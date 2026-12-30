use rstest::rstest;

use crate::config::{
    EngineMode, LanguageMode, TasteConfig, TimeContextOverride, VibePreference,
    normalize_language_code, parse_cluster_count, parse_engine_mode, parse_exploration_ratio,
    parse_genre_list, parse_language_mode, parse_playlist_size, parse_preferred_languages,
    parse_time_context, parse_vibe_preference,
};

#[test]
fn test_default_config_values() {
    let config = TasteConfig::default();

    assert_eq!(config.engine_mode, EngineMode::AudioMl);
    assert_eq!(config.vibe_preference, VibePreference::Auto);
    assert_eq!(config.language_mode, LanguageMode::Auto);
    assert!(config.preferred_languages.is_empty());
    assert_eq!(config.time_context, TimeContextOverride::Auto);
    assert_eq!(config.timezone_offset_minutes, 0);
    assert_eq!(config.cluster_count, 3);
    assert_eq!(config.playlist_size, 25);
    assert!(config.online_discovery);
}

#[rstest]
#[case(false, EngineMode::AudioMl)]
#[case(true, EngineMode::MetadataLite)]
fn test_parse_engine_mode(#[case] flag: bool, #[case] expected: EngineMode) {
    let mode = parse_engine_mode(flag);

    assert_eq!(mode, expected);
}

#[rstest]
#[case("upbeat", VibePreference::Upbeat)]
#[case("low-key", VibePreference::Lowkey)]
#[case("CHILL", VibePreference::Lowkey)]
#[case("study", VibePreference::Focus)]
#[case("balanced", VibePreference::Balanced)]
#[case("unknown", VibePreference::Auto)]
fn test_parse_vibe_preference(#[case] raw_value: &str, #[case] expected: VibePreference) {
    let vibe = parse_vibe_preference(raw_value);

    assert_eq!(vibe, expected);
}

#[rstest]
#[case("language_mix", LanguageMode::LanguageMix)]
#[case("mix", LanguageMode::LanguageMix)]
#[case("single_language", LanguageMode::SingleLanguage)]
#[case("auto", LanguageMode::Auto)]
#[case("other", LanguageMode::Auto)]
fn test_parse_language_mode(#[case] raw_value: &str, #[case] expected: LanguageMode) {
    let mode = parse_language_mode(raw_value);

    assert_eq!(mode, expected);
}

#[rstest]
#[case("early_morning", TimeContextOverride::EarlyMorning)]
#[case("morning", TimeContextOverride::Morning)]
#[case("afternoon", TimeContextOverride::Afternoon)]
#[case("evening", TimeContextOverride::Evening)]
#[case("late_night", TimeContextOverride::LateNight)]
#[case("weekend_party", TimeContextOverride::WeekendParty)]
#[case("weekday_focus", TimeContextOverride::WeekdayFocus)]
#[case("invalid", TimeContextOverride::Auto)]
fn test_parse_time_context(#[case] raw_value: &str, #[case] expected: TimeContextOverride) {
    let parsed = parse_time_context(raw_value);

    assert_eq!(parsed, expected);
}

#[rstest]
#[case("English", Some("en"))]
#[case("hin", Some("hi"))]
#[case("japanese", Some("ja"))]
#[case("es", Some("es"))]
#[case("", None)]
#[case("not_a_language", None)]
fn test_normalize_language_code(#[case] raw_value: &str, #[case] expected: Option<&str>) {
    let normalized = normalize_language_code(raw_value);

    assert_eq!(normalized.as_deref(), expected);
}

#[test]
fn test_parse_preferred_languages_deduplicates_and_normalizes() {
    let raw = "en, Hindi, hin, japanese, invalid, ES";

    let languages = parse_preferred_languages(raw);

    assert_eq!(languages, vec!["en", "hi", "ja", "es"]);
}

#[test]
fn test_parse_genre_list_deduplicates_and_lowercases() {
    let raw = "Synthwave,  lo-fi, synthwave, , Indie Pop";

    let genres = parse_genre_list(raw);

    assert_eq!(genres, vec!["synthwave", "lo-fi", "indie pop"]);
}

#[test]
fn test_numeric_parsers_clamp_out_of_range_values() {
    assert_eq!(parse_exploration_ratio(150.0), 1.0);
    assert_eq!(parse_exploration_ratio(-10.0), 0.0);
    assert_eq!(parse_cluster_count(9.0), 5);
    assert_eq!(parse_cluster_count(0.0), 1);
    assert_eq!(parse_playlist_size(200.0), 50);
    assert_eq!(parse_playlist_size(2.0), 5);
}
