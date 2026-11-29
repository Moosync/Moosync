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

use std::{path::PathBuf, sync::Arc, time::Duration};

pub use autoplay::{AutoplayHandler, AutoplayResolver};
pub use cache::{DiskAudioCacheContext, NoopAudioCacheContext};
pub use context::{AudioPlayerContext, RodioPlayerContext};
#[cfg(any(test, feature = "test"))]
pub use context::{DummyAudioPlayerContext, DummyPersistContext};
use extensions_proto::moosync::types::{LoadingEvent, PlayerState, player_event::Event};
pub use mux_player::MuxPlayer;
pub use player_data_ext::PlayerDataExt;
pub use player_data_state::PlayerDataState;
use player_proto::moosync::types::RepeatMode;
use songs_proto::moosync::types::{PlaybackUrl, Song};
pub use source::SourceResolver;
use source::get_valid_src;
use tokio::{
    sync::mpsc::{UnboundedSender, unbounded_channel},
    time::interval,
};
use tracing::{Instrument, debug};
use types::{
    plugin::{Plugin, PluginContext},
    prelude::{SongsExt, core_to_proto_duration},
    subscription::SubscriberList,
};

use crate::{
    context::{PersistContext, file_persist::FilePersist},
    error::PlayerError,
};

pub struct PlayerHandler {
    pub player_data: PlayerDataState,
    pub(crate) player: MuxPlayer,
    pub autoplay: AutoplayHandler,
}

#[plugin_macro::generate]
impl PlayerHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(ended_tx: UnboundedSender<()>, data_dir: PathBuf) -> Self {
        Self::new_with_contexts(
            ended_tx,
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
        ended_tx: UnboundedSender<()>,
        contexts: Vec<Arc<dyn AudioPlayerContext>>,
        persist_context: Box<dyn PersistContext>,
    ) -> Self {
        let player_data = PlayerDataState::new(persist_context);
        let player = MuxPlayer::new_with_contexts(SubscriberList::new(), contexts);
        let on_player_event_clone = player_data.on_player_event.clone();
        player.on_player_event.listen(move |event| {
            if let Some(Event::Ended(_)) = event.event {
                let _ = ended_tx.send(());
                return;
            }
            on_player_event_clone.emit(event);
        });
        PlayerHandler {
            player_data,
            player,
            autoplay: AutoplayHandler::new(),
        }
    }

