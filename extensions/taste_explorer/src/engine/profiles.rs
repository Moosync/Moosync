//! Multiple contextual taste profiles built from your listening history.
//!
//! Instead of smashing your whole library into one average, we maintain
//! separate taste profiles for:
//! - Time of day (`time:morning`, `time:evening`, `time:late_night`, ...)
//! - Day type (`day:weekday`, `day:weekend`) and exact day (`day_name:friday`)
//! - Energy/vibe (`vibe:upbeat`, `vibe:lowkey`, `vibe:focus`, `vibe:balanced`)
//! - Language (`lang:en`, `lang:hi`, `lang:ja`, ...)
//! - Mixed-language listening (`lang_mix:auto`)
//! - Overall baseline (`global`)
//!
//! Each profile tracks what you **finish** (positive centroid) and what you
//! **skip** (negative centroid), with recent plays counting more than old ones.

use std::collections::{HashMap, HashSet};

use super::{
    config::TasteConfig,
    context::{DayOfWeek, DayType, EnergyVibe, LocalClock, TimeOfDay},
    features::{TrackMetadata, embed_track, l2_normalize},
};

const SECONDS_PER_DAY: f32 = 86_400.0;
const RECENCY_DECAY_DAYS: f32 = 30.0;
const MIN_RECENCY_WEIGHT: f32 = 0.20;
const SKIP_WEIGHT: f32 = -0.75;

/// Where a listening session started from (manual choice vs autoplay).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackOrigin {
    Manual,
    Autoplay,
    #[default]
    Unknown,
}

/// One play or skip recorded by Moosync's listening history.
#[derive(Debug, Clone)]
pub struct ListeningEvent {
    pub track: TrackMetadata,
    pub started_at_secs: i64,
    pub listened_secs: f64,
    pub completed: bool,
    pub skipped: bool,
    pub replayed: bool,
    pub origin: PlaybackOrigin,
}

/// Computes a positive or negative learning weight for one listening event.
///
/// - Completed tracks get `+1.0 * recency`
/// - Partial non-skipped listens get `+0.4 * completion_ratio * recency`
/// - Replays (hitting Previous to restart or repeat mode) boost positive weight
///   by `1.4x`
/// - Manual plays get `1.15x` positive weight; autoplay plays get `0.90x`
/// - Early skips get `-0.75 * recency` (and `1.20x` stronger for autoplay
///   skips)
pub fn compute_feedback_weight(event: &ListeningEvent, now_secs: i64) -> f32 {
    let age_secs = (now_secs - event.started_at_secs).max(0) as f32;
    let age_days = age_secs / SECONDS_PER_DAY;
    let recency = (-age_days / RECENCY_DECAY_DAYS)
        .exp()
        .clamp(MIN_RECENCY_WEIGHT, 1.0);

    if event.skipped {
        let origin_mult = if event.origin == PlaybackOrigin::Autoplay {
            1.20
        } else {
            1.0
        };
        return SKIP_WEIGHT * recency * origin_mult;
    }
    let replay_mult = if event.replayed { 1.40 } else { 1.0 };
    let origin_mult = match event.origin {
        PlaybackOrigin::Manual => 1.15,
        PlaybackOrigin::Autoplay => 0.90,
        PlaybackOrigin::Unknown => 1.0,
    };
    if event.completed {
        return recency * replay_mult * origin_mult;
    }

    let duration = event.track.duration_secs.unwrap_or(180.0).max(1.0);
    let completion_ratio = (event.listened_secs / duration).clamp(0.0, 1.0) as f32;
    let base_weight = 0.10 + 0.40 * completion_ratio;
    base_weight * recency * replay_mult * origin_mult
}

/// A single contextual taste profile (for example `"Evening"` or `"Hindi"`).
#[derive(Debug, Clone)]
pub struct TasteProfile {
    pub positive_centroid: Vec<f32>,
    pub negative_centroid: Vec<f32>,
    pub language_weights: HashMap<String, f32>,
    pub positive_tracks: Vec<(TrackMetadata, Vec<f32>, f32)>,
}

