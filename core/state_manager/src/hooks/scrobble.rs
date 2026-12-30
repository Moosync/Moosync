use std::{
    error::Error,
    sync::{Arc, Mutex},
    time::Instant,
};

use async_trait::async_trait;
use extensions::ExtensionGroupExt;
use extensions_proto::moosync::types::{
    ExtensionProviderScope, ScrobbleRequest, player_event::Event as ProtoPlayerEvent,
};
use futures::StreamExt;
use player::PlayerHandler;
use songs_proto::moosync::types::Song;
use tracing::{Instrument, error};
use types::prelude::SongsExt;

use super::Hook;
use crate::StateManager;

pub(crate) const SCROBBLE_THRESHOLD_SECONDS: f64 = 20.0;

#[derive(Debug, Clone)]
pub(crate) struct ScrobbleSession {
    pub song: Song,
    pub accumulated_play_time: f64,
    pub last_resumed_at: Option<Instant>,
    pub scrobbled: bool,
}

impl ScrobbleSession {
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn new(song: Song, is_playing: bool, now: Instant) -> Self {
        Self {
            song,
            accumulated_play_time: 0.0,
            last_resumed_at: if is_playing { Some(now) } else { None },
            scrobbled: false,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn resume(&mut self, now: Instant) {
        if self.last_resumed_at.is_none() {
            self.last_resumed_at = Some(now);
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn pause(&mut self, now: Instant) {
        if let Some(resumed) = self.last_resumed_at.take() {
            self.accumulated_play_time += now.duration_since(resumed).as_secs_f64();
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn effective_play_time(&self, now: Instant) -> f64 {
        let current_slice = self
            .last_resumed_at
            .map_or(0.0, |resumed| now.duration_since(resumed).as_secs_f64());
        self.accumulated_play_time + current_slice
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn take_scrobble_if_ready(&mut self, now: Instant) -> Option<Song> {
        if self.scrobbled || self.effective_play_time(now) < SCROBBLE_THRESHOLD_SECONDS {
            return None;
        }
        self.scrobbled = true;
        Some(self.song.clone())
    }

    /// Updates cached song metadata in place if the updated song has the same
    /// ID, without resetting accumulated play time or scrobble state.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn update_song_metadata(&mut self, updated: Song) {
        if self.song.get_id().is_some() && self.song.get_id() == updated.get_id() {
            self.song = updated;
        }
    }
}

pub struct ScrobbleHook {
    session: Arc<Mutex<Option<ScrobbleSession>>>,
}

impl Default for ScrobbleHook {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl ScrobbleHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(None)),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn dispatch_scrobble(state_manager: &StateManager, song: Song) {
        let sm = state_manager.clone();
        tokio::spawn(
            async move {
                let extensions = sm
                    .get_extension_handler()
                    .get_extensions_with_scope(ExtensionProviderScope::Scrobble)
                    .await;
                let mut stream = extensions.with(|ext| {
                    let song = song.clone();
                    async move {
                        if let Err(err) = ext.scrobble(ScrobbleRequest { song: Some(song) }).await {
                            error!(
                                "Failed to scrobble song to extension {}: {:?}",
                                ext.get_package_name(),
                                err
                            );
                        }
                    }
                });
                while stream.next().await.is_some() {}
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_song_changes(&self, player_handler: &Arc<PlayerHandler>) {
        let session_lock = Arc::clone(&self.session);

        player_handler
            .player_data
            .on_song_changed
            .listen(move |new_song| {
                let now = Instant::now();
                let mut guard = session_lock.lock().unwrap();
                *guard = new_song.map(|song| ScrobbleSession::new(song, false, now));
            });

        let session_meta = Arc::clone(&self.session);
        player_handler
            .player_data
            .on_song_metadata_updated
            .listen(move |updated_song| {
                let mut guard = session_meta.lock().unwrap();
                if let Some(session) = guard.as_mut() {
                    session.update_song_metadata(updated_song);
                }
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_player_events(
        &self,
        state_manager: &StateManager,
        player_handler: &Arc<PlayerHandler>,
    ) {
        let session_lock = Arc::clone(&self.session);
        let sm = state_manager.clone();

        player_handler
            .player_data
            .on_player_event
            .listen(move |player_event| {
                let Some(event) = player_event.event else {
                    return;
                };
                let now = Instant::now();
                let song_to_scrobble = {
                    let mut guard = session_lock.lock().unwrap();
                    let Some(session) = guard.as_mut() else {
                        return;
                    };
                    match event {
                        ProtoPlayerEvent::Play(_) => {
                            session.resume(now);
                            None
                        }
                        ProtoPlayerEvent::Pause(_) | ProtoPlayerEvent::Ended(_) => {
                            session.pause(now);
                            session.take_scrobble_if_ready(now)
                        }
                        ProtoPlayerEvent::Loading(_) => {
                            session.pause(now);
                            None
                        }
                        ProtoPlayerEvent::TimeUpdate(_) => session.take_scrobble_if_ready(now),
                        ProtoPlayerEvent::Error(_) => None,
                    }
                };

                if let Some(song) = song_to_scrobble {
                    Self::dispatch_scrobble(&sm, song);
                }
            });
    }
}

#[async_trait]
impl Hook for ScrobbleHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let player_handler = state_manager.plugins.get::<PlayerHandler>();
        if let Some(current_song) = player_handler.player_data.current_song() {
            *self.session.lock().unwrap() =
                Some(ScrobbleSession::new(current_song, false, Instant::now()));
        }
        self.bind_song_changes(&player_handler);
        self.bind_player_events(state_manager, &player_handler);
        Ok(())
    }
}
