use std::{
    collections::HashSet,
    sync::{Arc, RwLock},
    time::Duration,
};

use extensions_proto::moosync::types::{PlayerEvent, player_event::Event};
use player_proto::moosync::types::{PlayerData, RepeatMode};
use songs_proto::moosync::types::{PlaybackUrl, Song};
use types::{prelude::SongsExt, subscription::SubscriberList};

use crate::{PlayerDataExt, context::PersistContext};

#[derive(Clone)]
pub struct PlayerDataState {
    data: Arc<RwLock<PlayerData>>,
    persist_context: Arc<Box<dyn PersistContext>>,
    /// Fires when the active track changes (e.g., `Some(next_song)` on skip or
    /// `None` when cleared).
    pub on_song_changed: SubscriberList<Option<Song>>,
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
    playback_origin: Arc<RwLock<String>>,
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
        Self {
            data: Arc::new(RwLock::new(player_data)),
            persist_context: Arc::new(persist_context),
            on_song_changed: SubscriberList::new(),
            on_queue_updated: SubscriberList::new(),
            on_repeat_changed: SubscriberList::new(),
            on_player_event: SubscriberList::new(),
            on_volume_changed: SubscriberList::new(),
            on_seeked: SubscriberList::new(),
            on_song_skipped: SubscriberList::new(),
            on_song_replayed: SubscriberList::new(),
            playback_origin: Arc::new(RwLock::new(String::new())),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn set_playback_origin(&self, origin: &str) {
        *self.playback_origin.write().unwrap() = origin.to_string();
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn get_playback_origin(&self) -> String { self.playback_origin.read().unwrap().clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    fn persist(&self) {
        let pd = self.data.read().unwrap().clone();
        if let Err(e) = self.persist_context.persist(&pd) {
            tracing::error!("Failed to persist player data: {}", e);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_queue_updated(&self) {
        let queue = self.data.read().unwrap().song_queue.clone();
        self.on_queue_updated.emit(queue);
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_repeat_changed(&self) {
        let mode = RepeatMode::try_from(self.data.read().unwrap().repeat_mode).unwrap_or_default();
        self.on_repeat_changed.emit(mode);
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn emit_player_event(&self, event: Event) {
        let player_event = PlayerEvent { event: Some(event) };
        self.on_player_event.emit(player_event);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_queue(&self) -> Vec<Song> { self.data.read().unwrap().song_queue.clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_autoplay_queue(&self) -> Vec<Song> {
        self.data.read().unwrap().autoplay_queue.clone()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_autoplay_queue(&self, queue: Vec<Song>) {
        self.data.write().unwrap().autoplay_queue = queue;
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn queue_len(&self) -> usize { self.data.read().unwrap().song_queue.len() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_queue_empty(&self) -> bool { self.data.read().unwrap().song_queue.is_empty() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_current_idx(&self) -> usize { self.data.read().unwrap().current_idx as usize }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn current_song(&self) -> Option<Song> { self.data.read().unwrap().current_song().cloned() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn song_at(&self, idx: usize) -> Option<Song> {
        self.data.read().unwrap().song_queue.get(idx).cloned()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn peek_next_song(&self) -> Option<Song> {
        let (mode, next_idx) = {
            let data = self.data.read().unwrap();
            let mode = RepeatMode::try_from(data.repeat_mode).unwrap_or_default();
            (mode, (data.current_idx as usize).saturating_add(1))
        };
        match mode {
            RepeatMode::RepeatOnce | RepeatMode::RepeatInfinite => self.current_song(),
            RepeatMode::RepeatNone => self.song_at(next_idx),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_repeat_mode(&self) -> RepeatMode {
        RepeatMode::try_from(self.data.read().unwrap().repeat_mode).unwrap_or_default()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_playing(&self) -> bool { self.data.read().unwrap().is_playing }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn queue_song_ids(&self) -> HashSet<String> {
        self.data
            .read()
            .unwrap()
            .song_queue
            .iter()
            .filter_map(|s| s.get_id().map(|id| id.into_owned()))
            .collect()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn upcoming_songs_to_prefetch(&self) -> Vec<Song> {
        let data = self.data.read().unwrap();
        let start = (data.current_idx as usize).saturating_add(1);
        let end = (start + 15).min(data.song_queue.len());
        if start >= end {
            return Vec::new();
        }
        data.song_queue[start..end].to_vec()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn append_songs(&self, songs: Vec<Song>) {
        self.data.write().unwrap().append_songs(songs);
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn insert_songs_next(&self, songs: Vec<Song>) {
        self.data.write().unwrap().insert_songs_next(songs);
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn insert_song_at(&self, idx: usize, song: Song) {
        {
            let mut data = self.data.write().unwrap();
            let insert_pos = idx.min(data.song_queue.len());
            let was_empty = data.song_queue.is_empty();
            data.insert_songs_at(insert_pos, vec![song]);
            if !was_empty && insert_pos <= data.current_idx as usize {
                data.current_idx += 1;
            }
        }
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn promote_next_song(&self, song: Song) {
        {
            let mut data = self.data.write().unwrap();
            if data.song_queue.is_empty() {
                data.clear_and_set(vec![song]);
            } else {
                data.insert_songs_next(vec![song]);
                data.advance_index();
            }
        }
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn clear_and_set(&self, songs: Vec<Song>) {
        self.data.write().unwrap().clear_and_set(songs);
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn clear_and_set_with_index(&self, songs: Vec<Song>, idx: usize) {
        {
            let mut data = self.data.write().unwrap();
            let len = songs.len();
            data.clear_and_set(songs);
            if len > 0 {
                data.set_index(idx.min(len - 1));
            }
        }
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn play_now_at_current(&self, songs: Vec<Song>) {
        {
            let mut pd = self.data.write().unwrap();
            let insert_pos = pd.current_idx as usize;
            pd.insert_songs_at(insert_pos, songs);
            pd.set_index(insert_pos);
        }
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn shuffle(&self) {
        self.data.write().unwrap().shuffle_queue();
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_repeat_mode(&self, mode: RepeatMode) {
        self.data.write().unwrap().set_repeat_mode(mode);
        self.emit_repeat_changed();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_is_playing(&self, is_playing: bool) {
        self.data.write().unwrap().is_playing = is_playing;
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn advance_index(&self) {
        self.data.write().unwrap().advance_index();
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn rewind_index(&self) {
        self.data.write().unwrap().rewind_index();
        self.persist();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_index(&self, idx: usize) -> bool {
        let mut data = self.data.write().unwrap();
        if idx >= data.song_queue.len() {
            return false;
        }
        data.set_index(idx);
        drop(data);
        self.persist();
        true
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_at_index(&self, idx: usize) {
        self.data.write().unwrap().remove_at_index(idx);
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn clear_except_current(&self) -> bool {
        let is_single = {
            let mut data = self.data.write().unwrap();
            let is_single = data.song_queue.len() == 1;
            data.clear_except_current();
            is_single
        };
        self.emit_queue_updated();
        is_single
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn reorder(&self, from_idx: usize, to_idx: usize) {
        self.data.write().unwrap().reorder(from_idx, to_idx);
        self.emit_queue_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn update_song_in_queue(&self, updated_song: &Song) {
        let Some(target_id) = updated_song.song.as_ref().and_then(|s| s.id.as_deref()) else {
            return;
        };
        let mut merged_current: Option<Song> = None;
        let mut changed = false;
        {
            let mut data = self.data.write().unwrap();
            let current_idx = data.current_idx as usize;
            for (idx, queued) in data.song_queue.iter_mut().enumerate() {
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
            self.on_song_changed.emit(Some(current));
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn update_prefetched_playback_url(&self, song_id: &str, playback_url: PlaybackUrl) {
        let updated = {
            let mut data = self.data.write().unwrap();
            let mut updated = false;
            for queued in &mut data.song_queue {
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
