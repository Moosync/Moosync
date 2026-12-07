pub mod autoplay;
pub mod cache;
pub mod context;
pub mod error;
pub mod mux_player;
pub mod player_data_ext;
pub mod player_data_state;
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
mod source_test;

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

pub use autoplay::{AutoplayHandler, AutoplayResolver};
pub use cache::{DiskAudioCacheContext, NoopAudioCacheContext};
pub use context::{AudioPlayerContext, RodioPlayerContext};
#[cfg(any(test, feature = "test"))]
pub use context::{DummyAudioPlayerContext, DummyPersistContext};
use extensions_proto::moosync::types::{LoadingEvent, PlayerState, player_event::Event};
use mux_player::playback_url_from_response;
pub use mux_player::{MuxPlayer, ResolvedSongDetails};
pub use player_data_ext::PlayerDataExt;
pub use player_data_state::PlayerDataState;
use player_proto::moosync::types::RepeatMode;
use songs_proto::moosync::types::Song;
use source::get_valid_src;
pub use source::{FallbackResolution, SourceResolver};
use tokio::{
    sync::mpsc::{UnboundedSender, unbounded_channel},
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

pub struct PlayerHandler {
    pub player_data: PlayerDataState,
    pub(crate) player: MuxPlayer,
    pub autoplay: AutoplayHandler,
    prequeued_song_id: Mutex<Option<String>>,
    /// Receives notifications from `MuxPlayer::on_transition` when a pre-queued
    /// gapless or crossfade transition becomes active on the audio thread.
    transition_rx: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
    /// Signaled immediately after the current track starts playing so the
    /// worker resolves and pre-queues the next track without blocking
    /// `play()`.
    resolve_next_tx: UnboundedSender<()>,
    resolve_next_rx: Mutex<Option<tokio::sync::mpsc::UnboundedReceiver<()>>>,
    fallback_state: FallbackState,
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

#[plugin_macro::generate]
impl PlayerHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(data_dir: PathBuf) -> Arc<Self> {
        Self::new_with_contexts(
            vec![
                Arc::new(RodioPlayerContext::new()),
                #[cfg(any(test, feature = "test"))]
                Arc::new(DummyAudioPlayerContext::new()),
            ],
            Box::new(FilePersist::new(data_dir)),
        )
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_contexts(
        contexts: Vec<Arc<dyn AudioPlayerContext>>,
        persist_context: Box<dyn PersistContext>,
    ) -> Arc<Self> {
        let player_data = PlayerDataState::new(persist_context);
        let autoplay = AutoplayHandler::new_with_queue(player_data.get_autoplay_queue());
        let player_data_for_autoplay = player_data.clone();
        let _ = autoplay.on_queue_updated.listen(move |queue| {
            player_data_for_autoplay.set_autoplay_queue(queue);
        });
        let player = MuxPlayer::new_with_contexts(SubscriberList::new(), contexts);
        let (transition_tx, transition_rx) = unbounded_channel();
        player.on_transition.listen(move |()| {
            let _ = transition_tx.send(());
        });
        let (resolve_next_tx, resolve_next_rx) = unbounded_channel();
        let ph = Arc::new(PlayerHandler {
            player_data,
            player,
            autoplay,
            prequeued_song_id: Mutex::new(None),
            transition_rx: Mutex::new(Some(transition_rx)),
            resolve_next_tx,
            resolve_next_rx: Mutex::new(Some(resolve_next_rx)),
            fallback_state: FallbackState::default(),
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
    pub fn get_player_state(&self) -> i32 { self.player.get_player_state() as i32 }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_volume(&self) -> u8 { self.player.get_volume() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_current_pos(&self) -> Result<Duration, PlayerError> { self.player.get_current_pos() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn add_to_queue(&self, songs: Vec<Song>) {
        if songs.is_empty() {
            return;
        }

        if self.player_data.current_song().is_none() {
            self.play_now(songs).await;
            return;
        }

        self.player_data.append_songs(songs);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_config(&self, config: PlaybackAudioConfig) { self.player.set_config(config); }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cancel_prequeued_next(&self) {
        *self.prequeued_song_id.lock().unwrap() = None;
        if let Err(e) = self.player.cancel_queued_next().await {
            tracing::error!("Failed to cancel queued next song: {:?}", e);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_next(&self, songs: Vec<Song>) {
        if songs.is_empty() {
            return;
        }

        if self.player_data.current_song().is_none() {
            self.play_now(songs).await;
            return;
        }

        self.cancel_prequeued_next().await;
        self.player_data.insert_songs_next(songs);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn clear_and_play(&self, songs: Vec<Song>) {
        self.cancel_prequeued_next().await;
        self.player_data.clear_and_set(Vec::new());
        self.play_now(songs).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_now(&self, songs: Vec<Song>) {
        if songs.is_empty() {
            return;
        }

        debug!("Playing songs now: {:?}", songs);
        self.player.invalidate_pending_ended();
        if self.player_data.current_song().is_none() {
            self.player_data.clear_and_set(songs);
            self.trigger_song_changed().await;
            if let Err(e) = self.play().await {
                tracing::error!("Failed to play song: {:?}", e);
            }
            return;
        }

        self.cancel_prequeued_next().await;
        let should_crossfade = self.should_crossfade_on_skip();
        self.player_data.play_now_at_current(songs);
        self.transition_to_current_song(should_crossfade).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_initial_song(&self, persist_playback_state: bool) {
        if self.player.get_player_state() != PlayerState::Stopped {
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
            self.player_data.emit_player_event(Event::Pause(true));
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play(&self) -> Result<(), PlayerError> {
        if self.player.get_player_state() == PlayerState::Stopped
            && let Some(song) = self.player_data.current_song()
        {
            self.player_data
                .emit_player_event(Event::Loading(LoadingEvent {}));
            if let Err(e) = self.set_song_src(&song).await {
                self.player_data.emit_player_event(Event::Pause(true));
                self.player_data.set_is_playing(false);
                return Err(PlayerError::PlaybackUrlResolutionFailed(format!(
                    "Failed to load song on play: {:?}",
                    e
                )));
            }
        }
        if let Err(e) = self.player.play().await {
            self.player_data.emit_player_event(Event::Pause(true));
            self.player_data.set_is_playing(false);
            return Err(e);
        }
        self.player_data.set_is_playing(true);
        self.player_data.emit_player_event(Event::Play(true));
        let _ = self.resolve_next_tx.send(());
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn pause(&self) -> Result<(), PlayerError> {
        self.player.pause().await?;
        self.player_data.set_is_playing(false);
        self.player_data.emit_player_event(Event::Pause(true));
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn stop(&self) -> Result<(), PlayerError> {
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
        self.play_now(vec![song]).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn move_autoplay_to_queue(&self, autoplay_idx: usize, to_queue_idx: usize) {
        let Some(song) = self
            .autoplay
            .take_at(autoplay_idx, self.player_data.queue_song_ids())
        else {
            return;
        };
        self.player_data.insert_song_at(to_queue_idx, song);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn should_crossfade_on_skip(&self) -> bool {
        !self.player.get_config().crossfade_duration.is_zero()
            && self.player.get_player_state() == PlayerState::Playing
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn try_prequeued_crossfade_on_skip(&self) -> bool {
        if !self.should_crossfade_on_skip() || self.prequeued_song_id.lock().unwrap().is_none() {
            return false;
        }
        let duration = self.player.get_config().crossfade_duration;
        match self.player.trigger_queued_crossfade(duration).await {
            Ok(triggered) => triggered,
            Err(err) => {
                tracing::error!("Failed to trigger prequeued crossfade on skip: {:?}", err);
                false
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn transition_to_current_song(&self, try_crossfade: bool) {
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
                    self.player_data.set_is_playing(true);
                    self.player_data.emit_player_event(Event::Play(true));
                    let _ = self.resolve_next_tx.send(());
                    return;
                }
                Ok(false) => {
                    self.load_current_song_without_metadata(&song).await;
                    if let Err(e) = self.play().await {
                        tracing::error!("Failed to play song: {:?}", e);
                    }
                    return;
                }
                Err(e) => {
                    tracing::error!(
                        "Crossfade on skip failed, falling back to hard switch: {:?}",
                        e
                    );
                    self.load_current_song_without_metadata(&song).await;
                    if let Err(e) = self.play().await {
                        tracing::error!("Failed to play song: {:?}", e);
                    }
                    return;
                }
            }
        }

        self.trigger_song_changed().await;
        if let Err(e) = self.play().await {
            tracing::error!("Failed to play song: {:?}", e);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn load_current_song_without_metadata(&self, song: &Song) {
        if let Err(e) = self.player.set_src(song).await {
            tracing::error!("Failed to load song: {:?}", e);
            let _ = self.player.stop().await;
            self.player_data.emit_player_event(Event::Pause(true));
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn next(&self) {
        if self.try_prequeued_crossfade_on_skip().await {
            return;
        }
        self.cancel_prequeued_next().await;
        let should_crossfade = self.should_crossfade_on_skip();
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
        if self.player_data.get_current_idx() > 0 {
            self.cancel_prequeued_next().await;
            let should_crossfade = self.should_crossfade_on_skip();
            self.player_data.rewind_index();
            self.transition_to_current_song(should_crossfade).await;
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
        if let Err(e) = self.player.seek(pos).await {
            tracing::error!("Failed to seek: {:?}", e);
        }
        if let Ok(pos) = self.player.get_current_pos() {
            self.player_data
                .emit_player_event(Event::TimeUpdate(core_to_proto_duration(pos)));
            self.player_data.on_seeked.emit(pos);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_index(&self, idx: usize) {
        self.cancel_prequeued_next().await;
        let should_crossfade = self.should_crossfade_on_skip();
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
        let was_playing = self.player.get_player_state() == PlayerState::Playing;

        self.cancel_prequeued_next().await;
        self.player_data.remove_at_index(idx);

        if is_current {
            self.handle_current_removed(was_playing).await;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn handle_current_removed(&self, was_playing: bool) {
        self.trigger_song_changed().await;
        if self.player_data.current_song().is_none() {
            return;
        }

        if was_playing {
            if let Err(e) = self.play().await {
                tracing::error!("Failed to play song: {:?}", e);
            }
            return;
        }

        let _ = self.pause().await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn clear_queue(&self) {
        self.cancel_prequeued_next().await;
        let is_single = self.player_data.clear_except_current();
        if is_single {
            self.trigger_song_changed().await;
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
                    self.trigger_song_changed().await;
                    if let Err(e) = self.play().await {
                        tracing::error!("Failed to play song: {:?}", e);
                    }
                }
            }
            RepeatMode::RepeatInfinite => {
                if self.player_data.get_current_idx() < self.player_data.queue_len() {
                    self.trigger_song_changed().await;
                    if let Err(e) = self.play().await {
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
        *self.prequeued_song_id.lock().unwrap() = None;
        self.player_data
            .emit_player_event(Event::Ended(String::new()));

        match self.player_data.get_repeat_mode() {
            RepeatMode::RepeatOnce => {
                self.player_data.set_repeat_mode(RepeatMode::RepeatNone);
            }
            RepeatMode::RepeatInfinite => {}
            RepeatMode::RepeatNone => {
                let at_queue_end = self.player_data.is_queue_empty()
                    || self.player_data.get_current_idx() + 1 >= self.player_data.queue_len();
                if let Some(song) = self
                    .autoplay
                    .take_next(at_queue_end, self.player_data.queue_song_ids())
                {
                    self.player_data.promote_next_song(song);
                } else {
                    self.player_data.advance_index();
                }
            }
        }

        let current = self.player_data.current_song();
        self.emit_song_changed_metadata(current);
        self.player_data.set_is_playing(true);
        self.player_data.emit_player_event(Event::Play(true));
        let _ = self.resolve_next_tx.send(());
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_song_changed_metadata(&self, current: Option<Song>) {
        if let Some(ref song) = current {
            self.autoplay
                .record_and_maybe_fetch(song.clone(), self.player_data.queue_song_ids());
        }
        self.player_data.on_song_changed.emit(current);
        self.player_data
            .emit_player_event(Event::TimeUpdate(Default::default()));
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_audio_cache_context(&self, context: Arc<dyn types::player::AudioCacheContext>) {
        self.player.set_audio_cache_context(context);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_resolver(&self, resolver: Arc<dyn SourceResolver>) {
        self.player.set_resolver(resolver);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_song_src(&self, song: &Song) -> Result<(), PlayerError> {
        let resolved = self.player.load_song_with_details(song).await?;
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
                .update_prefetched_playback_url(song_id.as_ref(), pb);
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn trigger_song_changed(&self) {
        let current = self.player_data.current_song();
        if let Some(ref song) = current {
            self.autoplay
                .record_and_maybe_fetch(song.clone(), self.player_data.queue_song_ids());
        }
        self.player_data.on_song_changed.emit(current.clone());
        self.player_data
            .emit_player_event(Event::TimeUpdate(Default::default()));
        self.player.set_playback_source(String::new());

        if let Some(song) = current.as_ref() {
            self.player_data
                .emit_player_event(Event::Loading(LoadingEvent {}));
            if let Err(e) = self.set_song_src(song).await {
                tracing::error!("Failed to load song: {:?}", e);
                let _ = self.player.stop().await;
                self.player_data.emit_player_event(Event::Pause(true));
            }
        } else {
            let _ = self.player.stop().await;
            self.player_data.emit_player_event(Event::Pause(true));
        }
    }
}

impl Plugin for PlayerHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn init(context: &PluginContext) -> Arc<Self> {
        #[cfg(target_os = "android")]
        let rodio_ctx = RodioPlayerContext::new_with_android(context.android_context.clone());
        #[cfg(not(target_os = "android"))]
        let rodio_ctx = RodioPlayerContext::new();

        let ph = PlayerHandler::new_with_contexts(
            vec![
                Arc::new(rodio_ctx),
                #[cfg(any(test, feature = "test"))]
                Arc::new(DummyAudioPlayerContext::new()),
            ],
            Box::new(FilePersist::new(context.data_dir.clone())),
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
    async fn run_worker_loop(&self) {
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
        let mut prefetch_ticker = interval(Duration::from_secs(2));
        loop {
            tokio::select! {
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
                    self.resolve_and_prequeue_next().await;
                }
                _ = position_ticker.tick() => {
                    self.emit_current_position();
                    self.check_prequeue_and_crossfade().await;
                }
                _ = prefetch_ticker.tick() => {
                    for song in self.upcoming_songs_to_prefetch() {
                        self.prefetch_song(&song).await;
                    }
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

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_and_prequeue_next(&self) {
        let cfg = self.player.get_config();
        if !cfg.gapless_enabled && cfg.crossfade_duration.is_zero() {
            return;
        }
        let Some(next_song) = self.player_data.peek_next_song() else {
            return;
        };
        let next_id = next_song.get_id().map(|id| id.into_owned());
        if next_id.is_some()
            && *self.prequeued_song_id.lock().unwrap() == next_id
            && get_valid_src(&next_song).is_ok()
        {
            return;
        }

        // Resolve/prefetch URL if missing or expired, then pre-queue into
        // active player.
        self.prefetch_song(&next_song).await;
        let refreshed_song = self.player_data.peek_next_song().unwrap_or(next_song);
        match self.player.queue_next_song(&refreshed_song).await {
            Ok(true) => {
                *self.prequeued_song_id.lock().unwrap() =
                    refreshed_song.get_id().map(|id| id.into_owned());
            }
            Ok(false) => {}
            Err(e) => {
                tracing::debug!("Could not pre-queue next song: {:?}", e);
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn check_prequeue_and_crossfade(&self) {
        if self.player.is_transitioning() || self.player.get_player_state() != PlayerState::Playing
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

        // Double-check PlaybackUrl expiration near the end of the track.
        if let Some(next_song) = self.player_data.peek_next_song()
            && get_valid_src(&next_song).is_err()
        {
            *self.prequeued_song_id.lock().unwrap() = None;
            self.resolve_and_prequeue_next().await;
        }

        if !cfg.crossfade_duration.is_zero() && remaining <= cfg.crossfade_duration {
            if let Ok(true) = self
                .player
                .trigger_queued_crossfade(cfg.crossfade_duration)
                .await
            {
                return;
            }
            if let Some(next_song) = self.player_data.peek_next_song()
                && let Ok(true) = self
                    .player
                    .crossfade_to_song(&next_song, cfg.crossfade_duration)
                    .await
            {
                self.on_prequeued_transition().await;
            }
        } else if cfg.crossfade_duration.is_zero()
            && cfg.gapless_enabled
            && remaining <= Duration::from_secs(2)
        {
            let _ = self.player.trigger_queued_crossfade(Duration::ZERO).await;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_current_position(&self) {
        if self.player.is_transitioning() || self.player.get_player_state() != PlayerState::Playing
        {
            return;
        }
        if let Ok(pos) = self.player.get_current_pos() {
            self.player_data
                .emit_player_event(Event::TimeUpdate(core_to_proto_duration(pos)));
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn upcoming_songs_to_prefetch(&self) -> Vec<Song> {
        self.player_data.upcoming_songs_to_prefetch()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn prefetch_song(&self, song: &Song) {
        if get_valid_src(song).is_ok() {
            return;
        }
        let Ok(resp) = self.player.get_resolver().resolve(song, true).await else {
            return;
        };
        if resp.url.is_empty() {
            return;
        }
        let Some(song_id) = song.get_id() else {
            return;
        };

        let new_pb = playback_url_from_response(&resp);
        self.player_data
            .update_prefetched_playback_url(song_id.as_ref(), new_pb);
    }
}
