//! Context detection: time of day, day of week, energy/vibe, and language.
//!
//! Your music taste is not the same on a Saturday night as it is on a Tuesday
//! morning. This module turns raw timestamps and song metadata into simple
//! labels that our taste profiles can group by.

use super::{config::normalize_language_code, features::AcousticFeatures};

/// Broad time-of-day buckets used to build separate taste profiles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TimeOfDay {
    /// 05:00 - 08:59
    EarlyMorning,
    /// 09:00 - 11:59
    Morning,
    /// 12:00 - 16:59
    Afternoon,
    /// 17:00 - 20:59
    Evening,
    /// 21:00 - 04:59
    LateNight,
}

impl TimeOfDay {
    /// Returns a short, stable key used inside profile IDs.
    pub fn key(self) -> &'static str {
        match self {
            TimeOfDay::EarlyMorning => "early_morning",
            TimeOfDay::Morning => "morning",
            TimeOfDay::Afternoon => "afternoon",
            TimeOfDay::Evening => "evening",
            TimeOfDay::LateNight => "late_night",
        }
    }

    /// Maps a local 24-hour clock hour (`0..=23`) to its bucket.
    pub fn from_hour(hour: u32) -> Self {
        match hour % 24 {
            5..=8 => TimeOfDay::EarlyMorning,
            9..=11 => TimeOfDay::Morning,
            12..=16 => TimeOfDay::Afternoon,
            17..=20 => TimeOfDay::Evening,
            _ => TimeOfDay::LateNight,
        }
    }
}

/// Day of the week computed from a Unix timestamp and timezone offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DayOfWeek {
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl DayOfWeek {
    /// Returns a short, stable key used inside profile IDs.
    pub fn key(self) -> &'static str {
        match self {
            DayOfWeek::Monday => "monday",
            DayOfWeek::Tuesday => "tuesday",
            DayOfWeek::Wednesday => "wednesday",
            DayOfWeek::Thursday => "thursday",
            DayOfWeek::Friday => "friday",
            DayOfWeek::Saturday => "saturday",
            DayOfWeek::Sunday => "sunday",
        }
    }

    /// Returns whether this day counts as a weekday or weekend.
    pub fn day_type(self) -> DayType {
        match self {
            DayOfWeek::Saturday | DayOfWeek::Sunday => DayType::Weekend,
            _ => DayType::Weekday,
        }
    }

    /// Converts Unix epoch day count (`0` = Thursday 1970-01-01) into a day.
    pub fn from_unix_days(days_since_epoch: i64) -> Self {
        let day_index = (days_since_epoch + 3).rem_euclid(7);
        match day_index {
            0 => DayOfWeek::Monday,
            1 => DayOfWeek::Tuesday,
            2 => DayOfWeek::Wednesday,
            3 => DayOfWeek::Thursday,
            4 => DayOfWeek::Friday,
            5 => DayOfWeek::Saturday,
            _ => DayOfWeek::Sunday,
        }
    }
}

/// Distinguishes workweek routines from weekend listening.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DayType {
    Weekday,
    Weekend,
}

impl DayType {
    /// Returns a short, stable key used inside profile IDs.
    pub fn key(self) -> &'static str {
        match self {
            DayType::Weekday => "weekday",
            DayType::Weekend => "weekend",
        }
    }
}

/// Local time summary derived without any external timezone crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalClock {
    pub hour: u32,
    pub time_of_day: TimeOfDay,
    pub day_of_week: DayOfWeek,
    pub day_type: DayType,
}

