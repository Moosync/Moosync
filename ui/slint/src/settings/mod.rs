use std::{fs, io::ErrorKind, path::Path};

use ::extensions::extension_data_dir;
use extensions_proto::moosync::types::{PreferenceArgs, PreferenceChangedRequest};
use preferences::keys::{
    AUTO_STARTUP, CUSTOM_TITLEBAR, I18N_LANGUAGE, LOG_CUSTOM_FILTER, LOG_LEVEL,
    LOG_RECORDING_ENABLED, PreferenceItemExt, TRACY_PROFILING,
};
use preferences_proto::moosync::types::{
    PreferenceItem as ProtoPreferenceItem, PreferenceType, PreferenceValue,
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use rfd::FileDialog;
use slint::{ComponentHandle, Model};
use state_manager::StateManager;
use tracing::Instrument;

#[cfg(target_os = "ios")]
use crate::ios::with_main_window;
use crate::{
    AppCallbacks, MainWindow,
    pages::PageHandler,
    settings::{
        extensions::ExtensionsPageHandler, logs::LogsPageHandler, paths::PathsPageHandler,
        system::SystemPageHandler, themes::ThemesPageHandler,
    },
    utils::autostart::update_auto_startup,
};
#[cfg(any(target_os = "android", target_os = "ios"))]
use crate::{PreferenceChange, SettingsState};
#[cfg(target_os = "android")]
use crate::{android_bridge::with_main_window, utils::android::get_android_context};

pub mod cache;
pub mod extensions;
pub mod lan_sync;
pub mod logs;
pub mod paths;
pub mod system;
pub mod themes;
pub mod utils;

#[cfg(test)]
mod cache_test;
#[cfg(test)]
mod extensions_test;
#[cfg(test)]
mod lan_sync_test;
#[cfg(test)]
mod logs_test;
#[cfg(test)]
mod paths_test;
#[cfg(test)]
mod system_test;
#[cfg(test)]
mod themes_test;
#[cfg(test)]
mod utils_test;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tracing::instrument(level = "debug", skip_all)]
fn select_directory() -> String {
    if let Some(path) = FileDialog::new().pick_folder() {
        tracing::info!("Selected directory: {:?}", path);
        path.to_string_lossy().to_string()
    } else {
        String::new()
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[tracing::instrument(level = "debug", skip_all)]
fn select_file(filter: String) -> String {
    let filter_items: Vec<&str> = filter.split(',').collect();
    if let Some(path) = FileDialog::new()
        .add_filter("Custom files", &filter_items)
        .pick_file()
    {
        tracing::info!("Selected file: {:?}", path);
        path.to_string_lossy().to_string()
    } else {
        String::new()
    }
}

#[cfg(target_os = "android")]
#[tracing::instrument(level = "debug", skip_all)]
fn select_directory() -> String {
    let context = get_android_context();
    if let Err(err) = context.call_activity::<_, ()>("openDirectoryPicker", ()) {
        tracing::error!("Failed to invoke openDirectoryPicker via JNI: {:?}", err);
    }
    String::new()
}

#[cfg(target_os = "android")]
#[tracing::instrument(level = "debug", skip_all)]
fn select_file(filter: String) -> String {
    let context = get_android_context();
    if let Err(err) = context.call_activity::<_, ()>("openFilePicker", filter.as_str()) {
        tracing::error!("Failed to invoke openFilePicker via JNI: {:?}", err);
    }
    String::new()
}

#[cfg(target_os = "ios")]
#[tracing::instrument(level = "debug", skip_all)]
fn select_directory() -> String {
    ios_bridge::documents::pick_folder(on_directory_picked);
    String::new()
}

#[cfg(target_os = "ios")]
#[tracing::instrument(level = "debug", skip_all)]
fn select_file(filter: String) -> String {
    ios_bridge::documents::pick_file(&filter, on_file_picked);
    String::new()
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tracing::instrument(level = "debug", skip_all)]
fn dispatch_picked_path(path: String) {
    if path.is_empty() {
        return;
    }
    with_main_window(move |main_window| {
        let settings_state = main_window.global::<SettingsState>();
        let target_id = settings_state.get_picker_target_id().to_string();
        settings_state.set_picker_target_id("".into());
        settings_state.set_picked_file_path(path.clone().into());

        let app_callbacks = main_window.global::<AppCallbacks>();
        if target_id == "__install_extension__" {
            app_callbacks.invoke_install_extension(path.into());
        } else if !target_id.is_empty() {
            app_callbacks.invoke_preference_changed(PreferenceChange {
                id: target_id.into(),
                value_string: path.into(),
                value_bool: false,
                value_number: 0.0,
                value_list: Default::default(),
            });
        }
    });
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tracing::instrument(level = "debug", skip_all)]
pub fn on_directory_picked(path: String) {
    tracing::info!("on_directory_picked: {}", path);
    dispatch_picked_path(path);
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tracing::instrument(level = "debug", skip_all)]
pub fn on_file_picked(path: String) {
    tracing::info!("on_file_picked: {}", path);
    dispatch_picked_path(path);
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn get_all_static_preferences() -> Vec<ProtoPreferenceItem> {
    let mut prefs = PathsPageHandler::get_preferences();
    prefs.extend(SystemPageHandler::get_preferences());
    prefs.extend(ExtensionsPageHandler::get_preferences());
    prefs.extend(utils::clone_lazy_preferences(
        extensions::TASTE_EXPLORER_PREFERENCES,
    ));
    prefs.extend(ThemesPageHandler::get_preferences());
    prefs.extend(LogsPageHandler::get_preferences());
    prefs
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn find_preference_item(
    key: &str,
    state_manager: &StateManager,
) -> Option<ProtoPreferenceItem> {
    let config = state_manager.get_preference_config();
    if let Some(item) = config.get(key) {
        return Some(item);
    }

    if let Some(item) = get_all_static_preferences()
        .into_iter()
        .find(|p| p.id == key)
    {
        return Some(item);
    }

    if key.starts_with("ext:") {
        let ext_handler = state_manager.get_extension_handler();
        for ext in ext_handler.get_installed_extensions() {
            for mut p in ext.preferences {
                let scoped_id = format!("ext:{}:{}", ext.package_name, p.id);
                if scoped_id == key {
                    p.id = scoped_id;
                    return Some(p);
                }
            }
        }
    }

    None
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn compute_list_value(
    item: &ProtoPreferenceItem,
    value_string: String,
    value_list: Vec<String>,
) -> preferences_proto::moosync::types::preference_value::Value {
    let list_to_save = if !value_list.is_empty() {
        value_list
    } else if !value_string.is_empty() {
        let mut current_list = item.value::<Vec<String>>().unwrap_or_default();
        if let Some(pos) = current_list.iter().position(|s| s == &value_string) {
            current_list.remove(pos);
        } else {
            current_list.push(value_string);
        }
        current_list
    } else {
        Vec::new()
    };

    preferences_proto::moosync::types::preference_value::Value::ListValue(
        preferences_proto::moosync::types::StringList {
            values: list_to_save,
        },
    )
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn compute_updated_preference_value(
    item: &ProtoPreferenceItem,
    value_string: String,
    value_bool: bool,
    value_number: f32,
    value_list: Vec<String>,
) -> preferences_proto::moosync::types::preference_value::Value {
    let pref_type = preferences_proto::moosync::types::PreferenceType::try_from(item.pref_type)
        .unwrap_or(preferences_proto::moosync::types::PreferenceType::TextInputGroup);

    match pref_type {
        preferences_proto::moosync::types::PreferenceType::ToggleGroup => {
            preferences_proto::moosync::types::preference_value::Value::BoolValue(value_bool)
        }
        preferences_proto::moosync::types::PreferenceType::NumberInputGroup => {
            preferences_proto::moosync::types::preference_value::Value::NumberValue(value_number)
        }
        preferences_proto::moosync::types::PreferenceType::PathSelector
        | preferences_proto::moosync::types::PreferenceType::TextArrayInput => {
            compute_list_value(item, value_string, value_list)
        }
        _ => preferences_proto::moosync::types::preference_value::Value::StringValue(value_string),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn refresh_relevant_page(
    key: &str,
    main_window_weak: slint::Weak<MainWindow>,
    state_manager: StateManager,
) {
    if paths::PREFERENCES.iter().any(|p| p.id == key) {
        PathsPageHandler::refresh_preferences(main_window_weak, state_manager).await;
    } else if system::PREFERENCES.iter().any(|p| p.id == key) {
        SystemPageHandler::refresh_preferences(main_window_weak, state_manager).await;
    } else if extensions::PREFERENCES.iter().any(|p| p.id == key)
        || extensions::TASTE_EXPLORER_PREFERENCES
            .iter()
            .any(|p| p.id == key)
        || key.starts_with("ext:")
    {
        ExtensionsPageHandler::refresh_preferences(main_window_weak, state_manager).await;
    } else if themes::PREFERENCES.iter().any(|p| p.id == key) {
        ThemesPageHandler::refresh_preferences(main_window_weak, &state_manager);
    } else if logs::PREFERENCES.iter().any(|p| p.id == key) {
        LogsPageHandler::refresh_preferences(main_window_weak, state_manager).await;
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn notify_extension_preference_changed(key: &str, state_manager: &StateManager) {
    let Some(rest) = key.strip_prefix("ext:") else {
        return;
    };
    let Some((pkg, ext_key)) = rest.split_once(':') else {
        return;
    };

    let ext_handler = state_manager.get_extension_handler();
    match ext_handler.get_extension(pkg) {
        Ok(ext) => {
            if let Err(e) = ext
                .preference_changed(PreferenceChangedRequest {
                    preference: Some(PreferenceArgs {
                        key: ext_key.to_string(),
                        value: Default::default(),
                    }),
                })
                .await
            {
                tracing::error!("Failed to notify extension {}: {:?}", pkg, e);
            }
        }
        Err(e) => {
            tracing::error!("Failed to get extension {} for pref change: {:?}", pkg, e);
        }
    }
}

const MAX_EXTENSION_PREF_FILE_BYTES: u64 = 16 * 1024 * 1024;
const EXTENSION_PREF_FILES_DIR: &str = "pref_files";

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn sanitize_pref_file_name(ext_key: &str) -> Option<String> {
    if ext_key.is_empty() {
        return None;
    }
    let valid = ext_key
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if !valid {
        return None;
    }
    Some(ext_key.to_string())
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn sync_extension_pref_file(
    ext_data_dir: &Path,
    ext_key: &str,
    picked_path: &str,
) -> Result<String, String> {
    let safe_name = sanitize_pref_file_name(ext_key)
        .ok_or_else(|| format!("Invalid extension preference file key: {ext_key}"))?;
    let pref_files_dir = ext_data_dir.join(EXTENSION_PREF_FILES_DIR);
    let dest = pref_files_dir.join(safe_name);

    let trimmed = picked_path.trim();
    if trimmed.is_empty() {
        if let Err(err) = fs::remove_file(&dest) {
            if err.kind() != ErrorKind::NotFound {
                return Err(format!("Failed to remove preference file {dest:?}: {err}"));
            }
        }
        return Ok(String::new());
    }

    let metadata = fs::metadata(trimmed)
        .map_err(|err| format!("Failed to read metadata for {trimmed}: {err}"))?;
    if !metadata.is_file() {
        return Err(format!("Selected path is not a regular file: {trimmed}"));
    }
    if metadata.len() > MAX_EXTENSION_PREF_FILE_BYTES {
        return Err(format!(
            "Selected file exceeds maximum allowed size of {} bytes",
            MAX_EXTENSION_PREF_FILE_BYTES
        ));
    }

    fs::create_dir_all(&pref_files_dir)
        .map_err(|err| format!("Failed to create directory {pref_files_dir:?}: {err}"))?;
    fs::copy(trimmed, &dest)
        .map_err(|err| format!("Failed to copy {trimmed} to {dest:?}: {err}"))?;
    Ok(trimmed.to_string())
}

#[tracing::instrument(level = "debug", skip_all)]
fn sync_extension_single_file_pref(
    key: &str,
    value_string: &str,
    state_manager: &StateManager,
) -> Result<String, String> {
    let Some(rest) = key.strip_prefix("ext:") else {
        return Ok(value_string.to_string());
    };
    let Some((pkg, ext_key)) = rest.split_once(':') else {
        return Err(format!("Invalid extension preference key: {key}"));
    };
    let ext_dir = state_manager
        .get_extension_handler()
        .extensions_dir
        .join(pkg);
    let Some(ext_data_dir) = extension_data_dir(&ext_dir, pkg) else {
        return Err(format!(
            "Unable to resolve data directory for extension {pkg}"
        ));
    };
    sync_extension_pref_file(&ext_data_dir, ext_key, value_string)
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn handle_preference_change(
    key: String,
    value_string: String,
    value_bool: bool,
    value_number: f32,
    value_list: Vec<String>,
    state_manager: StateManager,
    main_window_weak: slint::Weak<MainWindow>,
) {
    tracing::debug!(
        "handle_preference_change: received update for key = {}",
        key
    );
    let config = state_manager.get_preference_config();

    let Some(mut item) = find_preference_item(&key, &state_manager) else {
        tracing::error!("Preference {} not found in store or static registry", key);
        return;
    };

    if key == I18N_LANGUAGE.id {
        let lang = value_string.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Err(e) = slint::select_bundled_translation(&lang) {
                tracing::error!("Failed to select bundled translation {}: {:?}", lang, e);
            }
        });
    }
    if key == AUTO_STARTUP.id {
        update_auto_startup(value_bool);
    }
    if key == CUSTOM_TITLEBAR.id {
        themes::set_custom_titlebar_ui(main_window_weak.clone(), value_bool);
    }

    let pref_type =
        PreferenceType::try_from(item.pref_type).unwrap_or(PreferenceType::TextInputGroup);

    let effective_value_string = if pref_type == PreferenceType::SingleFileInput
        && !item.validation.is_empty()
        && key.starts_with("ext:")
    {
        match sync_extension_single_file_pref(&key, &value_string, &state_manager) {
            Ok(synced) => synced,
            Err(err) => {
                tracing::error!("Failed to sync extension preference file for {key}: {err}");
                return;
            }
        }
    } else {
        value_string
    };

    let val = compute_updated_preference_value(
        &item,
        effective_value_string,
        value_bool,
        value_number,
        value_list,
    );
    item.value = Some(PreferenceValue { value: Some(val) });

    if let Err(e) = config.save(item) {
        tracing::error!("Failed to save preference for {}: {:?}", key, e);
    } else {
        tracing::debug!("Successfully applied preference change: key = {}", key);
    }

    if key == LOG_LEVEL.id || key == LOG_CUSTOM_FILTER.id || key.starts_with("log_component_") {
        logs::apply_saved_logging(&state_manager);
    } else if key == TRACY_PROFILING.id {
        if let Err(err) = state_manager
            .get_log_controller()
            .set_tracy_profiling(value_bool)
        {
            tracing::error!("Failed to toggle Tracy profiling: {}", err);
        }
    } else if key == LOG_RECORDING_ENABLED.id {
        let controller = state_manager.get_log_controller();
        let res = if value_bool {
            controller.enable_ui_log_capture()
        } else {
            controller.disable_ui_log_capture()
        };
        if let Err(err) = res {
            tracing::error!("Failed to toggle log recording: {}", err);
        }
    }

    if pref_type != PreferenceType::TextInputGroup && pref_type != PreferenceType::NumberInputGroup
    {
        refresh_relevant_page(&key, main_window_weak, state_manager.clone()).await;
    }
    notify_extension_preference_changed(&key, &state_manager).await;
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn apply_saved_language(state_manager: &StateManager) {
    let lang = state_manager
        .get_preference_config()
        .load(&I18N_LANGUAGE)
        .value::<String>()
        .unwrap_or_else(|| "en_US".to_string());
    if let Err(e) = slint::select_bundled_translation(&lang) {
        tracing::error!("Failed to select bundled translation {}: {:?}", lang, e);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn setup_settings(main_window: &MainWindow, state_manager: &StateManager) {
    apply_saved_language(state_manager);
    themes::apply_saved_custom_titlebar(main_window, state_manager);
    logs::apply_saved_logging(state_manager);

    let auto_startup_enabled = state_manager
        .get_preference_config()
        .load(&AUTO_STARTUP)
        .value::<bool>()
        .unwrap_or(false);
    update_auto_startup(auto_startup_enabled);

    let paths_handler = PathsPageHandler::new(main_window, state_manager);
    let system_handler = SystemPageHandler::new(main_window, state_manager);
    let extensions_handler = ExtensionsPageHandler::new(main_window, state_manager);

    paths_handler.initialize();
    system_handler.initialize();
    extensions_handler.initialize();

    let main_window_weak = main_window.as_weak();
    let sm = state_manager.clone();
    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_preference_changed,
        move |change| {
            let main_window_weak = main_window_weak.clone();
            let key = change.id.to_string();
            let value_string = change.value_string.to_string();
            let value_bool = change.value_bool;
            let value_number = change.value_number;
            let value_list: Vec<String> = change.value_list.iter().map(|s| s.to_string()).collect();
            let state_manager = sm.clone();

            tokio::spawn(
                async move {
                    handle_preference_change(
                        key,
                        value_string,
                        value_bool,
                        value_number,
                        value_list,
                        state_manager,
                        main_window_weak,
                    )
                    .await;
                }
                .in_current_span(),
            );
        }
    );

    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_open_directory_picker,
        move || select_directory().into()
    );

    crate::slint_cb!(
        main_window.global::<AppCallbacks>(),
        on_open_file_picker,
        move |filter| select_file(filter.into()).into()
    );
}
