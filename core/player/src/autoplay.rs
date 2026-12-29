use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};

use async_trait::async_trait;
use rand::Rng;
use songs_proto::moosync::types::{PlaybackUrl, Song};
use tracing::Instrument;
use types::{prelude::SongsExt, subscription::SubscriberList};

pub const DEFAULT_PLAY_HISTORY_LIMIT: usize = 15;
pub const DEFAULT_AUTOPLAY_WEIGHT: u8 = 50;
pub const DEFAULT_AUTOPLAY_REFILL_THRESHOLD: usize = 10;

#[async_trait]
pub trait AutoplayResolver: Send + Sync {
    async fn fetch_recommendations(&self, related_songs: Vec<Song>) -> Vec<Song>;
}

#[derive(Debug)]
pub struct AutoplayState {
    history: VecDeque<Song>,
    history_ids: HashSet<String>,
    queue: Vec<Song>,
    enabled: bool,
    weight: u8,
}

impl Default for AutoplayState {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl AutoplayState {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self::new_with_queue(Vec::new()) }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_queue(queue: Vec<Song>) -> Self {
        Self {
            history: VecDeque::new(),
            history_ids: HashSet::new(),
            queue,
            enabled: true,
            weight: DEFAULT_AUTOPLAY_WEIGHT,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_enabled(&self) -> bool { self.enabled }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_enabled(&mut self, enabled: bool) -> bool {
        self.enabled = enabled;
        if !enabled && !self.queue.is_empty() {
            self.queue.clear();
            return true;
        }
        false
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn weight(&self) -> u8 { self.weight }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_weight(&mut self, weight: u8) { self.weight = weight.min(100); }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn record_history(&mut self, song: Song, max_len: usize) {
        if max_len == 0 {
            return;
        }

        let id = song.get_id().map(|id| id.into_owned());
        if let Some(ref song_id) = id {
            if self.history_ids.contains(song_id) {
                return;
            }
            self.history_ids.insert(song_id.clone());
        }

        while self.history.len() >= max_len {
            if let Some(evicted) = self.history.pop_front()
                && let Some(evicted_id) = evicted.get_id()
            {
                self.history_ids.remove(evicted_id.as_ref());
            }
        }

        self.history.push_back(song);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn history_songs(&self) -> Vec<Song> { self.history.iter().cloned().collect() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn queue(&self) -> Vec<Song> { self.queue.clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn queue_len(&self) -> usize { self.queue.len() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn append_queue(&mut self, songs: Vec<Song>, exclude_ids: &HashSet<String>) -> usize {
        let mut seen: HashSet<String> = self
            .queue
            .iter()
            .filter_map(|s| s.get_id().map(|id| id.into_owned()))
            .collect();
        let initial_len = self.queue.len();
        for song in songs {
            let Some(song_id) = song.get_id().map(|id| id.into_owned()) else {
                self.queue.push(song);
                continue;
            };
            if exclude_ids.contains(&song_id) || !seen.insert(song_id) {
                continue;
            }
            self.queue.push(song);
        }
        self.queue.len() - initial_len
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn take_first(&mut self) -> Option<Song> {
        if self.queue.is_empty() {
            return None;
        }
        Some(self.queue.remove(0))
    }

    /// Clones the first autoplay candidate without removing it from the queue.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn peek_first(&self) -> Option<Song> { self.queue.first().cloned() }

    /// Removes and returns the first queued song matching `song_id`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn take_by_id(&mut self, song_id: &str) -> Option<Song> {
        let idx = self
            .queue
            .iter()
            .position(|s| s.get_id().as_deref() == Some(song_id))?;
        Some(self.queue.remove(idx))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn take_at(&mut self, idx: usize) -> Option<Song> {
        if idx >= self.queue.len() {
            return None;
        }
        Some(self.queue.remove(idx))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        if from >= self.queue.len() || to >= self.queue.len() || from == to {
            return false;
        }
        let item = self.queue.remove(from);
        self.queue.insert(to, item);
        true
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn should_pick_autoplay(&self, at_queue_end: bool) -> bool {
        if !self.enabled || self.queue.is_empty() {
            return false;
        }
        if at_queue_end {
            return true;
        }
        if self.weight == 0 {
            return false;
        }
        if self.weight >= 100 {
            return true;
        }
        rand::rng().random_bool(f64::from(self.weight) / 100.0)
    }
}

#[derive(Clone)]
pub struct AutoplayHandler {
    state: Arc<RwLock<AutoplayState>>,
    resolver: Arc<RwLock<Option<Arc<dyn AutoplayResolver>>>>,
    is_fetching: Arc<AtomicBool>,
    pub on_queue_updated: Arc<SubscriberList<Vec<Song>>>,
}

impl Default for AutoplayHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl AutoplayHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self::new_with_queue(Vec::new()) }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_queue(queue: Vec<Song>) -> Self {
        Self {
            state: Arc::new(RwLock::new(AutoplayState::new_with_queue(queue))),
            resolver: Arc::new(RwLock::new(None)),
            is_fetching: Arc::new(AtomicBool::new(false)),
            on_queue_updated: Arc::new(SubscriberList::new()),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_resolver(&self, resolver: Arc<dyn AutoplayResolver>) {
        *self.resolver.write().unwrap() = Some(resolver);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_enabled(&self, enabled: bool) {
        if self.state.write().unwrap().set_enabled(enabled) {
            self.on_queue_updated.emit(Vec::new());
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_weight(&self, weight: u8) { self.state.write().unwrap().set_weight(weight); }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_queue(&self) -> Vec<Song> { self.state.read().unwrap().queue() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn move_item(&self, from: usize, to: usize) -> bool {
        let (moved, remaining) = {
            let mut state = self.state.write().unwrap();
            let moved = state.move_item(from, to);
            let remaining = if moved { state.queue() } else { Vec::new() };
            (moved, remaining)
        };
        if moved {
            self.on_queue_updated.emit(remaining);
        }
        moved
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn take_at(&self, idx: usize, exclude_ids: HashSet<String>) -> Option<Song> {
        let (song, remaining) = {
            let mut state = self.state.write().unwrap();
            let song = state.take_at(idx);
            let remaining = state.queue();
            (song, remaining)
        };
        if song.is_some() {
            self.on_queue_updated.emit(remaining);
            self.maybe_fetch(exclude_ids);
        }
        song
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn take_next(&self, at_queue_end: bool, exclude_ids: HashSet<String>) -> Option<Song> {
        let (song, remaining) = {
            let mut state = self.state.write().unwrap();
            if !state.should_pick_autoplay(at_queue_end) {
                return None;
            }
            let song = state.take_first();
            let remaining = state.queue();
            (song, remaining)
        };
        if song.is_some() {
            self.on_queue_updated.emit(remaining);
            self.maybe_fetch(exclude_ids);
        }
        song
    }

    /// Picks a candidate autoplay track for prequeuing without removing it from
    /// the queue yet. Call `take_by_id` once playback actually transitions
    /// to the prequeued track.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn peek_next(&self, at_queue_end: bool) -> Option<Song> {
        let state = self.state.read().unwrap();
        if !state.should_pick_autoplay(at_queue_end) {
            return None;
        }
        state.peek_first()
    }

    /// Consumes a previously peeked autoplay song by ID when its transition
    /// activates, emitting queue updates and refilling recommendations if
    /// needed.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn take_by_id(&self, song_id: &str, exclude_ids: HashSet<String>) -> Option<Song> {
        let (song, remaining) = {
            let mut state = self.state.write().unwrap();
            let song = state.take_by_id(song_id);
            let remaining = state.queue();
            (song, remaining)
        };
        if song.is_some() {
            self.on_queue_updated.emit(remaining);
            self.maybe_fetch(exclude_ids);
        }
        song
    }

    /// Returns the first autoplay track without removing it from the queue.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn peek_first(&self) -> Option<Song> { self.state.read().unwrap().peek_first() }

    /// Returns up to the first 15 autoplay tracks eligible for prefetching.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn upcoming_songs_to_prefetch(&self) -> Vec<Song> {
        let state = self.state.read().unwrap();
        if !state.is_enabled() {
            return Vec::new();
        }
        let end = 15.min(state.queue.len());
        state.queue[..end].to_vec()
    }

    /// Updates `playback_url` on matching autoplay entries in place without
    /// emitting `on_queue_updated`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn update_prefetched_playback_url(&self, song_id: &str, playback_url: PlaybackUrl) -> bool {
        let mut state = self.state.write().unwrap();
        let mut updated = false;
        for queued in &mut state.queue {
            if queued.get_id().as_deref() == Some(song_id)
                && let Some(ref mut inner) = queued.song
            {
                inner.playback_url = Some(playback_url.clone());
                updated = true;
            }
        }
        updated
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn record_and_maybe_fetch(&self, song: Song, exclude_ids: HashSet<String>) {
        self.state
            .write()
            .unwrap()
            .record_history(song, DEFAULT_PLAY_HISTORY_LIMIT);
        self.maybe_fetch(exclude_ids);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn maybe_fetch(&self, exclude_ids: HashSet<String>) {
        let related_songs = {
            let state = self.state.read().unwrap();
            if !state.is_enabled() || state.queue_len() >= DEFAULT_AUTOPLAY_REFILL_THRESHOLD {
                return;
            }
            state.history_songs()
        };

        let Some(resolver) = self.resolver.read().unwrap().clone() else {
            return;
        };
        if self
            .is_fetching
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }

        let state = Arc::clone(&self.state);
        let is_fetching = Arc::clone(&self.is_fetching);
        let on_queue_updated = Arc::clone(&self.on_queue_updated);

        tokio::spawn(
            async move {
                let recommendations = resolver.fetch_recommendations(related_songs).await;
                let updated_queue = {
                    let mut guard = state.write().unwrap();
                    if guard.is_enabled() && guard.queue_len() < DEFAULT_AUTOPLAY_REFILL_THRESHOLD {
                        let added = guard.append_queue(recommendations, &exclude_ids);
                        if added > 0 { Some(guard.queue()) } else { None }
                    } else {
                        None
                    }
                };
                is_fetching.store(false, Ordering::SeqCst);
                if let Some(queue) = updated_queue {
                    on_queue_updated.emit(queue);
                }
            }
            .in_current_span(),
        );
    }
}
