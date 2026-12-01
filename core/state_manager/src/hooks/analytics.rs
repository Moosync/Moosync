use std::{
    error::Error,
    sync::{Arc, Mutex},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{PlayerState, player_event::Event as ProtoPlayerEvent};
use player::PlayerHandler;
use songs_proto::moosync::types::Song;
use tracing::{Instrument, error};

use super::Hook;
use crate::StateManager;

pub(crate) const MIN_RECORD_SECONDS: f64 = 1.0;
pub(crate) const COMPLETION_RATIO_THRESHOLD: f64 = 0.60;
pub(crate) const SKIP_THRESHOLD_SECONDS: f64 = 15.0;

#[derive(Debug, Clone)]
pub(crate) struct AnalyticsSession {
    pub song: Song,
    pub started_at: i64,
    pub accumulated_play_time: f64,
    pub last_resumed_at: Option<Instant>,
    pub ended: bool,
}

impl AnalyticsSession {
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn new(song: Song, started_at: i64, is_playing: bool, now: Instant) -> Self {
        Self {
            song,
            started_at,
            accumulated_play_time: 0.0,
            last_resumed_at: if is_playing { Some(now) } else { None },
            ended: false,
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
    pub(crate) fn finalize(&mut self, now: Instant) -> (f64, bool, bool) {
        self.pause(now);
        let listened = self.accumulated_play_time;
        let duration = self
            .song
            .song
            .as_ref()
            .and_then(|inner| inner.duration.as_ref())
            .map(|dur| dur.seconds as f64 + dur.nanos as f64 / 1_000_000_000.0);

        let completed = self.ended
            || duration
                .is_some_and(|dur| dur > 0.0 && (listened / dur) >= COMPLETION_RATIO_THRESHOLD);
        let skipped = !self.ended && !completed && listened < SKIP_THRESHOLD_SECONDS;
        (listened, completed, skipped)
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn current_unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|dur| dur.as_secs() as i64)
        .unwrap_or(0)
}

pub struct AnalyticsHook {
    session: Arc<Mutex<Option<AnalyticsSession>>>,
}

impl Default for AnalyticsHook {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl AnalyticsHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(None)),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_song_changes(&self, state_manager: &StateManager, player_handler: &Arc<PlayerHandler>) {
        let session_lock = Arc::clone(&self.session);
        let sm = state_manager.clone();
        let ph = Arc::clone(player_handler);

        player_handler
            .player_data
            .on_song_changed
            .listen(move |new_song| {
                let now = Instant::now();
                let is_playing = ph.get_player_state() == PlayerState::Playing as i32;
                let previous = {
                    let mut guard = session_lock.lock().unwrap();
                    let prev = guard.take();
                    if let Some(song) = new_song {
                        *guard = Some(AnalyticsSession::new(
                            song,
                            current_unix_timestamp(),
                            is_playing,
                            now,
                        ));
                    }
                    prev
                };

                if let Some(mut prev_session) = previous {
                    let (listened, completed, skipped) = prev_session.finalize(now);
                    if listened >= MIN_RECORD_SECONDS || prev_session.ended {
                        let db = sm.get_database();
                        tokio::spawn(
                            async move {
                                if let Err(err) = db
                                    .record_playback_session(
                                        &prev_session.song,
                                        prev_session.started_at,
                                        listened,
                                        completed,
                                        skipped,
                                    )
                                    .await
                                {
                                    error!("Failed to record playback session: {:?}", err);
                                }
                            }
                            .in_current_span(),
                        );
                    }
                }
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_player_events(&self, player_handler: &Arc<PlayerHandler>) {
        let session_lock = Arc::clone(&self.session);
        player_handler
            .player_data
            .on_player_event
            .listen(move |player_event| {
                let Some(event) = player_event.event else {
                    return;
                };
                let now = Instant::now();
                let mut guard = session_lock.lock().unwrap();
                let Some(session) = guard.as_mut() else {
                    return;
                };
                match event {
                    ProtoPlayerEvent::Play(_) => session.resume(now),
                    ProtoPlayerEvent::Pause(_) => session.pause(now),
                    ProtoPlayerEvent::Ended(_) => {
                        session.pause(now);
                        session.ended = true;
                    }
                    ProtoPlayerEvent::Loading(_)
                    | ProtoPlayerEvent::TimeUpdate(_)
                    | ProtoPlayerEvent::Error(_) => {}
                }
            });
    }
}

#[async_trait]
impl Hook for AnalyticsHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let player_handler = state_manager.plugins.get::<PlayerHandler>();
        self.bind_song_changes(state_manager, &player_handler);
        self.bind_player_events(&player_handler);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_exit(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let now = Instant::now();
        let previous = self.session.lock().unwrap().take();
        if let Some(mut prev_session) = previous {
            let (listened, completed, skipped) = prev_session.finalize(now);
            if listened >= MIN_RECORD_SECONDS || prev_session.ended {
                let db = state_manager.get_database();
                if let Err(err) = db
                    .record_playback_session(
                        &prev_session.song,
                        prev_session.started_at,
                        listened,
                        completed,
                        skipped,
                    )
                    .await
                {
                    error!("Failed to flush playback session on exit: {:?}", err);
                }
            }
        }
        Ok(())
    }
}
