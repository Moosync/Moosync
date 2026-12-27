use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use preferences::keys::{AUTO_CHECK_UPDATES, PreferenceItemExt, UPDATE_INCLUDE_PRERELEASES};
use rstest::rstest;
use slint::ComponentHandle;
use tracing_test::traced_test;
use updater::models::{InstallKind, UpdateInfo, UpdaterSnapshot, UpdaterStatus};

use crate::{
    MainWindow, UpdaterState, UpdaterUiStatus,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
    updater::{apply_snapshot_to_ui, format_download_progress, setup_updater},
};

#[tracing::instrument(level = "debug", skip_all)]
fn sample_update_info(version: &str) -> UpdateInfo {
    UpdateInfo {
        version: version.to_string(),
        current_version: "12.0.0".to_string(),
        notes: "Release notes".to_string(),
        pub_date: "2026-12-28T00:00:00Z".to_string(),
        release_url: "https://github.com/Moosync/Moosync/releases/tag/Moosync-v12.1.0".to_string(),
        is_prerelease: false,
        download_url: "https://github.com/Moosync/Moosync/releases/download/v1/a.bin".to_string(),
        sha256: "0".repeat(64),
        size: Some(1024),
    }
}

#[rstest]
#[case(512, Some(1024), 0.5)]
#[case(0, None, 0.0)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_format_download_progress(
    #[case] downloaded: u64,
    #[case] total: Option<u64>,
    #[case] expected_ratio: f32,
) {
    let (ratio, text) = format_download_progress(downloaded, total);

    assert!((ratio - expected_ratio).abs() < 0.001);
    assert!(!text.is_empty());
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_apply_snapshot_available_prompts_once_per_version(main_window: MainWindow) {
    let prompted = Arc::new(Mutex::new(None));
    let snapshot = UpdaterSnapshot {
        current_version: "12.0.0".to_string(),
        install_kind: InstallKind::LinuxAppImage {
            appimage_path: PathBuf::from("/tmp/Moosync.AppImage"),
        },
        status: UpdaterStatus::Available(sample_update_info("12.1.0")),
    };

    apply_snapshot_to_ui(&main_window, &snapshot, &prompted);
    let first_modal = main_window.global::<UpdaterState>().get_show_modal();
    main_window.global::<UpdaterState>().set_show_modal(false);
    apply_snapshot_to_ui(&main_window, &snapshot, &prompted);

    assert!(first_modal);
    assert!(main_window.global::<UpdaterState>().get_has_update_badge());
    assert!(!main_window.global::<UpdaterState>().get_show_modal());
    assert_eq!(
        main_window.global::<UpdaterState>().get_status(),
        UpdaterUiStatus::Available
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_setup_updater_persists_toggle_preferences(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    setup_updater(&main_window, &sm);
    let state = main_window.global::<UpdaterState>();

    state.invoke_toggle_auto_check(false);
    state.invoke_toggle_include_prereleases(true);

    let prefs = sm.get_preference_config();
    assert!(!prefs.load(&AUTO_CHECK_UPDATES).value::<bool>().unwrap());
    assert!(
        prefs
            .load(&UPDATE_INCLUDE_PRERELEASES)
            .value::<bool>()
            .unwrap()
    );
}
