use std::sync::LazyLock;

use i_slint_backend_testing::{AccessibleRole, ElementHandle};
use preferences::keys::{
    ARTIST_SPLITTER, ARTWORK_PATH, AUTO_STARTUP, CLEAR_QUEUE, CUSTOM_TITLEBAR, EXCLUDE_MUSIC_PATHS,
    EXTENSION_REGISTRIES, I18N_LANGUAGE, MIN_SONG_DURATION, MINIMIZE_TO_TRAY, MUSIC_PATHS,
    PreferenceItemExt, SCAN_INTERVAL, SCAN_THREADS, THUMBNAIL_PATH, VOLUME_PERSIST_MODE,
};
use preferences_proto::moosync::types::PreferenceItem;
use slint::{
    ComponentHandle, LogicalPosition, Model, ModelRc,
    platform::{PointerEventButton, WindowEvent},
};
use slint_app::{
    AppCallbacks, AppPreferences, ExtensionsPreferenceProps, MainWindow, PreferenceChange,
    SettingsPages, SettingsState, WindowInfo,
    test_utils::integration::{integration_test, parameterized_test, wait_until},
};
use state_manager::StateManager;

#[tracing::instrument(level = "debug", skip_all)]
async fn do_preference_paths_list(
    main_window: MainWindow,
    state_manager: StateManager,
    pref_id: &'static str,
    pref_key: &'static LazyLock<PreferenceItem>,
    sample_path: &'static str,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Paths);

    let paths_loaded = wait_until(|| {
        let items = main_window.global::<AppPreferences>().get_paths_items();
        items.row_count() == 8
    })
    .await;
    assert!(paths_loaded);

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: pref_id.into(),
            value_string: sample_path.into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let config = state_manager.get_preference_config();
    let path_saved = wait_until(|| {
        config
            .load(pref_key)
            .value::<Vec<String>>()
            .is_some_and(|paths| paths.contains(&sample_path.to_string()))
    })
    .await;
    assert!(path_saved);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_preference_scan_number(
    main_window: MainWindow,
    state_manager: StateManager,
    pref_id: &'static str,
    pref_key: &'static LazyLock<PreferenceItem>,
    number_val: u32,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Paths);

    let _ = wait_until(|| {
        main_window
            .global::<AppPreferences>()
            .get_paths_items()
            .row_count()
            == 9
    })
    .await;

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: pref_id.into(),
            value_string: number_val.to_string().into(),
            value_bool: false,
            value_number: number_val as f32,
            value_list: ModelRc::default(),
        });

    let config = state_manager.get_preference_config();
    let saved = wait_until(|| {
        config
            .load(pref_key)
            .value::<u32>()
            .is_some_and(|val| val == number_val)
    })
    .await;
    assert!(saved);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_preference_path_string(
    main_window: MainWindow,
    state_manager: StateManager,
    pref_id: &'static str,
    pref_key: &'static LazyLock<PreferenceItem>,
    path_val: &'static str,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Paths);

    let _ = wait_until(|| {
        main_window
            .global::<AppPreferences>()
            .get_paths_items()
            .row_count()
            == 9
    })
    .await;

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: pref_id.into(),
            value_string: path_val.into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let config = state_manager.get_preference_config();
    let saved = wait_until(|| {
        config
            .load(pref_key)
            .value::<String>()
            .is_some_and(|val| val == path_val)
    })
    .await;
    assert!(saved);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_preference_system_bool(
    main_window: MainWindow,
    state_manager: StateManager,
    pref_id: &'static str,
    pref_key: &'static LazyLock<PreferenceItem>,
    bool_val: bool,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::System);

    let system_loaded = wait_until(|| {
        let items = main_window.global::<AppPreferences>().get_system_items();
        items.row_count() == 13
    })
    .await;
    assert!(system_loaded);

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: pref_id.into(),
            value_string: "".into(),
            value_bool: bool_val,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let config = state_manager.get_preference_config();
    let saved = wait_until(|| {
        config
            .load(pref_key)
            .value::<bool>()
            .is_some_and(|val| val == bool_val)
    })
    .await;
    assert!(saved);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_preference_system_string(
    main_window: MainWindow,
    state_manager: StateManager,
    pref_id: &'static str,
    pref_key: &'static LazyLock<PreferenceItem>,
    str_val: &'static str,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::System);

    let _ = wait_until(|| {
        main_window
            .global::<AppPreferences>()
            .get_system_items()
            .row_count()
            == 6
    })
    .await;

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: pref_id.into(),
            value_string: str_val.into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let config = state_manager.get_preference_config();
    let saved = wait_until(|| {
        config
            .load(pref_key)
            .value::<String>()
            .is_some_and(|val| val == str_val)
    })
    .await;
    assert!(saved);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_preference_extension_registries(main_window: MainWindow, state_manager: StateManager) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Extensions);

    let ext_loaded = wait_until(|| {
        let items = main_window
            .global::<ExtensionsPreferenceProps>()
            .get_static_preferences();
        items.row_count() == 1
    })
    .await;
    assert!(ext_loaded);

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: "extension_registries".into(),
            value_string: "https://example.com/manifest.json".into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let config = state_manager.get_preference_config();
    let registry_saved = wait_until(|| {
        config
            .load(&EXTENSION_REGISTRIES)
            .value::<Vec<String>>()
            .is_some_and(|urls| urls.contains(&"https://example.com/manifest.json".to_string()))
    })
    .await;
    assert!(registry_saved);

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: "extension_registries".into(),
            value_string: "https://example.com/manifest.json".into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let registry_removed = wait_until(|| {
        config
            .load(&EXTENSION_REGISTRIES)
            .value::<Vec<String>>()
            .is_some_and(|urls| !urls.contains(&"https://example.com/manifest.json".to_string()))
    })
    .await;
    assert!(registry_removed);
}

