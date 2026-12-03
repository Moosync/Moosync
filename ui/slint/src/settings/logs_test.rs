use std::time::{Duration, UNIX_EPOCH};

use logging::{LogEntry, LogLevel};
use preferences::keys::{
    LOG_COMPONENT_PLAYER, LOG_LEVEL, LOG_RECORDING_ENABLED, PreferenceItemExt,
};
use rstest::rstest;
use slint::{ComponentHandle, Model};
use tracing_test::traced_test;

use crate::{
    AppPreferences, LogFilterLevel, LogViewerState, MainWindow,
    pages::PageHandler,
    settings::{
        handle_preference_change,
        logs::{FormattedLogEntry, LogFilterCriteria, LogsPageHandler},
    },
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
};

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_logs_page_handler_populates_preferences(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = LogsPageHandler::new(&main_window, &sm);
    handler.initialize();
    tokio::time::sleep(Duration::from_millis(50)).await;

    let items = main_window.global::<AppPreferences>().get_logs_items();
    assert_eq!(items.row_count(), 18);
    assert_eq!(items.row_data(0).unwrap().id.as_str(), LOG_LEVEL.id);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_logs_preferences_persist_and_apply_per_component_levels(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let weak = main_window.as_weak();

    handle_preference_change(
        LOG_LEVEL.id.to_string(),
        "warn".to_string(),
        false,
        0.0,
        vec![],
        sm.clone(),
        weak.clone(),
    )
    .await;

    handle_preference_change(
        LOG_COMPONENT_PLAYER.id.to_string(),
        "debug".to_string(),
        false,
        0.0,
        vec![],
        sm.clone(),
        weak.clone(),
    )
    .await;

    handle_preference_change(
        LOG_RECORDING_ENABLED.id.to_string(),
        String::new(),
        true,
        0.0,
        vec![],
        sm.clone(),
        weak,
    )
    .await;

    let config = sm.get_preference_config();
    assert_eq!(
        config.load(&LOG_LEVEL).value::<String>().as_deref(),
        Some("warn")
    );
    assert_eq!(
        config
            .load(&LOG_COMPONENT_PLAYER)
            .value::<String>()
            .as_deref(),
        Some("debug")
    );
    assert_eq!(
        config.load(&LOG_RECORDING_ENABLED).value::<bool>(),
        Some(true)
    );
}

#[rstest]
#[tracing::instrument(level = "debug", skip_all)]
fn test_matches_log_filter_across_all_dimensions() {
    let entry = LogEntry {
        id: 1,
        timestamp: UNIX_EPOCH + Duration::from_secs(36_615), // 10:10:15.000
        level: LogLevel::Warn,
        origin: "Extension (spotify)".to_string(),
        crate_name: "extensions",
        target: "extensions::ext_runner",
        source: "core/extensions/src/ext_runner.rs:42".to_string(),
        span: "slint_cb_play_song",
        message: "Track playback delayed".to_string(),
    };
    let formatted = FormattedLogEntry::new(&entry);
    assert_eq!(formatted.timestamp, "10:10:15.000");

    let mut criteria = LogFilterCriteria {
        level: LogFilterLevel::All,
        crate_name: "All".to_string(),
        source: String::new(),
        text: String::new(),
        time_from: String::new(),
        time_to: String::new(),
    };
    assert_eq!(formatted, criteria);

    criteria.level = LogFilterLevel::Error;
    assert_ne!(formatted, criteria);
    criteria.level = LogFilterLevel::Warn;
    assert_eq!(formatted, criteria);

    criteria.crate_name = "player".to_string();
    assert_ne!(formatted, criteria);
    criteria.crate_name = "extensions".to_string();
    assert_eq!(formatted, criteria);

    criteria.source = "slint_cb_play_song".to_string();
    assert_eq!(formatted, criteria);
    criteria.source = "spotify".to_string();
    assert_eq!(formatted, criteria);
    criteria.source = "ext_runner.rs:42".to_string();
    assert_eq!(formatted, criteria);
    criteria.source = "nonexistent".to_string();
    assert_ne!(formatted, criteria);
    criteria.source.clear();

    criteria.text = "DELAYED".to_string();
    assert_eq!(formatted, criteria);
    criteria.text = "missing".to_string();
    assert_ne!(formatted, criteria);
    criteria.text.clear();

    criteria.time_from = "10:10:10".to_string();
    criteria.time_to = "10:10:20".to_string();
    assert_eq!(formatted, criteria);
    criteria.time_from = "10:10:16".to_string();
    assert_ne!(formatted, criteria);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_logs_page_handler_callbacks_and_visibility_lifecycle(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = LogsPageHandler::new(&main_window, &sm);
    handler.initialize();
    handler.on_show();

    let viewer_state = main_window.global::<LogViewerState>();
    assert!(!viewer_state.get_paused());
    viewer_state.invoke_toggle_pause();
    assert!(viewer_state.get_paused());
    viewer_state.invoke_toggle_pause();
    assert!(!viewer_state.get_paused());

    viewer_state.invoke_clear_logs();
    assert_eq!(viewer_state.get_total_count(), 0);
    assert_eq!(viewer_state.get_filtered_count(), 0);

    handler.on_hide();
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_slint_cb_macro_records_callback_span(main_window: MainWindow) {
    crate::slint_cb!(
        main_window.global::<LogViewerState>(),
        on_refresh_logs,
        move || {
            tracing::info!("inside callback");
        }
    );
    main_window.global::<LogViewerState>().invoke_refresh_logs();
    assert!(logs_contain("slint_on_refresh_logs"));
    assert!(logs_contain("inside callback"));
}