impl LocalClock {
    /// Converts a Unix timestamp (seconds since 1970-01-01 UTC) and timezone
    /// offset (in minutes) into local time-of-day and day-of-week buckets.
    pub fn from_unix_seconds(unix_seconds: i64, timezone_offset_minutes: i32) -> Self {
        let adjusted_seconds = unix_seconds + i64::from(timezone_offset_minutes) * 60;
        let seconds_per_day = 86_400_i64;
        let days_since_epoch = adjusted_seconds.div_euclid(seconds_per_day);
        let seconds_today = adjusted_seconds.rem_euclid(seconds_per_day);
        let hour = (seconds_today / 3_600) as u32;
        let day_of_week = DayOfWeek::from_unix_days(days_since_epoch);
        Self {
            hour,
            time_of_day: TimeOfDay::from_hour(hour),
            day_of_week,
            day_type: day_of_week.day_type(),
        }
    }
}

/// Broad mood/energy category for a song.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EnergyVibe {
    Upbeat,
    Balanced,
    Lowkey,
    Focus,
}

impl EnergyVibe {
    /// Returns a short, stable key used inside profile IDs.
    pub fn key(self) -> &'static str {
        match self {
            EnergyVibe::Upbeat => "upbeat",
            EnergyVibe::Balanced => "balanced",
            EnergyVibe::Lowkey => "lowkey",
            EnergyVibe::Focus => "focus",
        }
    }

    /// Returns a human-friendly label for explanations and playlist names.
    pub fn label(self) -> &'static str {
        match self {
            EnergyVibe::Upbeat => "Upbeat",
            EnergyVibe::Balanced => "Balanced",
            EnergyVibe::Lowkey => "Lowkey",
            EnergyVibe::Focus => "Focus",
        }
    }
}

/// Classifies a track into `Upbeat`, `Lowkey`, `Focus`, or `Balanced`.
///
/// When real Essentia acoustic features are available (Option 1), those drive
/// the decision. Otherwise we fall back to genre, tag, and title keywords.
pub fn classify_vibe(
    acoustic: Option<&AcousticFeatures>,
    tags: &[String],
    title: &str,
) -> EnergyVibe {
    if let Some(features) = acoustic {
        if features.instrumentalness >= 0.65 && features.mood_aggressive < 0.45 {
            return EnergyVibe::Focus;
        }
        let upbeat_score = 0.35 * features.energy
            + 0.30 * features.danceability
            + 0.20 * features.mood_party
            + 0.15 * features.valence_happy;
        let lowkey_score = 0.40 * features.mood_relaxed
            + 0.25 * features.mood_sad
            + 0.20 * features.acousticness
            + 0.15 * (1.0 - features.energy);
        if upbeat_score >= 0.62 && upbeat_score > lowkey_score + 0.10 {
            return EnergyVibe::Upbeat;
        }
        if lowkey_score >= 0.56 && lowkey_score > upbeat_score + 0.08 {
            return EnergyVibe::Lowkey;
        }
    }

    let combined = collect_lowercase_text(tags, title);
    if contains_any(
        &combined,
        &[
            "instrumental",
            "classical",
            "piano",
            "soundtrack",
            "score",
            "study",
            "focus",
            "concentration",
            "orchestral",
        ],
    ) {
        return EnergyVibe::Focus;
    }
    if contains_any(
        &combined,
        &[
            "lo-fi",
            "lofi",
            "ambient",
            "chill",
            "acoustic",
            "sad",
            "ballad",
            "sleep",
            "soft",
            "downtempo",
            "mellow",
            "ghazal",
            "indian folk",
            "sufi",
            "indie folk",
            "singer-songwriter",
        ],
    ) {
        return EnergyVibe::Lowkey;
    }
    if contains_any(
        &combined,
        &[
            "dance",
            "edm",
            "party",
            "workout",
            "gym",
            "punk",
            "reggaeton",
            "house",
            "techno",
            "hip-hop",
            "hip hop",
            "pop",
            "k-pop",
            "bhangra",
            "funk",
            "disco",
        ],
    ) {
        return EnergyVibe::Upbeat;
    }

    EnergyVibe::Balanced
}