parameterized_test!(
    do_preference_paths_list,
    (
        test_preference_music_paths,
        "music_paths",
        &MUSIC_PATHS,
        "/music/test_dir"
    ),
    (
        test_preference_exclude_music_paths,
        "exclude_music_paths",
        &EXCLUDE_MUSIC_PATHS,
        "/music/excluded_dir"
    ),
);

parameterized_test!(
    do_preference_scan_number,
    (
        test_preference_scan_interval,
        "scan_interval",
        &SCAN_INTERVAL,
        3600
    ),
    (
        test_preference_scan_threads,
        "scan_threads",
        &SCAN_THREADS,
        8
    ),
    (
        test_preference_min_song_duration,
        "min_song_duration",
        &MIN_SONG_DURATION,
        15
    ),
);

parameterized_test!(
    do_preference_path_string,
    (
        test_preference_artwork_path,
        "artwork_path",
        &ARTWORK_PATH,
        "/custom/artwork"
    ),
    (
        test_preference_thumbnail_path,
        "thumbnail_path",
        &THUMBNAIL_PATH,
        "/custom/thumbnails"
    ),
    (
        test_preference_artist_splitter,
        "artist_splitter",
        &ARTIST_SPLITTER,
        ";,"
    ),
);

parameterized_test!(
    do_preference_system_bool,
    (
        test_preference_auto_startup,
        "auto_startup",
        &AUTO_STARTUP,
        true
    ),
    (
        test_preference_minimize_to_tray,
        "minimize_to_tray",
        &MINIMIZE_TO_TRAY,
        true
    ),
    (
        test_preference_clear_queue,
        "clear_queue",
        &CLEAR_QUEUE,
        true
    ),
);

parameterized_test!(
    do_preference_system_string,
    (
        test_preference_volume_persist_mode,
        "volume_persist_mode",
        &VOLUME_PERSIST_MODE,
        "PerTrack"
    ),
    (
        test_preference_i18n_language,
        "i18n_language",
        &I18N_LANGUAGE,
        "en_US"
    ),
);

#[tracing::instrument(level = "debug", skip_all)]
async fn do_preference_language_translation_switch(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::System);

    let initial_rendered = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Settings System").count() > 0
    })
    .await;
    assert!(initial_rendered);

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: "i18n_language".into(),
            value_string: "fr_FR".into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let config = state_manager.get_preference_config();
    let saved = wait_until(|| {
        config
            .load(&I18N_LANGUAGE)
            .value::<String>()
            .is_some_and(|val| val == "fr_FR")
    })
    .await;
    assert!(saved);

    let translated = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Paramètres système").count() > 0
    })
    .await;
    assert!(translated);
}