/// Temporary helper used while accumulating events into a `TasteProfile`.
struct ProfileAccumulator {
    positive_sum: Vec<f32>,
    negative_sum: Vec<f32>,
    positive_weight_sum: f32,
    negative_weight_sum: f32,
    language_weights: HashMap<String, f32>,
    track_entries: HashMap<String, (TrackMetadata, Vec<f32>, f32)>,
}

impl ProfileAccumulator {
    fn new(dimensions: usize) -> Self {
        Self {
            positive_sum: vec![0.0_f32; dimensions],
            negative_sum: vec![0.0_f32; dimensions],
            positive_weight_sum: 0.0,
            negative_weight_sum: 0.0,
            language_weights: HashMap::new(),
            track_entries: HashMap::new(),
        }
    }

    fn record(&mut self, track: &TrackMetadata, embedding: &[f32], weight: f32, language: &str) {
        if weight >= 0.0 {
            for (sum_value, embed_value) in self.positive_sum.iter_mut().zip(embedding.iter()) {
                *sum_value += embed_value * weight;
            }
            self.positive_weight_sum += weight;
            *self
                .language_weights
                .entry(language.to_string())
                .or_insert(0.0) += weight;

            if let Some(existing) = self.track_entries.get_mut(&track.id) {
                existing.2 += weight;
            } else {
                self.track_entries.insert(
                    track.id.clone(),
                    (track.clone(), embedding.to_vec(), weight),
                );
            }
        } else {
            let penalty = weight.abs();
            for (sum_value, embed_value) in self.negative_sum.iter_mut().zip(embedding.iter()) {
                *sum_value += embed_value * penalty;
            }
            self.negative_weight_sum += penalty;
        }
    }

