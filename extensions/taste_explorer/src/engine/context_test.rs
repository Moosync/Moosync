use rstest::rstest;

use crate::{
    context::{
        DayOfWeek, DayType, EnergyVibe, LocalClock, TimeOfDay, classify_vibe, detect_language,
    },
    features::AcousticFeatures,
};

#[test]
fn test_local_clock_computes_time_and_day_with_timezone_offset() {
    let saturday_morning_utc = 1_704_535_200_i64;

    let utc_clock = LocalClock::from_unix_seconds(saturday_morning_utc, 0);
    let cst_clock = LocalClock::from_unix_seconds(saturday_morning_utc, -360);

    assert_eq!(utc_clock.day_of_week, DayOfWeek::Saturday);
    assert_eq!(utc_clock.day_type, DayType::Weekend);
    assert_eq!(utc_clock.hour, 10);
    assert_eq!(utc_clock.time_of_day, TimeOfDay::Morning);
    assert_eq!(cst_clock.hour, 4);
    assert_eq!(cst_clock.time_of_day, TimeOfDay::LateNight);
}

#[rstest]
#[case(6, TimeOfDay::EarlyMorning)]
#[case(10, TimeOfDay::Morning)]
#[case(14, TimeOfDay::Afternoon)]
#[case(19, TimeOfDay::Evening)]
#[case(23, TimeOfDay::LateNight)]
#[case(2, TimeOfDay::LateNight)]
fn test_time_of_day_from_hour(#[case] hour: u32, #[case] expected: TimeOfDay) {
    let bucket = TimeOfDay::from_hour(hour);

    assert_eq!(bucket, expected);
}

#[test]
fn test_classify_vibe_prefers_acoustic_features_for_upbeat_track() {
    let features = AcousticFeatures {
        energy: 0.90,
        danceability: 0.88,
        mood_party: 0.85,
        valence_happy: 0.80,
        mood_relaxed: 0.10,
        mood_sad: 0.05,
        acousticness: 0.10,
        instrumentalness: 0.05,
        ..AcousticFeatures::neutral()
    };

    let vibe = classify_vibe(Some(&features), &[], "Night Drive");

    assert_eq!(vibe, EnergyVibe::Upbeat);
}

#[test]
fn test_classify_vibe_detects_focus_and_lowkey_from_tags() {
    let focus_tags = vec!["classical".to_string(), "piano".to_string()];
    let lowkey_tags = vec!["lo-fi".to_string(), "chill".to_string()];

    let focus = classify_vibe(None, &focus_tags, "Nocturne");
    let lowkey = classify_vibe(None, &lowkey_tags, "Rainy Window");

    assert_eq!(focus, EnergyVibe::Focus);
    assert_eq!(lowkey, EnergyVibe::Lowkey);
}

#[test]
fn test_detect_language_uses_explicit_code_first() {
    let tags = vec!["k-pop".to_string()];
    let artists = vec!["Test Artist".to_string()];

    let code = detect_language(Some("hin"), "Hello", &artists, &tags);

    assert_eq!(code, "hi");
}

#[rstest]
#[case("तुम ही हो", "hi")]
#[case("夜に駆ける", "ja")]
#[case("봄날", "ko")]
#[case("Midnight City", "en")]
fn test_detect_language_from_unicode_script(#[case] title: &str, #[case] expected: &str) {
    let detected = detect_language(None, title, &[], &[]);

    assert_eq!(detected, expected);
}

#[test]
fn test_detect_language_from_genre_tags() {
    let tags = vec!["bollywood".to_string(), "romantic".to_string()];

    let detected = detect_language(None, "Kesariya", &[], &tags);

    assert_eq!(detected, "hi");
}

#[rstest]
#[case("Tum Se Tum Tak", "Niyam", &[], "hi")]
#[case("Parshawan", "Harhnoor", &[], "pa")]
#[case("Beriaan", "Hari & Sukhmani", &["Indian Folk"], "hi")]
#[case("Mere Liye Tum Kaafi Ho", "Ayushmann Khurrana", &["Indian Pop"], "hi")]
#[case("i'm too pretty for this", "Claire Rosinkranz", &["Pop"], "en")]
#[case("Mad at Disney", "salem ilese", &["Pop"], "en")]
fn test_detect_language_from_romanized_and_indian_genres(
    #[case] title: &str,
    #[case] artist: &str,
    #[case] tags: &[&str],
    #[case] expected: &str,
) {
    let artists = vec![artist.to_string()];
    let tag_vec: Vec<String> = tags.iter().map(|tag| (*tag).to_string()).collect();

    let detected = detect_language(None, title, &artists, &tag_vec);

    assert_eq!(detected, expected);
}
