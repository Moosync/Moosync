use std::{
    error::Error,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use database::PlaybackSessionRecord;
use extensions_proto::moosync::types::player_event::Event as ProtoPlayerEvent;
use player::PlayerHandler;
use songs_proto::moosync::types::{PlaybackSource, Song};
use tracing::{Instrument, error};
use types::prelude::SongsExt;

use super::Hook;
use crate::StateManager;

pub(crate) const MIN_RECORD_SECONDS: f64 = 1.0;
pub(crate) const COMPLETION_RATIO_THRESHOLD: f64 = 0.60;
pub(crate) const SKIP_THRESHOLD_SECONDS: f64 = 15.0;
pub(crate) const AUTOPLAY_SEED_MIN_SECONDS: f64 = 15.0;
pub(crate) const AUTOPLAY_SEED_RATIO_THRESHOLD: f64 = 0.30;
pub(crate) const REPLAY_SEEK_TARGET_SECONDS: u64 = 5;
pub(crate) const REPLAY_MIN_LISTENED_SECONDS: f64 = 30.0;
pub(crate) const REPLAY_SPLIT_MIN_SECONDS: f64 = 5.0;
pub(crate) const SESSION_GAP_SECONDS: i64 = 30 * 60;

/// Tracks restart-safe listening session IDs across playback transitions.
#[derive(Debug, Clone)]
pub(crate) struct SessionIdTracker {
    current_session_id: i64,
    last_activity_ts: Option<i64>,
}

impl SessionIdTracker {
    /// Initializes the tracker from the latest persisted `(session_id,
    /// started_at)` row.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn from_latest(latest: Option<(i64, i64)>) -> Self {
        match latest {
            Some((session_id, started_at)) => Self {
                current_session_id: session_id.max(1),
                last_activity_ts: Some(started_at),
            },
            None => Self {
                current_session_id: 1,
                last_activity_ts: None,
            },
        }
    }

    /// Returns the active session ID for `now_ts`, incrementing after an idle
    /// gap of at least `SESSION_GAP_SECONDS`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn next_for_timestamp(&mut self, now_ts: i64) -> i64 {
        if let Some(prev_ts) = self.last_activity_ts
            && now_ts.saturating_sub(prev_ts) >= SESSION_GAP_SECONDS
        {
            self.current_session_id += 1;
        }
        self.last_activity_ts = Some(now_ts);
        self.current_session_id
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AnalyticsSession {
    pub song: Song,
    pub started_at: i64,
    pub accumulated_play_time: f64,
    pub listened_since_last_replay: f64,
    pub last_resumed_at: Option<Instant>,
    pub ended: bool,
    pub force_skipped: bool,
    pub source: PlaybackSource,
    pub session_id: Option<i64>,
    pub replayed: bool,
    pub committed_to_autoplay: bool,
}

impl AnalyticsSession {
    /// Creates a new playback analytics session with explicit origin, session
    /// ID, and initial replay flag.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn new_with_context(
        song: Song,
        started_at: i64,
        is_playing: bool,
        now: Instant,
        source: PlaybackSource,
        session_id: Option<i64>,
        replayed: bool,
    ) -> Self {
        Self {
            song,
            started_at,
            accumulated_play_time: 0.0,
            listened_since_last_replay: 0.0,
            last_resumed_at: if is_playing { Some(now) } else { None },
            ended: false,
            force_skipped: false,
            source,
            session_id,
            replayed,
            committed_to_autoplay: false,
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
            let elapsed = now.duration_since(resumed).as_secs_f64();
            self.accumulated_play_time += elapsed;
            self.listened_since_last_replay += elapsed;
        }
    }

    /// Returns total accumulated plus currently active playback time at `now`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn effective_play_time(&self, now: Instant) -> f64 {
        let current_slice = self
            .last_resumed_at
            .map_or(0.0, |resumed| now.duration_since(resumed).as_secs_f64());
        self.accumulated_play_time + current_slice
    }

    /// Returns playback time elapsed since session start or the last detected
    /// seek-back replay.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn effective_since_last_replay(&self, now: Instant) -> f64 {
        let current_slice = self
            .last_resumed_at
            .map_or(0.0, |resumed| now.duration_since(resumed).as_secs_f64());
        self.listened_since_last_replay + current_slice
    }

    /// Marks the session as replayed when seeking back near the start after
    /// listening at least `REPLAY_MIN_LISTENED_SECONDS`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn handle_seek(&mut self, pos: Duration, now: Instant) -> bool {
        if pos >= Duration::from_secs(REPLAY_SEEK_TARGET_SECONDS) {
            return false;
        }
        if self.effective_since_last_replay(now) < REPLAY_MIN_LISTENED_SECONDS {
            return false;
        }
        let was_playing = self.last_resumed_at.is_some();
        self.pause(now);
        self.listened_since_last_replay = 0.0;
        self.replayed = true;
        if was_playing {
            self.last_resumed_at = Some(now);
        }
        true
    }

    /// Returns the song once it qualifies as an autoplay seed (`>= 15s`,
    /// `>= 30%`, or `Ended`), guarded against duplicate commits.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn take_autoplay_seed_if_ready(&mut self, now: Instant) -> Option<Song> {
        if self.committed_to_autoplay {
            return None;
        }
        let listened = self.effective_play_time(now);
        let duration = self.song_duration_secs();
        let reached_ratio = duration
            .is_some_and(|dur| dur > 0.0 && (listened / dur) >= AUTOPLAY_SEED_RATIO_THRESHOLD);
        if self.ended || listened >= AUTOPLAY_SEED_MIN_SECONDS || reached_ratio {
            self.committed_to_autoplay = true;
            return Some(self.song.clone());
        }
        None
    }

    /// Marks the session as skipped by the user regardless of listen time.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn mark_skipped(&mut self) { self.force_skipped = true; }

    /// Restarts the session for an explicit replay of the same song, returning
    /// the finished listen when it was long enough to record on its own.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn split_for_replay(
        &mut self,
        is_playing: bool,
        now: Instant,
        now_ts: i64,
    ) -> Option<Self> {
        self.pause(now);
        let finished = (self.ended || self.accumulated_play_time >= REPLAY_SPLIT_MIN_SECONDS)
            .then(|| self.clone());
        *self = Self::new_with_context(
            self.song.clone(),
            now_ts,
            is_playing,
            now,
            self.source,
            self.session_id,
            true,
        );
        finished
    }

    /// Updates cached song metadata in place if the updated song has the same
    /// ID.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn update_song_metadata(&mut self, updated: Song) {
        if self.song.get_id().is_some() && self.song.get_id() == updated.get_id() {
            self.song = updated;
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn song_duration_secs(&self) -> Option<f64> {
        self.song
            .song
            .as_ref()
            .and_then(|inner| inner.duration.as_ref())
            .map(|dur| dur.seconds as f64 + dur.nanos as f64 / 1_000_000_000.0)
    }

    /// Finalizes playback duration and computes `(listened_seconds, completed,
    /// skipped)`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn finalize(&mut self, now: Instant) -> (f64, bool, bool) {
        self.pause(now);
        let listened = self.accumulated_play_time;
        if self.force_skipped {
            return (listened, false, true);
        }
        let duration = self.song_duration_secs();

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

/// Tracks active playback sessions and persists listening analytics to the
/// database.
pub struct AnalyticsHook {
    session: Arc<Mutex<Option<AnalyticsSession>>>,
    session_tracker: Arc<Mutex<SessionIdTracker>>,
}

impl Default for AnalyticsHook {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl AnalyticsHook {
    /// Creates a new `AnalyticsHook` with empty session state.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(None)),
            session_tracker: Arc::new(Mutex::new(SessionIdTracker::from_latest(None))),
        }
    }

    /// Commits a qualified song into the autoplay and recommendation seed
    /// history.
    #[tracing::instrument(level = "debug", skip_all)]
    fn commit_autoplay_seed(
        state_manager: &StateManager,
        player_handler: &PlayerHandler,
        song: Song,
    ) {
        state_manager
            .get_recommendation_service()
            .record_session_song(&song);
        let exclude_ids = player_handler.player_data.queue_song_ids();
        player_handler
            .autoplay
            .record_and_maybe_fetch(song, exclude_ids);
    }

    /// Replaces the active analytics session for `new_song`, returning the
    /// previous session if any.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn rotate_session(
        session_lock: &Mutex<Option<AnalyticsSession>>,
        tracker_lock: &Mutex<SessionIdTracker>,
        new_song: Option<Song>,
        source: PlaybackSource,
        now: Instant,
        now_ts: i64,
    ) -> Option<AnalyticsSession> {
        let mut guard = session_lock.lock().unwrap();
        let previous = guard.take();
        if let Some(song) = new_song {
            let is_same_song_restart = previous.as_ref().is_some_and(|prev_session| {
                prev_session.song.get_id().is_some()
                    && prev_session.song.get_id() == song.get_id()
                    && (prev_session.effective_play_time(now) >= MIN_RECORD_SECONDS
                        || prev_session.ended
                        || prev_session.replayed)
            });
            let session_id = tracker_lock.lock().unwrap().next_for_timestamp(now_ts);
            *guard = Some(AnalyticsSession::new_with_context(
                song,
                now_ts,
                false,
                now,
                source,
                Some(session_id),
                is_same_song_restart,
            ));
        }
        previous
    }

    /// Applies a player event to `session` and returns an autoplay seed when
    /// newly qualified.
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn apply_player_event(
        session: &mut AnalyticsSession,
        event: ProtoPlayerEvent,
        now: Instant,
    ) -> Option<Song> {
        match event {
            ProtoPlayerEvent::Play(_) => {
                session.resume(now);
                None
            }
            ProtoPlayerEvent::Pause(_) | ProtoPlayerEvent::Loading(_) => {
                session.pause(now);
                None
            }
            ProtoPlayerEvent::Ended(_) => {
                session.pause(now);
                session.ended = true;
                session.take_autoplay_seed_if_ready(now)
            }
            ProtoPlayerEvent::TimeUpdate(_) => session.take_autoplay_seed_if_ready(now),
            ProtoPlayerEvent::Error(_) => None,
        }
    }

    /// Persists a finalized playback session when it meets the minimum listen
    /// threshold.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn persist_playback_session(
        state_manager: &StateManager,
        mut session: AnalyticsSession,
        now: Instant,
        context_label: &str,
    ) {
        let (listened, completed, skipped) = session.finalize(now);
        if listened < MIN_RECORD_SECONDS && !session.ended && !session.force_skipped {
            return;
        }
        let database = state_manager.get_database();
        if let Err(err) = database
            .record_playback_session(PlaybackSessionRecord {
                song: &session.song,
                started_at: session.started_at,
                listened_seconds: listened,
                completed,
                skipped,
                source: session.source,
                session_id: session.session_id,
                replayed: session.replayed,
            })
            .await
        {
            error!("Failed to {context_label}: {:?}", err);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_song_changes(&self, state_manager: &StateManager, player_handler: &Arc<PlayerHandler>) {
        let session_lock = Arc::clone(&self.session);
        let tracker_lock = Arc::clone(&self.session_tracker);
        let state_manager = state_manager.clone();
        let player_handler_clone = Arc::clone(player_handler);

        player_handler
            .player_data
            .on_song_changed
            .listen(move |new_song| {
                let now = Instant::now();
                let now_ts = current_unix_timestamp();
                let source = player_handler_clone.player_data.current_playback_source();
                let previous = Self::rotate_session(
                    &session_lock,
                    &tracker_lock,
                    new_song,
                    source,
                    now,
                    now_ts,
                );
                if let Some(prev_session) = previous {
                    let state_manager_persist = state_manager.clone();
                    tokio::spawn(
                        async move {
                            Self::persist_playback_session(
                                &state_manager_persist,
                                prev_session,
                                now,
                                "record playback session",
                            )
                            .await;
                        }
                        .in_current_span(),
                    );
                }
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
    fn bind_song_skipped(&self, player_handler: &Arc<PlayerHandler>) {
        let session_lock = Arc::clone(&self.session);
        player_handler.player_data.on_song_skipped.listen(move |_| {
            if let Some(session) = session_lock.lock().unwrap().as_mut() {
                session.mark_skipped();
            }
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_song_replayed(
        &self,
        state_manager: &StateManager,
        player_handler: &Arc<PlayerHandler>,
    ) {
        let session_lock = Arc::clone(&self.session);
        let state_manager = state_manager.clone();
        let player_handler_clone = Arc::clone(player_handler);
        player_handler
            .player_data
            .on_song_replayed
            .listen(move |replayed_song| {
                let now = Instant::now();
                let is_playing = player_handler_clone.player_data.is_playing();
                let finished = {
                    let mut guard = session_lock.lock().unwrap();
                    let Some(session) = guard.as_mut() else {
                        return;
                    };
                    if session.song.get_id().is_none()
                        || session.song.get_id() != replayed_song.get_id()
                    {
                        return;
                    }
                    session.split_for_replay(is_playing, now, current_unix_timestamp())
                };
                let Some(finished_session) = finished else {
                    return;
                };
                let state_manager = state_manager.clone();
                tokio::spawn(
                    async move {
                        Self::persist_playback_session(
                            &state_manager,
                            finished_session,
                            now,
                            "record replayed playback session",
                        )
                        .await;
                    }
                    .in_current_span(),
                );
            });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn bind_player_events(
        &self,
        state_manager: &StateManager,
        player_handler: &Arc<PlayerHandler>,
    ) {
        let session_lock = Arc::clone(&self.session);
        let state_manager = state_manager.clone();
        let player_handler_events = Arc::clone(player_handler);
        player_handler
            .player_data
            .on_player_event
            .listen(move |player_event| {
                let Some(event) = player_event.event else {
                    return;
                };
                let now = Instant::now();
                let autoplay_seed = {
                    let mut guard = session_lock.lock().unwrap();
                    let Some(session) = guard.as_mut() else {
                        return;
                    };
                    Self::apply_player_event(session, event, now)
                };

                if let Some(song) = autoplay_seed {
                    Self::commit_autoplay_seed(&state_manager, &player_handler_events, song);
                }
            });

        let session_seek = Arc::clone(&self.session);
        player_handler.player_data.on_seeked.listen(move |pos| {
            let now = Instant::now();
            let mut guard = session_seek.lock().unwrap();
            if let Some(session) = guard.as_mut() {
                session.handle_seek(pos, now);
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
        let database = state_manager.get_database();
        let latest = match database.get_latest_listening_session().await {
            Ok(latest) => latest,
            Err(err) => {
                error!(
                    "Failed to load latest listening session on startup: {:?}",
                    err
                );
                None
            }
        };
        *self.session_tracker.lock().unwrap() = SessionIdTracker::from_latest(latest);

        let player_handler = state_manager.plugins.get::<PlayerHandler>();
        if let Some(current_song) = player_handler.player_data.current_song() {
            let now_ts = current_unix_timestamp();
            let session_id = self
                .session_tracker
                .lock()
                .unwrap()
                .next_for_timestamp(now_ts);
            let source = player_handler.player_data.current_playback_source();
            *self.session.lock().unwrap() = Some(AnalyticsSession::new_with_context(
                current_song,
                now_ts,
                false,
                Instant::now(),
                source,
                Some(session_id),
                false,
            ));
        }

        self.bind_song_changes(state_manager, &player_handler);
        self.bind_song_skipped(&player_handler);
        self.bind_song_replayed(state_manager, &player_handler);
        self.bind_player_events(state_manager, &player_handler);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_exit(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let now = Instant::now();
        let previous = self.session.lock().unwrap().take();
        if let Some(prev_session) = previous {
            Self::persist_playback_session(
                state_manager,
                prev_session,
                now,
                "flush playback session on exit",
            )
            .await;
        }
        Ok(())
    }
}
