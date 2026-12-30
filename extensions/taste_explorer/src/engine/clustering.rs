//! Blending multiple taste profiles and clustering them with K-Means++.
//!
//! Real listeners rarely fit into a single box. For example, on a Friday
//! evening you might want a blend of:
//! - Your **Evening** profile (`time:evening`)
//! - Your **Weekend** profile (`day:weekend`)
//! - An **Upbeat** vibe (`vibe:upbeat`)
//! - A **Language Mix** of English and Hindi (`lang:en`, `lang:hi`)
//!
//! Once we combine those profiles, **Spherical K-Means++** groups the matching
//! tracks into `k` distinct "taste clusters" (sub-vibes). That way, your queue
//! explores *every* side of your mood instead of repeating one narrow sound.

use std::collections::HashMap;

use super::{
    config::{LanguageMode, TasteConfig, TimeContextOverride, VibePreference},
    context::{DayType, EnergyVibe, LocalClock, TimeOfDay},
    features::{
        TrackMetadata, cosine_similarity, embed_track, euclidean_distance_sq, l2_normalize,
        weighted_average,
    },
    profiles::TasteProfileStore,
};

const MAX_KMEANS_ITERATIONS: usize = 15;

/// Optional override used by dynamic playlists (e.g. `"Late Night Lowkey"`).
#[derive(Debug, Clone, Default)]
pub struct BlendOverride {
    pub time_of_day: Option<TimeOfDay>,
    pub day_type: Option<DayType>,
    pub vibe: Option<EnergyVibe>,
    pub language_mode: Option<LanguageMode>,
    pub preferred_languages: Option<Vec<String>>,
    pub forced_tags: Vec<String>,
    pub exploration_ratio: Option<f32>,
    pub seed_tracks: Vec<TrackMetadata>,
    pub seed_dominance: Option<f32>,
}

/// One discovered sub-vibe cluster produced by K-Means++.
#[derive(Debug, Clone)]
pub struct TasteCluster {
    pub cluster_id: usize,
    pub centroid: Vec<f32>,
    pub weight: f32,
    pub seed_tracks: Vec<TrackMetadata>,
    pub dominant_language: String,
    pub dominant_vibe: EnergyVibe,
}

/// Combined taste target and clusters ready to feed into the ranker.
#[derive(Debug, Clone)]
pub struct BlendedTaste {
    pub target_centroid: Vec<f32>,
    pub avoid_centroid: Vec<f32>,
    pub clusters: Vec<TasteCluster>,
    pub target_language_ratios: HashMap<String, f32>,
    pub target_vibe: EnergyVibe,
    pub effective_exploration_ratio: f32,
    pub active_profile_ids: Vec<String>,
    pub requested_tags: Vec<String>,
    pub strict_seed_coherence: bool,
}

/// Combines contextual taste profiles and runs deterministic K-Means++
/// clustering.
pub struct ProfileBlender;

