use songs_proto::moosync::types::Playlist;
use taste_explorer_engine::{
    clustering::BlendOverride,
    config::{LanguageMode, TasteConfig},
    context::{DayType, EnergyVibe, LocalClock, TimeOfDay},
};

pub const TASTE_MIX_PREFIX: &str = "moosync_taste:";

pub const PLAYLIST_RIGHT_NOW: &str = "taste_right_now";
pub const PLAYLIST_MORNING_UPBEAT: &str = "taste_morning_upbeat";
pub const PLAYLIST_WEEKDAY_FOCUS: &str = "taste_weekday_focus";
pub const PLAYLIST_AFTERNOON_FOCUS: &str = "taste_afternoon_focus";
pub const PLAYLIST_AFTERNOON_GROOVE: &str = "taste_afternoon_groove";
pub const PLAYLIST_EVENING_GROOVE: &str = "taste_evening_groove";
pub const PLAYLIST_EVENING_LOWKEY: &str = "taste_evening_lowkey";
pub const PLAYLIST_LATE_NIGHT_LOWKEY: &str = "taste_late_night_lowkey";
pub const PLAYLIST_MIDNIGHT_FOCUS: &str = "taste_midnight_focus";
pub const PLAYLIST_WEEKEND_UPBEAT: &str = "taste_weekend_upbeat";
pub const PLAYLIST_WEEKEND_CHILL: &str = "taste_weekend_chill";
pub const PLAYLIST_WEEKEND_ENERGY: &str = "taste_weekend_energy";
pub const PLAYLIST_LANGUAGE_MIX: &str = "taste_language_mix";
pub const PLAYLIST_DISCOVERY_WEEKLY: &str = "taste_discovery_radar";

