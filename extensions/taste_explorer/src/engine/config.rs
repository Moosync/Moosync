//! User settings and safe parsing helpers for Taste Explorer.
//!
//! Users can switch between two recommendation engines at any time:
//! - `EngineMode::AudioMl` (Option 1): richer sonic embeddings using acoustic
//!   features plus a small 2-layer neural encoder.
//! - `EngineMode::MetadataLite` (Option 3): super-fast metadata feature hashing
//!   for older phones or slower laptops.

/// Selects which ML embedding model scores songs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineMode {
    /// Option 1: Acoustic features + tiny 2-layer neural audio encoder.
    AudioMl,
    /// Option 3: Lightweight metadata-only feature hashing for slower devices.
    MetadataLite,
}

/// Selects the target energy or mood for recommendations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VibePreference {
    /// Automatically match the vibe you usually play right now.
    Auto,
    /// High-energy, danceable, bright tracks.
    Upbeat,
    /// A mix of moderate energy tracks.
    Balanced,
    /// Calm, acoustic, ambient, or mellow tracks.
    Lowkey,
    /// Instrumental, steady, low-distraction tracks for study or work.
    Focus,
}

/// Controls how languages are chosen when blending taste profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageMode {
    /// Follow the language mix you naturally play at this time of day.
    Auto,
    /// Intentionally weave multiple languages together into one queue.
    LanguageMix,
    /// Focus on one primary language.
    SingleLanguage,
}

/// Lets the user force a time/day context instead of using the live clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeContextOverride {
    /// Read the current time of day and day of week from the system clock.
    Auto,
    EarlyMorning,
    Morning,
    Afternoon,
    Evening,
    LateNight,
    WeekendParty,
    WeekdayFocus,
}

/// All tunable knobs for the Taste Explorer recommendation engine.
#[derive(Debug, Clone, PartialEq)]
pub struct TasteConfig {
    /// Active ML model (Option 1 Audio ML or Option 3 Metadata Lite).
    pub engine_mode: EngineMode,
    /// Desired mood or energy level.
    pub vibe_preference: VibePreference,
    /// How languages should be selected or mixed.
    pub language_mode: LanguageMode,
    /// Normalized ISO-639-1 language codes (for example `["en", "hi", "ja"]`).
    pub preferred_languages: Vec<String>,
    /// Optional preferred music types, genres, or mood tags (used especially
    /// when listening history is short or empty).
    pub preferred_genres: Vec<String>,
    /// Optional manual override for time of day and day of week.
    pub time_context: TimeContextOverride,
    /// Offset from UTC in minutes (for example `-360` for UTC-6).
    pub timezone_offset_minutes: i32,
    /// How strongly to favor new artists and variety (`0.0` safe to `1.0`
    /// bold).
    pub exploration_ratio: f32,
    /// Number of taste clusters (sub-vibes) to form with K-Means++.
    pub cluster_count: usize,
    /// Number of tracks to return for recommendations and generated playlists.
    pub playlist_size: usize,
    /// Whether to fetch new discovery candidates from ListenBrainz when online.
    pub online_discovery: bool,
}

impl Default for TasteConfig {
    fn default() -> Self {
        Self {
            engine_mode: EngineMode::AudioMl,
            vibe_preference: VibePreference::Auto,
            language_mode: LanguageMode::Auto,
            preferred_languages: Vec::new(),
            preferred_genres: Vec::new(),
            time_context: TimeContextOverride::Auto,
            timezone_offset_minutes: 0,
            exploration_ratio: 0.45,
            cluster_count: 3,
            playlist_size: 25,
            online_discovery: true,
        }
    }
}

/// Converts a boolean preference toggle into an `EngineMode`.
pub fn parse_engine_mode(use_metadata_lite: bool) -> EngineMode {
    if use_metadata_lite {
        return EngineMode::MetadataLite;
    }
    EngineMode::AudioMl
}

/// Converts a dropdown string into a `VibePreference`, falling back to `Auto`.
pub fn parse_vibe_preference(raw_value: &str) -> VibePreference {
    match raw_value.trim().to_ascii_lowercase().as_str() {
        "upbeat" => VibePreference::Upbeat,
        "balanced" => VibePreference::Balanced,
        "lowkey" | "low-key" | "chill" => VibePreference::Lowkey,
        "focus" | "study" => VibePreference::Focus,
        _ => VibePreference::Auto,
    }
}

