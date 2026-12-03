use std::{
    collections::BTreeSet,
    sync::LazyLock,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use logging::{LogController, LogEntry, LogLevel};
use preferences::keys::{
    LOG_COMPONENT_CACHE, LOG_COMPONENT_DATABASE, LOG_COMPONENT_EXTENSIONS,
    LOG_COMPONENT_FILE_SCANNER, LOG_COMPONENT_LOGGING, LOG_COMPONENT_MPRIS, LOG_COMPONENT_OAUTH,
    LOG_COMPONENT_PLAYER, LOG_COMPONENT_PREFERENCES, LOG_COMPONENT_SLINT_APP,
    LOG_COMPONENT_SPOTIFY_PLAYER, LOG_COMPONENT_STATE_MANAGER, LOG_COMPONENT_THEMES,
    LOG_COMPONENT_TYPES, LOG_CUSTOM_FILTER, LOG_LEVEL, LOG_RECORDING_ENABLED, PreferenceItemExt,
    TRACY_PROFILING,
};
use preferences_proto::moosync::types::PreferenceItem as ProtoPreferenceItem;
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use state_manager::StateManager;
use tracing::Instrument;

use super::utils::{clone_lazy_preferences, to_preference_model, update_preferences_in_ui};
use crate::{
    AppPreferences, LogEntryLevel, LogEntryModel, LogFilterLevel, LogViewerState, MainWindow,
    pages::PageHandler,
};

const LOG_REFRESH_INTERVAL: Duration = Duration::from_secs(10);

pub static PREFERENCES: &[&LazyLock<ProtoPreferenceItem>] = &[
    &LOG_LEVEL,
    &LOG_CUSTOM_FILTER,
    &LOG_RECORDING_ENABLED,
    &TRACY_PROFILING,
    &LOG_COMPONENT_SLINT_APP,
    &LOG_COMPONENT_STATE_MANAGER,
    &LOG_COMPONENT_PLAYER,
    &LOG_COMPONENT_DATABASE,
    &LOG_COMPONENT_EXTENSIONS,
    &LOG_COMPONENT_FILE_SCANNER,
    &LOG_COMPONENT_CACHE,
    &LOG_COMPONENT_MPRIS,
    &LOG_COMPONENT_THEMES,
    &LOG_COMPONENT_PREFERENCES,
    &LOG_COMPONENT_SPOTIFY_PLAYER,
    &LOG_COMPONENT_OAUTH,
    &LOG_COMPONENT_TYPES,
    &LOG_COMPONENT_LOGGING,
];

const COMPONENT_PREFS: &[(&str, &LazyLock<ProtoPreferenceItem>)] = &[
    ("slint_app", &LOG_COMPONENT_SLINT_APP),
    ("state_manager", &LOG_COMPONENT_STATE_MANAGER),
    ("player", &LOG_COMPONENT_PLAYER),
    ("database", &LOG_COMPONENT_DATABASE),
    ("extensions", &LOG_COMPONENT_EXTENSIONS),
    ("file_scanner", &LOG_COMPONENT_FILE_SCANNER),
    ("cache", &LOG_COMPONENT_CACHE),
    ("mpris", &LOG_COMPONENT_MPRIS),
    ("themes", &LOG_COMPONENT_THEMES),
    ("preferences", &LOG_COMPONENT_PREFERENCES),
    ("spotify_player", &LOG_COMPONENT_SPOTIFY_PLAYER),
    ("oauth", &LOG_COMPONENT_OAUTH),
    ("types", &LOG_COMPONENT_TYPES),
    ("logging", &LOG_COMPONENT_LOGGING),
];

#[tracing::instrument(level = "debug", skip_all)]
pub fn apply_saved_logging(state_manager: &StateManager) {
    let config = state_manager.get_preference_config();
    let global_level = config
        .load(&LOG_LEVEL)
        .value::<String>()
        .unwrap_or_else(|| "info".to_string());
    let custom_filter = config
        .load(&LOG_CUSTOM_FILTER)
        .value::<String>()
        .unwrap_or_default();

    let component_levels: Vec<(&str, String)> = COMPONENT_PREFS
        .iter()
        .map(|(crate_name, pref)| {
            let level = config
                .load(pref)
                .value::<String>()
                .unwrap_or_else(|| "inherit".to_string());
            (*crate_name, level)
        })
        .collect();
    let component_refs: Vec<(&str, &str)> = component_levels
        .iter()
        .map(|(name, level)| (*name, level.as_str()))
        .collect();

    let filter =
        LogController::build_env_filter_string(&global_level, &component_refs, &custom_filter);
    if let Err(err) = state_manager.get_log_controller().set_log_level(&filter) {
        tracing::error!("Failed to apply saved log level '{}': {}", filter, err);
    }

    let tracy_enabled = config
        .load(&TRACY_PROFILING)
        .value::<bool>()
        .unwrap_or(false);
    if let Err(err) = state_manager
        .get_log_controller()
        .set_tracy_profiling(tracy_enabled)
    {
        tracing::error!("Failed to apply saved Tracy profiling state: {}", err);
    }

    let recording_enabled = config
        .load(&LOG_RECORDING_ENABLED)
        .value::<bool>()
        .unwrap_or(false);
    let controller = state_manager.get_log_controller();
    let recording_res = if recording_enabled {
        controller.enable_ui_log_capture()
    } else {
        controller.disable_ui_log_capture()
    };
    if let Err(err) = recording_res {
        tracing::error!("Failed to apply saved log recording state: {}", err);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LogFilterCriteria {
    pub level: LogFilterLevel,
    pub crate_name: String,
    pub source: String,
    pub text: String,
    pub time_from: String,
    pub time_to: String,
}

impl LogFilterCriteria {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn from_ui(state: &LogViewerState<'_>) -> Self {
        Self {
            level: state.get_filter_level(),
            crate_name: state.get_filter_crate().to_string(),
            source: state.get_filter_source().to_string(),
            text: state.get_filter_text().to_string(),
            time_from: state.get_filter_time_from().to_string(),
            time_to: state.get_filter_time_to().to_string(),
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub fn format_timestamp_hms_ms(timestamp: SystemTime) -> String {
    let duration = timestamp.duration_since(UNIX_EPOCH).unwrap_or_default();
    let total_secs = duration.as_secs();
    let millis = duration.subsec_millis();
    let secs_of_day = total_secs % 86_400;
    let hours = secs_of_day / 3_600;
    let minutes = (secs_of_day % 3_600) / 60;
    let seconds = secs_of_day % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}.{millis:03}")
}

#[tracing::instrument(level = "trace", skip_all)]
fn to_slint_entry_level(level: LogLevel) -> LogEntryLevel {
    match level {
        LogLevel::Error => LogEntryLevel::Error,
        LogLevel::Warn => LogEntryLevel::Warn,
        LogLevel::Info => LogEntryLevel::Info,
        LogLevel::Debug => LogEntryLevel::Debug,
        LogLevel::Trace => LogEntryLevel::Trace,
    }
}

impl PartialEq<LogLevel> for LogFilterLevel {
    #[tracing::instrument(level = "trace", skip_all)]
    fn eq(&self, other: &LogLevel) -> bool {
        match self {
            Self::All => true,
            Self::Error => *other == LogLevel::Error,
            Self::Warn => *other == LogLevel::Warn,
            Self::Info => *other == LogLevel::Info,
            Self::Debug => *other == LogLevel::Debug,
            Self::Trace => *other == LogLevel::Trace,
        }
    }
}

impl PartialEq<LogFilterLevel> for LogLevel {
    #[tracing::instrument(level = "trace", skip_all)]
    fn eq(&self, other: &LogFilterLevel) -> bool { other == self }
}

trait CaseInsensitiveContains {
    fn contains_ci(&self, needle: &str) -> bool;
}

impl CaseInsensitiveContains for str {
    #[tracing::instrument(level = "trace", skip_all)]
    fn contains_ci(&self, needle: &str) -> bool {
        self.to_lowercase().contains(&needle.to_lowercase())
    }
}

#[derive(Debug)]
pub struct FormattedLogEntry<'a> {
    pub entry: &'a LogEntry,
    pub timestamp: String,
}

impl<'a> FormattedLogEntry<'a> {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn new(entry: &'a LogEntry) -> Self {
        Self {
            entry,
            timestamp: format_timestamp_hms_ms(entry.timestamp),
        }
    }
}

impl PartialEq<LogFilterCriteria> for FormattedLogEntry<'_> {
    #[tracing::instrument(level = "trace", skip_all)]
    fn eq(&self, criteria: &LogFilterCriteria) -> bool {
        if self.entry.level != criteria.level {
            return false;
        }

        let crate_filter = criteria.crate_name.trim();
        if !crate_filter.is_empty()
            && crate_filter != "All"
            && self.entry.crate_name != crate_filter
        {
            return false;
        }

        let source_filter = criteria.source.trim();
        if !source_filter.is_empty() {
            let matches_source = self.entry.origin.contains_ci(source_filter)
                || self.entry.crate_name.contains_ci(source_filter)
                || self.entry.target.contains_ci(source_filter)
                || self.entry.source.contains_ci(source_filter)
                || self.entry.span.contains_ci(source_filter);
            if !matches_source {
                return false;
            }
        }

        let text_filter = criteria.text.trim();
        if !text_filter.is_empty() && !self.entry.message.contains_ci(text_filter) {
            return false;
        }

        let hms = self.timestamp.get(..8).unwrap_or(&self.timestamp);
        let from = criteria.time_from.trim();
        if !from.is_empty() && hms < from {
            return false;
        }

        let to = criteria.time_to.trim();
        if !to.is_empty() {
            let cmp_len = to.len().min(hms.len());
            if &hms[..cmp_len] > to {
                return false;
            }
        }

        true
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn collect_available_crates(entries: &[LogEntry]) -> ModelRc<SharedString> {
    let crates: BTreeSet<&str> = entries.iter().map(|entry| entry.crate_name).collect();
    let mut options: Vec<SharedString> = Vec::with_capacity(crates.len() + 1);
    options.push("All".into());
    options.extend(crates.into_iter().map(SharedString::from));
    ModelRc::new(VecModel::from(options))
}

impl From<FormattedLogEntry<'_>> for LogEntryModel {
    fn from(formatted: FormattedLogEntry<'_>) -> Self {
        let entry = formatted.entry;
        Self {
            id: entry.id as i32,
            timestamp: formatted.timestamp.into(),
            level: to_slint_entry_level(entry.level),
            level_text: entry.level.as_str().into(),
            origin: entry.origin.clone().into(),
            crate_name: entry.crate_name.into(),
            target: entry.target.into(),
            source: entry.source.clone().into(),
            span: entry.span.into(),
            message: entry.message.clone().into(),
        }
    }
}

trait LogFilterExt {
    fn filter_by(&self, criteria: &LogFilterCriteria) -> Vec<LogEntryModel>;
}

impl LogFilterExt for [LogEntry] {
    #[tracing::instrument(level = "trace", skip_all)]
    fn filter_by(&self, criteria: &LogFilterCriteria) -> Vec<LogEntryModel> {
        self.iter()
            .map(FormattedLogEntry::new)
            .filter(|formatted| formatted == criteria)
            .map(Into::into)
            .collect()
    }
}

pub struct LogsPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    refresh_timer: Timer,
}

impl LogsPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
            refresh_timer: Timer::default(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_preferences() -> Vec<ProtoPreferenceItem> { clone_lazy_preferences(PREFERENCES) }

    #[tracing::instrument(level = "debug", skip_all)]
    fn setup_callbacks(&self) {
        let viewer_state = self.main_window.global::<LogViewerState>();

        let mw_refresh = self.main_window.as_weak();
        let sm_refresh = self.state_manager.clone();
        crate::slint_cb!(viewer_state, on_refresh_logs, move || {
            if let Some(mw) = mw_refresh.upgrade() {
                Self::refresh_logs_in_ui(&mw, &sm_refresh);
            }
        });

        let mw_filters = self.main_window.as_weak();
        let sm_filters = self.state_manager.clone();
        crate::slint_cb!(viewer_state, on_filters_changed, move || {
            if let Some(mw) = mw_filters.upgrade() {
                Self::refresh_logs_in_ui(&mw, &sm_filters);
            }
        });

        let mw_clear = self.main_window.as_weak();
        let sm_clear = self.state_manager.clone();
        crate::slint_cb!(viewer_state, on_clear_logs, move || {
            sm_clear.get_log_controller().clear_ui_logs();
            if let Some(mw) = mw_clear.upgrade() {
                let state = mw.global::<LogViewerState>();
                state.set_entries(ModelRc::default());
                state.set_total_count(0);
                state.set_filtered_count(0);
            }
        });

        let mw_pause = self.main_window.as_weak();
        let sm_pause = self.state_manager.clone();
        crate::slint_cb!(viewer_state, on_toggle_pause, move || {
            let Some(mw) = mw_pause.upgrade() else {
                return;
            };
            let state = mw.global::<LogViewerState>();
            let next_paused = !state.get_paused();
            state.set_paused(next_paused);
            if !next_paused {
                Self::refresh_logs_in_ui(&mw, &sm_pause);
            }
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn refresh_logs_in_ui(main_window: &MainWindow, state_manager: &StateManager) {
        let entries = state_manager.get_log_controller().snapshot_ui_logs();
        let viewer_state = main_window.global::<LogViewerState>();
        let criteria = LogFilterCriteria::from_ui(&viewer_state);
        let models = entries.filter_by(&criteria);

        viewer_state.set_total_count(entries.len() as i32);
        viewer_state.set_filtered_count(models.len() as i32);
        viewer_state.set_available_crates(collect_available_crates(&entries));
        viewer_state.set_entries(ModelRc::new(VecModel::from(models)));
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn refresh_preferences(
        main_window_weak: slint::Weak<MainWindow>,
        state_manager: StateManager,
    ) {
        let controller = state_manager.get_log_controller();
        let log_dir = controller.get_log_dir();
        let tracy_status = controller.get_tracy_status();

        update_preferences_in_ui(
            main_window_weak,
            state_manager,
            PREFERENCES,
            "logs",
            move |main_window, mut items| {
                for item in &mut items {
                    if item.id == LOG_LEVEL.id {
                        item.subtitle = format!("{} (Log dir: {})", item.subtitle, log_dir);
                    } else if item.id == TRACY_PROFILING.id {
                        item.subtitle = tracy_status.clone();
                    }
                }
                main_window
                    .global::<AppPreferences>()
                    .set_logs_items(to_preference_model(items));
            },
        )
        .await;
    }
}

impl PageHandler for LogsPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        self.setup_callbacks();
        let main_window_weak = self.main_window.as_weak();
        let state_manager = self.state_manager.clone();
        tokio::spawn(
            async move {
                Self::refresh_preferences(main_window_weak, state_manager).await;
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        let main_window_weak = self.main_window.as_weak();
        let state_manager = self.state_manager.clone();

        Self::refresh_logs_in_ui(&self.main_window, &state_manager);

        let mw_timer = self.main_window.as_weak();
        let sm_timer = state_manager.clone();
        self.refresh_timer
            .start(TimerMode::Repeated, LOG_REFRESH_INTERVAL, move || {
                let Some(mw) = mw_timer.upgrade() else {
                    return;
                };
                if !mw.global::<LogViewerState>().get_paused() {
                    Self::refresh_logs_in_ui(&mw, &sm_timer);
                }
            });

        tokio::spawn(
            async move {
                Self::refresh_preferences(main_window_weak, state_manager).await;
            }
            .in_current_span(),
        );
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_hide(&self) { self.refresh_timer.stop(); }
}
