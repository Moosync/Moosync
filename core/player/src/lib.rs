pub mod autoplay;
pub mod cache;
pub mod context;
pub mod error;
pub mod mux_player;
pub mod player_data_ext;
pub mod player_data_state;
mod prefetch;
mod rodio;
mod source;

#[cfg(test)]
mod autoplay_test;
#[cfg(test)]
mod lib_test;
#[cfg(test)]
mod lib_test_smoke;
#[cfg(test)]
mod mux_player_test;
#[cfg(test)]
mod player_data_ext_test;
#[cfg(test)]
mod player_data_state_test;
#[cfg(test)]
mod prefetch_test;
#[cfg(test)]
mod source_test;

use std::{
    collections::HashSet,
    env,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::Duration,
};

pub use autoplay::{AutoplayHandler, AutoplayResolver, DEFAULT_PLAY_HISTORY_LIMIT};
pub use cache::{DiskAudioCacheContext, NoopAudioCacheContext};
pub use context::{AudioPlayerContext, RodioPlayerContext};
#[cfg(any(test, debug_assertions))]
pub use context::{DummyAudioPlayerContext, DummyPersistContext};
use extensions_proto::moosync::types::{LoadingEvent, PlayerState, player_event::Event};
pub use mux_player::{CacheSongOutcome, MuxPlayer, ResolvedSongDetails};
pub use player_data_ext::PlayerDataExt;
pub use player_data_state::PlayerDataState;
use player_proto::moosync::types::RepeatMode;
use prefetch::PrefetchHandler;
pub use rodio::widevine::{CdmSource, CdmStatus, WidevineError, WidevineManager};
use songs_proto::moosync::types::{PlaybackSource, Song};
use source::get_valid_src;
pub use source::{FallbackResolution, SourceResolver};
use tokio::{
    runtime::Handle,
    sync::mpsc::{UnboundedSender, unbounded_channel},
    task::AbortHandle,
    time::interval,
};
use tracing::{Instrument, debug};
use types::{
    player::PlaybackAudioConfig,
    plugin::{Plugin, PluginContext},
    prelude::{SongsExt, core_to_proto_duration},
    subscription::SubscriberList,
};

use crate::{
    context::{PersistContext, file_persist::FilePersist},
    error::PlayerError,
};

#[derive(Default)]
struct FallbackStateInner {
    song_id: Option<String>,
    blacklist: HashSet<String>,
    active_extension: Option<String>,
}

#[derive(Default)]
struct FallbackState {
    inner: Mutex<FallbackStateInner>,
}

