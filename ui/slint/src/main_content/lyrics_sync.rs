use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use extensions_proto::moosync::types::{PlayerState, player_event::Event as PlayerEvent};
use slint::{ComponentHandle, EventLoopError, Weak};
use state_manager::StateManager;
use tokio::{
    runtime::Handle,
    sync::Notify,
    task::JoinHandle,
    time::{Instant, sleep_until},
};
use tracing::Instrument;
use types::subscription::CancelHandle;

use crate::{
    MainWindow, QueuePageProps,
    main_content::lyrics_timeline::{
        LyricsTimeline, compute_wakeup_delay_ms, proto_duration_to_ms,
    },
};

const DRIFT_RESYNC_THRESHOLD_MS: i64 = 350;
const MAX_TIMER_DELAY_MS: u64 = 3_600_000;

pub(crate) trait PlaybackPositionSource: Send + Sync {
    fn current_position_ms(&self) -> Result<i64, String>;
    fn is_playing(&self) -> bool;
}

struct StateManagerPositionSource {
    state_manager: StateManager,
}

impl PlaybackPositionSource for StateManagerPositionSource {
    #[tracing::instrument(level = "trace", skip_all)]
    fn current_position_ms(&self) -> Result<i64, String> {
        self.state_manager
            .get_player_handler()
            .get_current_pos()
            .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
            .map_err(|err| format!("{err:?}"))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn is_playing(&self) -> bool {
        self.state_manager.get_player_handler().get_player_state() == PlayerState::Playing as i32
    }
}

pub(crate) type ActiveLyricSink = Arc<dyn Fn(i32) -> bool + Send + Sync>;

#[tracing::instrument(level = "debug", skip_all)]
fn make_slint_active_lyric_sink(main_window_weak: Weak<MainWindow>) -> ActiveLyricSink {
    let window_alive = Arc::new(AtomicBool::new(true));
    Arc::new(move |active_index| {
        if !window_alive.load(Ordering::Acquire) {
            return false;
        }
        let weak_for_ui = main_window_weak.clone();
        let alive_for_ui = Arc::clone(&window_alive);
        match slint::invoke_from_event_loop(move || match weak_for_ui.upgrade() {
            Some(main_window) => {
                main_window
                    .global::<QueuePageProps>()
                    .set_active_lyric_index(active_index);
            }
            None => {
                alive_for_ui.store(false, Ordering::Release);
            }
        }) {
            Ok(()) => true,
            Err(EventLoopError::EventLoopTerminated) => {
                tracing::debug!("Stopping lyrics sync because Slint event loop terminated");
                window_alive.store(false, Ordering::Release);
                false
            }
            Err(err) => {
                tracing::debug!(
                    "Skipped updating active_lyric_index because Slint event loop is unavailable: {err:?}"
                );
                true
            }
        }
    })
}

enum LoopDirective {
    Exit,
    Park,
    SleepUntil(Instant),
}

struct LyricsSyncState {
    timeline: LyricsTimeline,
    offset_ms: i64,
    is_visible: bool,
    is_playing: bool,
    is_loading: bool,
    last_emitted_index: i32,
    anchor_pos_ms: i64,
    anchor_instant: Option<Instant>,
    consecutive_stalls: u32,
    visibility_epoch: u64,
    loop_task: Option<JoinHandle<()>>,
    player_subscriptions: Vec<CancelHandle>,
}

impl LyricsSyncState {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new() -> Self {
        Self {
            timeline: LyricsTimeline::empty(),
            offset_ms: 0,
            is_visible: false,
            is_playing: false,
            is_loading: false,
            last_emitted_index: -1,
            anchor_pos_ms: 0,
            anchor_instant: None,
            consecutive_stalls: 0,
            visibility_epoch: 0,
            loop_task: None,
            player_subscriptions: Vec::new(),
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn should_schedule(&self) -> bool {
        self.is_visible
            && self.is_playing
            && !self.is_loading
            && self.timeline.is_synced_and_non_empty()
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn expected_pos_ms(&self, now: Instant) -> i64 {
        let Some(anchor_instant) = self.anchor_instant else {
            return self.anchor_pos_ms;
        };
        let elapsed_ms = now
            .saturating_duration_since(anchor_instant)
            .as_millis()
            .min(i64::MAX as u128) as i64;
        self.anchor_pos_ms.saturating_add(elapsed_ms)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn set_anchor(&mut self, position_ms: i64, now: Instant) {
        self.anchor_pos_ms = position_ms;
        self.anchor_instant = self.is_playing.then_some(now);
    }
}

pub(crate) struct LyricsSyncCoordinator {
    state: Arc<Mutex<LyricsSyncState>>,
    notify: Arc<Notify>,
    position_source: Arc<dyn PlaybackPositionSource>,
    on_active_index: ActiveLyricSink,
    state_manager: Option<StateManager>,
}

impl LyricsSyncCoordinator {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(
        state_manager: StateManager,
        main_window_weak: Weak<MainWindow>,
    ) -> Arc<Self> {
        let position_source: Arc<dyn PlaybackPositionSource> =
            Arc::new(StateManagerPositionSource {
                state_manager: state_manager.clone(),
            });
        let on_active_index = make_slint_active_lyric_sink(main_window_weak);
        Self::build(position_source, on_active_index, Some(state_manager))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn build(
        position_source: Arc<dyn PlaybackPositionSource>,
        on_active_index: ActiveLyricSink,
        state_manager: Option<StateManager>,
    ) -> Arc<Self> {
        Arc::new(Self {
            state: Arc::new(Mutex::new(LyricsSyncState::new())),
            notify: Arc::new(Notify::new()),
            position_source,
            on_active_index,
            state_manager,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn set_visible(self: &Arc<Self>, visible: bool) {
        let (epoch, old_subscriptions, old_loop) = {
            let mut state = self.state.lock().unwrap();
            if state.is_visible == visible {
                return;
            }
            state.is_visible = visible;
            state.visibility_epoch = state.visibility_epoch.saturating_add(1);
            state.consecutive_stalls = 0;
            state.anchor_instant = None;
            if !visible {
                state.is_loading = false;
            }
            let subscriptions = std::mem::take(&mut state.player_subscriptions);
            let loop_task = state.loop_task.take();
            (state.visibility_epoch, subscriptions, loop_task)
        };

        for handle in old_subscriptions {
            handle.cancel();
        }
        self.notify.notify_one();

        if !visible {
            if let Some(handle) = old_loop {
                handle.abort();
            }
            return;
        }

        if let Some(handle) = old_loop {
            handle.abort();
        }

        let new_subscriptions = self.attach_player_listeners();
        let is_playing = self.position_source.is_playing();
        let position_ms = self.read_position_ms().unwrap_or(0);

        let initial_index = {
            let mut state = self.state.lock().unwrap();
            if !state.is_visible || state.visibility_epoch != epoch {
                drop(state);
                for handle in new_subscriptions {
                    handle.cancel();
                }
                return;
            }

            state.player_subscriptions = new_subscriptions;
            state.is_loading = false;
            state.is_playing = is_playing;
            state.set_anchor(position_ms, Instant::now());
            let snapshot = state.timeline.evaluate(position_ms, state.offset_ms);
            state.last_emitted_index = snapshot.active_index;
            state.loop_task = self.spawn_sync_loop();
            snapshot.active_index
        };

        self.emit_index(initial_index);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn set_lyrics(self: &Arc<Self>, timeline: LyricsTimeline, offset_ms: i64) -> i32 {
        let should_query = {
            let state = self.state.lock().unwrap();
            state.is_visible && !state.is_loading
        };
        let playback_state = if should_query {
            Some((
                self.position_source.is_playing(),
                self.read_position_ms().unwrap_or(0),
            ))
        } else {
            None
        };

        let active_index = {
            let mut state = self.state.lock().unwrap();
            if state.is_visible && !state.is_loading && playback_state.is_none() {
                drop(state);
                let fresh = (
                    self.position_source.is_playing(),
                    self.read_position_ms().unwrap_or(0),
                );
                let mut state = self.state.lock().unwrap();
                Self::apply_lyrics_to_state(&mut state, timeline, offset_ms, Some(fresh))
            } else {
                Self::apply_lyrics_to_state(&mut state, timeline, offset_ms, playback_state)
            }
        };

        self.notify.notify_one();
        active_index
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn apply_lyrics_to_state(
        state: &mut LyricsSyncState,
        timeline: LyricsTimeline,
        offset_ms: i64,
        playback_state: Option<(bool, i64)>,
    ) -> i32 {
        state.timeline = timeline;
        state.offset_ms = offset_ms;
        state.consecutive_stalls = 0;
        let snapshot = match playback_state {
            Some((is_playing, position_ms)) if state.is_visible && !state.is_loading => {
                state.is_playing = is_playing;
                state.set_anchor(position_ms, Instant::now());
                state.timeline.evaluate(position_ms, offset_ms)
            }
            _ => {
                state.is_playing = false;
                state.anchor_pos_ms = 0;
                state.anchor_instant = None;
                state.timeline.evaluate(0, offset_ms)
            }
        };
        state.last_emitted_index = snapshot.active_index;
        snapshot.active_index
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn clear_lyrics(self: &Arc<Self>) {
        {
            let mut state = self.state.lock().unwrap();
            state.timeline = LyricsTimeline::empty();
            state.offset_ms = 0;
            state.last_emitted_index = -1;
            state.anchor_instant = None;
            state.consecutive_stalls = 0;
        }
        self.notify.notify_one();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn set_offset(self: &Arc<Self>, offset_ms: i64) -> i32 {
        let position_ms = self.read_position_ms();

        let active_index = {
            let mut state = self.state.lock().unwrap();
            state.offset_ms = offset_ms;
            state.consecutive_stalls = 0;
            let now = Instant::now();
            let effective_position = match position_ms {
                Some(position_ms) => {
                    state.set_anchor(position_ms, now);
                    position_ms
                }
                None => state.expected_pos_ms(now),
            };
            let snapshot = state.timeline.evaluate(effective_position, offset_ms);
            state.last_emitted_index = snapshot.active_index;
            snapshot.active_index
        };

        self.notify.notify_one();
        active_index
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn on_seeked(self: &Arc<Self>, position: Duration) {
        let position_ms = position.as_millis().min(i64::MAX as u128) as i64;
        self.apply_position_resync(position_ms);
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn on_player_event(self: &Arc<Self>, event: &PlayerEvent) {
        match event {
            PlayerEvent::Play(_) => {
                {
                    let mut state = self.state.lock().unwrap();
                    state.is_loading = false;
                    state.is_playing = true;
                }
                self.resync_from_player();
            }
            PlayerEvent::Pause(_) | PlayerEvent::Ended(_) | PlayerEvent::Error(_) => {
                {
                    let mut state = self.state.lock().unwrap();
                    state.is_loading = false;
                    state.is_playing = false;
                    state.anchor_instant = None;
                    state.consecutive_stalls = 0;
                }
                self.notify.notify_one();
            }
            PlayerEvent::Loading(_) => {
                {
                    let mut state = self.state.lock().unwrap();
                    state.is_loading = true;
                    state.is_playing = false;
                    state.anchor_pos_ms = 0;
                    state.anchor_instant = None;
                    state.consecutive_stalls = 0;
                }
                self.notify.notify_one();
            }
            PlayerEvent::TimeUpdate(duration) => {
                self.handle_time_update(proto_duration_to_ms(duration));
            }
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_time_update(self: &Arc<Self>, reported_ms: i64) {
        let emit_if_changed = {
            let mut state = self.state.lock().unwrap();
            if !state.is_visible || !state.timeline.is_synced_and_non_empty() {
                return;
            }
            if !state.is_playing {
                if reported_ms == state.anchor_pos_ms {
                    return;
                }
                state.anchor_pos_ms = reported_ms;
                state.anchor_instant = None;
                let snapshot = state.timeline.evaluate(reported_ms, state.offset_ms);
                let changed = snapshot.active_index != state.last_emitted_index;
                state.last_emitted_index = snapshot.active_index;
                changed.then_some(snapshot.active_index)
            } else {
                let drift_ms = (reported_ms - state.expected_pos_ms(Instant::now())).abs();
                if drift_ms <= DRIFT_RESYNC_THRESHOLD_MS {
                    return;
                }
                drop(state);
                self.apply_position_resync(reported_ms);
                return;
            }
        };

        if let Some(active_index) = emit_if_changed {
            self.emit_index(active_index);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn resync_from_player(self: &Arc<Self>) {
        let Some(position_ms) = self.read_position_ms() else {
            self.notify.notify_one();
            return;
        };
        self.apply_position_resync(position_ms);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn apply_position_resync(self: &Arc<Self>, position_ms: i64) {
        let emit_if_changed = {
            let mut state = self.state.lock().unwrap();
            state.consecutive_stalls = 0;
            state.set_anchor(position_ms, Instant::now());
            let snapshot = state.timeline.evaluate(position_ms, state.offset_ms);
            let changed = snapshot.active_index != state.last_emitted_index;
            state.last_emitted_index = snapshot.active_index;
            (state.is_visible && changed).then_some(snapshot.active_index)
        };

        if let Some(active_index) = emit_if_changed {
            self.emit_index(active_index);
        }
        self.notify.notify_one();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn attach_player_listeners(self: &Arc<Self>) -> Vec<CancelHandle> {
        let Some(state_manager) = self.state_manager.as_ref() else {
            return Vec::new();
        };

        let player_handler = state_manager.get_player_handler();
        let coordinator_events = Arc::clone(self);
        let event_handle = player_handler
            .player_data
            .on_player_event
            .listen(move |message| {
                if let Some(event) = message.event.as_ref() {
                    coordinator_events.on_player_event(event);
                }
            });

        let coordinator_seek = Arc::clone(self);
        let seek_handle = player_handler
            .player_data
            .on_seeked
            .listen(move |position| {
                coordinator_seek.on_seeked(position);
            });

        vec![event_handle, seek_handle]
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn spawn_sync_loop(self: &Arc<Self>) -> Option<JoinHandle<()>> {
        match Handle::try_current() {
            Ok(handle) => {
                let coordinator = Arc::clone(self);
                Some(
                    handle.spawn(
                        async move {
                            coordinator.run_sync_loop().await;
                        }
                        .in_current_span(),
                    ),
                )
            }
            Err(err) => {
                tracing::debug!("No active Tokio runtime when starting lyrics sync loop: {err:?}");
                None
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn run_sync_loop(self: Arc<Self>) {
        loop {
            match self.compute_next_directive() {
                LoopDirective::Exit => break,
                LoopDirective::Park => {
                    self.notify.notified().await;
                }
                LoopDirective::SleepUntil(deadline) => {
                    tokio::select! {
                        biased;
                        _ = self.notify.notified() => {}
                        _ = sleep_until(deadline) => {
                            self.handle_deadline_reached();
                        }
                    }
                }
            }
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn compute_next_directive(&self) -> LoopDirective {
        let state = self.state.lock().unwrap();
        if !state.is_visible {
            return LoopDirective::Exit;
        }
        if !state.is_playing || state.is_loading || !state.timeline.is_synced_and_non_empty() {
            return LoopDirective::Park;
        }

        let now = Instant::now();
        let expected_pos_ms = state.expected_pos_ms(now);
        let snapshot = state.timeline.evaluate(expected_pos_ms, state.offset_ms);
        if snapshot.active_index != state.last_emitted_index {
            return LoopDirective::SleepUntil(now);
        }

        let Some(remaining_ms) = snapshot.next_transition_delay_ms else {
            return LoopDirective::Park;
        };
        let delay_ms =
            compute_wakeup_delay_ms(remaining_ms, state.consecutive_stalls).min(MAX_TIMER_DELAY_MS);
        LoopDirective::SleepUntil(now + Duration::from_millis(delay_ms))
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn handle_deadline_reached(self: &Arc<Self>) {
        let should_query = {
            let state = self.state.lock().unwrap();
            state.should_schedule()
        };
        if !should_query {
            return;
        }
        if !self.position_source.is_playing() {
            let mut state = self.state.lock().unwrap();
            state.is_playing = false;
            state.anchor_instant = None;
            state.consecutive_stalls = 0;
            return;
        }

        let Some(position_ms) = self.read_position_ms() else {
            let mut state = self.state.lock().unwrap();
            if state.should_schedule() {
                state.consecutive_stalls = state.consecutive_stalls.saturating_add(1);
            }
            return;
        };

        let emit_if_changed = {
            let mut state = self.state.lock().unwrap();
            if !state.should_schedule() {
                return;
            }
            state.set_anchor(position_ms, Instant::now());
            let snapshot = state.timeline.evaluate(position_ms, state.offset_ms);
            if snapshot.active_index != state.last_emitted_index {
                state.consecutive_stalls = 0;
                state.last_emitted_index = snapshot.active_index;
                Some(snapshot.active_index)
            } else {
                state.consecutive_stalls = state.consecutive_stalls.saturating_add(1);
                None
            }
        };

        if let Some(active_index) = emit_if_changed {
            self.emit_index(active_index);
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn read_position_ms(&self) -> Option<i64> {
        match self.position_source.current_position_ms() {
            Ok(position_ms) => Some(position_ms),
            Err(err) => {
                tracing::error!("Failed to read playback position for lyrics sync: {err}");
                None
            }
        }
    }

    #[cfg(test)]
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn is_visible(&self) -> bool { self.state.lock().unwrap().is_visible }

    #[tracing::instrument(level = "debug", skip_all)]
    fn emit_index(self: &Arc<Self>, active_index: i32) {
        if !(self.on_active_index)(active_index) {
            self.set_visible(false);
        }
    }
}

impl Drop for LyricsSyncCoordinator {
    #[tracing::instrument(level = "debug", skip_all)]
    fn drop(&mut self) {
        let (subscriptions, loop_task) = {
            let mut state = self.state.lock().unwrap();
            state.is_visible = false;
            state.visibility_epoch = state.visibility_epoch.saturating_add(1);
            (
                std::mem::take(&mut state.player_subscriptions),
                state.loop_task.take(),
            )
        };
        for handle in subscriptions {
            handle.cancel();
        }
        if let Some(handle) = loop_task {
            handle.abort();
        }
        self.notify.notify_one();
    }
}
