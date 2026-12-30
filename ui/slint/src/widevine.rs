use std::{cell::RefCell, path::PathBuf, sync::Arc};

use player::{CdmSource, CdmStatus, WidevineManager};
use preferences::keys::{PreferenceItemExt, WIDEVINE_CDM_PATH};
use preferences_proto::moosync::types::{PreferenceValue, preference_value};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use rfd::AsyncFileDialog;
use slint::{ComponentHandle, Weak, invoke_from_event_loop};
use state_manager::StateManager;
use tracing::{Instrument, error};
use types::subscription::CancelHandle;

use crate::{MainWindow, WidevineState, WidevineUiStatus, slint_cb};

thread_local! {
    static WIDEVINE_SUBSCRIPTIONS: RefCell<Vec<CancelHandle>> = const { RefCell::new(Vec::new()) };
}

/// Maps a [`CdmSource`] to its user-facing status label.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn source_label(source: CdmSource) -> &'static str {
    match source {
        CdmSource::Custom => "Custom library",
        CdmSource::SystemBrowser => "System browser",
        CdmSource::Downloaded => "Downloaded",
        CdmSource::BuiltIn => "Built-in (Android)",
        CdmSource::Missing => "Missing",
    }
}

/// Applies a [`CdmStatus`] snapshot to the global Slint `WidevineState`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn apply_status_to_ui(main_window: &MainWindow, status: &CdmStatus) {
    let state = main_window.global::<WidevineState>();
    let ui_status = if status.source == CdmSource::Missing {
        WidevineUiStatus::Missing
    } else {
        WidevineUiStatus::Ready
    };
    state.set_status(ui_status);
    state.set_source_label(source_label(status.source).into());
    state.set_cdm_path(
        status
            .path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
            .into(),
    );
    state.set_cdm_version(status.version.clone().unwrap_or_default().into());
    state.set_has_custom_path(status.source == CdmSource::Custom);
    state.set_error_message("".into());
}