integration_test!(
    test_preference_extension_registries => do_preference_extension_registries,
    test_preference_language_translation_switch => do_preference_language_translation_switch,
    test_language_dropdown_ui_selection => do_language_dropdown_ui_selection,
    test_preference_components_wrap_within_width => do_preference_components_wrap_within_width,
    test_custom_titlebar_toggle => do_custom_titlebar_toggle,
    test_custom_titlebar_window_controls_end_to_end => do_custom_titlebar_window_controls_end_to_end,
    test_custom_titlebar_stays_visible_with_settings_modal_open => do_custom_titlebar_stays_visible_with_settings_modal_open,
);

#[tracing::instrument(level = "debug", skip_all)]
async fn do_custom_titlebar_window_controls_end_to_end(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window.global::<WindowInfo>().set_custom_titlebar(true);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count() == 1
    })
    .await;
    assert!(ready);

    let maximize_button = ElementHandle::find_by_accessible_label(&main_window, "Maximize Window")
        .next()
        .expect("Maximize Window button not found");
    maximize_button.single_click(PointerEventButton::Left).await;
    let maximized_ok = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Restore Window").count() == 1
            && ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count() == 0
            && main_window.global::<WindowInfo>().get_is_maximized()
            && main_window.window().is_maximized()
    })
    .await;
    let restore_button = ElementHandle::find_by_accessible_label(&main_window, "Restore Window")
        .next()
        .expect("Restore Window button not found");
    restore_button.single_click(PointerEventButton::Left).await;
    let restored_ok = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count() == 1
            && ElementHandle::find_by_accessible_label(&main_window, "Restore Window").count() == 0
            && !main_window.global::<WindowInfo>().get_is_maximized()
            && !main_window.window().is_maximized()
    })
    .await;
    let minimize_button = ElementHandle::find_by_accessible_label(&main_window, "Minimize Window")
        .next()
        .expect("Minimize Window button not found");
    minimize_button.single_click(PointerEventButton::Left).await;
    let minimized_ok = wait_until(|| main_window.window().is_minimized()).await;

    assert!(maximized_ok);
    assert!(restored_ok);
    assert!(minimized_ok);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_custom_titlebar_stays_visible_with_settings_modal_open(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window.global::<WindowInfo>().set_custom_titlebar(true);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Themes);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Themes);
    let ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Custom Titlebar")
            .any(|h| h.accessible_role() == Some(AccessibleRole::Checkbox))
    })
    .await;
    assert!(ready);

    let logo_count = ElementHandle::find_by_accessible_label(&main_window, "Moosync Logo").count();
    let minimize_count =
        ElementHandle::find_by_accessible_label(&main_window, "Minimize Window").count();
    let maximize_count =
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count();
    let close_buttons: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Close Window").collect();

    assert_eq!(logo_count, 1);
    assert_eq!(minimize_count, 1);
    assert_eq!(maximize_count, 1);
    assert_eq!(close_buttons.len(), 1);
    assert!(close_buttons[0].absolute_position().y < 1.0);
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_custom_titlebar_toggle(main_window: MainWindow, state_manager: StateManager) {
    let initial_enabled = !cfg!(target_os = "macos");
    let expected_initial_count = usize::from(initial_enabled);
    let toggled_enabled = !initial_enabled;
    let expected_toggled_count = usize::from(toggled_enabled);
    let config = state_manager.get_preference_config();

    let initial_logo_count =
        ElementHandle::find_by_accessible_label(&main_window, "Moosync Logo").count();
    let initial_minimize_count =
        ElementHandle::find_by_accessible_label(&main_window, "Minimize Window").count();
    let initial_maximize_count =
        ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count();
    let initial_close_count =
        ElementHandle::find_by_accessible_label(&main_window, "Close Window").count();
    let initial_prop = main_window.global::<WindowInfo>().get_custom_titlebar();
    let initial_pref = config.load(&CUSTOM_TITLEBAR).value::<bool>();

    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::Themes);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::Themes);

    let toggle_ready = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Custom Titlebar")
            .any(|h| h.accessible_role() == Some(AccessibleRole::Checkbox))
    })
    .await;
    assert!(toggle_ready);

    let toggle = ElementHandle::find_by_accessible_label(&main_window, "Custom Titlebar")
        .find(|h| h.accessible_role() == Some(AccessibleRole::Checkbox))
        .expect("Custom Titlebar checkbox not found");
    toggle.invoke_accessible_default_action();

    let toggled_ok = wait_until(|| {
        main_window.global::<WindowInfo>().get_custom_titlebar() == toggled_enabled
            && config.load(&CUSTOM_TITLEBAR).value::<bool>() == Some(toggled_enabled)
            && ElementHandle::find_by_accessible_label(&main_window, "Moosync Logo").count()
                == expected_toggled_count
            && ElementHandle::find_by_accessible_label(&main_window, "Minimize Window").count()
                == expected_toggled_count
            && ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count()
                == expected_toggled_count
            && ElementHandle::find_by_accessible_label(&main_window, "Close Window").count()
                == expected_toggled_count
    })
    .await;

    let toggle_again = ElementHandle::find_by_accessible_label(&main_window, "Custom Titlebar")
        .find(|h| h.accessible_role() == Some(AccessibleRole::Checkbox))
        .expect("Custom Titlebar checkbox not found");
    toggle_again.invoke_accessible_default_action();

    let restored_ok = wait_until(|| {
        main_window.global::<WindowInfo>().get_custom_titlebar() == initial_enabled
            && config.load(&CUSTOM_TITLEBAR).value::<bool>() == Some(initial_enabled)
            && ElementHandle::find_by_accessible_label(&main_window, "Moosync Logo").count()
                == expected_initial_count
            && ElementHandle::find_by_accessible_label(&main_window, "Minimize Window").count()
                == expected_initial_count
            && ElementHandle::find_by_accessible_label(&main_window, "Maximize Window").count()
                == expected_initial_count
            && ElementHandle::find_by_accessible_label(&main_window, "Close Window").count()
                == expected_initial_count
    })
    .await;

    assert_eq!(initial_logo_count, expected_initial_count);
    assert_eq!(initial_minimize_count, expected_initial_count);
    assert_eq!(initial_maximize_count, expected_initial_count);
    assert_eq!(initial_close_count, expected_initial_count);
    assert_eq!(initial_prop, initial_enabled);
    assert_eq!(initial_pref, Some(initial_enabled));
    assert!(toggled_ok);
    assert!(restored_ok);
}

