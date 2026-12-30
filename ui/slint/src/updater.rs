use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
};

use humansize::{BINARY, format_size};
use preferences::keys::{
    AUTO_CHECK_UPDATES, PreferenceItemExt, SKIPPED_UPDATE_VERSION, UPDATE_INCLUDE_PRERELEASES,
};
use preferences_proto::moosync::types::{
    PreferenceItem as ProtoPreferenceItem, PreferenceValue, preference_value,
};
use slint::ComponentHandle;
use state_manager::StateManager;
use tracing::Instrument;
use types::subscription::CancelHandle;
use updater::models::{UpdaterSnapshot, UpdaterStatus};

#[cfg(target_os = "android")]
use crate::utils::android::get_android_context;
use crate::{MainWindow, UpdaterState, UpdaterUiStatus};

thread_local! {
    static UPDATER_SUBSCRIPTION: RefCell<Option<CancelHandle>> = const { RefCell::new(None) };
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn format_download_progress(
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
) -> (f32, String) {
    match total_bytes {
        Some(total) if total > 0 => {
            let ratio = (downloaded_bytes as f32 / total as f32).clamp(0.0, 1.0);
            let text = format!(
                "{} / {}",
                format_size(downloaded_bytes, BINARY),
                format_size(total, BINARY)
            );
            (ratio, text)
        }
        _ => (0.0, format_size(downloaded_bytes, BINARY)),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn apply_snapshot_to_ui(
    main_window: &MainWindow,
    snapshot: &UpdaterSnapshot,
    last_prompted_version: &Arc<Mutex<Option<String>>>,
) {
    let state = main_window.global::<UpdaterState>();
    let supported = snapshot.install_kind.is_supported();
    state.set_is_supported(supported);
    state.set_current_version(snapshot.current_version.clone().into());
    state.set_install_source_label(snapshot.install_kind.source_label().into());

    match &snapshot.status {
        UpdaterStatus::Idle => {
            state.set_status(if supported {
                UpdaterUiStatus::Idle
            } else {
                UpdaterUiStatus::Unsupported
            });
            state.set_error_message("".into());
            state.set_download_progress(0.0);
            state.set_download_progress_text("".into());
        }
        UpdaterStatus::Checking => {
            state.set_status(UpdaterUiStatus::Checking);
            state.set_error_message("".into());
        }
        UpdaterStatus::UpToDate => {
            state.set_status(UpdaterUiStatus::UpToDate);
            state.set_has_update_badge(false);
            state.set_error_message("".into());
        }
        UpdaterStatus::Available(info) => {
            state.set_status(UpdaterUiStatus::Available);
            state.set_has_update_badge(true);
            state.set_available_version(info.version.clone().into());
            state.set_release_notes(info.notes.clone().into());
            state.set_release_url(info.release_url.clone().into());
            state.set_published_date(info.pub_date.clone().into());
            state.set_is_prerelease(info.is_prerelease);
            state.set_download_progress(0.0);
            state.set_download_progress_text("".into());
            state.set_error_message("".into());

            if let Ok(mut guard) = last_prompted_version.lock() {
                if guard.as_deref() != Some(info.version.as_str()) {
                    *guard = Some(info.version.clone());
                    state.set_show_modal(true);
                }
            }
        }
        UpdaterStatus::Downloading {
            info,
            downloaded_bytes,
            total_bytes,
        } => {
            let (progress, text) = format_download_progress(*downloaded_bytes, *total_bytes);
            state.set_status(UpdaterUiStatus::Downloading);
            state.set_available_version(info.version.clone().into());
            state.set_download_progress(progress);
            state.set_download_progress_text(text.into());
            state.set_error_message("".into());
        }
        UpdaterStatus::Verifying { info } => {
            state.set_status(UpdaterUiStatus::Verifying);
            state.set_available_version(info.version.clone().into());
        }
        UpdaterStatus::Installing { info } => {
            state.set_status(UpdaterUiStatus::Installing);
            state.set_available_version(info.version.clone().into());
        }
        UpdaterStatus::NeedsPermission { info, .. } => {
            state.set_status(UpdaterUiStatus::NeedsPermission);
            state.set_available_version(info.version.clone().into());
            state.set_show_modal(true);
        }
        UpdaterStatus::ReadyToQuit { .. } => {
            state.set_status(UpdaterUiStatus::Installing);
            state.set_show_modal(false);
            if let Err(err) = slint::quit_event_loop() {
                tracing::error!("Failed quitting event loop to apply update: {:?}", err);
            }
        }
        UpdaterStatus::Error {
            message,
            available_update,
        } => {
            state.set_status(UpdaterUiStatus::Error);
            state.set_error_message(message.clone().into());
            if let Some(info) = available_update {
                state.set_has_update_badge(true);
                state.set_available_version(info.version.clone().into());
            }
        }
        UpdaterStatus::Unsupported { label } => {
            state.set_status(UpdaterUiStatus::Unsupported);
            state.set_install_source_label(label.clone().into());
            state.set_has_update_badge(false);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn save_bool_preference(state_manager: &StateManager, item: &ProtoPreferenceItem, value: bool) {
    let mut updated = item.clone();
    updated.value = Some(PreferenceValue {
        value: Some(preference_value::Value::BoolValue(value)),
    });
    if let Err(err) = state_manager.get_preference_config().save(updated) {
        tracing::error!("Failed saving updater preference '{}': {:?}", item.id, err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn save_string_preference(state_manager: &StateManager, item: &ProtoPreferenceItem, value: String) {
    let mut updated = item.clone();
    updated.value = Some(PreferenceValue {
        value: Some(preference_value::Value::StringValue(value)),
    });
    if let Err(err) = state_manager.get_preference_config().save(updated) {
        tracing::error!("Failed saving updater preference '{}': {:?}", item.id, err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn open_external_url(url: &str) {
    if !url.starts_with("https://") {
        tracing::warn!("Refused to open non-HTTPS release URL: {url}");
        return;
    }
    #[cfg(target_os = "ios")]
    if !ios_bridge::open_url(url) {
        tracing::error!("Failed opening release URL on iOS '{}'", url);
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if let Err(err) = open::that_detached(url) {
            tracing::error!("Failed opening release URL '{}': {:?}", url, err);
        }
    }
    #[cfg(target_os = "android")]
    {
        if let Err(err) = get_android_context().open_url(url) {
            tracing::error!("Failed opening release URL on Android '{}': {:?}", url, err);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn setup_updater(main_window: &MainWindow, state_manager: &StateManager) {
    let updater = state_manager.get_updater_handler();
    let preferences = state_manager.get_preference_config();
    let auto_check_enabled = preferences
        .load(&AUTO_CHECK_UPDATES)
        .value::<bool>()
        .unwrap_or(true);
    let include_prereleases = preferences
        .load(&UPDATE_INCLUDE_PRERELEASES)
        .value::<bool>()
        .unwrap_or(false);

    let ui_state = main_window.global::<UpdaterState>();
    ui_state.set_auto_check_enabled(auto_check_enabled);
    ui_state.set_include_prereleases(include_prereleases);

    let last_prompted_version = Arc::new(Mutex::new(None));
    apply_snapshot_to_ui(main_window, &updater.snapshot(), &last_prompted_version);

    let mw_sub = main_window.as_weak();
    let prompted_sub = last_prompted_version.clone();
    let handle = updater.subscribe(Box::new(move |snapshot| {
        let mw_weak = mw_sub.clone();
        let prompted = prompted_sub.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(window) = mw_weak.upgrade() {
                apply_snapshot_to_ui(&window, &snapshot, &prompted);
            }
        });
    }));
    UPDATER_SUBSCRIPTION.with(|cell| {
        *cell.borrow_mut() = Some(handle);
    });

    let sm_check = state_manager.clone();
    crate::slint_cb!(ui_state, on_check_for_updates, move || {
        let sm = sm_check.clone();
        tokio::spawn(
            async move {
                let include_prereleases = sm
                    .get_preference_config()
                    .load(&UPDATE_INCLUDE_PRERELEASES)
                    .value::<bool>()
                    .unwrap_or(false);
                if let Err(err) = sm
                    .get_updater_handler()
                    .check_for_updates(include_prereleases)
                    .await
                {
                    tracing::error!("Manual update check failed: {:?}", err);
                }
            }
            .in_current_span(),
        );
    });

    let sm_download = state_manager.clone();
    crate::slint_cb!(ui_state, on_download_and_install, move || {
        let sm = sm_download.clone();
        tokio::spawn(
            async move {
                if let Err(err) = sm.get_updater_handler().download_and_install().await {
                    tracing::error!("Update download/install failed: {:?}", err);
                }
            }
            .in_current_span(),
        );
    });

    let sm_cancel = state_manager.clone();
    crate::slint_cb!(ui_state, on_cancel_download, move || {
        sm_cancel.get_updater_handler().cancel_download();
    });

    let mw_skip = main_window.as_weak();
    let sm_skip = state_manager.clone();
    crate::slint_cb!(ui_state, on_skip_version, move || {
        let Some(window) = mw_skip.upgrade() else {
            return;
        };
        let state = window.global::<UpdaterState>();
        let version = state.get_available_version().to_string();
        if !version.is_empty() {
            save_string_preference(&sm_skip, &SKIPPED_UPDATE_VERSION, version);
        }
        sm_skip.get_updater_handler().clear_available_update();
        state.set_show_modal(false);
        state.set_has_update_badge(false);
    });

    let mw_later = main_window.as_weak();
    crate::slint_cb!(ui_state, on_remind_later, move || {
        if let Some(window) = mw_later.upgrade() {
            window.global::<UpdaterState>().set_show_modal(false);
        }
    });

    let sm_perm = state_manager.clone();
    crate::slint_cb!(ui_state, on_open_install_permission_settings, move || {
        if let Err(err) = sm_perm
            .get_updater_handler()
            .open_install_permission_settings()
        {
            tracing::error!("Failed opening install permission settings: {:?}", err);
        }
    });

    let mw_auto = main_window.as_weak();
    let sm_auto = state_manager.clone();
    crate::slint_cb!(ui_state, on_toggle_auto_check, move |enabled| {
        if let Some(window) = mw_auto.upgrade() {
            window
                .global::<UpdaterState>()
                .set_auto_check_enabled(enabled);
        }
        save_bool_preference(&sm_auto, &AUTO_CHECK_UPDATES, enabled);
    });

    let mw_pre = main_window.as_weak();
    let sm_pre = state_manager.clone();
    crate::slint_cb!(ui_state, on_toggle_include_prereleases, move |enabled| {
        if let Some(window) = mw_pre.upgrade() {
            window
                .global::<UpdaterState>()
                .set_include_prereleases(enabled);
        }
        save_bool_preference(&sm_pre, &UPDATE_INCLUDE_PRERELEASES, enabled);
    });

    let mw_url = main_window.as_weak();
    crate::slint_cb!(ui_state, on_open_release_url, move || {
        if let Some(window) = mw_url.upgrade() {
            let url = window
                .global::<UpdaterState>()
                .get_release_url()
                .to_string();
            open_external_url(&url);
        }
    });
}