/// Converts a dropdown string into a `LanguageMode`, falling back to `Auto`.
pub fn parse_language_mode(raw_value: &str) -> LanguageMode {
    match raw_value.trim().to_ascii_lowercase().as_str() {
        "language_mix" | "mix" => LanguageMode::LanguageMix,
        "single_language" | "single" => LanguageMode::SingleLanguage,
        _ => LanguageMode::Auto,
    }
}

/// Converts a dropdown string into a `TimeContextOverride`.
pub fn parse_time_context(raw_value: &str) -> TimeContextOverride {
    match raw_value.trim().to_ascii_lowercase().as_str() {
        "early_morning" => TimeContextOverride::EarlyMorning,
        "morning" => TimeContextOverride::Morning,
        "afternoon" => TimeContextOverride::Afternoon,
        "evening" => TimeContextOverride::Evening,
        "late_night" => TimeContextOverride::LateNight,
        "weekend_party" => TimeContextOverride::WeekendParty,
        "weekday_focus" => TimeContextOverride::WeekdayFocus,
        _ => TimeContextOverride::Auto,
    }
}

/// Normalizes a language name or ISO-639 code into a 2-letter ISO-639-1 code.
///
/// Returns `None` when the text is empty or unrecognized.
pub fn normalize_language_code(raw_value: &str) -> Option<String> {
    let cleaned = raw_value.trim().to_ascii_lowercase();
    if cleaned.is_empty() {
        return None;
    }

    let mapped = match cleaned.as_str() {
        "en" | "eng" | "english" => "en",
        "hi" | "hin" | "hindi" => "hi",
        "ja" | "jpn" | "japanese" => "ja",
        "ko" | "kor" | "korean" => "ko",
        "es" | "spa" | "spanish" => "es",
        "fr" | "fra" | "fre" | "french" => "fr",
        "de" | "deu" | "ger" | "german" => "de",
        "pt" | "por" | "portuguese" => "pt",
        "ar" | "ara" | "arabic" => "ar",
        "zh" | "zho" | "chi" | "chinese" | "mandarin" | "cantonese" => "zh",
        "ta" | "tam" | "tamil" => "ta",
        "te" | "tel" | "telugu" => "te",
        "pa" | "pan" | "punjabi" => "pa",
        "bn" | "ben" | "bengali" => "bn",
        "ru" | "rus" | "russian" => "ru",
        "it" | "ita" | "italian" => "it",
        "tr" | "tur" | "turkish" => "tr",
        other if other.len() == 2 && other.bytes().all(|byte| byte.is_ascii_lowercase()) => other,
        _ => return None,
    };

    Some(mapped.to_string())
}

/// Parses a comma-separated list like `"en, hindi, japanese"` into unique
/// codes.
pub fn parse_preferred_languages(raw_value: &str) -> Vec<String> {
    let mut languages = Vec::new();
    for part in raw_value.split(',') {
        if let Some(code) = normalize_language_code(part) {
            if !languages.contains(&code) {
                languages.push(code);
            }
        }
    }
    languages
}

/// Parses a comma-separated list of music types, genres, or tags into unique
/// lowercase entries (for example `"lo-fi, synthwave, indie pop"`).
pub fn parse_genre_list(raw_value: &str) -> Vec<String> {
    let mut genres = Vec::new();
    for part in raw_value.split(',') {
        let cleaned = part.trim().to_ascii_lowercase();
        if !cleaned.is_empty() && !genres.contains(&cleaned) {
            genres.push(cleaned);
        }
    }
    genres
}

/// Converts a `0..=100` exploration percentage slider into `0.0..=1.0`.
pub fn parse_exploration_ratio(percent: f32) -> f32 {
    if !percent.is_finite() {
        return 0.45;
    }
    (percent / 100.0).clamp(0.0, 1.0)
}

/// Clamps the K-Means cluster count to a practical range of `1..=5`.
pub fn parse_cluster_count(raw_count: f32) -> usize {
    if !raw_count.is_finite() {
        return 3;
    }
    (raw_count.round() as i32).clamp(1, 5) as usize
}

/// Clamps the requested playlist size to `5..=50`.
pub fn parse_playlist_size(raw_size: f32) -> usize {
    if !raw_size.is_finite() {
        return 25;
    }
    (raw_size.round() as i32).clamp(5, 50) as usize
}
