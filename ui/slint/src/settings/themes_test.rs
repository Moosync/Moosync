use std::time::Duration;

use preferences::keys::{ACTIVE_THEME_ID, CUSTOM_TITLEBAR, PreferenceItemExt, THEME_REGISTRIES};
use preferences_proto::moosync::types::{PreferenceValue, preference_value};
use rstest::rstest;
use slint::{ComponentHandle, Model};
use themes_proto::moosync::types::{ThemeDetails, ThemeItem, ThemeManifest};
use tracing_test::traced_test;
use types::prelude::ThemeItemExt;

use crate::{
    MainWindow, ThemesPageProps, WindowInfo,
    pages::PageHandler,
    settings::{
        handle_preference_change,
        themes::{
            MOBILE_BOTTOM_BAR_PADDING_BOTTOM, MOBILE_TOP_BAR_PADDING_TOP, SystemInsetsState,
            ThemesPageHandler, apply_saved_custom_titlebar, set_custom_titlebar_ui,
        },
    },
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
};

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_themes_page_handler_initialize(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = ThemesPageHandler::new(&main_window, &state_manager);

    handler.initialize();

    assert_eq!(
        main_window
            .global::<ThemesPageProps>()
            .get_available_themes()
            .row_count(),
        0
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_themes_page_handler_map_and_apply_theme(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let _handler = ThemesPageHandler::new(&main_window, &state_manager);

    let theme = ThemeDetails {
        id: "custom_test".to_string(),
        name: "Custom Test Theme".to_string(),
        author: Some("Tester".to_string()),
        description: Some("A test theme".to_string()),
        ..Default::default()
    };

    let config = ThemesPageHandler::map_theme_to_config(&theme);
    assert_eq!(config.id.as_str(), "custom_test");
    assert_eq!(config.name.as_str(), "Custom Test Theme");
    assert_eq!(config.author.as_str(), "Tester");

    ThemesPageHandler::apply_theme(&main_window, &theme);
    assert!(main_window.global::<crate::Theme>().get_borderRadiusLg() >= 0.0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_themes_page_handler_all_themes_list(state_manager_fixture: TestSlintSmContext) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let theme_holder = sm.get_theme_holder();
    let themes = ThemesPageHandler::get_all_themes_list(&theme_holder.inner);
    assert!(!themes.is_empty());
    assert_eq!(themes[0].id, "default");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_themes_page_handler_callbacks(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = ThemesPageHandler::new(&main_window, &state_manager);
    handler.initialize();

    main_window
        .global::<crate::AppCallbacks>()
        .invoke_select_preset_theme("default".into());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    main_window
        .global::<crate::AppCallbacks>()
        .invoke_theme_constant_changed("primary".into(), "#ff0000".into());
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    main_window
        .global::<crate::AppCallbacks>()
        .invoke_save_custom_theme("Saved Theme".into(), "Author".into(), "Description".into());
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_themes_page_handler_registry_and_remote(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let main_window = main_window;
    let state_manager = sm;
    let handler = ThemesPageHandler::new(&main_window, &state_manager);

    let prefs = ThemesPageHandler::get_preferences();
    let expected_count = if cfg!(target_os = "android") { 1 } else { 2 };
    assert_eq!(prefs.len(), expected_count);
    assert!(prefs.iter().any(|p| p.id == THEME_REGISTRIES.id));
    if !cfg!(target_os = "android") {
        assert!(prefs.iter().any(|p| p.id == CUSTOM_TITLEBAR.id));
    }

    handler.initialize();
    ThemesPageHandler::refresh_preferences(main_window.as_weak(), &state_manager);
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    assert_eq!(
        main_window
            .global::<ThemesPageProps>()
            .get_static_preferences()
            .row_count(),
        expected_count
    );

    let manifest = ThemeManifest {
        id: "remote_ocean".to_string(),
        name: "Ocean Deep".to_string(),
        author: Some("DeepSea".to_string()),
        description: Some("Deep blue ocean".to_string()),
        url: Some("http://localhost:8081/ocean.mstx".to_string()),
        registry: Some("Official".to_string()),
        theme: Some(ThemeItem {
            primary: "#001122".to_string(),
            accent: "#0088cc".to_string(),
            ..Default::default()
        }),
    };

    let config = ThemesPageHandler::map_manifest_to_config(&manifest);
    assert_eq!(config.id.as_str(), "remote_ocean");
    assert_eq!(config.name.as_str(), "Ocean Deep");
    assert_eq!(config.registry.as_str(), "Official");

    let theme_holder = state_manager.get_theme_holder();
    theme_holder.set_remote_manifests(vec![manifest]);

    let all_configs = ThemesPageHandler::get_all_theme_configs(&theme_holder.inner);
    assert!(
        all_configs
            .iter()
            .any(|c| c.id == "remote_ocean" && c.registry == "Official")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_theme_constant_changed_creates_current_when_missing(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = ThemesPageHandler::new(&main_window, &sm);
    handler.initialize();

    let mut pref_item = (*ACTIVE_THEME_ID).clone();
    pref_item.value = Some(PreferenceValue {
        value: Some(preference_value::Value::StringValue("current".to_string())),
    });
    sm.get_preference_config().inner.save(pref_item).unwrap();

    main_window
        .global::<crate::AppCallbacks>()
        .invoke_theme_constant_changed("accent".into(), "rgba(96,165,250,1)".into());
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    let saved = sm
        .get_theme_holder()
        .inner
        .load_theme("current".to_string())
        .expect("'current' theme should be created when missing");
    assert_eq!(
        saved.theme.unwrap().get_constant("accent").as_deref(),
        Some("rgba(96,165,250,1)")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_theme_constant_changed_only_saves_modified_constant(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = ThemesPageHandler::new(&main_window, &sm);
    handler.initialize();
    let mut pref_item = (*ACTIVE_THEME_ID).clone();
    pref_item.value = Some(PreferenceValue {
        value: Some(preference_value::Value::StringValue("default".to_string())),
    });
    sm.get_preference_config().inner.save(pref_item).unwrap();

    main_window
        .global::<crate::AppCallbacks>()
        .invoke_theme_constant_changed("accent".into(), "rgba(96,165,250,1)".into());
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    let saved = sm
        .get_theme_holder()
        .inner
        .load_theme("current".to_string())
        .expect("'current' theme should be saved");
    let theme_item = saved.theme.unwrap();
    assert_eq!(
        theme_item.get_constant("accent").as_deref(),
        Some("rgba(96,165,250,1)")
    );
    assert!(theme_item.get_constant("borderRadiusLg").is_none());
    assert!(theme_item.get_constant("mobileTopBarPaddingTop").is_none());
    assert!(
        theme_item
            .get_constant("mobileBottomBarPaddingBottom")
            .is_none()
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_theme_constant_changed_preserves_manual_inset_overrides(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let mut preset_item = ThemeItem {
        primary: "#112233".to_string(),
        ..Default::default()
    };
    preset_item.set_constant("mobileBottomBarPaddingBottom", "20px".to_string());
    let preset = ThemeDetails {
        id: "custom_insets".to_string(),
        name: "Custom Insets".to_string(),
        theme: Some(preset_item),
        ..Default::default()
    };
    sm.get_theme_holder().inner.save_theme(preset).unwrap();
    let mut pref_item = (*ACTIVE_THEME_ID).clone();
    pref_item.value = Some(PreferenceValue {
        value: Some(preference_value::Value::StringValue(
            "custom_insets".to_string(),
        )),
    });
    sm.get_preference_config().inner.save(pref_item).unwrap();
    let handler = ThemesPageHandler::new(&main_window, &sm);
    handler.initialize();

    main_window
        .global::<crate::AppCallbacks>()
        .invoke_theme_constant_changed("accent".into(), "rgba(96,165,250,1)".into());
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;

    let saved = sm
        .get_theme_holder()
        .inner
        .load_theme("current".to_string())
        .expect("'current' theme should be saved");
    let theme_item = saved.theme.unwrap();
    assert_eq!(
        theme_item.get_constant("accent").as_deref(),
        Some("rgba(96,165,250,1)")
    );
    assert_eq!(
        theme_item.get_constant("primary").as_deref(),
        Some("#112233")
    );
    assert_eq!(
        theme_item
            .get_constant("mobileBottomBarPaddingBottom")
            .as_deref(),
        Some("20px")
    );
    assert!(theme_item.get_constant("mobileTopBarPaddingTop").is_none());
}

#[rstest]
#[case(10.0, -5.0, 24.0, 0.0)]
#[case(42.0, 48.0, 42.0, 48.0)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_system_insets_state_record_clamps_and_applies_to_default_item(
    #[case] input_top: f32,
    #[case] input_bottom: f32,
    #[case] expected_top: f32,
    #[case] expected_bottom: f32,
) {
    let mut state = SystemInsetsState::default();
    let mut default_item = ThemeItem::default();

    state.record(input_top, input_bottom);
    state.apply_to_default_item(&mut default_item);

    assert_eq!(
        state.pending_to_apply(),
        (Some(expected_top), Some(expected_bottom))
    );
    assert_eq!(
        default_item
            .get_constant(MOBILE_TOP_BAR_PADDING_TOP)
            .as_deref(),
        Some(format!("{}px", expected_top).as_str())
    );
    assert_eq!(
        default_item
            .get_constant(MOBILE_BOTTOM_BAR_PADDING_BOTTOM)
            .as_deref(),
        Some(format!("{}px", expected_bottom).as_str())
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_system_insets_state_respects_manual_theme_overrides() {
    let mut state = SystemInsetsState::default();
    state.record(40.0, 48.0);
    let mut item_with_bottom = ThemeItem::default();
    item_with_bottom.set_constant(MOBILE_BOTTOM_BAR_PADDING_BOTTOM, "20px".to_string());

    state.sync_overrides_from_theme(Some(&item_with_bottom));
    let pending_with_override = state.pending_to_apply();
    state.sync_overrides_from_theme(None);
    let pending_without_override = state.pending_to_apply();

    assert_eq!(pending_with_override, (Some(40.0), None));
    assert_eq!(pending_without_override, (Some(40.0), Some(48.0)));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_system_insets_state_mark_override_blocks_only_edited_inset() {
    let mut state = SystemInsetsState::default();
    state.record(40.0, 48.0);

    state.mark_override("accent");
    let after_accent = state.pending_to_apply();
    state.mark_override(MOBILE_TOP_BAR_PADDING_TOP);
    let after_top = state.pending_to_apply();
    state.mark_override(MOBILE_BOTTOM_BAR_PADDING_BOTTOM);
    let after_bottom = state.pending_to_apply();

    assert_eq!(after_accent, (Some(40.0), Some(48.0)));
    assert_eq!(after_top, (None, Some(48.0)));
    assert_eq!(after_bottom, (None, None));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_themes_page_handler_on_show_refreshes_constants(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let handler = ThemesPageHandler::new(&main_window, &sm);
    handler.initialize();

    handler.on_show();
    tokio::time::sleep(Duration::from_millis(100)).await;

    assert!(
        main_window
            .global::<ThemesPageProps>()
            .get_theme_constants()
            .row_count()
            > 0
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_apply_saved_custom_titlebar_uses_platform_default(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let expected = if cfg!(target_os = "android") {
        false
    } else {
        !cfg!(target_os = "macos")
    };

    apply_saved_custom_titlebar(&main_window, &sm);

    assert_eq!(
        main_window.global::<WindowInfo>().get_custom_titlebar(),
        expected
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_apply_saved_custom_titlebar_respects_saved_value(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let mut pref_item = (*CUSTOM_TITLEBAR).clone();
    pref_item.value = Some(PreferenceValue {
        value: Some(preference_value::Value::BoolValue(false)),
    });
    sm.get_preference_config().save(pref_item).unwrap();

    apply_saved_custom_titlebar(&main_window, &sm);

    assert!(!main_window.global::<WindowInfo>().get_custom_titlebar());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_handle_preference_change_custom_titlebar(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let expected_enabled = !cfg!(target_os = "android");

    handle_preference_change(
        CUSTOM_TITLEBAR.id.clone(),
        String::new(),
        false,
        0.0,
        vec![],
        sm.clone(),
        main_window.as_weak(),
    )
    .await;

    assert_eq!(
        sm.get_preference_config()
            .load(&CUSTOM_TITLEBAR)
            .value::<bool>(),
        Some(false)
    );
    assert!(!main_window.global::<WindowInfo>().get_custom_titlebar());

    handle_preference_change(
        CUSTOM_TITLEBAR.id.clone(),
        String::new(),
        true,
        0.0,
        vec![],
        sm.clone(),
        main_window.as_weak(),
    )
    .await;

    assert_eq!(
        sm.get_preference_config()
            .load(&CUSTOM_TITLEBAR)
            .value::<bool>(),
        Some(true)
    );
    assert_eq!(
        main_window.global::<WindowInfo>().get_custom_titlebar(),
        expected_enabled
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_set_custom_titlebar_ui_updates_window_info(main_window: MainWindow) {
    let expected_enabled = !cfg!(target_os = "android");

    set_custom_titlebar_ui(main_window.as_weak(), true);
    let after_enable = main_window.global::<WindowInfo>().get_custom_titlebar();
    set_custom_titlebar_ui(main_window.as_weak(), false);
    let after_disable = main_window.global::<WindowInfo>().get_custom_titlebar();

    assert_eq!(after_enable, expected_enabled);
    assert!(!after_disable);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_apply_saved_custom_titlebar_respects_saved_true(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let mut pref_item = (*CUSTOM_TITLEBAR).clone();
    pref_item.value = Some(PreferenceValue {
        value: Some(preference_value::Value::BoolValue(true)),
    });
    sm.get_preference_config().save(pref_item).unwrap();
    main_window
        .global::<WindowInfo>()
        .set_custom_titlebar(false);

    apply_saved_custom_titlebar(&main_window, &sm);

    assert_eq!(
        main_window.global::<WindowInfo>().get_custom_titlebar(),
        !cfg!(target_os = "android")
    );
}