impl ProfileBlender {
    /// Blends the active profiles for `now_secs` (or `explicit_override`) and
    /// partitions their songs into `config.cluster_count` taste clusters.
    pub fn blend_and_cluster(
        store: &TasteProfileStore,
        config: &TasteConfig,
        now_secs: i64,
        explicit_override: Option<BlendOverride>,
    ) -> BlendedTaste {
        let clock = LocalClock::from_unix_seconds(now_secs, config.timezone_offset_minutes);
        let override_cfg = explicit_override.unwrap_or_default();

        let (resolved_time, resolved_day_type) =
            resolve_time_and_day(clock, config.time_context, &override_cfg);
        let effective_exploration_ratio = override_cfg
            .exploration_ratio
            .unwrap_or(config.exploration_ratio)
            .clamp(0.0, 1.0);

        let mut active_profile_ids = Vec::new();
        let mut positive_vectors: Vec<(&[f32], f32)> = Vec::new();
        let mut negative_vectors: Vec<(&[f32], f32)> = Vec::new();
        let mut pooled_tracks: HashMap<String, (TrackMetadata, Vec<f32>, f32)> = HashMap::new();
        let mut seed_embeddings: Vec<Vec<f32>> = Vec::new();

        let strict_seed_coherence =
            override_cfg.seed_dominance.is_some() && !override_cfg.seed_tracks.is_empty();
        let (resolved_vibe, target_language_ratios, requested_tags) = if let Some(raw_dominance) =
            override_cfg.seed_dominance
            && !override_cfg.seed_tracks.is_empty()
        {
            let dominance = raw_dominance.clamp(0.0, 1.0);
            let global_weight = (1.0 - dominance).max(0.0);
            if global_weight > f32::EPSILON {
                add_profile_to_blend(
                    store,
                    "global",
                    global_weight,
                    &mut active_profile_ids,
                    &mut positive_vectors,
                    &mut negative_vectors,
                    &mut pooled_tracks,
                );
                for entry in pooled_tracks.values_mut() {
                    entry.2 = entry.2.min(0.55);
                }
            } else if let Some(global) = store.profile("global") {
                if !global.negative_centroid.is_empty() {
                    negative_vectors.push((global.negative_centroid.as_slice(), 1.0));
                }
            }

            let seed_count = override_cfg.seed_tracks.len();
            let mut seed_lang_counts: HashMap<String, f32> = HashMap::new();
            let mut seed_vibe_counts: HashMap<EnergyVibe, f32> = HashMap::new();
            for (index, seed_track) in override_cfg.seed_tracks.iter().enumerate() {
                let embedding = embed_track(seed_track, config.engine_mode);
                let recency_weight = if seed_count <= 1 {
                    3.5
                } else {
                    let frac = index as f32 / (seed_count - 1) as f32;
                    3.5 - frac * 1.3
                };
                pooled_tracks.insert(
                    seed_track.id.clone(),
                    (seed_track.clone(), embedding.clone(), recency_weight),
                );
                seed_embeddings.push(embedding);
                *seed_lang_counts
                    .entry(seed_track.resolved_language())
                    .or_insert(0.0) += recency_weight;
                *seed_vibe_counts
                    .entry(seed_track.resolved_vibe())
                    .or_insert(0.0) += recency_weight;
            }

            let per_seed_weight = dominance / (seed_embeddings.len() as f32);
            for embedding in &seed_embeddings {
                positive_vectors.push((embedding.as_slice(), per_seed_weight));
            }

            let vibe = override_cfg.vibe.unwrap_or_else(|| {
                seed_vibe_counts
                    .into_iter()
                    .max_by(|left, right| {
                        left.1
                            .partial_cmp(&right.1)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|(vibe, _)| vibe)
                    .unwrap_or(EnergyVibe::Balanced)
            });

            let mut lang_ratios: HashMap<String, f32> = HashMap::new();
            let total_seed_lang: f32 = seed_lang_counts.values().sum();
            if total_seed_lang > f32::EPSILON {
                for (lang, weight) in seed_lang_counts {
                    lang_ratios.insert(lang, weight / total_seed_lang);
                }
            }

            active_profile_ids.push(
                if seed_count == 1 {
                    "seed_radio"
                } else {
                    "queue_seeds"
                }
                .to_string(),
            );
            (vibe, lang_ratios, Vec::new())
        } else {
            let resolved_vibe =
                resolve_vibe(store, config.vibe_preference, resolved_time, &override_cfg);
            let resolved_language_mode = override_cfg.language_mode.unwrap_or(config.language_mode);
            let resolved_languages = resolve_languages(
                store,
                resolved_language_mode,
                override_cfg
                    .preferred_languages
                    .as_deref()
                    .unwrap_or(&config.preferred_languages),
            );

            add_profile_to_blend(
                store,
                &format!("time:{}", resolved_time.key()),
                0.35,
                &mut active_profile_ids,
                &mut positive_vectors,
                &mut negative_vectors,
                &mut pooled_tracks,
            );
            add_profile_to_blend(
                store,
                &format!("day:{}", resolved_day_type.key()),
                0.15,
                &mut active_profile_ids,
                &mut positive_vectors,
                &mut negative_vectors,
                &mut pooled_tracks,
            );
            add_profile_to_blend(
                store,
                &format!("vibe:{}", resolved_vibe.key()),
                0.25,
                &mut active_profile_ids,
                &mut positive_vectors,
                &mut negative_vectors,
                &mut pooled_tracks,
            );

            if resolved_language_mode == LanguageMode::LanguageMix && resolved_languages.len() >= 2
            {
                let per_language_weight = 0.25 / (resolved_languages.len() as f32);
                for language in &resolved_languages {
                    add_profile_to_blend(
                        store,
                        &format!("lang:{language}"),
                        per_language_weight,
                        &mut active_profile_ids,
                        &mut positive_vectors,
                        &mut negative_vectors,
                        &mut pooled_tracks,
                    );
                }
            } else if let Some(primary_language) = resolved_languages.first() {
                add_profile_to_blend(
                    store,
                    &format!("lang:{primary_language}"),
                    0.25,
                    &mut active_profile_ids,
                    &mut positive_vectors,
                    &mut negative_vectors,
                    &mut pooled_tracks,
                );
            }

            if positive_vectors.is_empty() {
                add_profile_to_blend(
                    store,
                    "global",
                    1.0,
                    &mut active_profile_ids,
                    &mut positive_vectors,
                    &mut negative_vectors,
                    &mut pooled_tracks,
                );
            }

            for seed_track in &override_cfg.seed_tracks {
                let embedding = embed_track(seed_track, config.engine_mode);
                pooled_tracks.insert(
                    seed_track.id.clone(),
                    (seed_track.clone(), embedding.clone(), 2.5),
                );
                seed_embeddings.push(embedding);
            }

            let mut requested_tags: Vec<String> = override_cfg
                .forced_tags
                .iter()
                .map(|tag| tag.trim().to_ascii_lowercase())
                .filter(|tag| !tag.is_empty())
                .collect();
            if requested_tags.is_empty() && !config.preferred_genres.is_empty() {
                requested_tags = config.preferred_genres.clone();
            }

            if !requested_tags.is_empty() {
                let synthetic_track = TrackMetadata {
                    id: "__smart_query_anchor__".to_string(),
                    title: requested_tags.join(" "),
                    artists: Vec::new(),
                    album: None,
                    genres: requested_tags.clone(),
                    tags: requested_tags.clone(),
                    year: None,
                    duration_secs: None,
                    language: resolved_languages.first().cloned(),
                    recording_mbid: None,
                    artist_mbid: None,
                    acoustic: None,
                    collaborative_score: 0.9,
                    is_local: false,
                    local_path: None,
                    cover_url: None,
                };
                let synthetic_embedding = embed_track(&synthetic_track, config.engine_mode);
                pooled_tracks.insert(
                    synthetic_track.id.clone(),
                    (synthetic_track, synthetic_embedding.clone(), 2.2),
                );
                seed_embeddings.push(synthetic_embedding);
                active_profile_ids.push(format!("tags:{}", requested_tags.join("+")));
            }

            for embedding in &seed_embeddings {
                positive_vectors.push((embedding.as_slice(), 0.85));
            }

            let target_language_ratios = compute_language_ratios(
                store,
                resolved_language_mode,
                &resolved_languages,
                resolved_time,
            );
            (resolved_vibe, target_language_ratios, requested_tags)
        };

        let target_centroid = weighted_average(&positive_vectors);
        let avoid_centroid = weighted_average(&negative_vectors);

        let track_items: Vec<(TrackMetadata, Vec<f32>, f32)> =
            if override_cfg.seed_dominance.is_some() && !override_cfg.seed_tracks.is_empty() {
                override_cfg
                    .seed_tracks
                    .iter()
                    .zip(seed_embeddings.iter())
                    .enumerate()
                    .map(|(index, (track, embedding))| {
                        let weight = (3.5 - index as f32 * 0.2).max(1.5);
                        (track.clone(), embedding.clone(), weight)
                    })
                    .collect()
            } else {
                pooled_tracks.into_values().collect()
            };
        let clusters = cluster_embeddings(&track_items, config.cluster_count);

        BlendedTaste {
            target_centroid,
            avoid_centroid,
            clusters,
            target_language_ratios,
            target_vibe: resolved_vibe,
            effective_exploration_ratio,
            active_profile_ids,
            requested_tags,
            strict_seed_coherence,
        }
    }
}

/// Groups track embeddings into up to `cluster_count` clusters using
/// deterministic **Spherical K-Means++**.
///
/// Steps:
/// 1. Pick the highest-weight song as the first cluster center.
/// 2. Pick each next center as the song farthest from all existing centers
///    (deterministic K-Means++ spread, so tests are 100% reproducible).
/// 3. Repeat up to 15 times: assign each song to its closest center, then move
///    each center to the normalized average of its assigned songs.
pub fn cluster_embeddings(
    items: &[(TrackMetadata, Vec<f32>, f32)],
    cluster_count: usize,
) -> Vec<TasteCluster> {
    if items.is_empty() || cluster_count == 0 {
        return Vec::new();
    }

    let target_k = cluster_count.min(items.len());
    let mut sorted_indices: Vec<usize> = (0..items.len()).collect();
    sorted_indices.sort_by(|left, right| {
        items[*right]
            .2
            .partial_cmp(&items[*left].2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| items[*left].0.id.cmp(&items[*right].0.id))
    });

    let mut centroids: Vec<Vec<f32>> = Vec::with_capacity(target_k);
    centroids.push(items[sorted_indices[0]].1.clone());

    while centroids.len() < target_k {
        let mut best_index = sorted_indices[0];
        let mut best_score = -1.0_f32;
        for &item_index in &sorted_indices {
            let candidate_vec = &items[item_index].1;
            let min_dist_sq = centroids
                .iter()
                .map(|centroid| euclidean_distance_sq(candidate_vec, centroid))
                .fold(f32::MAX, f32::min);
            let weighted_dist = min_dist_sq * items[item_index].2.max(0.05);
            if weighted_dist > best_score {
                best_score = weighted_dist;
                best_index = item_index;
            }
        }
        centroids.push(items[best_index].1.clone());
    }

    let mut assignments = vec![0_usize; items.len()];
    for _iteration in 0..MAX_KMEANS_ITERATIONS {
        let mut changed = false;
        for (item_index, item) in items.iter().enumerate() {
            let nearest = find_nearest_centroid(&item.1, &centroids);
            if assignments[item_index] != nearest {
                assignments[item_index] = nearest;
                changed = true;
            }
        }

        let dimensions = items[0].1.len();
        let mut sums = vec![vec![0.0_f32; dimensions]; target_k];
        let mut weights = vec![0.0_f32; target_k];

        for (item_index, item) in items.iter().enumerate() {
            let cluster_id = assignments[item_index];
            let weight = item.2.max(0.05);
            weights[cluster_id] += weight;
            for dim in 0..dimensions {
                sums[cluster_id][dim] += item.1[dim] * weight;
            }
        }

        for cluster_id in 0..target_k {
            if weights[cluster_id] > f32::EPSILON {
                l2_normalize(&mut sums[cluster_id]);
                centroids[cluster_id] = sums[cluster_id].clone();
            }
        }

        if !changed {
            break;
        }
    }

    build_clusters_from_assignments(items, &centroids, &assignments)
}

fn add_profile_to_blend<'a>(
    store: &'a TasteProfileStore,
    profile_id: &str,
    weight: f32,
    active_profile_ids: &mut Vec<String>,
    positive_vectors: &mut Vec<(&'a [f32], f32)>,
    negative_vectors: &mut Vec<(&'a [f32], f32)>,
    pooled_tracks: &mut HashMap<String, (TrackMetadata, Vec<f32>, f32)>,
) {
    let Some(profile) = store.profile(profile_id) else {
        return;
    };
    active_profile_ids.push(profile_id.to_string());
    if !profile.positive_centroid.is_empty() {
        positive_vectors.push((&profile.positive_centroid, weight));
    }
    if !profile.negative_centroid.is_empty() {
        negative_vectors.push((&profile.negative_centroid, weight));
    }
    for (track, embedding, track_weight) in &profile.positive_tracks {
        let contribution = *track_weight * weight;
        if let Some(existing) = pooled_tracks.get_mut(&track.id) {
            existing.2 += contribution;
        } else {
            pooled_tracks.insert(
                track.id.clone(),
                (track.clone(), embedding.clone(), contribution),
            );
        }
    }
}

fn find_nearest_centroid(vector: &[f32], centroids: &[Vec<f32>]) -> usize {
    let mut best_id = 0_usize;
    let mut best_similarity = f32::MIN;
    for (cluster_id, centroid) in centroids.iter().enumerate() {
        let similarity = cosine_similarity(vector, centroid);
        if similarity > best_similarity {
            best_similarity = similarity;
            best_id = cluster_id;
        }
    }
    best_id
}

fn build_clusters_from_assignments(
    items: &[(TrackMetadata, Vec<f32>, f32)],
    centroids: &[Vec<f32>],
    assignments: &[usize],
) -> Vec<TasteCluster> {
    let mut total_weight = 0.0_f32;
    let mut cluster_members: Vec<Vec<(TrackMetadata, f32)>> = vec![Vec::new(); centroids.len()];

    for (item_index, item) in items.iter().enumerate() {
        let cluster_id = assignments[item_index];
        let weight = item.2.max(0.05);
        total_weight += weight;
        cluster_members[cluster_id].push((item.0.clone(), weight));
    }

    let mut clusters = Vec::new();
    for (cluster_id, mut members) in cluster_members.into_iter().enumerate() {
        if members.is_empty() {
            continue;
        }
        members.sort_by(|left, right| {
            right
                .1
                .partial_cmp(&left.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let cluster_weight_sum: f32 = members.iter().map(|(_, weight)| *weight).sum();
        let normalized_weight = if total_weight > f32::EPSILON {
            cluster_weight_sum / total_weight
        } else {
            1.0 / (centroids.len() as f32)
        };

        let dominant_language = find_dominant_language(&members);
        let dominant_vibe = find_dominant_vibe(&members);
        let seed_tracks: Vec<TrackMetadata> = members
            .into_iter()
            .take(3)
            .map(|(track, _)| track)
            .collect();

        clusters.push(TasteCluster {
            cluster_id,
            centroid: centroids[cluster_id].clone(),
            weight: normalized_weight,
            seed_tracks,
            dominant_language,
            dominant_vibe,
        });
    }

    clusters
}

fn find_dominant_language(members: &[(TrackMetadata, f32)]) -> String {
    let mut counts: HashMap<String, f32> = HashMap::new();
    for (track, weight) in members {
        *counts.entry(track.resolved_language()).or_insert(0.0) += *weight;
    }
    counts
        .into_iter()
        .max_by(|left, right| {
            left.1
                .partial_cmp(&right.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(language, _)| language)
        .unwrap_or_else(|| "en".to_string())
}

fn find_dominant_vibe(members: &[(TrackMetadata, f32)]) -> EnergyVibe {
    let mut counts: HashMap<EnergyVibe, f32> = HashMap::new();
    for (track, weight) in members {
        *counts.entry(track.resolved_vibe()).or_insert(0.0) += *weight;
    }
    counts
        .into_iter()
        .max_by(|left, right| {
            left.1
                .partial_cmp(&right.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(vibe, _)| vibe)
        .unwrap_or(EnergyVibe::Balanced)
}

fn resolve_time_and_day(
    clock: LocalClock,
    time_override: TimeContextOverride,
    explicit: &BlendOverride,
) -> (TimeOfDay, DayType) {
    let (base_time, base_day) = match time_override {
        TimeContextOverride::Auto => (clock.time_of_day, clock.day_type),
        TimeContextOverride::EarlyMorning => (TimeOfDay::EarlyMorning, clock.day_type),
        TimeContextOverride::Morning => (TimeOfDay::Morning, clock.day_type),
        TimeContextOverride::Afternoon => (TimeOfDay::Afternoon, clock.day_type),
        TimeContextOverride::Evening => (TimeOfDay::Evening, clock.day_type),
        TimeContextOverride::LateNight => (TimeOfDay::LateNight, clock.day_type),
        TimeContextOverride::WeekendParty => (TimeOfDay::LateNight, DayType::Weekend),
        TimeContextOverride::WeekdayFocus => (TimeOfDay::Afternoon, DayType::Weekday),
    };
    (
        explicit.time_of_day.unwrap_or(base_time),
        explicit.day_type.unwrap_or(base_day),
    )
}

fn resolve_vibe(
    store: &TasteProfileStore,
    preference: VibePreference,
    time_of_day: TimeOfDay,
    explicit: &BlendOverride,
) -> EnergyVibe {
    if let Some(forced) = explicit.vibe {
        return forced;
    }
    match preference {
        VibePreference::Upbeat => EnergyVibe::Upbeat,
        VibePreference::Balanced => EnergyVibe::Balanced,
        VibePreference::Lowkey => EnergyVibe::Lowkey,
        VibePreference::Focus => EnergyVibe::Focus,
        VibePreference::Auto => {
            if let Some(time_profile) = store.profile(&format!("time:{}", time_of_day.key())) {
                if let Some((top_track, _, _)) = time_profile.positive_tracks.first() {
                    return top_track.resolved_vibe();
                }
            }
            match time_of_day {
                TimeOfDay::Morning => EnergyVibe::Upbeat,
                TimeOfDay::Afternoon => EnergyVibe::Focus,
                TimeOfDay::LateNight => EnergyVibe::Lowkey,
                _ => EnergyVibe::Balanced,
            }
        }
    }
}

fn resolve_languages(
    store: &TasteProfileStore,
    mode: LanguageMode,
    preferred: &[String],
) -> Vec<String> {
    if !preferred.is_empty() {
        return match mode {
            LanguageMode::SingleLanguage => vec![preferred[0].clone()],
            LanguageMode::LanguageMix | LanguageMode::Auto => preferred.to_vec(),
        };
    }

    let top = store.top_languages(3);
    if top.is_empty() {
        return vec!["en".to_string()];
    }
    match mode {
        LanguageMode::SingleLanguage => vec![top[0].0.clone()],
        LanguageMode::LanguageMix | LanguageMode::Auto => {
            top.into_iter().map(|(language, _)| language).collect()
        }
    }
}

fn compute_language_ratios(
    store: &TasteProfileStore,
    mode: LanguageMode,
    languages: &[String],
    time_of_day: TimeOfDay,
) -> HashMap<String, f32> {
    let mut ratios = HashMap::new();
    if languages.is_empty() {
        return ratios;
    }

    if mode == LanguageMode::SingleLanguage {
        ratios.insert(languages[0].clone(), 1.0);
        return ratios;
    }

    if mode == LanguageMode::LanguageMix {
        let share = 1.0 / (languages.len() as f32);
        for language in languages {
            ratios.insert(language.clone(), share);
        }
        return ratios;
    }

    let source_weights = store
        .profile(&format!("time:{}", time_of_day.key()))
        .or_else(|| store.profile("global"))
        .map(|profile| &profile.language_weights);

    let Some(weights) = source_weights else {
        ratios.insert(languages[0].clone(), 1.0);
        return ratios;
    };
    let total: f32 = weights.values().sum();
    if total <= f32::EPSILON {
        ratios.insert(languages[0].clone(), 1.0);
        return ratios;
    }
    for (language, weight) in weights {
        ratios.insert(language.clone(), weight / total);
    }
    ratios
}