struct PlaylistPreset {
    id: &'static str,
    name: &'static str,
    description: &'static str,
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn is_taste_mix_playlist_id(playlist_id: Option<&str>) -> bool {
    playlist_id.is_some_and(|id| id.starts_with(TASTE_MIX_PREFIX))
}

#[tracing::instrument(level = "debug", skip_all)]
fn preset_for_id(id: &str) -> PlaylistPreset {
    match id {
        PLAYLIST_MORNING_UPBEAT => PlaylistPreset {
            id: PLAYLIST_MORNING_UPBEAT,
            name: "Taste Mix · Morning Upbeat",
            description: "Bright, energetic clusters shaped from your morning listening profile.",
        },
        PLAYLIST_WEEKDAY_FOCUS => PlaylistPreset {
            id: PLAYLIST_WEEKDAY_FOCUS,
            name: "Taste Mix · Weekday Focus",
            description: "Steady, low-distraction instrumental and focus clusters for your workday.",
        },
        PLAYLIST_AFTERNOON_FOCUS => PlaylistPreset {
            id: PLAYLIST_AFTERNOON_FOCUS,
            name: "Taste Mix · Afternoon Focus",
            description: "Calm, rhythmic tracks tuned for deep afternoon concentration.",
        },
        PLAYLIST_AFTERNOON_GROOVE => PlaylistPreset {
            id: PLAYLIST_AFTERNOON_GROOVE,
            name: "Taste Mix · Afternoon Groove",
            description: "Balanced daytime groove blending familiar favorites with fresh picks.",
        },
        PLAYLIST_EVENING_GROOVE => PlaylistPreset {
            id: PLAYLIST_EVENING_GROOVE,
            name: "Taste Mix · Evening Groove",
            description: "Balanced evening mix blending familiar favorites with fresh artists.",
        },
        PLAYLIST_EVENING_LOWKEY => PlaylistPreset {
            id: PLAYLIST_EVENING_LOWKEY,
            name: "Taste Mix · Evening Unwind",
            description: "Warm, lowkey tracks to ease out of the day.",
        },
        PLAYLIST_LATE_NIGHT_LOWKEY => PlaylistPreset {
            id: PLAYLIST_LATE_NIGHT_LOWKEY,
            name: "Taste Mix · Late Night Lowkey",
            description: "Calm, ambient, and chill clusters tailored for late-night wind-down.",
        },
        PLAYLIST_MIDNIGHT_FOCUS => PlaylistPreset {
            id: PLAYLIST_MIDNIGHT_FOCUS,
            name: "Taste Mix · Midnight Focus",
            description: "Quiet, atmospheric focus tracks for late-night work or reading.",
        },
        PLAYLIST_WEEKEND_UPBEAT => PlaylistPreset {
            id: PLAYLIST_WEEKEND_UPBEAT,
            name: "Taste Mix · Weekend Upbeat",
            description: "High-energy daytime picks shaped for weekends.",
        },
        PLAYLIST_WEEKEND_CHILL => PlaylistPreset {
            id: PLAYLIST_WEEKEND_CHILL,
            name: "Taste Mix · Weekend Chill",
            description: "Easygoing lowkey tracks for a slow weekend afternoon.",
        },
        PLAYLIST_WEEKEND_ENERGY => PlaylistPreset {
            id: PLAYLIST_WEEKEND_ENERGY,
            name: "Taste Mix · Weekend Energy",
            description: "Upbeat weekend night clusters blended for maximum energy and variety.",
        },
        PLAYLIST_LANGUAGE_MIX => PlaylistPreset {
            id: PLAYLIST_LANGUAGE_MIX,
            name: "Taste Mix · Language Blend",
            description: "Evenly weaves your preferred (or top) languages into one cohesive queue.",
        },
        PLAYLIST_DISCOVERY_WEEKLY => PlaylistPreset {
            id: PLAYLIST_DISCOVERY_WEEKLY,
            name: "Taste Mix · Discovery Weekly",
            description: "High-exploration mix that prioritizes brand-new artists across your clusters.",
        },
        _ => PlaylistPreset {
            id: PLAYLIST_RIGHT_NOW,
            name: "Taste Mix · Right Now",
            description: "Auto-blends your current time of day, day of week, vibe, and language habits.",
        },
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn suggested_ids_for_clock(clock: LocalClock) -> [&'static str; 3] {
    match (clock.day_type, clock.time_of_day) {
        (DayType::Weekday, TimeOfDay::EarlyMorning | TimeOfDay::Morning) => [
            PLAYLIST_MORNING_UPBEAT,
            PLAYLIST_WEEKDAY_FOCUS,
            PLAYLIST_LANGUAGE_MIX,
        ],
        (DayType::Weekday, TimeOfDay::Afternoon) => [
            PLAYLIST_AFTERNOON_FOCUS,
            PLAYLIST_AFTERNOON_GROOVE,
            PLAYLIST_DISCOVERY_WEEKLY,
        ],
        (DayType::Weekday, TimeOfDay::Evening) => [
            PLAYLIST_EVENING_GROOVE,
            PLAYLIST_EVENING_LOWKEY,
            PLAYLIST_LANGUAGE_MIX,
        ],
        (DayType::Weekday, TimeOfDay::LateNight) => [
            PLAYLIST_LATE_NIGHT_LOWKEY,
            PLAYLIST_MIDNIGHT_FOCUS,
            PLAYLIST_DISCOVERY_WEEKLY,
        ],
        (DayType::Weekend, TimeOfDay::EarlyMorning | TimeOfDay::Morning | TimeOfDay::Afternoon) => {
            [
                PLAYLIST_WEEKEND_UPBEAT,
                PLAYLIST_WEEKEND_CHILL,
                PLAYLIST_LANGUAGE_MIX,
            ]
        }
        (DayType::Weekend, TimeOfDay::Evening | TimeOfDay::LateNight) => [
            PLAYLIST_WEEKEND_ENERGY,
            PLAYLIST_LATE_NIGHT_LOWKEY,
            PLAYLIST_DISCOVERY_WEEKLY,
        ],
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn build_playlist_list(config: &TasteConfig, now_secs: i64) -> Vec<Playlist> {
    let clock = LocalClock::from_unix_seconds(now_secs, config.timezone_offset_minutes);
    let count = config.playlist_size as f64;
    suggested_ids_for_clock(clock)
        .into_iter()
        .map(|id| {
            let preset = preset_for_id(id);
            Playlist {
                playlist_id: Some(format!("{TASTE_MIX_PREFIX}{}", preset.id)),
                playlist_name: preset.name.to_string(),
                playlist_desc: Some(preset.description.to_string()),
                playlist_song_count: count,
                library_item: Some(false),
                extension: None,
                ..Default::default()
            }
        })
        .collect()
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn resolve_blend_override(playlist_id: &str) -> Option<BlendOverride> {
    let raw_id = playlist_id.strip_prefix(TASTE_MIX_PREFIX)?;
    match raw_id {
        PLAYLIST_RIGHT_NOW => Some(BlendOverride::default()),
        PLAYLIST_MORNING_UPBEAT => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::Morning),
            vibe: Some(EnergyVibe::Upbeat),
            ..BlendOverride::default()
        }),
        PLAYLIST_WEEKDAY_FOCUS => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::Morning),
            day_type: Some(DayType::Weekday),
            vibe: Some(EnergyVibe::Focus),
            ..BlendOverride::default()
        }),
        PLAYLIST_AFTERNOON_FOCUS => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::Afternoon),
            day_type: Some(DayType::Weekday),
            vibe: Some(EnergyVibe::Focus),
            ..BlendOverride::default()
        }),
        PLAYLIST_AFTERNOON_GROOVE => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::Afternoon),
            day_type: Some(DayType::Weekday),
            vibe: Some(EnergyVibe::Balanced),
            ..BlendOverride::default()
        }),
        PLAYLIST_EVENING_GROOVE => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::Evening),
            vibe: Some(EnergyVibe::Balanced),
            ..BlendOverride::default()
        }),
        PLAYLIST_EVENING_LOWKEY => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::Evening),
            vibe: Some(EnergyVibe::Lowkey),
            ..BlendOverride::default()
        }),
        PLAYLIST_LATE_NIGHT_LOWKEY => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::LateNight),
            vibe: Some(EnergyVibe::Lowkey),
            ..BlendOverride::default()
        }),
        PLAYLIST_MIDNIGHT_FOCUS => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::LateNight),
            day_type: Some(DayType::Weekday),
            vibe: Some(EnergyVibe::Focus),
            ..BlendOverride::default()
        }),
        PLAYLIST_WEEKEND_UPBEAT => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::Afternoon),
            day_type: Some(DayType::Weekend),
            vibe: Some(EnergyVibe::Upbeat),
            ..BlendOverride::default()
        }),
        PLAYLIST_WEEKEND_CHILL => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::Afternoon),
            day_type: Some(DayType::Weekend),
            vibe: Some(EnergyVibe::Lowkey),
            ..BlendOverride::default()
        }),
        PLAYLIST_WEEKEND_ENERGY => Some(BlendOverride {
            time_of_day: Some(TimeOfDay::LateNight),
            day_type: Some(DayType::Weekend),
            vibe: Some(EnergyVibe::Upbeat),
            exploration_ratio: Some(0.55),
            ..BlendOverride::default()
        }),
        PLAYLIST_LANGUAGE_MIX => Some(BlendOverride {
            language_mode: Some(LanguageMode::LanguageMix),
            exploration_ratio: Some(0.55),
            ..BlendOverride::default()
        }),
        PLAYLIST_DISCOVERY_WEEKLY => Some(BlendOverride {
            exploration_ratio: Some(0.82),
            ..BlendOverride::default()
        }),
        _ => None,
    }
}