    fn finish(self) -> TasteProfile {
        let mut positive_centroid = self.positive_sum;
        if self.positive_weight_sum > f32::EPSILON {
            l2_normalize(&mut positive_centroid);
        } else {
            positive_centroid.clear();
        }

        let mut negative_centroid = self.negative_sum;
        if self.negative_weight_sum > f32::EPSILON {
            l2_normalize(&mut negative_centroid);
        } else {
            negative_centroid.clear();
        }

        let mut positive_tracks: Vec<(TrackMetadata, Vec<f32>, f32)> =
            self.track_entries.into_values().collect();
        positive_tracks.sort_by(|left, right| {
            right
                .2
                .partial_cmp(&left.2)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        TasteProfile {
            positive_centroid,
            negative_centroid,
            language_weights: self.language_weights,
            positive_tracks,
        }
    }
}

/// Collection of all contextual taste profiles derived from listening history.
#[derive(Debug, Clone)]
pub struct TasteProfileStore {
    profiles: HashMap<String, TasteProfile>,
    heard_track_ids: HashSet<String>,
    heard_artists: HashSet<String>,
}

impl TasteProfileStore {
    /// Builds all contextual taste profiles from listening history.
    ///
    /// If the user has no listening history yet (Day 1 cold start), we seed the
    /// profiles evenly from `library_fallback` so recommendations still work.
    pub fn build_from_history(
        events: &[ListeningEvent],
        library_fallback: &[TrackMetadata],
        config: &TasteConfig,
        now_secs: i64,
    ) -> Self {
        let mut accumulators: HashMap<String, ProfileAccumulator> = HashMap::new();
        let mut heard_track_ids = HashSet::new();
        let mut heard_artists = HashSet::new();
        let mut distinct_languages = HashSet::new();

        if !events.is_empty() {
            for event in events {
                let embedding = embed_track(&event.track, config.engine_mode);
                let weight = compute_feedback_weight(event, now_secs);
                let clock = LocalClock::from_unix_seconds(
                    event.started_at_secs,
                    config.timezone_offset_minutes,
                );
                let language = event.track.resolved_language();
                let vibe = event.track.resolved_vibe();

                distinct_languages.insert(language.clone());
                heard_track_ids.insert(event.track.id.clone());
                let artist_key = event.track.primary_artist_key();
                if !artist_key.is_empty() {
                    heard_artists.insert(artist_key);
                }

                record_into_profiles(
                    &mut accumulators,
                    &event.track,
                    &embedding,
                    weight,
                    clock.time_of_day,
                    clock.day_type,
                    clock.day_of_week,
                    vibe,
                    &language,
                );
            }
        } else {
            for track in library_fallback {
                let embedding = embed_track(track, config.engine_mode);
                let language = track.resolved_language();
                let vibe = track.resolved_vibe();
                distinct_languages.insert(language.clone());

                add_sample(
                    &mut accumulators,
                    "global",
                    track,
                    &embedding,
                    1.0,
                    &language,
                );
                add_sample(
                    &mut accumulators,
                    &format!("vibe:{}", vibe.key()),
                    track,
                    &embedding,
                    1.0,
                    &language,
                );
                add_sample(
                    &mut accumulators,
                    &format!("lang:{language}"),
                    track,
                    &embedding,
                    1.0,
                    &language,
                );
            }
        }

        // Build the mixed-language profile when the user listens across 2+
        // languages.
        if distinct_languages.len() >= 2 {
            let mut mix_source_events: Vec<(TrackMetadata, Vec<f32>, f32, String)> = Vec::new();
            if let Some(global) = accumulators.get("global") {
                for (track, embedding, weight) in global.track_entries.values() {
                    let language = track.resolved_language();
                    mix_source_events.push((track.clone(), embedding.clone(), *weight, language));
                }
            }
            for (track, embedding, weight, language) in mix_source_events {
                add_sample(
                    &mut accumulators,
                    "lang_mix:auto",
                    &track,
                    &embedding,
                    weight,
                    &language,
                );
            }
        }

        let mut profiles = HashMap::with_capacity(accumulators.len());
        for (id, accumulator) in accumulators {
            profiles.insert(id, accumulator.finish());
        }

        Self {
            profiles,
            heard_track_ids,
            heard_artists,
        }
    }

    /// Looks up a single profile by ID (for example `"time:evening"`).
    pub fn profile(&self, id: &str) -> Option<&TasteProfile> { self.profiles.get(id) }

    /// Returns the top languages from the global profile sorted by weight.
    pub fn top_languages(&self, limit: usize) -> Vec<(String, f32)> {
        let Some(global) = self.profiles.get("global") else {
            return Vec::new();
        };
        let mut items: Vec<(String, f32)> = global
            .language_weights
            .iter()
            .map(|(language, weight)| (language.clone(), *weight))
            .collect();
        items.sort_by(|left, right| {
            right
                .1
                .partial_cmp(&left.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        items.truncate(limit);
        items
    }

    /// Returns track IDs the user has already listened to or skipped.
    pub fn heard_track_ids(&self) -> &HashSet<String> { &self.heard_track_ids }

    /// Returns normalized primary artist names the user already knows.
    pub fn heard_artists(&self) -> &HashSet<String> { &self.heard_artists }
}

fn record_into_profiles(
    accumulators: &mut HashMap<String, ProfileAccumulator>,
    track: &TrackMetadata,
    embedding: &[f32],
    weight: f32,
    time_of_day: TimeOfDay,
    day_type: DayType,
    day_of_week: DayOfWeek,
    vibe: EnergyVibe,
    language: &str,
) {
    add_sample(accumulators, "global", track, embedding, weight, language);
    add_sample(
        accumulators,
        &format!("time:{}", time_of_day.key()),
        track,
        embedding,
        weight,
        language,
    );
    add_sample(
        accumulators,
        &format!("day:{}", day_type.key()),
        track,
        embedding,
        weight,
        language,
    );
    add_sample(
        accumulators,
        &format!("day_name:{}", day_of_week.key()),
        track,
        embedding,
        weight,
        language,
    );
    add_sample(
        accumulators,
        &format!("vibe:{}", vibe.key()),
        track,
        embedding,
        weight,
        language,
    );
    add_sample(
        accumulators,
        &format!("lang:{language}"),
        track,
        embedding,
        weight,
        language,
    );
}

fn add_sample(
    accumulators: &mut HashMap<String, ProfileAccumulator>,
    id: &str,
    track: &TrackMetadata,
    embedding: &[f32],
    weight: f32,
    language: &str,
) {
    let dimensions = embedding.len();
    let entry = accumulators
        .entry(id.to_string())
        .or_insert_with(|| ProfileAccumulator::new(dimensions));
    entry.record(track, embedding, weight, language);
}
