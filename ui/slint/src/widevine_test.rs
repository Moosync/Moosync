use std::{fs, path::PathBuf};

use player::{CdmSource, CdmStatus};
use preferences::keys::{PreferenceItemExt, WIDEVINE_CDM_PATH};
use preferences_proto::moosync::types::{PreferenceValue, preference_value};
use rstest::rstest;
use slint::ComponentHandle;
use tracing_test::traced_test;

use crate::{
    MainWindow, WidevineState, WidevineUiStatus,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
    widevine::{apply_status_to_ui, setup_widevine, source_label},
};

#[rstest]
#[case(CdmSource::Custom, "Custom library")]
#[case(CdmSource::SystemBrowser, "System browser")]
#[case(CdmSource::Downloaded, "Downloaded")]
#[case(CdmSource::BuiltIn, "Built-in (Android)")]
#[case(CdmSource::Missing, "Missing")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_widevine_source_label(#[case] source: CdmSource, #[case] expected: &str) {
    let label = source_label(source);

    assert_eq!(label, expected);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_apply_status_to_ui_sets_ready_and_missing(main_window: MainWindow) {
    let ready = CdmStatus {
        source: CdmSource::Custom,
        path: Some(PathBuf::from("/opt/libwidevinecdm.so")),
        version: Some("4.10.2891.0".to_string()),
    };
    let missing = CdmStatus {
        source: CdmSource::Missing,
        path: None,
        version: None,
    };

    apply_status_to_ui(&main_window, &ready);
    let state = main_window.global::<WidevineState>();
    let ready_status = state.get_status();
    let ready_custom = state.get_has_custom_path();
    let ready_version = state.get_cdm_version().to_string();
    apply_status_to_ui(&main_window, &missing);
    let missing_status = state.get_status();
    let missing_custom = state.get_has_custom_path();

    assert_eq!(ready_status, WidevineUiStatus::Ready);
    assert!(ready_custom);
    assert_eq!(ready_version, "4.10.2891.0");
    assert_eq!(missing_status, WidevineUiStatus::Missing);
    assert!(!missing_custom);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_setup_widevine_dismiss_and_clear_custom_path(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, _temp_dir } = state_manager_fixture;
    let fake_cdm = _temp_dir.path().join("libwidevinecdm.so");
    fs::write(&fake_cdm, b"cdm").unwrap();
    let mut item = WIDEVINE_CDM_PATH.clone();
    item.value = Some(PreferenceValue {
        value: Some(preference_value::Value::StringValue(
            fake_cdm.to_string_lossy().into_owned(),
        )),
    });
    sm.get_preference_config().save(item).unwrap();

    setup_widevine(&main_window, &sm);
    let state = main_window.global::<WidevineState>();
    let loaded_custom = sm
        .get_player_handler()
        .widevine()
        .custom_path()
        .is_some();
    state.set_show_consent_modal(true);
    state.invoke_dismiss_consent();
    let modal_after_dismiss = state.get_show_consent_modal();
    state.invoke_clear_custom_path();

    assert!(loaded_custom);
    assert!(!modal_after_dismiss);
    assert!(
        sm.get_player_handler()
            .widevine()
            .custom_path()
            .is_none()
    );
    assert_eq!(
        sm.get_preference_config()
            .load(&WIDEVINE_CDM_PATH)
            .value::<String>()
            .unwrap_or_default(),
        ""
    );
}