#[tracing::instrument(level = "trace", skip_all)]
fn dispatch_to_window(
    main_window_weak: Weak<MainWindow>,
    update: impl FnOnce(MainWindow) + Send + 'static,
) {
    if let Err(err) = invoke_from_event_loop(move || {
        if let Some(window) = main_window_weak.upgrade() {
            update(window);
        }
    }) {
        error!("Failed to dispatch Widevine UI update: {:?}", err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn save_custom_cdm_path(state_manager: &StateManager, path: String) {
    let mut item = WIDEVINE_CDM_PATH.clone();
    item.value = Some(PreferenceValue {
        value: Some(preference_value::Value::StringValue(path)),
    });
    if let Err(err) = state_manager.get_preference_config().save(item) {
        error!("Failed saving Widevine CDM path preference: {:?}", err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn restore_saved_custom_path(state_manager: &StateManager, widevine: &WidevineManager) {
    let saved_path = state_manager
        .get_preference_config()
        .load(&WIDEVINE_CDM_PATH)
        .value::<String>()
        .unwrap_or_default();
    if !saved_path.trim().is_empty() {
        widevine.set_custom_path(Some(PathBuf::from(saved_path.trim())));
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn listen_widevine_events(main_window: &MainWindow, widevine: &WidevineManager) {
    let window_for_status = main_window.as_weak();
    let status_handle = widevine.on_status_changed.listen(move |status| {
        dispatch_to_window(window_for_status.clone(), move |window| {
            apply_status_to_ui(&window, &status);
        });
    });

    let window_for_consent = main_window.as_weak();
    let consent_handle = widevine.on_consent_requested.listen(move |()| {
        dispatch_to_window(window_for_consent.clone(), |window| {
            window
                .global::<WidevineState>()
                .set_show_consent_modal(true);
        });
    });

    WIDEVINE_SUBSCRIPTIONS.with(|cell| {
        let mut handles = cell.borrow_mut();
        handles.clear();
        handles.push(status_handle);
        handles.push(consent_handle);
    });
}

#[tracing::instrument(level = "debug", skip_all)]
fn spawn_download_cdm(main_window_weak: Weak<MainWindow>, widevine: Arc<WidevineManager>) {
    if let Some(window) = main_window_weak.upgrade() {
        let state = window.global::<WidevineState>();
        state.set_status(WidevineUiStatus::Downloading);
        state.set_error_message("".into());
    }
    tokio::spawn(
        async move {
            match widevine.download_cdm().await {
                Ok(_) => {
                    let status = widevine.status();
                    dispatch_to_window(main_window_weak, move |window| {
                        apply_status_to_ui(&window, &status);
                        window
                            .global::<WidevineState>()
                            .set_show_consent_modal(false);
                    });
                }
                Err(err) => {
                    let message = err.to_string();
                    error!("Widevine CDM download failed: {}", message);
                    dispatch_to_window(main_window_weak, move |window| {
                        let state = window.global::<WidevineState>();
                        state.set_status(WidevineUiStatus::Error);
                        state.set_error_message(message.into());
                    });
                }
            }
        }
        .in_current_span(),
    );
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tracing::instrument(level = "debug", skip_all)]
fn spawn_choose_custom_path(main_window_weak: Weak<MainWindow>, state_manager: StateManager) {
    tokio::spawn(
        async move {
            let picked = AsyncFileDialog::new()
                .set_title("Select Widevine CDM Library")
                .add_filter("Shared library", &["so", "dylib", "dll"])
                .pick_file()
                .await;
            let Some(handle) = picked else {
                return;
            };
            let path = handle.path().to_path_buf();
            save_custom_cdm_path(&state_manager, path.to_string_lossy().into_owned());
            let widevine = state_manager.get_player_handler().widevine();
            widevine.set_custom_path(Some(path));
            let status = widevine.status();
            dispatch_to_window(main_window_weak, move |window| {
                apply_status_to_ui(&window, &status);
            });
        }
        .in_current_span(),
    );
}

#[tracing::instrument(level = "debug", skip_all)]
fn wire_widevine_callbacks(main_window: &MainWindow, state_manager: &StateManager) {
    let ui_state = main_window.global::<WidevineState>();

    let window_for_download = main_window.as_weak();
    let state_manager_for_download = state_manager.clone();
    slint_cb!(ui_state, on_download_cdm, move || {
        let widevine = state_manager_for_download.get_player_handler().widevine();
        spawn_download_cdm(window_for_download.clone(), widevine);
    });

    let window_for_choose = main_window.as_weak();
    let state_manager_for_choose = state_manager.clone();
    slint_cb!(ui_state, on_choose_custom_path, move || {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        spawn_choose_custom_path(window_for_choose.clone(), state_manager_for_choose.clone());
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = (&window_for_choose, &state_manager_for_choose);
    });

    let window_for_clear = main_window.as_weak();
    let state_manager_for_clear = state_manager.clone();
    slint_cb!(ui_state, on_clear_custom_path, move || {
        save_custom_cdm_path(&state_manager_for_clear, String::new());
        let widevine = state_manager_for_clear.get_player_handler().widevine();
        widevine.set_custom_path(None);
        if let Some(window) = window_for_clear.upgrade() {
            apply_status_to_ui(&window, &widevine.status());
        }
    });

    let window_for_dismiss = main_window.as_weak();
    slint_cb!(ui_state, on_dismiss_consent, move || {
        if let Some(window) = window_for_dismiss.upgrade() {
            window
                .global::<WidevineState>()
                .set_show_consent_modal(false);
        }
    });
}

/// Wires Widevine CDM discovery, consent modal, download, and custom-path
/// callbacks into `main_window`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn setup_widevine(main_window: &MainWindow, state_manager: &StateManager) {
    let widevine = state_manager.get_player_handler().widevine();
    restore_saved_custom_path(state_manager, &widevine);
    apply_status_to_ui(main_window, &widevine.status());
    listen_widevine_events(main_window, &widevine);
    wire_widevine_callbacks(main_window, state_manager);
}
