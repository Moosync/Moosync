use std::{
    error::Error,
    sync::{Arc, mpsc::RecvTimeoutError},
    thread::Builder,
    time::Duration,
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{PlayerState, player_event::Event as PlayerEvent};
use mpris::{MediaControlEvent, MediaPosition, MprisHolder, SeekDirection};
use player::PlayerHandler;
use player_proto::moosync::types::RepeatMode;
use tokio::runtime::Handle;
use tracing::{Instrument, error};
use types::prelude::SongsExt;

use super::Hook;
use crate::StateManager;

pub(crate) const DEFAULT_SEEK_STEP: Duration = Duration::from_secs(10);

pub struct MprisHook;

impl Default for MprisHook {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl MprisHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_mpris(player_handler: &Arc<PlayerHandler>, mpris_holder: &Arc<MprisHolder>) {
        if let Some(song) = player_handler.player_data.current_song() {
            if let Err(e) = mpris_holder.set_metadata(&song) {
                tracing::error!(
                    "Failed to update MPRIS metadata for current song on startup: {:?}",
                    e
                );
            }
            if let Err(e) = mpris_holder.set_playback_state(PlayerState::Paused) {
                tracing::error!(
                    "Failed to update MPRIS playback state for current song on startup: {:?}",
                    e
                );
            }
        }
        if let Err(e) =
            mpris_holder.set_repeat_mode(player_handler.player_data.get_repeat_mode() as i32)
        {
            tracing::error!("Failed to update MPRIS repeat mode on startup: {:?}", e);
        }
        Self::bind_mpris_song_change(player_handler, mpris_holder);
        Self::bind_mpris_player_event(player_handler, mpris_holder);
        Self::bind_mpris_repeat_change(player_handler, mpris_holder);
        Self::bind_mpris_controls(player_handler, mpris_holder);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_mpris_repeat_change(
        player_handler: &Arc<PlayerHandler>,
        mpris_holder: &Arc<MprisHolder>,
    ) {
        let mpris = mpris_holder.clone();
        player_handler
            .player_data
            .on_repeat_changed
            .listen(move |mode| {
                if let Err(e) = mpris.set_repeat_mode(mode as i32) {
                    tracing::error!("Failed to update MPRIS repeat mode: {:?}", e);
                }
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_mpris_song_change(
        player_handler: &Arc<PlayerHandler>,
        mpris_holder: &Arc<MprisHolder>,
    ) {
        let mpris = mpris_holder.clone();
        player_handler
            .player_data
            .on_song_changed
            .listen(move |song| {
                if let Some(song) = song.as_ref() {
                    if let Err(e) = mpris.set_metadata(song) {
                        tracing::error!("Failed to update MPRIS metadata: {:?}", e);
                    }
                } else if let Err(e) = mpris.set_playback_state(PlayerState::Stopped) {
                    tracing::error!("Failed to clear MPRIS playback state: {:?}", e);
                }
            });

        let mpris_meta = mpris_holder.clone();
        player_handler
            .player_data
            .on_song_metadata_updated
            .listen(move |song| {
                if let Err(e) = mpris_meta.set_metadata(&song) {
                    error!(
                        "Failed to update MPRIS metadata on metadata refresh: {:?}",
                        e
                    );
                }
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_mpris_player_event(
        player_handler: &Arc<PlayerHandler>,
        mpris_holder: &Arc<MprisHolder>,
    ) {
        let mpris = mpris_holder.clone();
        let player_data = player_handler.player_data.clone();
        player_handler
            .player_data
            .on_player_event
            .listen(move |event| {
                if let Some(ref ev) = event.event {
                    if matches!(ev, PlayerEvent::Play(_) | PlayerEvent::Pause(_))
                        && let Some(song) = player_data.current_song()
                        && let Err(e) = mpris.set_metadata(&song)
                    {
                        tracing::error!("Failed to sync MPRIS metadata on playback event: {:?}", e);
                    }
                    let res = match ev {
                        PlayerEvent::Play(_) => mpris.set_playback_state(PlayerState::Playing),
                        PlayerEvent::Pause(_) => mpris.set_playback_state(PlayerState::Paused),
                        PlayerEvent::Loading(_) => mpris.set_playback_state(PlayerState::Loading),
                        PlayerEvent::TimeUpdate(dur) => mpris.set_position(
                            dur.seconds as f64 + (dur.nanos as f64 / 1_000_000_000.0),
                        ),
                        _ => Ok(()),
                    };
                    if let Err(e) = res {
                        tracing::error!("Failed to update MPRIS playback state: {:?}", e);
                    }
                }
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_mpris_controls(player_handler: &Arc<PlayerHandler>, mpris_holder: &Arc<MprisHolder>) {
        let player = player_handler.clone();
        let mpris = mpris_holder.clone();
        let runtime_handle = Handle::try_current().ok();
        let spawn_result = Builder::new()
            .name("mpris-controls".to_string())
            .spawn(move || {
                let _guard = runtime_handle.as_ref().map(Handle::enter);
                while !mpris.is_shutdown() {
                    let recv_res = mpris
                        .event_rx
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_millis(200));
                    match recv_res {
                        Ok(event) => Self::handle_media_control_event(&player, event),
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
            });
        if let Err(err) = spawn_result {
            tracing::error!("Failed to spawn MPRIS controls thread: {:?}", err);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn current_song_duration(player: &PlayerHandler) -> Option<Duration> {
        let song = player.player_data.current_song()?;
        let duration = song.get_duration_or_default();
        if duration.is_zero() || duration.as_secs() == u64::MAX {
            return None;
        }
        Some(duration)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn clamp_seek_target(target: Duration, max_duration: Option<Duration>) -> Duration {
        if let Some(max_duration) = max_duration {
            return target.min(max_duration);
        }
        target
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn compute_relative_seek_target(
        current: Duration,
        direction: SeekDirection,
        delta: Duration,
        max_duration: Option<Duration>,
    ) -> Duration {
        let raw_target = match direction {
            SeekDirection::Forward => current.saturating_add(delta),
            SeekDirection::Backward => current.saturating_sub(delta),
        };
        Self::clamp_seek_target(raw_target, max_duration)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn spawn_set_position(player: &Arc<PlayerHandler>, position: Duration) {
        let player_clone = player.clone();
        tokio::spawn(
            async move {
                let target =
                    Self::clamp_seek_target(position, Self::current_song_duration(&player_clone));
                player_clone.seek(target).await;
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn spawn_relative_seek(player: &Arc<PlayerHandler>, direction: SeekDirection, delta: Duration) {
        let player_clone = player.clone();
        tokio::spawn(
            async move {
                let current = match player_clone.get_current_pos() {
                    Ok(pos) => pos,
                    Err(error) => {
                        tracing::error!(
                            "Failed to get current position for MPRIS seek: {:?}",
                            error
                        );
                        return;
                    }
                };
                let target = Self::compute_relative_seek_target(
                    current,
                    direction,
                    delta,
                    Self::current_song_duration(&player_clone),
                );
                player_clone.seek(target).await;
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_media_control_event(
        player: &Arc<PlayerHandler>,
        event: MediaControlEvent,
    ) {
        match event {
            MediaControlEvent::Play => {
                let player_clone = player.clone();
                tokio::spawn(
                    async move {
                        if let Err(e) = player_clone.play().await {
                            tracing::error!("Failed to handle MPRIS Play: {:?}", e);
                        }
                    }
                    .in_current_span(),
                );
            }
            MediaControlEvent::Pause => {
                let player_clone = player.clone();
                tokio::spawn(
                    async move {
                        if let Err(e) = player_clone.pause().await {
                            tracing::error!("Failed to handle MPRIS Pause: {:?}", e);
                        }
                    }
                    .in_current_span(),
                );
            }
            MediaControlEvent::Toggle => {
                let player_clone = player.clone();
                tokio::spawn(
                    async move {
                        if player_clone.get_player_state().await == PlayerState::Playing as i32 {
                            let _ = player_clone.pause().await;
                        } else if let Err(e) = player_clone.play().await {
                            tracing::error!("Failed to handle MPRIS Toggle: {:?}", e);
                        }
                    }
                    .in_current_span(),
                );
            }
            MediaControlEvent::Next => {
                let player_clone = player.clone();
                tokio::spawn(
                    async move {
                        player_clone.next().await;
                    }
                    .in_current_span(),
                );
            }
            MediaControlEvent::Previous => {
                let player_clone = player.clone();
                tokio::spawn(
                    async move {
                        player_clone.prev().await;
                    }
                    .in_current_span(),
                );
            }
            MediaControlEvent::Stop => {
                let player_clone = player.clone();
                tokio::spawn(
                    async move {
                        if let Err(e) = player_clone.pause().await {
                            tracing::error!("Failed to handle MPRIS Stop: {:?}", e);
                        }
                    }
                    .in_current_span(),
                );
            }
            MediaControlEvent::SetPosition(MediaPosition(position)) => {
                Self::spawn_set_position(player, position);
            }
            MediaControlEvent::SeekBy(direction, delta) => {
                Self::spawn_relative_seek(player, direction, delta);
            }
            MediaControlEvent::Seek(direction) => {
                Self::spawn_relative_seek(player, direction, DEFAULT_SEEK_STEP);
            }
            MediaControlEvent::Shuffle => {
                player.player_data.shuffle();
            }
            MediaControlEvent::ToggleRepeat => {
                let next_mode = match player.player_data.get_repeat_mode() {
                    RepeatMode::RepeatNone => RepeatMode::RepeatOnce,
                    RepeatMode::RepeatOnce => RepeatMode::RepeatInfinite,
                    RepeatMode::RepeatInfinite => RepeatMode::RepeatNone,
                };
                player.player_data.set_repeat_mode(next_mode);
            }
            _ => {}
        }
    }
}

#[async_trait]
impl Hook for MprisHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let player_handler = state_manager.plugins.get::<PlayerHandler>();
        let mpris_holder = state_manager.plugins.get::<MprisHolder>();
        Self::bind_mpris(&player_handler, &mpris_holder);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_exit(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        state_manager.plugins.get::<MprisHolder>().shutdown();
        Ok(())
    }
}