/// Detects a track's language code (`"en"`, `"hi"`, `"ja"`, etc.).
///
/// Order of trust:
/// 1. Explicit ISO code from MusicBrainz / metadata.
/// 2. Writing script (Unicode range) in the title or artist names.
/// 3. Genre / tag clues like `"bollywood"`, `"k-pop"`, or `"reggaeton"`.
/// 4. Safe fallback to `"en"`.
pub fn detect_language(
    explicit_code: Option<&str>,
    title: &str,
    artists: &[String],
    tags: &[String],
) -> String {
    if let Some(raw_code) = explicit_code {
        if let Some(normalized) = normalize_language_code(raw_code) {
            return normalized;
        }
    }

    if let Some(script_language) = detect_language_from_script(title, artists) {
        return script_language.to_string();
    }

    let combined_tags = tags.join(" ").to_ascii_lowercase();
    if contains_any(
        &combined_tags,
        &["punjabi", "punjabi pop", "bhangra", "modern punjab"],
    ) {
        return "pa".to_string();
    }
    if contains_any(
        &combined_tags,
        &[
            "bollywood",
            "hindi",
            "hindustani",
            "desi",
            "indian",
            "indian pop",
            "indian folk",
            "indipop",
            "sufi",
            "ghazal",
            "qawwali",
            "filmi",
        ],
    ) {
        return "hi".to_string();
    }
    if contains_any(&combined_tags, &["tamil", "kollywood"]) {
        return "ta".to_string();
    }
    if contains_any(&combined_tags, &["telugu", "tollywood"]) {
        return "te".to_string();
    }
    if contains_any(&combined_tags, &["bengali", "rabindra"]) {
        return "bn".to_string();
    }
    if contains_any(
        &combined_tags,
        &["j-pop", "jpop", "j-rock", "anime", "japanese", "city pop"],
    ) {
        return "ja".to_string();
    }
    if contains_any(&combined_tags, &["k-pop", "kpop", "korean", "k-rnb"]) {
        return "ko".to_string();
    }
    if contains_any(
        &combined_tags,
        &[
            "reggaeton",
            "latin",
            "salsa",
            "bachata",
            "spanish",
            "urbano",
        ],
    ) {
        return "es".to_string();
    }
    if contains_any(&combined_tags, &["french", "chanson", "francophone"]) {
        return "fr".to_string();
    }
    if contains_any(&combined_tags, &["german", "deutsch", "krautrock"]) {
        return "de".to_string();
    }
    if contains_any(
        &combined_tags,
        &["bossa nova", "mpb", "brazilian", "sertanejo", "portuguese"],
    ) {
        return "pt".to_string();
    }
    if contains_any(
        &combined_tags,
        &["mandopop", "cantopop", "c-pop", "chinese"],
    ) {
        return "zh".to_string();
    }
    if contains_any(&combined_tags, &["arabic", "khaleeji", "dabke"]) {
        return "ar".to_string();
    }
    if contains_any(&combined_tags, &["russian", "post-punk russia"]) {
        return "ru".to_string();
    }

    if let Some(romanized_lang) = detect_language_from_romanized_text(title, artists) {
        return romanized_lang.to_string();
    }

    "en".to_string()
}

