use preferences_proto::moosync::types::{
    PreferenceItem, PreferenceType, PreferenceValue, StringList, preference_value,
};
use tracing_test::traced_test;

use crate::keys::{
    ACTIVE_THEME_ID, ALL_PREFERENCES, ARTIST_SPLITTER, ARTWORK_PATH, AUTO_STARTUP, CLEAR_QUEUE,
    CUSTOM_TITLEBAR, DEFAULT_MIN_SONG_DURATION_SECS, EXCLUDE_MUSIC_PATHS, EXTENSION_REGISTRIES,
    I18N_LANGUAGE, JUKEBOX_MODE, MIN_SONG_DURATION, MINIMIZE_TO_TRAY, MUSIC_PATHS,
    PreferenceItemExt, PreferenceKeyTarget, SCAN_INTERVAL, SCAN_THREADS, THEME_REGISTRIES,
    THUMBNAIL_PATH, VOLUME_PERSIST_MODE, find_preference_key, format_extension_preference_key,
    is_logging_key, parse_extension_preference_key, resolve_user_preference_key,
};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_constants_definitions() {
    assert_eq!(MUSIC_PATHS.id, "music_paths");
    assert_eq!(MUSIC_PATHS.pref_type, PreferenceType::PathSelector as i32);
    assert_eq!(MUSIC_PATHS.title, "Music Paths");

    assert_eq!(EXCLUDE_MUSIC_PATHS.id, "exclude_music_paths");
    assert_eq!(
        EXCLUDE_MUSIC_PATHS.pref_type,
        PreferenceType::PathSelector as i32
    );

    assert_eq!(SCAN_THREADS.id, "scan_threads");
    assert_eq!(
        SCAN_THREADS.pref_type,
        PreferenceType::NumberInputGroup as i32
    );
    assert_eq!(SCAN_THREADS.validation, ">= 0 && <= 128");

    assert_eq!(ARTIST_SPLITTER.id, "artist_splitter");
    assert_eq!(
        ARTIST_SPLITTER.pref_type,
        PreferenceType::TextInputGroup as i32
    );
    assert_eq!(
        ARTIST_SPLITTER.placeholder.as_deref(),
        Some(r",|;|&|\s+/\s+|(?i)\b(?:feat|ft)\.?")
    );

    assert_eq!(SCAN_INTERVAL.id, "scan_interval");
    assert_eq!(
        SCAN_INTERVAL.pref_type,
        PreferenceType::NumberInputGroup as i32
    );
    assert_eq!(SCAN_INTERVAL.validation, ">= 0");

    assert_eq!(MIN_SONG_DURATION.id, "min_song_duration");
    assert_eq!(
        MIN_SONG_DURATION.pref_type,
        PreferenceType::NumberInputGroup as i32
    );
    assert_eq!(MIN_SONG_DURATION.validation, ">= 0");
    assert_eq!(
        MIN_SONG_DURATION.value::<i32>(),
        Some(DEFAULT_MIN_SONG_DURATION_SECS)
    );
    assert_eq!(
        MIN_SONG_DURATION.platform(),
        crate::keys::PreferencePlatform::All
    );

    assert_eq!(THUMBNAIL_PATH.id, "thumbnail_path");
    assert_eq!(
        THUMBNAIL_PATH.pref_type,
        PreferenceType::SingleFileInput as i32
    );

    assert_eq!(ARTWORK_PATH.id, "artwork_path");
    assert_eq!(
        ARTWORK_PATH.pref_type,
        PreferenceType::SingleFileInput as i32
    );

    assert_eq!(AUTO_STARTUP.id, "auto_startup");
    assert_eq!(AUTO_STARTUP.pref_type, PreferenceType::ToggleGroup as i32);

    assert_eq!(MINIMIZE_TO_TRAY.id, "minimize_to_tray");
    assert_eq!(
        MINIMIZE_TO_TRAY.pref_type,
        PreferenceType::ToggleGroup as i32
    );

    assert_eq!(JUKEBOX_MODE.id, "jukebox_mode");
    assert_eq!(JUKEBOX_MODE.pref_type, PreferenceType::ToggleGroup as i32);

    assert_eq!(CLEAR_QUEUE.id, "clear_queue");
    assert_eq!(CLEAR_QUEUE.pref_type, PreferenceType::ToggleGroup as i32);

    assert_eq!(VOLUME_PERSIST_MODE.id, "volume_persist_mode");
    assert_eq!(
        VOLUME_PERSIST_MODE.pref_type,
        PreferenceType::RadioGroup as i32
    );
    assert_eq!(VOLUME_PERSIST_MODE.options.len(), 3);

    assert_eq!(I18N_LANGUAGE.id, "i18n_language");
    assert_eq!(
        I18N_LANGUAGE.pref_type,
        PreferenceType::DropdownGroup as i32
    );
    assert_eq!(I18N_LANGUAGE.options.len(), 31);
    assert_eq!(I18N_LANGUAGE.value::<String>(), Some("en_US".to_string()));

    assert_eq!(ACTIVE_THEME_ID.id, "active_theme_id");
    assert_eq!(
        ACTIVE_THEME_ID.pref_type,
        PreferenceType::TextInputGroup as i32
    );
    assert_eq!(
        ACTIVE_THEME_ID.value::<String>().as_deref(),
        Some("current")
    );

    assert_eq!(EXTENSION_REGISTRIES.id, "extension_registries");
    assert_eq!(
        EXTENSION_REGISTRIES.pref_type,
        PreferenceType::TextArrayInput as i32
    );

    assert_eq!(THEME_REGISTRIES.id, "theme_registries");
    assert_eq!(
        THEME_REGISTRIES.pref_type,
        PreferenceType::TextArrayInput as i32
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_item_value_extraction() {
    let item_bool = PreferenceItem {
        id: "test_bool".to_string(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::BoolValue(true)),
        }),
        ..Default::default()
    };
    assert_eq!(item_bool.value::<bool>(), Some(true));

    let item_string = PreferenceItem {
        id: "test_str".to_string(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue("test_val".to_string())),
        }),
        ..Default::default()
    };
    assert_eq!(item_string.value::<String>().as_deref(), Some("test_val"));

    let item_number = PreferenceItem {
        id: "test_num".to_string(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::NumberValue(42.0)),
        }),
        ..Default::default()
    };
    assert_eq!(item_number.value::<f32>(), Some(42.0));
    assert_eq!(item_number.value::<i32>(), Some(42));
    assert_eq!(item_number.value::<u32>(), Some(42));
    assert_eq!(item_number.value::<usize>(), Some(42));

    let item_list = PreferenceItem {
        id: "test_list".to_string(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::ListValue(StringList {
                values: vec!["a".to_string(), "b".to_string()],
            })),
        }),
        ..Default::default()
    };
    assert_eq!(
        item_list.value::<Vec<String>>(),
        Some(vec!["a".to_string(), "b".to_string()])
    );

    assert_eq!(item_bool.value::<String>(), None);
    assert_eq!(item_bool.value::<f32>(), None);
    assert_eq!(item_bool.value::<i32>(), None);
    assert_eq!(item_bool.value::<u32>(), None);
    assert_eq!(item_bool.value::<usize>(), None);
    assert_eq!(item_bool.value::<Vec<String>>(), None);

    assert_eq!(item_string.value::<bool>(), None);
    assert_eq!(item_string.value::<f32>(), None);
    assert_eq!(item_string.value::<i32>(), None);
    assert_eq!(item_string.value::<u32>(), None);
    assert_eq!(item_string.value::<usize>(), None);
    assert_eq!(item_string.value::<Vec<String>>(), None);

    assert_eq!(item_number.value::<bool>(), None);
    assert_eq!(item_number.value::<String>(), None);
    assert_eq!(item_number.value::<Vec<String>>(), None);

    assert_eq!(item_list.value::<bool>(), None);
    assert_eq!(item_list.value::<String>(), None);
    assert_eq!(item_list.value::<f32>(), None);
    assert_eq!(item_list.value::<i32>(), None);
    assert_eq!(item_list.value::<u32>(), None);
    assert_eq!(item_list.value::<usize>(), None);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_item_value_fallback_to_default() {
    let item_default = PreferenceItem {
        id: "test_fallback".to_string(),
        value: None,
        default: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue("fallback".to_string())),
        }),
        ..Default::default()
    };
    assert_eq!(item_default.value::<String>().as_deref(), Some("fallback"));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_item_value_multiple_warning() {
    let item_both = PreferenceItem {
        id: "test_both".to_string(),
        value: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue("active".to_string())),
        }),
        default: Some(PreferenceValue {
            value: Some(preference_value::Value::StringValue("default".to_string())),
        }),
        ..Default::default()
    };
    assert_eq!(item_both.value::<String>().as_deref(), Some("active"));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_extension_registries_default() {
    let defaults = EXTENSION_REGISTRIES
        .value::<Vec<String>>()
        .unwrap_or_default();
    assert_eq!(
        defaults,
        vec!["https://github.com/Moosync/moosync-exts/releases/latest/download/manifest.pb"]
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_preference_platform_filtering() {
    use crate::keys::PreferencePlatform;

    assert_eq!(AUTO_STARTUP.platform(), PreferencePlatform::Desktop);
    assert_eq!(MINIMIZE_TO_TRAY.platform(), PreferencePlatform::Desktop);
    assert_eq!(JUKEBOX_MODE.platform(), PreferencePlatform::Desktop);
    assert_eq!(VOLUME_PERSIST_MODE.platform(), PreferencePlatform::Desktop);
    assert_eq!(CLEAR_QUEUE.platform(), PreferencePlatform::All);

    assert_eq!(
        AUTO_STARTUP.is_supported_on_current_platform(),
        !cfg!(target_os = "android")
    );
    assert!(CLEAR_QUEUE.is_supported_on_current_platform());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_custom_titlebar_preference_definition() {
    use crate::keys::PreferencePlatform;

    assert_eq!(CUSTOM_TITLEBAR.id, "custom_titlebar");
    assert_eq!(
        CUSTOM_TITLEBAR.pref_type,
        PreferenceType::ToggleGroup as i32
    );
    assert_eq!(
        CUSTOM_TITLEBAR.value::<bool>(),
        Some(!cfg!(target_os = "macos"))
    );
    assert_eq!(CUSTOM_TITLEBAR.platform(), PreferencePlatform::Desktop);
    assert_eq!(
        CUSTOM_TITLEBAR.is_supported_on_current_platform(),
        !cfg!(target_os = "android")
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_all_preferences_and_find_preference_key() {
    assert!(!ALL_PREFERENCES.is_empty());
    let registries_spec = find_preference_key("extension_registries").unwrap();
    assert!(registries_spec.internal);
    assert_eq!(registries_spec.item.id, "extension_registries");

    let log_level_spec = find_preference_key("log_level").unwrap();
    assert!(!log_level_spec.internal);
    assert_eq!(log_level_spec.item.id, "log_level");

    assert!(find_preference_key("nonexistent_pref_key").is_none());
    assert!(
        ALL_PREFERENCES
            .iter()
            .any(|spec| spec.item.id == "extension_registries" && spec.internal)
    );
    assert!(
        ALL_PREFERENCES
            .iter()
            .any(|spec| spec.item.id == "music_paths" && !spec.internal)
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_logging_key() {
    assert!(is_logging_key("log_level"));
    assert!(is_logging_key("log_custom_filter"));
    assert!(is_logging_key("tracy_profiling"));
    assert!(is_logging_key("log_component_player"));
    assert!(!is_logging_key("music_paths"));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_and_resolve_user_preference_key() {
    assert_eq!(
        format_extension_preference_key("app.demo", "token"),
        "ext:app.demo:token"
    );
    assert_eq!(
        parse_extension_preference_key("ext:app.demo:token"),
        Some(("app.demo", "token"))
    );
    assert_eq!(parse_extension_preference_key("ext::token"), None);
    assert_eq!(parse_extension_preference_key("ext:app.demo:"), None);
    assert_eq!(parse_extension_preference_key("log_level"), None);

    assert!(resolve_user_preference_key("extension_registries").is_err());
    assert!(resolve_user_preference_key("unknown_key").is_err());
    assert!(matches!(
        resolve_user_preference_key("log_level"),
        Ok(PreferenceKeyTarget::Builtin(item)) if item.id == "log_level"
    ));
    assert_eq!(
        resolve_user_preference_key("ext:app.demo:token"),
        Ok(PreferenceKeyTarget::Extension {
            full_key: "ext:app.demo:token",
            package_name: "app.demo",
            preference_key: "token",
        })
    );
}