#[tracing::instrument(level = "debug", skip_all)]
fn scroll_settings_page(main_window: &MainWindow, delta_y: f32) {
    main_window
        .window()
        .dispatch_event(WindowEvent::PointerScrolled {
            position: LogicalPosition::new(1100.0, 540.0),
            delta_x: 0.0,
            delta_y,
        });
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_preference_components_wrap_within_width(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::System);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::System);

    let system_ready = wait_until(|| {
        main_window.global::<SettingsState>().get_settings_mounted()
            && main_window
                .global::<AppPreferences>()
                .get_system_items()
                .row_count()
                == 13
    })
    .await;
    assert!(system_ready);
    scroll_settings_page(&main_window, -2400.0);

    let system_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Language")
            .any(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Combobox))
    })
    .await;
    assert!(system_loaded);

    let baseline_width = ElementHandle::find_by_accessible_label(&main_window, "Language")
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Combobox))
        .expect("Language combobox not found")
        .size()
        .width;
    assert!(baseline_width > 0.0);

    let long_title = "WrapTestDropdown ".repeat(10);
    let long_subtitle = "LongPreferenceSubtitle ".repeat(20);
    let dropdown_label = "WrapTestDropdownLabel";
    let items: Vec<slint_app::PreferenceItem> = vec![
        slint_app::PreferenceItem {
            id: "test_wrap_toggle".into(),
            pref_type: slint_app::PreferenceType::ToggleGroup,
            title: long_title.clone().into(),
            subtitle: long_subtitle.clone().into(),
            ..Default::default()
        },
        slint_app::PreferenceItem {
            id: "test_wrap_text".into(),
            pref_type: slint_app::PreferenceType::TextInputGroup,
            title: long_title.clone().into(),
            subtitle: long_subtitle.clone().into(),
            ..Default::default()
        },
        slint_app::PreferenceItem {
            id: "test_wrap_dropdown".into(),
            pref_type: slint_app::PreferenceType::DropdownGroup,
            title: dropdown_label.into(),
            subtitle: long_subtitle.clone().into(),
            options: ModelRc::new(slint::VecModel::from(vec![slint_app::PreferenceOption {
                id: "opt1".into(),
                label: long_title.clone().into(),
            }])),
            value_string: "opt1".into(),
            ..Default::default()
        },
    ];
    main_window
        .global::<AppPreferences>()
        .set_system_items(ModelRc::new(slint::VecModel::from(items)));
    scroll_settings_page(&main_window, 2400.0);

    let wrapped_loaded = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, dropdown_label)
            .any(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Combobox))
    })
    .await;
    assert!(wrapped_loaded);

    let dropdown_width = ElementHandle::find_by_accessible_label(&main_window, dropdown_label)
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Combobox))
        .expect("Wrapped dropdown not found")
        .size()
        .width;
    assert!(
        (dropdown_width - baseline_width).abs() < 2.0,
        "Dropdown extended beyond set width: baseline={}, actual={}",
        baseline_width,
        dropdown_width
    );
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_language_dropdown_ui_selection(main_window: MainWindow, state_manager: StateManager) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::System);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_toggled(true);
    main_window
        .global::<AppCallbacks>()
        .invoke_settings_active_page_changed(SettingsPages::System);

    let system_ready = wait_until(|| {
        main_window.global::<SettingsState>().get_settings_mounted()
            && main_window
                .global::<AppPreferences>()
                .get_system_items()
                .row_count()
                == 13
    })
    .await;
    assert!(system_ready);
    scroll_settings_page(&main_window, -2400.0);

    let system_loaded = wait_until(|| {
        let items = main_window.global::<AppPreferences>().get_system_items();
        items.row_count() == 13
            && ElementHandle::find_by_accessible_label(&main_window, "Language")
                .next()
                .is_some()
    })
    .await;
    assert!(system_loaded);

    let language_handles: Vec<ElementHandle> =
        ElementHandle::find_by_accessible_label(&main_window, "Language").collect();
    assert!(!language_handles.is_empty());

    let dropdown_trigger = language_handles
        .into_iter()
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::Combobox))
        .expect("Language combobox not found");

    dropdown_trigger.invoke_accessible_default_action();

    let spanish_item_found = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Español")
            .any(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::ListItem))
    })
    .await;
    assert!(spanish_item_found, "Dropdown popup list item not found");

    let spanish_item = ElementHandle::find_by_accessible_label(&main_window, "Español")
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::ListItem))
        .expect("Español list item not found");
    let english_item = ElementHandle::find_by_accessible_label(&main_window, "English")
        .find(|h| h.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::ListItem))
        .expect("English list item not found");
    assert!(
        (spanish_item.size().height - 25.0).abs() < 1.0,
        "Unexpected dropdown item height: {}",
        spanish_item.size().height
    );
    let item_width = english_item.size().width;
    assert!(item_width > 0.0);

    spanish_item
        .single_click(slint::platform::PointerEventButton::Left)
        .await;

    let config = state_manager.get_preference_config();
    let clicked_saved = wait_until(|| {
        config
            .load(&I18N_LANGUAGE)
            .value::<String>()
            .is_some_and(|val| val == "es_ES")
    })
    .await;
    assert!(
        clicked_saved,
        "Clicking dropdown item did not update preference"
    );

    main_window
        .global::<AppCallbacks>()
        .invoke_preference_changed(PreferenceChange {
            id: "i18n_language".into(),
            value_string: "fr_FR".into(),
            value_bool: false,
            value_number: 0.0,
            value_list: ModelRc::default(),
        });

    let saved = wait_until(|| {
        config
            .load(&I18N_LANGUAGE)
            .value::<String>()
            .is_some_and(|val| val == "fr_FR")
    })
    .await;
    assert!(saved);

    let items_updated = wait_until(|| {
        let items = main_window.global::<AppPreferences>().get_system_items();
        items
            .iter()
            .any(|item| item.id == "i18n_language" && item.value_string == "fr_FR")
    })
    .await;
    assert!(items_updated);

    let translated = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Paramètres système").count() > 0
    })
    .await;
    assert!(translated);

    let mut german_item = config.load(&I18N_LANGUAGE);
    german_item.value = Some(preferences_proto::moosync::types::PreferenceValue {
        value: Some(
            preferences_proto::moosync::types::preference_value::Value::StringValue(
                "de_DE".to_string(),
            ),
        ),
    });
    config.save(german_item).unwrap();

    slint_app::settings::apply_saved_language(&state_manager);

    let german_translated = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Einstellungssystem").count() > 0
    })
    .await;
    assert!(german_translated);
}