fn detect_language_from_romanized_text(title: &str, artists: &[String]) -> Option<&'static str> {
    const PUNJABI_MARKERS: &[&str] = &[
        "parshawan",
        "waalian",
        "morni",
        "gabhru",
        "gabru",
        "sohniye",
        "beriaan",
        "noormahal",
        "asle",
        "daaru",
        "bhangra",
        "punjabi",
        "munde",
        "patiala",
        "diljit",
        "harnoor",
        "harhnoor",
        "aujla",
        "dhillon",
        "shubh",
        "sukhmani",
        "sidhu",
        "moosewala",
        "gurlez",
        "chani",
        "nattan",
        "tarsem",
        "jassar",
        "ammy",
        "virk",
        "satinder",
        "sartaaj",
    ];
    const HINDI_MARKERS: &[&str] = &[
        "tum",
        "mere",
        "mera",
        "meri",
        "tera",
        "teri",
        "tere",
        "pyaar",
        "pyar",
        "ishq",
        "mohabbat",
        "yaar",
        "yaara",
        "kaafi",
        "khat",
        "channa",
        "raanjhana",
        "khuda",
        "humsafar",
        "zindagi",
        "aankhon",
        "naina",
        "faya",
        "nautanki",
        "baatein",
        "dhadkan",
        "saathiya",
        "sanam",
        "deewana",
        "aashiqui",
        "raataan",
        "lambiyan",
        "kesariya",
        "kabira",
        "shayad",
        "ghazal",
        "arijit",
        "rahman",
        "khurrana",
        "shreya",
        "ghoshal",
        "pritam",
        "trivedi",
        "jubin",
        "atif",
        "aslam",
        "darshan",
        "raval",
        "prateek",
        "kuhad",
        "anuv",
        "jain",
        "navjot",
        "ahuja",
        "niyam",
        "mohit",
        "chauhan",
        "javed",
        "ali",
        "sunidhi",
        "sonu",
        "nigam",
        "vishal",
        "shekhar",
        "mithoon",
    ];
    const HINGLISH_FUNCTION_WORDS: &[&str] = &[
        "se", "tak", "liye", "ho", "hai", "hain", "ki", "ka", "ke", "dil", "raat", "pal", "hum",
        "tu", "mein", "main", "kuch", "kaise", "kabhi", "bhi", "nahi", "tere", "tujhe", "mujhe",
    ];

    let mut sample = String::from(title);
    for artist in artists {
        sample.push(' ');
        sample.push_str(artist);
    }

    let mut function_word_hits = 0_usize;
    for token in sample
        .split(|character: char| !character.is_ascii_alphabetic())
        .filter(|part| !part.is_empty())
    {
        let lowered = token.to_ascii_lowercase();
        if PUNJABI_MARKERS.contains(&lowered.as_str()) {
            return Some("pa");
        }
        if HINDI_MARKERS.contains(&lowered.as_str()) {
            return Some("hi");
        }
        if HINGLISH_FUNCTION_WORDS.contains(&lowered.as_str()) {
            function_word_hits += 1;
        }
    }

    if function_word_hits >= 2 {
        return Some("hi");
    }
    None
}

fn detect_language_from_script(title: &str, artists: &[String]) -> Option<&'static str> {
    let mut sample = String::from(title);
    for artist in artists {
        sample.push(' ');
        sample.push_str(artist);
    }

    let mut saw_cjk_ideograph = false;
    for character in sample.chars() {
        let code = character as u32;
        if (0x0900..=0x097F).contains(&code) {
            return Some("hi");
        }
        if (0x0A00..=0x0A7F).contains(&code) {
            return Some("pa");
        }
        if (0x0B80..=0x0BFF).contains(&code) {
            return Some("ta");
        }
        if (0x0C00..=0x0C7F).contains(&code) {
            return Some("te");
        }
        if (0x0980..=0x09FF).contains(&code) {
            return Some("bn");
        }
        if (0x3040..=0x30FF).contains(&code) {
            return Some("ja");
        }
        if (0xAC00..=0xD7AF).contains(&code) || (0x1100..=0x11FF).contains(&code) {
            return Some("ko");
        }
        if (0x0600..=0x06FF).contains(&code) {
            return Some("ar");
        }
        if (0x0400..=0x04FF).contains(&code) {
            return Some("ru");
        }
        if (0x4E00..=0x9FFF).contains(&code) {
            saw_cjk_ideograph = true;
        }
    }
    if saw_cjk_ideograph {
        return Some("zh");
    }
    None
}

fn collect_lowercase_text(tags: &[String], title: &str) -> String {
    let mut combined = tags.join(" ");
    combined.push(' ');
    combined.push_str(title);
    combined.to_ascii_lowercase()
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}
