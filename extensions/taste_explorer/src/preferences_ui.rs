//! Extension settings registered inside Moosync → Settings → Extensions.
//!
//! This is where the user can:
//! - Toggle between **Option 1 (Audio + Acoustic ML)** and **Option 3
//!   (Lightweight Metadata Mode for Slower Devices)**.
//! - Choose their target vibe, language mode, preferred languages, time of day
//!   override, exploration boldness, cluster count, and offline/online
//!   discovery.

use moosync_edk::{
    preferences::{
        dropdown_pref, get_bool_pref, get_preference, get_trimmed_pref, text_input_pref,
        toggle_pref,
    },
    types::{PreferenceItem, PreferenceType, PreferenceValue, preference_value},
};

use crate::engine::config::{
    TasteConfig, parse_cluster_count, parse_engine_mode, parse_exploration_ratio, parse_genre_list,
    parse_language_mode, parse_playlist_size, parse_preferred_languages, parse_time_context,
    parse_vibe_preference,
};

pub const PREF_METADATA_LITE_MODE: &str = "use_metadata_lite_mode";
pub const PREF_VIBE: &str = "vibe_preference";
pub const PREF_LANGUAGE_MODE: &str = "language_mode";
pub const PREF_PREFERRED_LANGUAGES: &str = "preferred_languages";
pub const PREF_PREFERRED_GENRES: &str = "preferred_genres";
pub const PREF_TIME_CONTEXT: &str = "time_context";
pub const PREF_EXPLORATION_LEVEL: &str = "exploration_level";
pub const PREF_CLUSTER_COUNT: &str = "cluster_count";
pub const PREF_PLAYLIST_SIZE: &str = "playlist_size";
pub const PREF_ONLINE_DISCOVERY: &str = "online_discovery";

/// Builds the full list of user-configurable preferences shown in Moosync.
pub fn build_preference_items() -> Vec<PreferenceItem> {
    vec![
        toggle_pref(
            PREF_METADATA_LITE_MODE,
            "Lightweight Metadata Mode (Slower Devices)",
            "OFF = Option 1 (Audio + Acoustic ML, best sound matching). ON = Option 3 (Metadata-Lite feature hashing, fastest on older devices).",
            false,
        ),
        dropdown_pref(
            PREF_VIBE,
            "Target Energy / Vibe",
            "Pick a mood for autoplay and Taste Mixes, or leave on Auto to follow your habit for this hour.",
            "auto",
            &[
                ("auto", "Auto (Match Current Habit)"),
                ("upbeat", "Upbeat / Energetic"),
                ("balanced", "Balanced"),
                ("lowkey", "Lowkey / Chill"),
                ("focus", "Focus / Instrumental"),
            ],
        ),
        dropdown_pref(
            PREF_LANGUAGE_MODE,
            "Language Profile Mode",
            "Control whether recommendations stick to one language or blend multiple languages together.",
            "auto",
            &[
                ("auto", "Auto (Follow Time-of-Day Habit)"),
                ("language_mix", "Language Mix (Balanced Blend)"),
                ("single_language", "Single Language Focus"),
            ],
        ),
        text_input_pref(
            PREF_PREFERRED_LANGUAGES,
            "Preferred Languages",
            "Comma-separated languages for Single or Mix mode (example: en, hi, ja, es).",
            Some(""),
        ),
        text_input_pref(
            PREF_PREFERRED_GENRES,
            "Preferred Music Types / Genres",
            "Comma-separated genres or moods used when listening history is short (example: indie, lo-fi, synthwave, punjabi pop).",
            Some(""),
        ),
        dropdown_pref(
            PREF_TIME_CONTEXT,
            "Time & Day Profile Override",
            "Leave on Auto to blend your real time-of-day and weekday/weekend profiles automatically.",
            "auto",
            &[
                ("auto", "Auto (Use Live Clock)"),
                ("early_morning", "Early Morning (05:00-08:59)"),
                ("morning", "Morning (09:00-11:59)"),
                ("afternoon", "Afternoon (12:00-16:59)"),
                ("evening", "Evening (17:00-20:59)"),
                ("late_night", "Late Night (21:00-04:59)"),
                ("weekend_party", "Weekend Energy"),
                ("weekday_focus", "Weekday Focus"),
            ],
        ),
        number_input_pref(
            PREF_EXPLORATION_LEVEL,
            "Discovery Exploration (0-100)",
            "Higher values favor brand-new artists and bold variety, like Spotify Discover Weekly.",
            45.0,
        ),
        number_input_pref(
            PREF_CLUSTER_COUNT,
            "Taste Clusters (1-5)",
            "How many sub-vibe clusters K-Means++ creates when blending your profiles.",
            3.0,
        ),
        number_input_pref(
            PREF_PLAYLIST_SIZE,
            "Recommendations & Playlist Size (5-50)",
            "Maximum number of songs returned per recommendation batch or Taste Mix playlist.",
            25.0,
        ),
        toggle_pref(
            PREF_ONLINE_DISCOVERY,
            "Enable ListenBrainz Discovery",
            "Fetch open collaborative-filtering suggestions when online. Turn OFF for 100% offline local-library clustering.",
            true,
        ),
    ]
}

