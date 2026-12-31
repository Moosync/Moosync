use std::{
    collections::HashSet,
    iter::repeat_n,
    sync::{Arc, RwLock},
    time::Duration,
};

use extensions_proto::moosync::types::{PlayerEvent, player_event::Event};
use player_proto::moosync::types::{PlayerData, RepeatMode};
use rand::{rng, seq::SliceRandom};
use songs_proto::moosync::types::{PlaybackSource, PlaybackUrl, Song};
use types::{prelude::SongsExt, subscription::SubscriberList};

use crate::{PlayerDataExt, context::PersistContext};

struct QueueBundle {
    data: PlayerData,
    sources: Vec<PlaybackSource>,
}

#[derive(Clone)]
pub struct PlayerDataState {
    bundle: Arc<RwLock<QueueBundle>>,
    persist_context: Arc<Box<dyn PersistContext>>,
    /// Fires when the active track changes (e.g., `Some(next_song)` on skip or
    /// `None` when cleared).
    pub on_song_changed: SubscriberList<Option<Song>>,
    /// Fires when the active track's metadata is updated in place (e.g.,
    /// resolved duration or cover art) without starting a new track.
    pub on_song_metadata_updated: SubscriberList<Song>,
    /// Fires when queue items are added, removed, or reordered (e.g.,
    /// `play_now` or `shuffle`).
    pub on_queue_updated: SubscriberList<Vec<Song>>,
    /// Fires when repeat mode changes (e.g., `RepeatNone` -> `RepeatInfinite`).
    pub on_repeat_changed: SubscriberList<RepeatMode>,
    /// Broadcasts final player events to UI and external consumers (e.g.,
    /// playbar updates); do not listen here for backend triggers.
    pub on_player_event: SubscriberList<PlayerEvent>,
    /// Fires when volume changes in `0..=100` (e.g., slider moved to `75`).
    pub on_volume_changed: SubscriberList<u8>,
    /// Fires when playback seeks to a new timestamp (e.g.,
    /// `Duration::from_secs(30)`).
    pub on_seeked: SubscriberList<Duration>,
    /// Fires when the user explicitly clicks the Skip Song (dislike) button.
    pub on_song_skipped: SubscriberList<Song>,
    /// Fires when the user replays a track (Previous to restart/revisit or
    /// repeat mode looping the active track).
    pub on_song_replayed: SubscriberList<Song>,
    /// Fires after `on_queue_updated` when the user adds or removes queue
    /// items, but not when playback advances, reorders, or consumes
    /// autoplay tracks.
    pub on_queue_edited: SubscriberList<()>,
}