impl FallbackState {
    #[tracing::instrument(level = "debug", skip_all)]
    fn prepare_for_song(&self, song: &Song) -> HashSet<String> {
        let song_id = song.get_id().map(|id| id.into_owned());
        let mut inner = self.inner.lock().unwrap();
        if inner.song_id != song_id {
            inner.song_id = song_id;
            inner.blacklist.clear();
            inner.active_extension = None;
        }
        if let Some(ext) = inner.active_extension.take() {
            inner.blacklist.insert(ext);
        }
        inner.blacklist.clone()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn record_success(&self, blacklist: HashSet<String>, active_extension: Option<String>) {
        let mut inner = self.inner.lock().unwrap();
        inner.blacklist = blacklist;
        inner.active_extension = active_extension;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn record_failure(&self, blacklist: HashSet<String>) {
        self.inner.lock().unwrap().blacklist = blacklist;
    }
}

#[derive(Clone, PartialEq, Eq)]
enum PrequeueOrigin {
    QueueNext,
    Autoplay,
    Repeat,
}

#[derive(Clone)]
struct PrequeuedTrack {
    song: Song,
    origin: PrequeueOrigin,
}

#[derive(Default)]
struct PrequeueStateInner {
    track: Option<PrequeuedTrack>,
    epoch: u64,
}

#[derive(Default)]
struct PrequeueState {
    inner: Mutex<PrequeueStateInner>,
}

impl PrequeueState {
    /// Returns the current prequeue epoch before starting an async prequeue
    /// resolve.
    #[tracing::instrument(level = "debug", skip_all)]
    fn epoch(&self) -> u64 { self.inner.lock().unwrap().epoch }

    /// Clears any stored prequeued track, bumps epoch to reject in-flight
    /// resolves, and returns the new epoch.
    #[tracing::instrument(level = "debug", skip_all)]
    fn invalidate(&self) -> u64 {
        let mut inner = self.inner.lock().unwrap();
        inner.epoch = inner.epoch.wrapping_add(1);
        inner.track = None;
        inner.epoch
    }

    /// Returns a clone of the currently prequeued track, if any.
    #[tracing::instrument(level = "debug", skip_all)]
    fn get(&self) -> Option<PrequeuedTrack> { self.inner.lock().unwrap().track.clone() }

    /// Consumes the prequeued track when a transition activates and bumps
    /// epoch.
    #[tracing::instrument(level = "debug", skip_all)]
    fn take(&self) -> Option<PrequeuedTrack> {
        let mut inner = self.inner.lock().unwrap();
        inner.epoch = inner.epoch.wrapping_add(1);
        inner.track.take()
    }

    /// Stores `track` only if `expected_epoch` still matches; returns `false`
    /// if invalidated mid-resolve.
    #[tracing::instrument(level = "debug", skip_all)]
    fn store_if_current(&self, expected_epoch: u64, track: PrequeuedTrack) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if inner.epoch != expected_epoch {
            return false;
        }
        inner.track = Some(track);
        true
    }
}

const MAX_CONSECUTIVE_LOAD_FAILURES: u32 = 3;

pub struct PlayerHandler {
    pub player_data: PlayerDataState,
    pub(crate) player: Arc<MuxPlayer>,
    pub autoplay: AutoplayHandler,
    prequeue: PrequeueState,
    /// Receives notifications from `MuxPlayer::on_transition` when a pre-queued
    /// gapless transition becomes active on the audio thread.
    transition_rx: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
    /// Signaled immediately after the current track starts playing so the
    /// worker resolves and pre-queues the next track without blocking
    /// `play()`.
    resolve_next_tx: UnboundedSender<()>,
    resolve_next_rx: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
    fallback_state: FallbackState,
    pub(crate) prefetch: PrefetchHandler,
    widevine: Arc<WidevineManager>,
    transition_seq: AtomicU64,
    consecutive_load_failures: AtomicU32,
}

#[tracing::instrument(level = "debug", skip_all)]
fn is_stale_ended_track(ended_track_id: &str, player_data: &PlayerDataState) -> bool {
    if ended_track_id.is_empty() {
        return false;
    }
    let matches_current = player_data
        .current_song()
        .is_some_and(|song| song.get_id().as_deref() == Some(ended_track_id));
    if !matches_current {
        tracing::debug!(
            "Ignoring Ended event for non-current track: {}",
            ended_track_id
        );
        return true;
    }
    false
}

#[cfg(any(test, debug_assertions))]
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn should_enable_dummy_player() -> bool {
    if cfg!(test) {
        return true;
    }
    std::env::var_os("MOOSYNC_ENABLE_DUMMY_PLAYER").is_some()
}

#[plugin_macro::generate]
impl PlayerHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(data_dir: PathBuf) -> Arc<Self> {
        let rodio_ctx = RodioPlayerContext::new_with_data_dir(data_dir.clone());
        let widevine = rodio_ctx.widevine();
        let mut contexts: Vec<Arc<dyn AudioPlayerContext>> = vec![Arc::new(rodio_ctx)];
        #[cfg(any(test, debug_assertions))]
        if should_enable_dummy_player() {
            contexts.push(Arc::new(DummyAudioPlayerContext::new()));
        }
        Self::new_with_contexts_and_widevine(
            contexts,
            Box::new(FilePersist::new(data_dir)),
            widevine,
        )
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_contexts(
        contexts: Vec<Arc<dyn AudioPlayerContext>>,
        persist_context: Box<dyn PersistContext>,
    ) -> Arc<Self> {
        let widevine = WidevineManager::new(
            env::temp_dir().join("moosync_widevine"),
            #[cfg(target_os = "android")]
            None,
        );
        Self::new_with_contexts_and_widevine(contexts, persist_context, widevine)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_contexts_and_widevine(
        contexts: Vec<Arc<dyn AudioPlayerContext>>,
        persist_context: Box<dyn PersistContext>,
        widevine: Arc<WidevineManager>,
    ) -> Arc<Self> {
        let player_data = PlayerDataState::new(persist_context);
        let autoplay = AutoplayHandler::new_with_queue(player_data.get_autoplay_queue());
        let player_data_for_autoplay = player_data.clone();
        let _ = autoplay.on_queue_updated.listen(move |queue| {
            player_data_for_autoplay.set_autoplay_queue(queue);
        });
        let player = Arc::new(MuxPlayer::new_with_contexts(
            SubscriberList::new(),
            contexts,
        ));
        let (transition_tx, transition_rx) = unbounded_channel();
        player.on_transition.listen(move |()| {
            let _ = transition_tx.send(());
        });
        let (resolve_next_tx, resolve_next_rx) = unbounded_channel();
        let prefetch = PrefetchHandler::new(player_data.clone(), autoplay.clone());
        let ph = Arc::new(PlayerHandler {
            player_data,
            player,
            autoplay,
            prequeue: PrequeueState::default(),
            transition_rx: Mutex::new(Some(transition_rx)),
            resolve_next_tx,
            resolve_next_rx: Mutex::new(Some(resolve_next_rx)),
            fallback_state: FallbackState::default(),
            prefetch,
            widevine,
            transition_seq: AtomicU64::new(0),
            consecutive_load_failures: AtomicU32::new(0),
        });

        let ph_queue = ph.clone();
        ph.player_data.on_queue_updated.listen(move |_| {
            ph_queue.invalidate_prequeued_if_stale();
        });

        let ph_edited = ph.clone();
        ph.player_data.on_queue_edited.listen(move |()| {
            ph_edited.autoplay.recalculate_for_queue(
                ph_edited.player_data.autoplay_seed_songs(),
                ph_edited.player_data.queue_song_ids(),
            );
        });

        let ph_repeat = ph.clone();
        ph.player_data.on_repeat_changed.listen(move |_| {
            ph_repeat.invalidate_prequeued_if_stale();
        });

        let ph_autoplay = ph.clone();
        let _ = ph.autoplay.on_queue_updated.listen(move |_| {
            ph_autoplay.invalidate_prequeued_if_stale();
        });

        // Subscribe to backend events directly (not player_data), because
        // on_prequeued_transition() emits Ended("") onto player_data for
        // gapless/crossfade switches without a backend Ended event.
        let ph_events = ph.clone();
        ph.player.on_player_event.listen(move |event| {
            if let Some(Event::Ended(ref ended_track_id)) = event.event
                && is_stale_ended_track(ended_track_id, &ph_events.player_data)
            {
                return;
            }
            ph_events.player_data.on_player_event.emit(event.clone());
            match event.event {
                Some(Event::Play(_)) => ph_events.player_data.set_is_playing(true),
                Some(Event::Pause(_)) => ph_events.player_data.set_is_playing(false),
                _ => {}
            }
            let ph_task = ph_events.clone();
            tokio::spawn(
                async move {
                    match event.event {
                        Some(Event::Ended(_)) => ph_task.on_song_ended().await,
                        Some(Event::Error(err)) => ph_task.on_player_error(err).await,
                        _ => {}
                    }
                }
                .in_current_span(),
            );
        });

        ph
    }

    /// Returns the shared [`WidevineManager`] for CDM discovery, download, and
    /// status events.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn widevine(&self) -> Arc<WidevineManager> { Arc::clone(&self.widevine) }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn add_context(&self, context: Arc<dyn AudioPlayerContext>) {
        self.player.add_player(context);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_context(&self, id: &str) { self.player.remove_player(id); }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_player_ids(&self) -> Vec<String> { self.player.get_player_ids() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_active_player_id(&self) -> Option<String> { self.player.get_active_player_id() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_playback_source(&self) -> String { self.player.get_playback_source() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn on_playback_source_changed(&self) -> &SubscriberList<String> {
        &self.player.on_playback_source_changed
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_cache_status(&self) -> String { self.player.get_cache_status() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn on_cache_status_changed(&self) -> &SubscriberList<String> {
        &self.player.on_cache_status_changed
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_player_state(&self) -> i32 { self.player.get_player_state().await as i32 }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_volume(&self) -> u8 { self.player.get_volume().await }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_current_pos(&self) -> Result<Duration, PlayerError> { self.player.get_current_pos() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn add_to_queue(&self, songs: Vec<Song>) {
        self.add_to_queue_with_origin(songs, PlaybackSource::Manual)
            .await;
    }

    /// Appends `songs` to the queue tagged with `origin`, starting playback if
    /// the queue is currently empty.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn add_to_queue_with_origin(&self, songs: Vec<Song>, origin: PlaybackSource) {
        if songs.is_empty() {
            return;
        }

        if self.player_data.current_song().is_none() {
            self.play_now_with_origin(songs, origin).await;
            return;
        }

        self.player_data.append_songs_with_origin(songs, origin);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_config(&self, config: PlaybackAudioConfig) {
        let prev = self.player.get_config();
        self.player.set_config(config);
        if prev.gapless_enabled != config.gapless_enabled
            || prev.crossfade_duration != config.crossfade_duration
        {
            self.prequeue.invalidate();
            if let Ok(handle) = Handle::try_current() {
                let player = Arc::clone(&self.player);
                let resolve_next_tx = self.resolve_next_tx.clone();
                handle.spawn(
                    async move {
                        if player.get_player_state().await == PlayerState::Playing {
                            let _ = resolve_next_tx.send(());
                        }
                    }
                    .in_current_span(),
                );
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cancel_prequeued_next(&self) {
        if self.prequeue.take().is_none() {
            return;
        }
        if let Err(e) = self.player.cancel_prefetch().await {
            tracing::error!("Failed to cancel prefetched next song: {:?}", e);
        }
    }

    /// Invalidates prequeued state on queue, repeat, or autoplay mutations when
    /// the stored track is stale.
    #[tracing::instrument(level = "debug", skip_all)]
    fn invalidate_prequeued_if_stale(self: &Arc<Self>) {
        let had_prequeued = match self.prequeue.get() {
            Some(target) => {
                if self.is_prequeued_track_valid(&target) {
                    return;
                }
                true
            }
            None => false,
        };
        let epoch = self.prequeue.invalidate();
        if let Ok(handle) = Handle::try_current() {
            let player_handler = Arc::clone(self);
            handle.spawn(
                async move {
                    if player_handler.prequeue.epoch() != epoch {
                        return;
                    }
                    if had_prequeued && let Err(e) = player_handler.player.cancel_prefetch().await {
                        tracing::error!("Failed to cancel stale prefetched song: {:?}", e);
                    }
                    if player_handler.player.get_player_state().await == PlayerState::Playing
                        && !player_handler.player.is_transitioning()
                    {
                        let _ = player_handler.resolve_next_tx.send(());
                    }
                }
                .in_current_span(),
            );
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_next(&self, songs: Vec<Song>) {
        self.play_next_with_origin(songs, PlaybackSource::Manual)
            .await;
    }

    /// Inserts `songs` immediately after the current track tagged with
    /// `origin`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_next_with_origin(&self, songs: Vec<Song>, origin: PlaybackSource) {
        if songs.is_empty() {
            return;
        }

        if self.player_data.current_song().is_none() {
            self.play_now_with_origin(songs, origin).await;
            return;
        }

        self.cancel_prequeued_next().await;
        self.player_data
            .insert_songs_next_with_origin(songs, origin);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn clear_and_play(&self, songs: Vec<Song>) {
        self.clear_and_play_with_origin(songs, PlaybackSource::Manual)
            .await;
    }

    /// Clears the queue and starts playing `songs` tagged with `origin`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn clear_and_play_with_origin(&self, songs: Vec<Song>, origin: PlaybackSource) {
        self.reset_consecutive_load_failures();
        self.cancel_prequeued_next().await;
        self.player_data.clear_and_set(Vec::new());
        self.play_now_with_origin(songs, origin).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_now(&self, songs: Vec<Song>) {
        self.play_now_with_origin(songs, PlaybackSource::Manual)
            .await;
    }

    /// Inserts `songs` at the active queue position tagged with `origin` and
    /// begins playing the first inserted track.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_now_with_origin(&self, songs: Vec<Song>, origin: PlaybackSource) {
        if songs.is_empty() {
            return;
        }

        debug!("Playing songs now: {:?}", songs);
        self.reset_consecutive_load_failures();
        self.player.invalidate_pending_ended();
        if self.player_data.current_song().is_none() {
            let seq = self.next_transition_seq();
            self.player_data.clear_and_set_with_origin(songs, origin);
            if let Err(e) = Box::pin(self.load_and_play_current_with_skip(seq)).await {
                tracing::error!("Failed to play song: {:?}", e);
            }
            return;
        }

        self.cancel_prequeued_next().await;
        let should_crossfade = self.should_crossfade_on_skip().await;
        self.player_data
            .play_now_at_current_with_origin(songs, origin);
        Box::pin(self.transition_to_current_song(should_crossfade)).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_initial_song(&self, persist_playback_state: bool) {
        if self.player.get_player_state().await != PlayerState::Stopped {
            return;
        }

        let song = self.player_data.current_song();
        let was_playing = self.player_data.is_playing();
        let Some(song) = song else {
            return;
        };

        self.player_data
            .emit_player_event(Event::Loading(LoadingEvent {}));
        if let Err(e) = self.set_song_src(&song).await {
            tracing::error!("Failed to preload initial song on startup: {:?}", e);
            self.player_data.set_is_playing(false);
            self.player_data.emit_player_event(Event::Pause(true));
            return;
        }

        if persist_playback_state && was_playing {
            if let Err(e) = self.play().await {
                tracing::error!("Failed to resume playback on startup: {:?}", e);
            }
        } else {
            if let Err(e) = self.player.pause().await {
                tracing::error!("Failed to keep initial song paused on startup: {:?}", e);
            }
            self.player_data.set_is_playing(false);
            self.player_data.emit_player_event(Event::Pause(true));
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn should_restore_position(song: &Song, resume_pos: Duration) -> bool {
        if resume_pos <= Duration::ZERO {
            return false;
        }
        let known_duration = song
            .song
            .as_ref()
            .and_then(|s| s.duration.as_ref())
            .filter(|d| d.seconds > 0 || d.nanos > 0)
            .map(|d| Duration::new(d.seconds.max(0) as u64, d.nanos.max(0) as u32));
        match known_duration {
            Some(duration) if duration > Duration::from_secs(1) => {
                resume_pos < duration.saturating_sub(Duration::from_secs(1))
            }
            _ => true,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn reset_consecutive_load_failures(&self) {
        self.consecutive_load_failures.store(0, Ordering::SeqCst);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop_and_pause_state(&self) {
        if let Err(e) = self.player.stop().await {
            tracing::error!("Failed to stop player: {:?}", e);
        }
        self.player_data.set_is_playing(false);
        self.player_data.emit_player_event(Event::Pause(true));
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn start_loaded_playback(&self) -> Result<(), PlayerError> {
        if let Err(e) = self.player.play().await {
            self.player_data.set_is_playing(false);
            self.player_data.emit_player_event(Event::Pause(true));
            return Err(e);
        }
        self.player_data.set_is_playing(true);
        self.player_data.emit_player_event(Event::Play(true));
        let _ = self.resolve_next_tx.send(());
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn advance_to_next_on_failure(&self) -> bool {
        if self.player_data.is_queue_empty() {
            return false;
        }
        let at_queue_end = self.player_data.get_current_idx() + 1 >= self.player_data.queue_len();
        if let Some(song) = self
            .autoplay
            .take_next(at_queue_end, self.player_data.queue_song_ids())
        {
            self.player_data.promote_next_song(song);
            return true;
        }
        if at_queue_end {
            return false;
        }
        self.player_data.advance_index();
        true
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn handle_song_load_failure(&self, seq: u64) -> bool {
        if !self.is_transition_current(seq) {
            return false;
        }
        let failures = self
            .consecutive_load_failures
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        if failures > MAX_CONSECUTIVE_LOAD_FAILURES {
            tracing::warn!("Pausing after {} consecutive song load failures", failures);
            self.stop_and_pause_state().await;
            return false;
        }
        if !self.advance_to_next_on_failure() {
            tracing::warn!("No next song available after load failure; stopping playback");
            self.stop_and_pause_state().await;
            return false;
        }
        tracing::warn!(
            "Skipping failed song to next track (consecutive failure {}/{})",
            failures,
            MAX_CONSECUTIVE_LOAD_FAILURES
        );
        true
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn load_and_play_current_with_skip(&self, seq: u64) -> Result<(), PlayerError> {
        loop {
            if !self.is_transition_current(seq) {
                return Ok(());
            }
            let load_result = self.trigger_song_changed().await;
            if !self.is_transition_current(seq) {
                return Ok(());
            }
            match load_result {
                Ok(true) => match self.start_loaded_playback().await {
                    Ok(()) => {
                        self.reset_consecutive_load_failures();
                        return Ok(());
                    }
                    Err(PlayerError::WidevineConsentRequired) => {
                        tracing::info!("Pausing playback while waiting for Widevine CDM consent");
                        self.stop_and_pause_state().await;
                        return Err(PlayerError::WidevineConsentRequired);
                    }
                    Err(err) => {
                        tracing::error!("Failed to play loaded song: {:?}", err);
                        if !self.handle_song_load_failure(seq).await {
                            return Err(err);
                        }
                    }
                },
                Ok(false) => return Ok(()),
                Err(PlayerError::WidevineConsentRequired) => {
                    tracing::info!("Pausing playback while waiting for Widevine CDM consent");
                    self.stop_and_pause_state().await;
                    return Err(PlayerError::WidevineConsentRequired);
                }
                Err(err) => {
                    tracing::error!("Failed to load song: {:?}", err);
                    if !self.handle_song_load_failure(seq).await {
                        return Err(err);
                    }
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play(&self) -> Result<(), PlayerError> {
        self.reset_consecutive_load_failures();
        let seq = self.next_transition_seq();
        if self.player.get_player_state().await == PlayerState::Stopped
            && let Some(song) = self.player_data.current_song()
        {
            let resume_pos = self.player.get_current_pos().unwrap_or(Duration::ZERO);
            let restore_pos = Self::should_restore_position(&song, resume_pos);
            self.player_data
                .emit_player_event(Event::Loading(LoadingEvent {}));
            match self.set_song_src(&song).await {
                Ok(()) => {}
                Err(PlayerError::WidevineConsentRequired) => {
                    tracing::info!("Pausing playback while waiting for Widevine CDM consent");
                    self.stop_and_pause_state().await;
                    return Err(PlayerError::WidevineConsentRequired);
                }
                Err(e) => {
                    if self.handle_song_load_failure(seq).await {
                        return self.load_and_play_current_with_skip(seq).await;
                    }
                    return Err(PlayerError::PlaybackUrlResolutionFailed(format!(
                        "Failed to load song on play: {:?}",
                        e
                    )));
                }
            }
            if !self.is_transition_current(seq) {
                return Ok(());
            }
            if restore_pos && let Err(e) = self.player.seek(resume_pos).await {
                tracing::warn!(
                    "Failed to restore playback position {:?} after reload: {:?}",
                    resume_pos,
                    e
                );
            }
        }
        self.start_loaded_playback().await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn pause(&self) -> Result<(), PlayerError> {
        self.player.pause().await?;
        self.player_data.set_is_playing(false);
        self.player_data.emit_player_event(Event::Pause(true));
        Ok(())
    }

    /// Allocates a monotonic sequence number for a track transition to detect
    /// superseding skips.
    #[tracing::instrument(level = "debug", skip_all)]
    fn next_transition_seq(&self) -> u64 { self.transition_seq.fetch_add(1, Ordering::SeqCst) + 1 }

    /// Returns `true` if no newer track transition or stop has started since
    /// `seq`.
    #[tracing::instrument(level = "debug", skip_all)]
    fn is_transition_current(&self, seq: u64) -> bool {
        self.transition_seq.load(Ordering::SeqCst) == seq
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn stop(&self) -> Result<(), PlayerError> {
        self.reset_consecutive_load_failures();
        self.next_transition_seq();
        self.cancel_prequeued_next().await;
        self.player.stop().await?;
        self.player_data.set_is_playing(false);
        self.player_data.emit_player_event(Event::Pause(true));
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_autoplay_index(&self, idx: usize) {
        let Some(song) = self
            .autoplay
            .take_at(idx, self.player_data.queue_song_ids())
        else {
            return;
        };
        self.play_now_with_origin(vec![song], PlaybackSource::Autoplay)
            .await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn move_autoplay_to_queue(&self, autoplay_idx: usize, to_queue_idx: usize) {
        let Some(song) = self
            .autoplay
            .take_at(autoplay_idx, self.player_data.queue_song_ids())
        else {
            return;
        };
        self.player_data
            .insert_song_at_with_origin(to_queue_idx, song, PlaybackSource::Autoplay);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn should_crossfade_on_skip(&self) -> bool {
        !self.player.get_config().crossfade_duration.is_zero()
            && self.player.get_player_state().await == PlayerState::Playing
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn finish_hard_switch_after_crossfade(&self, song: &Song, seq: u64) {
        if !self.is_transition_current(seq) {
            return;
        }
        let load_result = self.load_current_song_without_metadata(song).await;
        if !self.is_transition_current(seq) {
            return;
        }
        if let Err(err) = load_result {
            tracing::error!("Failed to load song after crossfade fallback: {:?}", err);
            if self.handle_song_load_failure(seq).await
                && let Err(skip_err) = self.load_and_play_current_with_skip(seq).await
            {
                tracing::error!("Failed to skip to next song: {:?}", skip_err);
            }
            return;
        }
        match self.start_loaded_playback().await {
            Ok(()) => self.reset_consecutive_load_failures(),
            Err(err) => {
                tracing::error!("Failed to play song after crossfade fallback: {:?}", err);
                if self.handle_song_load_failure(seq).await
                    && let Err(skip_err) = self.load_and_play_current_with_skip(seq).await
                {
                    tracing::error!("Failed to skip to next song: {:?}", skip_err);
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn transition_to_current_song(&self, try_crossfade: bool) {
        let seq = self.next_transition_seq();
        self.prequeue.invalidate();
        self.player.invalidate_pending_ended();
        if try_crossfade && let Some(song) = self.player_data.current_song() {
            // Update now-playing UI and state immediately on user click/skip,
            // before awaiting URL resolution or crossfade decoding.
            self.emit_song_changed_metadata(Some(song.clone()));
            self.player_data
                .emit_player_event(Event::Loading(LoadingEvent {}));
            let duration = self.player.get_config().crossfade_duration;
            match self.player.crossfade_to_song(&song, duration).await {
                Ok(true) => {
                    if !self.is_transition_current(seq) {
                        return;
                    }
                    self.reset_consecutive_load_failures();
                    self.prefetch.reset_for_song(&song);
                    self.player_data.set_is_playing(true);
                    self.player_data.emit_player_event(Event::Play(true));
                    let _ = self.resolve_next_tx.send(());
                    return;
                }
                Ok(false) => {
                    self.finish_hard_switch_after_crossfade(&song, seq).await;
                    return;
                }
                Err(e) => {
                    tracing::error!(
                        "Crossfade on skip failed, falling back to hard switch: {:?}",
                        e
                    );
                    self.finish_hard_switch_after_crossfade(&song, seq).await;
                    return;
                }
            }
        }

        if let Err(e) = self.load_and_play_current_with_skip(seq).await {
            tracing::error!("Failed to play song: {:?}", e);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn load_current_song_without_metadata(&self, song: &Song) -> Result<(), PlayerError> {
        self.set_song_src(song).await
    }

    /// Consumes a valid non-repeat prequeued track so manual `next` can reuse
    /// it whether or not crossfade is enabled.
    #[tracing::instrument(level = "debug", skip_all)]
    fn try_advance_prequeued(&self) -> bool {
        let Some(target) = self.prequeue.get() else {
            return false;
        };
        if target.origin == PrequeueOrigin::Repeat || !self.is_prequeued_track_valid(&target) {
            return false;
        }
        self.prequeue.take();
        match target.origin {
            PrequeueOrigin::Autoplay => {
                if let Some(id) = target.song.get_id() {
                    let _ = self
                        .autoplay
                        .take_by_id(id.as_ref(), self.player_data.queue_song_ids());
                }
                self.player_data.promote_next_song(target.song);
            }
            PrequeueOrigin::QueueNext => self.player_data.advance_index(),
            PrequeueOrigin::Repeat => {}
        }
        true
    }

    /// Explicitly skips the current track, records it as skipped for taste
    /// profiles, removes it from autoplay candidates, and advances to the next
    /// track.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn skip_song(&self) {
        if let Some(song) = self.player_data.current_song() {
            if let Some(id) = song.get_id() {
                self.autoplay.remove_by_id(id.as_ref());
            }
            self.player_data.on_song_skipped.emit(song);
        }
        self.next().await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn next(&self) {
        self.reset_consecutive_load_failures();
        let should_crossfade = self.should_crossfade_on_skip().await;
        if self.try_advance_prequeued() {
            self.transition_to_current_song(should_crossfade).await;
            return;
        }

        self.prequeue.invalidate();
        let at_queue_end = self.player_data.is_queue_empty()
            || self.player_data.get_current_idx() + 1 >= self.player_data.queue_len();
        if let Some(song) = self
            .autoplay
            .take_next(at_queue_end, self.player_data.queue_song_ids())
        {
            self.player_data.promote_next_song(song);
            self.transition_to_current_song(should_crossfade).await;
            return;
        }
        if self.player_data.is_queue_empty() {
            let _ = self.player.stop().await;
            self.player_data.set_is_playing(false);
            self.player_data.emit_player_event(Event::Pause(true));
            return;
        }
        self.player_data.advance_index();
        self.transition_to_current_song(should_crossfade).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn prev(&self) {
        if self.player_data.is_queue_empty() {
            return;
        }
        self.reset_consecutive_load_failures();
        let pos = self.player.get_current_pos().unwrap_or_default();
        if pos >= Duration::from_secs(3) || self.player_data.get_current_idx() == 0 {
            if let Some(song) = self.player_data.current_song() {
                self.player_data.on_song_replayed.emit(song);
            }
            self.seek(Duration::ZERO).await;
            return;
        }
        self.cancel_prequeued_next().await;
        let should_crossfade = self.should_crossfade_on_skip().await;
        self.player_data.rewind_index();
        self.transition_to_current_song(should_crossfade).await;
        if let Some(song) = self.player_data.current_song() {
            self.player_data.on_song_replayed.emit(song);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn set_volume(&self, volume: u8) {
        if let Err(e) = self.player.set_volume(volume).await {
            tracing::error!("Failed to set volume: {:?}", e);
            return;
        }
        self.player_data.on_volume_changed.emit(volume);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn seek(&self, pos: Duration) {
        self.cancel_prequeued_next().await;
        if self.player.get_player_state().await == PlayerState::Stopped
            && let Some(song) = self.player_data.current_song()
        {
            self.player_data
                .emit_player_event(Event::Loading(LoadingEvent {}));
            if let Err(e) = self.set_song_src(&song).await {
                tracing::error!("Failed to reload song before seek: {:?}", e);
                self.player_data.set_is_playing(false);
                self.player_data.emit_player_event(Event::Pause(true));
                return;
            }
            if let Err(e) = self.player.seek(pos).await {
                tracing::error!("Failed to seek: {:?}", e);
            }
            if let Ok(actual_pos) = self.player.get_current_pos() {
                self.player_data
                    .emit_player_event(Event::TimeUpdate(core_to_proto_duration(actual_pos)));
                self.player_data.on_seeked.emit(actual_pos);
            }
            self.player_data.set_is_playing(false);
            self.player_data.emit_player_event(Event::Pause(true));
            return;
        }
        if let Err(e) = self.player.seek(pos).await {
            tracing::error!("Failed to seek: {:?}", e);
        }
        if let Ok(pos) = self.player.get_current_pos() {
            self.player_data
                .emit_player_event(Event::TimeUpdate(core_to_proto_duration(pos)));
            self.player_data.on_seeked.emit(pos);
        }
        if self.player.get_player_state().await == PlayerState::Playing {
            let _ = self.resolve_next_tx.send(());
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_index(&self, idx: usize) {
        self.reset_consecutive_load_failures();
        self.cancel_prequeued_next().await;
        let should_crossfade = self.should_crossfade_on_skip().await;
        if self.player_data.set_index(idx) {
            self.transition_to_current_song(should_crossfade).await;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn remove_from_queue(&self, idx: usize) {
        if idx >= self.player_data.queue_len() {
            return;
        }

        let is_current = idx == self.player_data.get_current_idx();
        let was_playing = self.player.get_player_state().await == PlayerState::Playing;

        self.cancel_prequeued_next().await;
        self.player_data.remove_at_index(idx);

        if is_current {
            self.handle_current_removed(was_playing).await;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn handle_current_removed(&self, was_playing: bool) {
        if self.player_data.current_song().is_none() {
            let _ = self.trigger_song_changed().await;
            return;
        }

        if was_playing {
            let seq = self.next_transition_seq();
            if let Err(e) = self.load_and_play_current_with_skip(seq).await {
                tracing::error!("Failed to play song: {:?}", e);
            }
            return;
        }

        match self.trigger_song_changed().await {
            Ok(true) => {
                if let Err(e) = self.pause().await {
                    tracing::error!("Failed to pause song: {:?}", e);
                }
            }
            Ok(false) => {}
            Err(e) => {
                tracing::error!("Failed to load song: {:?}", e);
                self.stop_and_pause_state().await;
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn clear_queue(&self) {
        self.reset_consecutive_load_failures();
        self.cancel_prequeued_next().await;
        let is_single = self.player_data.clear_except_current();
        if is_single && let Err(e) = self.trigger_song_changed().await {
            tracing::error!("Failed to reload song after clearing queue: {:?}", e);
            self.stop_and_pause_state().await;
        }
    }

    /// Handles a natural track end when no gapless/crossfade successor was
    /// pre-queued (for example: the last track in the queue, gapless disabled,
    /// an endless stream, or an extension player that does not pre-queue).
    /// Pre-queued transitions are handled by `on_prequeued_transition()`
    /// instead so `set_src()` is not called on an already-playing successor.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn on_song_ended(&self) {
        match self.player_data.get_repeat_mode() {
            RepeatMode::RepeatOnce => {
                self.player_data.set_repeat_mode(RepeatMode::RepeatNone);
                if self.player_data.get_current_idx() < self.player_data.queue_len() {
                    if let Some(song) = self.player_data.current_song() {
                        self.player_data.on_song_replayed.emit(song);
                    }
                    let seq = self.next_transition_seq();
                    if let Err(e) = self.load_and_play_current_with_skip(seq).await {
                        tracing::error!("Failed to play song: {:?}", e);
                    }
                }
            }
            RepeatMode::RepeatInfinite => {
                if self.player_data.get_current_idx() < self.player_data.queue_len() {
                    if let Some(song) = self.player_data.current_song() {
                        self.player_data.on_song_replayed.emit(song);
                    }
                    let seq = self.next_transition_seq();
                    if let Err(e) = self.load_and_play_current_with_skip(seq).await {
                        tracing::error!("Failed to play song: {:?}", e);
                    }
                }
            }
            RepeatMode::RepeatNone => {
                self.next().await;
            }
        }
    }

    /// Advances queue state and updates UI/MPRIS/extensions after a pre-queued
    /// gapless or crossfade transition has already started on the audio thread.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn on_prequeued_transition(&self) {
        let target = self.prequeue.take();
        self.apply_prequeued_transition(target);
    }

    /// Commits queue/repeat/autoplay state for the exact `PrequeuedTrack` that
    /// started playing.
    #[tracing::instrument(level = "debug", skip_all)]
    fn apply_prequeued_transition(&self, target: Option<PrequeuedTrack>) {
        self.reset_consecutive_load_failures();
        self.next_transition_seq();
        self.player.promote_prequeued_cache_status();
        self.player_data
            .emit_player_event(Event::Ended(String::new()));

        match target {
            Some(PrequeuedTrack {
                song,
                origin: PrequeueOrigin::Repeat,
            }) => {
                if self.player_data.get_repeat_mode() == RepeatMode::RepeatOnce {
                    self.player_data.set_repeat_mode(RepeatMode::RepeatNone);
                }
                self.player_data.on_song_replayed.emit(song);
            }
            Some(PrequeuedTrack {
                song,
                origin: PrequeueOrigin::Autoplay,
            }) => {
                if let Some(id) = song.get_id() {
                    let _ = self
                        .autoplay
                        .take_by_id(id.as_ref(), self.player_data.queue_song_ids());
                }
                self.player_data.promote_next_song(song);
            }
            Some(PrequeuedTrack {
                origin: PrequeueOrigin::QueueNext,
                ..
            }) => {
                self.player_data.advance_index();
            }
            None => match self.player_data.get_repeat_mode() {
                RepeatMode::RepeatOnce => {
                    self.player_data.set_repeat_mode(RepeatMode::RepeatNone);
                }
                RepeatMode::RepeatInfinite => {}
                RepeatMode::RepeatNone => {
                    self.player_data.advance_index();
                }
            },
        }

        let current = self.player_data.current_song();
        self.emit_song_changed_metadata(current);
        self.player_data.set_is_playing(true);
        self.player_data.emit_player_event(Event::Play(true));
        let _ = self.resolve_next_tx.send(());
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_song_changed_metadata(&self, current: Option<Song>) {
        if current.is_some() {
            self.autoplay.maybe_fetch(self.player_data.queue_song_ids());
        }
        self.player_data.on_song_changed.emit(current);
        self.player_data
            .emit_player_event(Event::TimeUpdate(Default::default()));
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_audio_cache_context(&self, context: Arc<dyn types::player::AudioCacheContext>) {
        self.player.set_audio_cache_context(context);
    }

    /// Sequentially caches every remote song in `songs` to disk and returns
    /// `(newly_cached, already_cached_or_local, failed)`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn cache_songs<F>(&self, songs: &[Song], on_progress: F) -> (usize, usize, usize)
    where
        F: FnMut(usize, usize),
    {
        let mut on_progress = on_progress;
        let total = songs.len();
        let mut newly_cached = 0usize;
        let mut already_cached = 0usize;
        let mut failed = 0usize;
        for (index, song) in songs.iter().enumerate() {
            match self.player.cache_song(song).await {
                Ok(CacheSongOutcome::Cached) => newly_cached += 1,
                Ok(CacheSongOutcome::AlreadyCached) | Ok(CacheSongOutcome::SkippedLocal) => {
                    already_cached += 1;
                }
                Err(error) => {
                    failed += 1;
                    tracing::warn!("Failed to cache song {:?}: {:?}", song.get_title(), error);
                }
            }
            on_progress(index + 1, total);
        }
        (newly_cached, already_cached, failed)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_resolver(&self, resolver: Arc<dyn SourceResolver>) {
        self.player.set_resolver(resolver);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_song_src(&self, song: &Song) -> Result<(), PlayerError> {
        self.set_song_src_with_fresh(song, false).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_song_src_with_fresh(&self, song: &Song, fresh: bool) -> Result<(), PlayerError> {
        let resolved = if fresh {
            self.player.load_song_fresh_with_details(song).await?
        } else {
            self.player.load_song_with_details(song).await?
        };
        let resolved_duration = resolved.duration.filter(|d| !d.is_zero()).filter(|_| {
            let existing_secs = song
                .song
                .as_ref()
                .and_then(|s| s.duration.as_ref())
                .map(|d| d.seconds)
                .unwrap_or(0);
            existing_secs <= 0
        });

        if let Some(duration) = resolved_duration {
            let mut updated = song.clone();
            if let Some(inner) = updated.song.as_mut() {
                inner.duration = Some(core_to_proto_duration(duration));
                if let Some(pb) = resolved.playback_url {
                    inner.playback_url = Some(pb);
                }
            }
            self.player_data.update_song_in_queue(&updated);
        } else if let Some(pb) = resolved.playback_url
            && let Some(song_id) = song.get_id()
        {
            self.player_data
                .update_prefetched_playback_url(song_id.as_ref(), pb.clone());
            self.autoplay
                .update_prefetched_playback_url(song_id.as_ref(), pb);
        }
        self.prefetch.reset_for_song(song);
        Ok(())
    }

    /// Replaces the queue and autoplay queue from a LAN transfer, ignoring any
    /// stale cached audio/URLs and seeking before playback starts.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn apply_transferred_queue(
        &self,
        songs: Vec<Song>,
        autoplay_songs: Vec<Song>,
        idx: usize,
        position: Duration,
        is_playing: bool,
    ) {
        let _ = self.stop().await;
        self.player.invalidate_pending_ended();

        if autoplay_songs.is_empty() {
            self.autoplay.replace_queue_direct(Vec::new());
            self.player_data
                .clear_and_set_with_index(songs, idx, PlaybackSource::Queue);
        } else {
            self.player_data
                .clear_and_set_with_index(songs, idx, PlaybackSource::Queue);
            self.autoplay.replace_queue_direct(autoplay_songs);
        }

        let seq = self.next_transition_seq();
        let current = self.player_data.current_song();
        if current.is_some() {
            self.autoplay.maybe_fetch(self.player_data.queue_song_ids());
        }
        self.player_data.on_song_changed.emit(current.clone());
        self.player_data
            .emit_player_event(Event::TimeUpdate(Default::default()));
        self.player.set_playback_source(String::new());
        self.player.clear_cache_status();

        let Some(song) = current else {
            self.stop_and_pause_state().await;
            return;
        };

        self.player_data
            .emit_player_event(Event::Loading(LoadingEvent {}));
        match self.set_song_src_with_fresh(&song, true).await {
            Ok(()) => {
                if !self.is_transition_current(seq) {
                    return;
                }
                if position > Duration::ZERO {
                    if let Err(err) = self.player.seek(position).await {
                        tracing::warn!("Failed to seek after queue transfer: {:?}", err);
                    }
                    if let Ok(actual_pos) = self.player.get_current_pos() {
                        self.player_data.emit_player_event(Event::TimeUpdate(
                            core_to_proto_duration(actual_pos),
                        ));
                        self.player_data.on_seeked.emit(actual_pos);
                    }
                }
                if is_playing {
                    if let Err(err) = self.start_loaded_playback().await {
                        tracing::error!("Failed to play transferred song: {:?}", err);
                        if self.handle_song_load_failure(seq).await {
                            let _ = self.load_and_play_current_with_skip(seq).await;
                        }
                    } else {
                        self.reset_consecutive_load_failures();
                    }
                } else {
                    if let Err(err) = self.player.pause().await {
                        tracing::error!("Failed to pause after queue transfer: {:?}", err);
                    }
                    self.player_data.set_is_playing(false);
                    self.player_data.emit_player_event(Event::Pause(true));
                }
            }
            Err(PlayerError::WidevineConsentRequired) => {
                tracing::info!("Pausing playback while waiting for Widevine CDM consent");
                self.stop_and_pause_state().await;
            }
            Err(err) => {
                tracing::error!("Failed to load transferred song: {:?}", err);
                if is_playing && self.handle_song_load_failure(seq).await {
                    let _ = self.load_and_play_current_with_skip(seq).await;
                } else if !is_playing {
                    self.stop_and_pause_state().await;
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn trigger_song_changed(&self) -> Result<bool, PlayerError> {
        let current = self.player_data.current_song();
        if current.is_some() {
            self.autoplay.maybe_fetch(self.player_data.queue_song_ids());
        }
        self.player_data.on_song_changed.emit(current.clone());
        self.player_data
            .emit_player_event(Event::TimeUpdate(Default::default()));
        self.player.set_playback_source(String::new());
        self.player.clear_cache_status();

        let Some(song) = current.as_ref() else {
            self.stop_and_pause_state().await;
            return Ok(false);
        };
        self.player_data
            .emit_player_event(Event::Loading(LoadingEvent {}));
        self.set_song_src(song).await?;
        Ok(true)
    }
}

impl Plugin for PlayerHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn init(context: &PluginContext) -> Arc<Self> {
        #[cfg(target_os = "android")]
        let rodio_ctx = RodioPlayerContext::new_with_android(
            context.data_dir.clone(),
            context.android_context.clone(),
        );
        #[cfg(not(target_os = "android"))]
        let rodio_ctx = RodioPlayerContext::new_with_data_dir(context.data_dir.clone());
        let widevine = rodio_ctx.widevine();

        let mut contexts: Vec<Arc<dyn AudioPlayerContext>> = vec![Arc::new(rodio_ctx)];
        #[cfg(any(test, debug_assertions))]
        if should_enable_dummy_player() {
            contexts.push(Arc::new(DummyAudioPlayerContext::new()));
        }

        let ph = PlayerHandler::new_with_contexts_and_widevine(
            contexts,
            Box::new(FilePersist::new(context.data_dir.clone())),
            widevine,
        );

        let ph_worker = ph.clone();
        tokio::spawn(
            async move {
                ph_worker.run_worker_loop().await;
            }
            .in_current_span(),
        );

        ph
    }
}

impl PlayerHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn run_worker_loop(self: Arc<Self>) {
        let mut transition_rx = self
            .transition_rx
            .lock()
            .unwrap()
            .take()
            .expect("transition_rx already taken");
        let mut resolve_next_rx = self
            .resolve_next_rx
            .lock()
            .unwrap()
            .take()
            .expect("resolve_next_rx already taken");
        let mut position_ticker = interval(Duration::from_millis(250));
        let mut prequeue_task: Option<AbortHandle> = None;

        let prefetch_worker = Arc::clone(&self);
        tokio::spawn(
            async move {
                let mut prefetch_ticker = interval(Duration::from_secs(2));
                loop {
                    prefetch_ticker.tick().await;
                    prefetch_worker
                        .prefetch
                        .prefetch_upcoming(&prefetch_worker.player)
                        .await;
                }
            }
            .in_current_span(),
        );

        loop {
            tokio::select! {
                biased;
                transition = transition_rx.recv() => {
                    if transition.is_none() {
                        break;
                    }
                    self.on_prequeued_transition().await;
                }
                resolve = resolve_next_rx.recv() => {
                    if resolve.is_none() {
                        break;
                    }
                    while resolve_next_rx.try_recv().is_ok() {}
                    if let Some(handle) = prequeue_task.take() {
                        handle.abort();
                    }
                    let worker = Arc::clone(&self);
                    prequeue_task = Some(
                        tokio::spawn(
                            async move {
                                worker.resolve_and_prequeue_next().await;
                            }
                            .in_current_span(),
                        )
                        .abort_handle(),
                    );
                }
                _ = position_ticker.tick() => {
                    self.emit_current_position().await;
                    self.check_prequeue_and_crossfade().await;
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn try_fallback_and_play(
        &self,
        song: &Song,
        resume_pos: Duration,
        blacklist: &mut HashSet<String>,
    ) -> Result<Option<String>, PlayerError> {
        loop {
            let loaded = self.player.load_song_fallback(song, blacklist).await?;
            if resume_pos > Duration::ZERO
                && let Err(seek_err) = self.player.seek(resume_pos).await
            {
                tracing::warn!("Fallback seek to {:?} failed: {:?}", resume_pos, seek_err);
            }
            match self.player.play().await {
                Ok(()) => return Ok(loaded.extension),
                Err(play_err) => {
                    tracing::error!("Fallback play failed: {:?}", play_err);
                    let Some(failed_ext) = loaded.extension else {
                        return Err(play_err);
                    };
                    blacklist.insert(failed_ext);
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_player_error(&self, err: String) {
        tracing::warn!("Active player reported error, attempting fallback: {}", err);
        let Some(song) = self.player_data.current_song() else {
            return;
        };
        let mut blacklist = self.fallback_state.prepare_for_song(&song);
        let resume_pos = self.player.get_current_pos().unwrap_or(Duration::ZERO);
        match self
            .try_fallback_and_play(&song, resume_pos, &mut blacklist)
            .await
        {
            Ok(active_ext) => self.fallback_state.record_success(blacklist, active_ext),
            Err(fallback_err) => {
                tracing::error!("All fallback audio resolutions failed: {:?}", fallback_err);
                self.fallback_state.record_failure(blacklist);
                self.next().await;
            }
        }
    }

    /// Returns `true` if `target` still matches the current repeat mode, queue
    /// next, or autoplay queue.
    #[tracing::instrument(level = "debug", skip_all)]
    fn is_prequeued_track_valid(&self, target: &PrequeuedTrack) -> bool {
        let mode = self.player_data.get_repeat_mode();
        match target.origin {
            PrequeueOrigin::Repeat => {
                matches!(mode, RepeatMode::RepeatOnce | RepeatMode::RepeatInfinite)
                    && self
                        .player_data
                        .current_song()
                        .is_some_and(|s| s.get_id() == target.song.get_id())
            }
            PrequeueOrigin::QueueNext => {
                mode == RepeatMode::RepeatNone
                    && self
                        .player_data
                        .peek_next_song()
                        .is_some_and(|s| s.get_id() == target.song.get_id())
            }
            PrequeueOrigin::Autoplay => {
                mode == RepeatMode::RepeatNone
                    && self
                        .autoplay
                        .peek_first()
                        .is_some_and(|s| s.get_id() == target.song.get_id())
            }
        }
    }

    /// Chooses the upcoming track to prequeue, reusing an existing valid choice
    /// to avoid re-rolling autoplay.
    #[tracing::instrument(level = "debug", skip_all)]
    fn select_next_to_prequeue(&self) -> Option<PrequeuedTrack> {
        if let Some(existing) = self.prequeue.get()
            && self.is_prequeued_track_valid(&existing)
        {
            let refreshed = match existing.origin {
                PrequeueOrigin::Repeat => self.player_data.current_song().unwrap_or(existing.song),
                PrequeueOrigin::QueueNext => {
                    self.player_data.peek_next_song().unwrap_or(existing.song)
                }
                PrequeueOrigin::Autoplay => self.autoplay.peek_first().unwrap_or(existing.song),
            };
            return Some(PrequeuedTrack {
                song: refreshed,
                origin: existing.origin,
            });
        }

        match self.player_data.get_repeat_mode() {
            RepeatMode::RepeatOnce | RepeatMode::RepeatInfinite => {
                self.player_data.current_song().map(|song| PrequeuedTrack {
                    song,
                    origin: PrequeueOrigin::Repeat,
                })
            }
            RepeatMode::RepeatNone => {
                let at_queue_end = self.player_data.is_queue_empty()
                    || self.player_data.get_current_idx() + 1 >= self.player_data.queue_len();
                if let Some(song) = self.autoplay.peek_next(at_queue_end) {
                    return Some(PrequeuedTrack {
                        song,
                        origin: PrequeueOrigin::Autoplay,
                    });
                }
                self.player_data
                    .peek_next_song()
                    .map(|song| PrequeuedTrack {
                        song,
                        origin: PrequeueOrigin::QueueNext,
                    })
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn has_playable_src(&self, song: &Song) -> bool {
        get_valid_src(song).is_ok() || self.player.has_completely_cached_src(song)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_and_prequeue_next(&self) {
        if self.player.is_transitioning() {
            return;
        }
        let Some(mut target) = self.select_next_to_prequeue() else {
            self.cancel_prequeued_next().await;
            return;
        };
        if let Some(existing) = self.prequeue.get()
            && existing.origin == target.origin
            && existing.song.get_id().is_some()
            && existing.song.get_id() == target.song.get_id()
            && self.has_playable_src(&target.song)
        {
            return;
        }

        self.cancel_prequeued_next().await;
        let epoch = self.prequeue.epoch();

        match self
            .prefetch
            .resolve_for_prefetch(&self.player, &target.song)
            .await
        {
            Ok(Some(new_pb)) => {
                if let Some(inner) = target.song.song.as_mut() {
                    inner.playback_url = Some(new_pb);
                }
            }
            Ok(None) => {}
            Err(()) => return,
        }
        if self.prequeue.epoch() != epoch || self.player.is_transitioning() {
            return;
        }

        match self.player.prefetch_next_song(&target.song).await {
            Ok(true) => {
                if !self.prequeue.store_if_current(epoch, target)
                    && let Err(e) = self.player.cancel_prefetch().await
                {
                    tracing::error!("Failed to cancel stale prefetched song: {:?}", e);
                }
            }
            Ok(false) => {}
            Err(e) => {
                tracing::debug!("Could not prefetch next song: {:?}", e);
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn check_prequeue_and_crossfade(&self) {
        if self.player.is_transitioning()
            || self.player.get_player_state().await != PlayerState::Playing
        {
            return;
        }
        let Some(current) = self.player_data.current_song() else {
            return;
        };
        let Some(duration_secs) = current
            .song
            .as_ref()
            .and_then(|s| s.duration.as_ref())
            .map(|d| d.seconds as f64 + d.nanos as f64 / 1e9)
        else {
            return;
        };
        if duration_secs <= 0.0 {
            return;
        }
        let Ok(pos) = self.player.get_current_pos() else {
            return;
        };
        let remaining = Duration::from_secs_f64((duration_secs - pos.as_secs_f64()).max(0.0));
        let cfg = self.player.get_config();
        let check_window =
            (cfg.crossfade_duration + Duration::from_secs(5)).max(Duration::from_secs(8));
        if remaining > check_window {
            return;
        }

        if let Some(target) = self.prequeue.get() {
            if !self.is_prequeued_track_valid(&target) || !self.has_playable_src(&target.song) {
                self.prequeue.invalidate();
                self.resolve_and_prequeue_next().await;
            }
        } else if self.select_next_to_prequeue().is_some() {
            self.resolve_and_prequeue_next().await;
        }

        if !cfg.crossfade_duration.is_zero()
            && remaining <= cfg.crossfade_duration
            && self.prequeue.get().is_none()
            && let Some(target) = self.select_next_to_prequeue()
        {
            let seq = self.next_transition_seq();
            if let Ok(true) = self
                .player
                .crossfade_to_song(&target.song, cfg.crossfade_duration)
                .await
                && self.is_transition_current(seq)
            {
                self.prequeue.invalidate();
                self.apply_prequeued_transition(Some(target));
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn emit_current_position(&self) {
        if self.player.is_transitioning()
            || self.player.get_player_state().await != PlayerState::Playing
        {
            return;
        }
        if let Ok(pos) = self.player.get_current_pos() {
            self.player_data
                .emit_player_event(Event::TimeUpdate(core_to_proto_duration(pos)));
        }
    }
}