/// Reads all extension settings from Moosync with safe defaults.
pub fn load_config_from_host() -> TasteConfig {
    let use_metadata_lite = get_bool_pref(PREF_METADATA_LITE_MODE, false);
    let vibe_raw = get_trimmed_pref(PREF_VIBE).unwrap_or_else(|| "auto".to_string());
    let language_mode_raw =
        get_trimmed_pref(PREF_LANGUAGE_MODE).unwrap_or_else(|| "auto".to_string());
    let preferred_languages_raw = get_trimmed_pref(PREF_PREFERRED_LANGUAGES).unwrap_or_default();
    let preferred_genres_raw = get_trimmed_pref(PREF_PREFERRED_GENRES).unwrap_or_default();
    let time_context_raw =
        get_trimmed_pref(PREF_TIME_CONTEXT).unwrap_or_else(|| "auto".to_string());
    let timezone_offset_minutes = read_system_timezone_offset_minutes();
    let exploration_percent = get_number_pref(PREF_EXPLORATION_LEVEL, 45.0);
    let cluster_count = get_number_pref(PREF_CLUSTER_COUNT, 3.0);
    let playlist_size = get_number_pref(PREF_PLAYLIST_SIZE, 25.0);
    let online_discovery = get_bool_pref(PREF_ONLINE_DISCOVERY, true);

    TasteConfig {
        engine_mode: parse_engine_mode(use_metadata_lite),
        vibe_preference: parse_vibe_preference(&vibe_raw),
        language_mode: parse_language_mode(&language_mode_raw),
        preferred_languages: parse_preferred_languages(&preferred_languages_raw),
        preferred_genres: parse_genre_list(&preferred_genres_raw),
        time_context: parse_time_context(&time_context_raw),
        timezone_offset_minutes,
        exploration_ratio: parse_exploration_ratio(exploration_percent),
        cluster_count: parse_cluster_count(cluster_count),
        playlist_size: parse_playlist_size(playlist_size),
        online_discovery,
    }
}

/// Reads the host device's local timezone offset automatically from Moosync.
fn read_system_timezone_offset_minutes() -> i32 {
    moosync_edk::config::get("tz_offset_minutes")
        .ok()
        .flatten()
        .and_then(|raw| raw.trim().parse::<i32>().ok())
        .map(|minutes| minutes.clamp(-720, 840))
        .unwrap_or(0)
}

fn number_input_pref(id: &str, title: &str, subtitle: &str, default: f32) -> PreferenceItem {
    let value = PreferenceValue {
        value: Some(preference_value::Value::NumberValue(default)),
    };
    PreferenceItem {
        pref_type: PreferenceType::NumberInputGroup as i32,
        id: id.into(),
        title: title.into(),
        subtitle: subtitle.into(),
        default: Some(value.clone()),
        value: Some(value),
        ..Default::default()
    }
}

fn get_number_pref(key: &str, default: f32) -> f32 {
    match get_preference::<f64>(key) {
        Ok(Some(value)) if value.is_finite() => value as f32,
        _ => match get_trimmed_pref(key).and_then(|text| text.parse::<f32>().ok()) {
            Some(parsed) if parsed.is_finite() => parsed,
            _ => default,
        },
    }
}