impl PlayerDataState {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(persist_context: Box<dyn PersistContext>) -> Self {
        let mut player_data = match persist_context.load() {
            Ok(data) => data,
            Err(e) => {
                tracing::error!("Failed to load player data: {:?}", e);
                PlayerData::default()
            }
        };
        if player_data.current_idx as usize >= player_data.song_queue.len() {
            player_data.current_idx = 0;
        }
        let sources = vec![PlaybackSource::Unknown; player_data.song_queue.len()];
        Self {
            bundle: Arc::new(RwLock::new(QueueBundle {
                data: player_data,
                sources,
            })),
            persist_context: Arc::new(persist_context),
            on_song_changed: SubscriberList::new(),
            on_song_metadata_updated: SubscriberList::new(),
            on_queue_updated: SubscriberList::new(),
            on_repeat_changed: SubscriberList::new(),
            on_player_event: SubscriberList::new(),
            on_volume_changed: SubscriberList::new(),
            on_seeked: SubscriberList::new(),
            on_song_skipped: SubscriberList::new(),
            on_song_replayed: SubscriberList::new(),
            on_queue_edited: SubscriberList::new(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn persist(&self) {
        let pd = self.bundle.read().unwrap().data.clone();
        if let Err(e) = self.persist_context.persist(&pd) {
            tracing::error!("Failed to persist player data: {}", e);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_queue_updated(&self) {
        let queue = self.bundle.read().unwrap().data.song_queue.clone();
        self.on_queue_updated.emit(queue);
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_queue_edited(&self) {
        self.emit_queue_updated();
        self.on_queue_edited.emit(());
    }

    /// Emits a queue edit unless the change only consumed an autoplay track.
    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_queue_changed_by(&self, origin: PlaybackSource) {
        if origin == PlaybackSource::Autoplay {
            self.emit_queue_updated();
            return;
        }
        self.emit_queue_edited();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_repeat_changed(&self) {
        let mode =
            RepeatMode::try_from(self.bundle.read().unwrap().data.repeat_mode).unwrap_or_default();
        self.on_repeat_changed.emit(mode);
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn emit_player_event(&self, event: Event) {
        let player_event = PlayerEvent { event: Some(event) };
        self.on_player_event.emit(player_event);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_queue(&self) -> Vec<Song> { self.bundle.read().unwrap().data.song_queue.clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_autoplay_queue(&self) -> Vec<Song> {
        self.bundle.read().unwrap().data.autoplay_queue.clone()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_autoplay_queue(&self, queue: Vec<Song>) {
        self.bundle.write().unwrap().data.autoplay_queue = queue;
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn queue_len(&self) -> usize { self.bundle.read().unwrap().data.song_queue.len() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_queue_empty(&self) -> bool { self.bundle.read().unwrap().data.song_queue.is_empty() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_current_idx(&self) -> usize { self.bundle.read().unwrap().data.current_idx as usize }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn current_song(&self) -> Option<Song> {
        self.bundle.read().unwrap().data.current_song().cloned()
    }

    /// Returns the playback origin associated with the currently active queue
    /// item.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn current_playback_source(&self) -> PlaybackSource {
        let guard = self.bundle.read().unwrap();
        guard
            .sources
            .get(guard.data.current_idx as usize)
            .copied()
            .unwrap_or(PlaybackSource::Unknown)
    }

    /// Returns the playback origin for the queue item at `idx`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn playback_source_at(&self, idx: usize) -> PlaybackSource {
        self.bundle
            .read()
            .unwrap()
            .sources
            .get(idx)
            .copied()
            .unwrap_or(PlaybackSource::Unknown)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn song_at(&self, idx: usize) -> Option<Song> {
        self.bundle
            .read()
            .unwrap()
            .data
            .song_queue
            .get(idx)
            .cloned()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn peek_next_song(&self) -> Option<Song> {
        let (mode, next_idx) = {
            let guard = self.bundle.read().unwrap();
            let mode = RepeatMode::try_from(guard.data.repeat_mode).unwrap_or_default();
            (mode, (guard.data.current_idx as usize).saturating_add(1))
        };
        match mode {
            RepeatMode::RepeatOnce | RepeatMode::RepeatInfinite => self.current_song(),
            RepeatMode::RepeatNone => self.song_at(next_idx),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_repeat_mode(&self) -> RepeatMode {
        RepeatMode::try_from(self.bundle.read().unwrap().data.repeat_mode).unwrap_or_default()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_playing(&self) -> bool { self.bundle.read().unwrap().data.is_playing }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn queue_song_ids(&self) -> HashSet<String> {
        self.bundle
            .read()
            .unwrap()
            .data
            .song_queue
            .iter()
            .filter_map(|s| s.get_id().map(|id| id.into_owned()))
            .collect()
    }

    /// Returns songs the user queued that should steer autoplay: every upcoming
    /// track plus the active one unless autoplay picked it. Already passed
    /// tracks only count through qualified play history.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn autoplay_seed_songs(&self) -> Vec<Song> {
        let is_autoplay_pick = self.current_playback_source() == PlaybackSource::Autoplay;
        let guard = self.bundle.read().unwrap();
        let current_idx = guard.data.current_idx as usize;
        let start = current_idx + usize::from(is_autoplay_pick);
        let seeds: Vec<Song> = guard.data.song_queue.iter().skip(start).cloned().collect();
        if seeds.is_empty()
            && is_autoplay_pick
            && let Some(current) = guard.data.song_queue.get(current_idx)
        {
            return vec![current.clone()];
        }
        seeds
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn upcoming_songs_to_prefetch(&self) -> Vec<Song> {
        let guard = self.bundle.read().unwrap();
        let start = (guard.data.current_idx as usize).saturating_add(1);
        let end = (start + 15).min(guard.data.song_queue.len());
        if start >= end {
            return Vec::new();
        }
        guard.data.song_queue[start..end].to_vec()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn append_songs(&self, songs: Vec<Song>) {
        self.append_songs_with_origin(songs, PlaybackSource::Manual);
    }

    /// Appends songs to the end of the queue with an explicit playback origin.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn append_songs_with_origin(&self, songs: Vec<Song>, origin: PlaybackSource) {
        {
            let mut guard = self.bundle.write().unwrap();
            let count = songs.len();
            guard.data.append_songs(songs);
            guard.sources.extend(repeat_n(origin, count));
        }
        self.emit_queue_edited();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn insert_songs_next(&self, songs: Vec<Song>) {
        self.insert_songs_next_with_origin(songs, PlaybackSource::Manual);
    }

    /// Inserts songs immediately after the current track with an explicit
    /// playback origin.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn insert_songs_next_with_origin(&self, songs: Vec<Song>, origin: PlaybackSource) {
        {
            let mut guard = self.bundle.write().unwrap();
            let count = songs.len();
            let insert_pos = ((guard.data.current_idx as usize) + 1).min(guard.sources.len());
            guard.data.insert_songs_next(songs);
            guard
                .sources
                .splice(insert_pos..insert_pos, repeat_n(origin, count));
        }
        self.emit_queue_edited();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn insert_song_at(&self, idx: usize, song: Song) {
        self.insert_song_at_with_origin(idx, song, PlaybackSource::Manual);
    }

    /// Inserts a single song at `idx` with an explicit playback origin.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn insert_song_at_with_origin(&self, idx: usize, song: Song, origin: PlaybackSource) {
        {
            let mut guard = self.bundle.write().unwrap();
            let insert_pos = idx.min(guard.data.song_queue.len());
            let was_empty = guard.data.song_queue.is_empty();
            guard.data.insert_songs_at(insert_pos, vec![song]);
            guard.sources.insert(insert_pos, origin);
            if !was_empty && insert_pos <= guard.data.current_idx as usize {
                guard.data.current_idx += 1;
            }
        }
        self.emit_queue_edited();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn promote_next_song(&self, song: Song) {
        self.promote_next_song_with_origin(song, PlaybackSource::Autoplay);
    }

    /// Promotes a song into the next slot and advances `current_idx` to it,
    /// recording its playback origin.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn promote_next_song_with_origin(&self, song: Song, origin: PlaybackSource) {
        {
            let mut guard = self.bundle.write().unwrap();
            if guard.data.song_queue.is_empty() {
                guard.data.clear_and_set(vec![song]);
                guard.sources = vec![origin];
            } else {
                let insert_pos = ((guard.data.current_idx as usize) + 1).min(guard.sources.len());
                guard.data.insert_songs_next(vec![song]);
                guard.sources.insert(insert_pos, origin);
                guard.data.advance_index();
            }
        }
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn clear_and_set(&self, songs: Vec<Song>) {
        self.clear_and_set_with_origin(songs, PlaybackSource::Manual);
    }

    /// Replaces the entire queue with `songs`, tagging each item with `origin`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn clear_and_set_with_origin(&self, songs: Vec<Song>, origin: PlaybackSource) {
        {
            let mut guard = self.bundle.write().unwrap();
            let count = songs.len();
            guard.data.clear_and_set(songs);
            guard.sources = vec![origin; count];
        }
        self.emit_queue_changed_by(origin);
    }

    /// Replaces the entire queue with `songs` and selects the item at `idx`,
    /// tagging each item with `origin`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn clear_and_set_with_index(&self, songs: Vec<Song>, idx: usize, origin: PlaybackSource) {
        {
            let mut guard = self.bundle.write().unwrap();
            let count = songs.len();
            guard.data.clear_and_set(songs);
            guard.sources = vec![origin; count];
            if count > 0 {
                guard.data.set_index(idx.min(count - 1));
            }
        }
        self.emit_queue_edited();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn play_now_at_current(&self, songs: Vec<Song>) {
        self.play_now_at_current_with_origin(songs, PlaybackSource::Manual);
    }

    /// Inserts `songs` at `current_idx` and selects the first inserted item,
    /// tagging each item with `origin`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn play_now_at_current_with_origin(&self, songs: Vec<Song>, origin: PlaybackSource) {
        {
            let mut guard = self.bundle.write().unwrap();
            let count = songs.len();
            let insert_pos = (guard.data.current_idx as usize).min(guard.data.song_queue.len());
            guard.data.insert_songs_at(insert_pos, songs);
            guard
                .sources
                .splice(insert_pos..insert_pos, repeat_n(origin, count));
            guard.data.set_index(insert_pos);
        }
        self.emit_queue_changed_by(origin);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn shuffle(&self) {
        {
            let mut guard = self.bundle.write().unwrap();
            let bundle = &mut *guard;
            let len = bundle.data.song_queue.len();
            if len > 1 {
                let current_idx = (bundle.data.current_idx as usize).min(len - 1);
                let current_song = bundle.data.song_queue.remove(current_idx);
                let current_source = bundle.sources.remove(current_idx);

                let mut pairs: Vec<(Song, PlaybackSource)> = bundle
                    .data
                    .song_queue
                    .drain(..)
                    .zip(bundle.sources.drain(..))
                    .collect();
                let mut generator = rng();
                pairs.shuffle(&mut generator);

                let (mut songs, mut sources): (Vec<Song>, Vec<PlaybackSource>) =
                    pairs.into_iter().unzip();
                songs.insert(current_idx, current_song);
                sources.insert(current_idx, current_source);
                bundle.data.song_queue = songs;
                bundle.sources = sources;
            }
        }
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_repeat_mode(&self, mode: RepeatMode) {
        self.bundle.write().unwrap().data.set_repeat_mode(mode);
        self.emit_repeat_changed();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_is_playing(&self, is_playing: bool) {
        self.bundle.write().unwrap().data.is_playing = is_playing;
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn advance_index(&self) {
        self.bundle.write().unwrap().data.advance_index();
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn rewind_index(&self) {
        self.bundle.write().unwrap().data.rewind_index();
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_index(&self, idx: usize) -> bool {
        let mut guard = self.bundle.write().unwrap();
        if idx >= guard.data.song_queue.len() {
            return false;
        }
        guard.data.set_index(idx);
        drop(guard);
        self.persist();
        true
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_at_index(&self, idx: usize) {
        {
            let mut guard = self.bundle.write().unwrap();
            if idx < guard.data.song_queue.len() {
                guard.data.remove_at_index(idx);
                if idx < guard.sources.len() {
                    guard.sources.remove(idx);
                }
            }
        }
        self.emit_queue_edited();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn clear_except_current(&self) -> bool {
        let is_single = {
            let mut guard = self.bundle.write().unwrap();
            let len = guard.data.song_queue.len();
            let is_single = len == 1;
            let current_idx = guard.data.current_idx as usize;
            if len > 1 && current_idx < len {
                let current_source = guard
                    .sources
                    .get(current_idx)
                    .copied()
                    .unwrap_or(PlaybackSource::Unknown);
                guard.sources = vec![current_source];
            } else if is_single {
                guard.sources.clear();
            }
            guard.data.clear_except_current();
            is_single
        };
        self.emit_queue_edited();
        is_single
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn reorder(&self, from_idx: usize, to_idx: usize) {
        {
            let mut guard = self.bundle.write().unwrap();
            if from_idx < guard.data.song_queue.len() && to_idx < guard.data.song_queue.len() {
                guard.data.reorder(from_idx, to_idx);
                if from_idx < guard.sources.len() && to_idx < guard.sources.len() {
                    let source = guard.sources.remove(from_idx);
                    guard.sources.insert(to_idx, source);
                }
            }
        }
        self.emit_queue_updated();
    }

    /// Merges updated metadata for matching queue entries and emits
    /// `on_song_metadata_updated` when the active track changed.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn update_song_in_queue(&self, updated_song: &Song) {
        let Some(target_id) = updated_song.song.as_ref().and_then(|s| s.id.as_deref()) else {
            return;
        };
        let mut merged_current: Option<Song> = None;
        let mut changed = false;
        {
            let mut guard = self.bundle.write().unwrap();
            let current_idx = guard.data.current_idx as usize;
            for (idx, queued) in guard.data.song_queue.iter_mut().enumerate() {
                if queued.song.as_ref().and_then(|s| s.id.as_deref()) == Some(target_id) {
                    queued.merge(updated_song);
                    changed = true;
                    if idx == current_idx {
                        merged_current = Some(queued.clone());
                    }
                }
            }
        }
        if changed {
            self.persist();
        }
        if let Some(current) = merged_current {
            self.on_song_metadata_updated.emit(current);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn update_prefetched_playback_url(&self, song_id: &str, playback_url: PlaybackUrl) {
        let updated = {
            let mut guard = self.bundle.write().unwrap();
            let data = &mut guard.data;
            let mut updated = false;
            for queued in data
                .song_queue
                .iter_mut()
                .chain(data.autoplay_queue.iter_mut())
            {
                if queued.get_id().as_deref() == Some(song_id)
                    && let Some(ref mut inner) = queued.song
                {
                    inner.playback_url = Some(playback_url.clone());
                    updated = true;
                }
            }
            updated
        };
        if updated {
            self.persist();
        }
    }
}
