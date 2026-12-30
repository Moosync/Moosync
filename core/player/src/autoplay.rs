use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use rand::Rng;
use songs_proto::moosync::types::Song;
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

    /// Replaces the entire autoplay queue with fresh recommendations while
    /// excluding songs already in the manual queue and deduplicating entries.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn replace_queue(&mut self, songs: Vec<Song>, exclude_ids: &HashSet<String>) -> usize {
        self.queue.clear();
        self.append_queue(songs, exclude_ids)
    }

    /// Removes any queued autoplay song matching `song_id`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_by_id(&mut self, song_id: &str) -> bool {
        let initial_len = self.queue.len();
        self.queue
            .retain(|s| s.get_id().as_deref() != Some(song_id));
        self.queue.len() != initial_len
    }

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
    pub fn take_random(&mut self) -> Option<Song> {
        if self.queue.is_empty() {
            return None;
        }
        let idx = rand::rng().random_range(0..self.queue.len());
        Some(self.queue.remove(idx))
    }

    /// Removes and returns the first queued autoplay song so playback matches
    /// the order displayed in the Auto-play Queue.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn take_first(&mut self) -> Option<Song> {
        if self.queue.is_empty() {
            return None;
        }
        Some(self.queue.remove(0))
    }

    /// Clones a random autoplay candidate without removing it from the queue.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn peek_random(&self) -> Option<Song> {
        if self.queue.is_empty() {
            return None;
        }
        let idx = rand::rng().random_range(0..self.queue.len());
        self.queue.get(idx).cloned()
    }

    /// Clones the first queued autoplay candidate without removing it.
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

    /// Returns `true` if `song_id` is still present in the autoplay queue.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn contains_id(&self, song_id: &str) -> bool {
        self.queue
            .iter()
            .any(|s| s.get_id().as_deref() == Some(song_id))
    }

    /// Returns `true` if `song_id` is currently the first song in the autoplay
    /// queue.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_first_id(&self, song_id: &str) -> bool {
        self.queue
            .first()
            .and_then(|s| s.get_id())
            .as_deref()
            == Some(song_id)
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

pub struct AutoplayHandler {
    state: Arc<RwLock<AutoplayState>>,
    resolver: Arc<RwLock<Option<Arc<dyn AutoplayResolver>>>>,
    is_fetching: Arc<AtomicBool>,
    refresh_gen: Arc<AtomicU64>,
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
            refresh_gen: Arc::new(AtomicU64::new(0)),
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

    /// Directly replaces the autoplay queue, superseding any in-flight
    /// recommendation refresh task.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn replace_queue_direct(&self, songs: Vec<Song>) {
        self.refresh_gen.fetch_add(1, Ordering::SeqCst);
        let updated = {
            let mut state = self.state.write().unwrap();
            state.queue = songs;
            state.queue()
        };
        self.on_queue_updated.emit(updated);
    }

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

    /// Picks the next autoplay track for prequeuing without removing it from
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

    /// Returns `true` if `song_id` is still queued in autoplay (used to
    /// validate prequeued tracks).
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn contains_id(&self, song_id: &str) -> bool {
        self.state.read().unwrap().contains_id(song_id)
    }

    /// Returns `true` if `song_id` is currently at the head of the autoplay
    /// queue.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_first_id(&self, song_id: &str) -> bool {
        self.state.read().unwrap().is_first_id(song_id)
    }

    /// Removes any autoplay candidate matching `song_id` and emits an update.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_by_id(&self, song_id: &str) {
        let (removed, remaining) = {
            let mut state = self.state.write().unwrap();
            let removed = state.remove_by_id(song_id);
            let remaining = if removed { state.queue() } else { Vec::new() };
            (removed, remaining)
        };
        if removed {
            self.on_queue_updated.emit(remaining);
        }
    }

    /// Completely recalculates the autoplay queue from the full current main
    /// queue (played tracks still in queue, active track, and upcoming tracks).
    /// Superseded in-flight fetches are discarded via `refresh_gen`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn recalculate_for_queue(&self, queue_songs: Vec<Song>, exclude_ids: HashSet<String>) {
        if !self.state.read().unwrap().is_enabled() {
            return;
        }
        {
            let mut state = self.state.write().unwrap();
            for song in &queue_songs {
                state.record_history(song.clone(), DEFAULT_PLAY_HISTORY_LIMIT);
            }
        }
        let Some(resolver) = self.resolver.read().unwrap().clone() else {
            return;
        };
        let generation = self.refresh_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let state = Arc::clone(&self.state);
        let refresh_gen = Arc::clone(&self.refresh_gen);
        let on_queue_updated = Arc::clone(&self.on_queue_updated);

        tokio::spawn(
            async move {
                let recommendations = resolver.fetch_recommendations(queue_songs).await;
                if refresh_gen.load(Ordering::SeqCst) != generation {
                    return;
                }
                let updated_queue = {
                    let mut guard = state.write().unwrap();
                    if guard.is_enabled() {
                        guard.replace_queue(recommendations, &exclude_ids);
                        Some(guard.queue())
                    } else {
                        None
                    }
                };
                if let Some(queue) = updated_queue {
                    on_queue_updated.emit(queue);
                }
            }
            .in_current_span(),
        );
    }

    /// Records newly queued seed songs and refreshes the autoplay queue from
    /// recommendations so upcoming autoplay tracks adapt immediately.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn refresh_with_seeds(&self, seed_songs: Vec<Song>, exclude_ids: HashSet<String>) {
        if seed_songs.is_empty() {
            return;
        }
        let related_songs = {
            let mut state = self.state.write().unwrap();
            for song in seed_songs {
                state.record_history(song, DEFAULT_PLAY_HISTORY_LIMIT);
            }
            if !state.is_enabled() {
                return;
            }
            state.history_songs()
        };

        let Some(resolver) = self.resolver.read().unwrap().clone() else {
            return;
        };
        let generation = self.refresh_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let state = Arc::clone(&self.state);
        let refresh_gen = Arc::clone(&self.refresh_gen);
        let on_queue_updated = Arc::clone(&self.on_queue_updated);

        tokio::spawn(
            async move {
                let recommendations = resolver.fetch_recommendations(related_songs).await;
                if refresh_gen.load(Ordering::SeqCst) != generation {
                    return;
                }
                let updated_queue = {
                    let mut guard = state.write().unwrap();
                    if guard.is_enabled() && !recommendations.is_empty() {
                        guard.replace_queue(recommendations, &exclude_ids);
                        Some(guard.queue())
                    } else {
                        None
                    }
                };
                if let Some(queue) = updated_queue {
                    on_queue_updated.emit(queue);
                }
            }
            .in_current_span(),
        );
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
        let generation = self.refresh_gen.load(Ordering::SeqCst);

        let state = Arc::clone(&self.state);
        let is_fetching = Arc::clone(&self.is_fetching);
        let refresh_gen = Arc::clone(&self.refresh_gen);
        let on_queue_updated = Arc::clone(&self.on_queue_updated);

        tokio::spawn(
            async move {
                let recommendations = resolver.fetch_recommendations(related_songs).await;
                let updated_queue = if refresh_gen.load(Ordering::SeqCst) == generation {
                    let mut guard = state.write().unwrap();
                    if guard.is_enabled() && guard.queue_len() < DEFAULT_AUTOPLAY_REFILL_THRESHOLD {
                        let added = guard.append_queue(recommendations, &exclude_ids);
                        if added > 0 { Some(guard.queue()) } else { None }
                    } else {
                        None
                    }
                } else {
                    None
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