    #[cfg(any(test, feature = "test"))]
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_dummy(ended_tx: UnboundedSender<()>) -> Self {
        Self::new_with_contexts(
            ended_tx,
            vec![Arc::new(DummyAudioPlayerContext::new())],
            Box::new(DummyPersistContext {}),
        )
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
    pub async fn play_next(&self, songs: Vec<Song>) {
        if songs.is_empty() {
            return;
        }

        if self.player_data.current_song().is_none() {
            self.play_now(songs).await;
            return;
        }

        self.player_data.insert_songs_next(songs);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn clear_and_play(&self, songs: Vec<Song>) {
        self.player_data.clear_and_set(Vec::new());
        self.play_now(songs).await;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn play_now(&self, songs: Vec<Song>) {
        if songs.is_empty() {
            return;
        }

        debug!("Playing songs now: {:?}", songs);
        if self.player_data.current_song().is_none() {
            self.player_data.clear_and_set(songs);
            self.trigger_song_changed().await;
            if let Err(e) = self.play().await {
                tracing::error!("Failed to play song: {:?}", e);
            }
            return;
        }

        self.player_data.play_now_at_current(songs);
        self.trigger_song_changed().await;

        if let Err(e) = self.play().await {
            tracing::error!("Failed to play song: {:?}", e);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_initial_song(&self, persist_playback_state: bool) {
        let song = self.player_data.current_song();
        let was_playing = self.player_data.is_playing();
        let Some(song) = song else {
            return;
        };

        self.player_data
            .emit_player_event(Event::Loading(LoadingEvent {}));
        if let Err(e) = self.player.set_src(&song).await {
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
            if let Err(e) = self.player.set_src(&song).await {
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
    pub async fn next(&self) {
        let at_queue_end = self.player_data.is_queue_empty()
            || self.player_data.get_current_idx() + 1 >= self.player_data.queue_len();
        if let Some(song) = self
            .autoplay
            .take_next(at_queue_end, self.player_data.queue_song_ids())
        {
            self.player_data.promote_next_song(song);
            self.trigger_song_changed().await;
            if let Err(e) = self.play().await {
                tracing::error!("Failed to play song: {:?}", e);
            }
            return;
        }
        if self.player_data.is_queue_empty() {
            let _ = self.player.stop().await;
            self.player_data.emit_player_event(Event::Pause(true));
            return;
        }
        self.player_data.advance_index();
        self.trigger_song_changed().await;
        if let Err(e) = self.play().await {
            tracing::error!("Failed to play song: {:?}", e);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn prev(&self) {
        if self.player_data.is_queue_empty() {
            return;
        }
        if self.player_data.get_current_idx() > 0 {
            self.player_data.rewind_index();
            self.trigger_song_changed().await;
            if let Err(e) = self.play().await {
                tracing::error!("Failed to play song: {:?}", e);
            }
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
        if self.player_data.set_index(idx) {
            self.trigger_song_changed().await;
            if let Err(e) = self.play().await {
                tracing::error!("Failed to play song at index {}: {:?}", idx, e);
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn remove_from_queue(&self, idx: usize) {
        if idx >= self.player_data.queue_len() {
            return;
        }

        let is_current = idx == self.player_data.get_current_idx();
        let was_playing = self.player.get_player_state() == PlayerState::Playing;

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
        let is_single = self.player_data.clear_except_current();
        if is_single {
            self.trigger_song_changed().await;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn on_song_ended(&self) {
        self.player_data.emit_player_event(Event::Ended(true));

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

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_audio_cache_context(&self, context: Arc<dyn types::player::AudioCacheContext>) {
        self.player.set_audio_cache_context(context);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_resolver(&self, resolver: Arc<dyn SourceResolver>) {
        self.player.set_resolver(resolver);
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

        if let Some(song) = current.as_ref() {
            self.player_data
                .emit_player_event(Event::Loading(LoadingEvent {}));
            if let Err(e) = self.player.set_src(song).await {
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
        let (ended_tx, ended_rx) = unbounded_channel();
        #[cfg(target_os = "android")]
        let rodio_ctx = RodioPlayerContext::new_with_android(context.android_context.clone());
        #[cfg(not(target_os = "android"))]
        let rodio_ctx = RodioPlayerContext::new();

        let ph = Arc::new(PlayerHandler::new_with_contexts(
            ended_tx,
            vec![
                Arc::new(rodio_ctx),
                #[cfg(any(test, feature = "test"))]
                Arc::new(DummyAudioPlayerContext::new()),
            ],
            Box::new(FilePersist::new(context.data_dir.clone())),
        ));

        let ph_worker = ph.clone();
        tokio::spawn(
            async move {
                ph_worker.run_worker_loop(ended_rx).await;
            }
            .in_current_span(),
        );

        ph
    }
}

impl PlayerHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn run_worker_loop(&self, mut ended_rx: tokio::sync::mpsc::UnboundedReceiver<()>) {
        let mut position_ticker = interval(Duration::from_millis(250));
        let mut prefetch_ticker = interval(Duration::from_secs(2));
        loop {
            tokio::select! {
                ended = ended_rx.recv() => {
                    if ended.is_none() {
                        break;
                    }
                    self.on_song_ended().await;
                }
                _ = position_ticker.tick() => {
                    self.emit_current_position();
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
    fn emit_current_position(&self) {
        if self.player.get_player_state() != PlayerState::Playing {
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

        let new_pb = PlaybackUrl {
            url: resp.url,
            expires_at: resp.expires_at,
            decryption_key: resp.decryption_key,
            cache_key: resp.cache_key,
        };
        self.player_data
            .update_prefetched_playback_url(song_id.as_ref(), new_pb);
    }
}
