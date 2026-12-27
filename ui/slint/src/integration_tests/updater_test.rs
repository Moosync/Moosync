use i_slint_backend_testing::ElementHandle;
use preferences::keys::{PreferenceItemExt, SKIPPED_UPDATE_VERSION};
use slint::{ComponentHandle, platform::PointerEventButton};
use slint_app::{
    MainWindow, SettingsPages, SettingsState, UpdaterState, UpdaterUiStatus,
    test_utils::integration::{integration_test, wait_until},
};
use state_manager::StateManager;

#[tracing::instrument(level = "debug", skip_all)]
async fn do_unsupported_install_hides_update_controls(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::System);

    let status_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Update Management Status")
            .next()
            .is_some()
    })
    .await;

    assert!(status_visible);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Check for Updates").count(),
        0
    );
    assert!(!main_window.global::<UpdaterState>().get_is_supported());
    assert!(!state_manager.get_updater_handler().is_supported());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_supported_install_shows_controls(
    main_window: MainWindow,
    _state_manager: StateManager,
) {
    let updater_state = main_window.global::<UpdaterState>();
    updater_state.set_is_supported(true);
    updater_state.set_status(UpdaterUiStatus::Idle);
    main_window
        .global::<SettingsState>()
        .set_show_settings(true);
    main_window
        .global::<SettingsState>()
        .set_active_page(SettingsPages::System);

    let check_button_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Check for Updates")
            .next()
            .is_some()
    })
    .await;

    assert!(check_button_visible);
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Check for Updates").count(),
        1
    );
    assert!(main_window.global::<UpdaterState>().get_is_supported());
}

#[tracing::instrument(level = "debug", skip_all)]
async fn do_update_badge_modal_later_and_skip(
    main_window: MainWindow,
    state_manager: StateManager,
) {
    let updater_state = main_window.global::<UpdaterState>();
    updater_state.set_is_supported(true);
    updater_state.set_current_version("12.0.0".into());
    updater_state.set_available_version("12.1.0".into());
    updater_state.set_release_notes("New features".into());
    updater_state.set_status(UpdaterUiStatus::Available);
    updater_state.set_has_update_badge(true);

    let badge_visible = wait_until(|| {
        ElementHandle::find_by_accessible_label(&main_window, "Update Available")
            .next()
            .is_some()
    })
    .await;
    assert!(badge_visible);

    let badge = ElementHandle::find_by_accessible_label(&main_window, "Update Available")
        .next()
        .unwrap();
    badge.single_click(PointerEventButton::Left).await;
    let modal_opened = wait_until(|| main_window.global::<UpdaterState>().get_show_modal()).await;
    assert!(modal_opened);

    let later = ElementHandle::find_by_accessible_label(&main_window, "Remind Later")
        .next()
        .unwrap();
    later.single_click(PointerEventButton::Left).await;
    let modal_closed = wait_until(|| !main_window.global::<UpdaterState>().get_show_modal()).await;
    assert!(modal_closed);
    assert!(main_window.global::<UpdaterState>().get_has_update_badge());

    let badge_again = ElementHandle::find_by_accessible_label(&main_window, "Update Available")
        .next()
        .unwrap();
    badge_again.single_click(PointerEventButton::Left).await;
    assert!(wait_until(|| main_window.global::<UpdaterState>().get_show_modal()).await);

    let skip = ElementHandle::find_by_accessible_label(&main_window, "Skip Version")
        .next()
        .unwrap();
    skip.single_click(PointerEventButton::Left).await;

    let badge_cleared =
        wait_until(|| !main_window.global::<UpdaterState>().get_has_update_badge()).await;
    assert!(badge_cleared);
    assert!(!main_window.global::<UpdaterState>().get_show_modal());
    assert_eq!(
        ElementHandle::find_by_accessible_label(&main_window, "Update Available").count(),
        0
    );
    assert_eq!(
        state_manager
            .get_preference_config()
            .load(&SKIPPED_UPDATE_VERSION)
            .value::<String>()
            .unwrap(),
        "12.1.0"
    );
}

integration_test! {
    test_unsupported_install_hides_update_controls => do_unsupported_install_hides_update_controls,
    test_supported_install_shows_controls => do_supported_install_shows_controls,
    test_update_badge_modal_later_and_skip => do_update_badge_modal_later_and_skip,
}
