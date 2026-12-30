//! Ranking, discovery exploration, language-mix balancing, and MMR diversity.
//!
//! Finding songs that *match* your taste is easy — the hard part is avoiding
//! boring repeats. Like Spotify's Discover Weekly, this ranker uses:
//! 1. **Cluster similarity** — match the sub-vibes we clustered earlier.
//! 2. **Skip penalty** — push away from your skipped-songs centroid.
//! 3. **Exploration bonus** — reward artists and tracks you haven't heard yet.
//! 4. **Maximal Marginal Relevance (MMR)** — pick songs that are both relevant
//!    AND different from songs we already picked for this queue.
//! 5. **Language-mix balancing** — keep a multi-language mix (for example
//!    English + Hindi) evenly represented instead of letting one dominate.

use std::collections::{HashMap, HashSet};

use super::{
    clustering::BlendedTaste,
    config::EngineMode,
    features::{TrackMetadata, cosine_similarity, embed_track},
    profiles::TasteProfileStore,
};

/// Where a candidate song came from before ranking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CandidateSource {
    ListenBrainzSimilarRecording,
    ListenBrainzSimilarArtist,
    LocalLibrary,
}

impl CandidateSource {
    fn label(self) -> &'static str {
        match self {
            CandidateSource::ListenBrainzSimilarRecording => "ListenBrainz Track Graph",
            CandidateSource::ListenBrainzSimilarArtist => "ListenBrainz Artist Graph",
            CandidateSource::LocalLibrary => "Local Library",
        }
    }
}

/// A song being evaluated for inclusion in the queue or playlist.
#[derive(Debug, Clone)]
pub struct CandidateTrack {
    pub metadata: TrackMetadata,
    pub source: CandidateSource,
    pub collaborative_score: f32,
}

/// Final ranked track along with a plain-English reason explaining why it won.
#[derive(Debug, Clone)]
pub struct RankedRecommendation {
    pub metadata: TrackMetadata,
    pub final_score: f32,
    pub assigned_cluster: usize,
    pub reason: String,
}

struct ScoredCandidate {
    candidate: CandidateTrack,
    embedding: Vec<f32>,
    base_score: f32,
    assigned_cluster: usize,
    language: String,
    artist_key: String,
    is_new_artist: bool,
}

/// Scores, balances across clusters & languages, and selects top `limit`
/// tracks.
pub fn rank_and_select(
    candidates: Vec<CandidateTrack>,
    blended: &BlendedTaste,
    store: &TasteProfileStore,
    engine_mode: EngineMode,
    limit: usize,
) -> Vec<RankedRecommendation> {
    if candidates.is_empty() || limit == 0 {
        return Vec::new();
    }

    let heard_ids = store.heard_track_ids();
    let heard_artists = store.heard_artists();
    let exploration = blended.effective_exploration_ratio.clamp(0.0, 1.0);
    let diversity_weight = if blended.strict_seed_coherence {
        (0.12 + 0.10 * exploration).min(0.22)
    } else {
        0.25 + 0.35 * exploration
    };

    let mut unique_keys: HashSet<String> = HashSet::new();
    let mut pool: Vec<ScoredCandidate> = Vec::new();
    let mut cluster_sims: Vec<f32> = Vec::new();
    let mut lang_affinities: Vec<f32> = Vec::new();

    for candidate in candidates {
        let dedup_key = candidate_dedup_key(&candidate.metadata);
        if !unique_keys.insert(dedup_key) {
            continue;
        }

        let embedding = embed_track(&candidate.metadata, engine_mode);
        let (assigned_cluster, cluster_sim) = best_cluster_match(&embedding, blended);
        let global_sim = cosine_similarity(&embedding, &blended.target_centroid);
        let avoid_sim = cosine_similarity(&embedding, &blended.avoid_centroid).max(0.0);

        let vibe = candidate.metadata.resolved_vibe();
        let vibe_bonus = if vibe == blended.target_vibe {
            1.0
        } else {
            0.25
        };

        let language = candidate.metadata.resolved_language();
        let language_aff = language_affinity(&language, &blended.target_language_ratios);
        let artist_key = candidate.metadata.primary_artist_key();
        let is_new_track = !heard_ids.contains(&candidate.metadata.id);
        let is_new_artist = !artist_key.is_empty() && !heard_artists.contains(&artist_key);
        let collab = candidate.collaborative_score.clamp(0.0, 1.0);

        let base_score = if blended.strict_seed_coherence {
            let sim_gate = cluster_sim.max(0.0);
            let exploration_bonus = if is_new_artist {
                0.10 * exploration * sim_gate
            } else if is_new_track {
                0.06 * exploration * sim_gate
            } else {
                -0.08 * exploration
            };
            let lang_term = if language_aff < 0.0 {
                -0.38
            } else {
                0.18 * language_aff
            };
            0.52 * cluster_sim
                + 0.16 * global_sim
                + 0.14 * collab
                + 0.10 * vibe_bonus
                + lang_term
                - 0.35 * avoid_sim
                + exploration_bonus
        } else {
            let language_bonus = blended
                .target_language_ratios
                .get(&language)
                .copied()
                .unwrap_or(0.0);
            let exploration_bonus = if is_new_artist {
                0.24 * exploration
            } else if is_new_track {
                0.12 * exploration
            } else {
                -0.18 * exploration
            };
            0.45 * cluster_sim
                + 0.20 * global_sim
                + 0.20 * collab
                + 0.10 * vibe_bonus
                + 0.05 * language_bonus
                - 0.35 * avoid_sim
                + exploration_bonus
        };

        cluster_sims.push(cluster_sim);
        lang_affinities.push(language_aff);
        pool.push(ScoredCandidate {
            candidate,
            embedding,
            base_score,
            assigned_cluster,
            language,
            artist_key,
            is_new_artist,
        });
    }

    if blended.strict_seed_coherence {
        let min_coherent = limit.min(6);
        let coherent_count = cluster_sims
            .iter()
            .zip(lang_affinities.iter())
            .filter(|(sim, aff)| **sim >= 0.45 && **aff >= 0.0)
            .count();
        if coherent_count >= min_coherent {
            let mut filtered = Vec::with_capacity(pool.len());
            for ((item, sim), aff) in pool
                .into_iter()
                .zip(cluster_sims.into_iter())
                .zip(lang_affinities.into_iter())
            {
                let is_outlier = sim < 0.35 || (aff < 0.0 && sim < 0.70);
                if !is_outlier {
                    filtered.push(item);
                }
            }
            pool = filtered;
        }
    }

    select_with_mmr(pool, blended, diversity_weight, limit)
}

fn language_affinity(candidate_lang: &str, target_ratios: &HashMap<String, f32>) -> f32 {
    if target_ratios.is_empty() {
        return 0.0;
    }
    if let Some(&ratio) = target_ratios.get(candidate_lang)
        && ratio > 0.0
    {
        return ratio;
    }
    if (candidate_lang == "hi" && target_ratios.contains_key("pa"))
        || (candidate_lang == "pa" && target_ratios.contains_key("hi"))
    {
        return 0.45;
    }
    -1.0
}

fn select_with_mmr(
    mut pool: Vec<ScoredCandidate>,
    blended: &BlendedTaste,
    diversity_weight: f32,
    limit: usize,
) -> Vec<RankedRecommendation> {
    let target_count = limit.min(pool.len());
    let mut selected: Vec<RankedRecommendation> = Vec::with_capacity(target_count);
    let mut selected_embeddings: Vec<Vec<f32>> = Vec::with_capacity(target_count);
    let mut selected_languages: HashMap<String, usize> = HashMap::new();
    let mut recent_artists: Vec<String> = Vec::new();
    let mut cluster_counts: HashMap<usize, usize> = HashMap::new();

    for step in 0..target_count {
        let mut best_idx = 0_usize;
        let mut best_mmr = f32::NEG_INFINITY;

        for (index, item) in pool.iter().enumerate() {
            let max_sim = selected_embeddings
                .iter()
                .map(|chosen| cosine_similarity(&item.embedding, chosen))
                .fold(0.0_f32, f32::max);

            let mmr_core = (1.0 - diversity_weight) * item.base_score - diversity_weight * max_sim;
            let artist_penalty = recent_artist_penalty(&item.artist_key, &recent_artists);
            let language_boost = language_balance_boost(
                &item.language,
                step,
                &selected_languages,
                &blended.target_language_ratios,
            );
            let cluster_boost = cluster_balance_boost(
                item.assigned_cluster,
                step,
                &cluster_counts,
                &blended.clusters,
            );
            let combined = mmr_core + language_boost + cluster_boost - artist_penalty;

            if combined > best_mmr {
                best_mmr = combined;
                best_idx = index;
            }
        }

        let winner = pool.swap_remove(best_idx);
        *selected_languages
            .entry(winner.language.clone())
            .or_insert(0) += 1;
        *cluster_counts.entry(winner.assigned_cluster).or_insert(0) += 1;
        if !winner.artist_key.is_empty() {
            recent_artists.push(winner.artist_key.clone());
            if recent_artists.len() > 3 {
                recent_artists.remove(0);
            }
        }
        selected_embeddings.push(winner.embedding);

        let discovery_label = if winner.is_new_artist {
            "New Artist Discovery"
        } else {
            winner.candidate.source.label()
        };
        let reason = format!(
            "Cluster {} · {} · {} · {}",
            winner.assigned_cluster + 1,
            winner.candidate.metadata.resolved_vibe().label(),
            winner.language,
            discovery_label
        );
        selected.push(RankedRecommendation {
            metadata: winner.candidate.metadata,
            final_score: best_mmr,
            assigned_cluster: winner.assigned_cluster,
            reason,
        });
    }

    selected
}

fn best_cluster_match(embedding: &[f32], blended: &BlendedTaste) -> (usize, f32) {
    if blended.clusters.is_empty() {
        return (0, cosine_similarity(embedding, &blended.target_centroid));
    }
    let mut best_cluster = blended.clusters[0].cluster_id;
    let mut best_sim = f32::NEG_INFINITY;
    for cluster in &blended.clusters {
        let similarity = cosine_similarity(embedding, &cluster.centroid);
        if similarity > best_sim {
            best_sim = similarity;
            best_cluster = cluster.cluster_id;
        }
    }
    (best_cluster, best_sim)
}

fn recent_artist_penalty(artist_key: &str, recent_artists: &[String]) -> f32 {
    if artist_key.is_empty() {
        return 0.0;
    }
    if recent_artists.iter().any(|recent| recent == artist_key) {
        return 0.35;
    }
    0.0
}

fn language_balance_boost(
    language: &str,
    step: usize,
    selected_languages: &HashMap<String, usize>,
    target_ratios: &HashMap<String, f32>,
) -> f32 {
    let Some(&target_ratio) = target_ratios.get(language) else {
        return 0.0;
    };
    let expected_so_far = target_ratio * ((step + 1) as f32);
    let actual_so_far = selected_languages.get(language).copied().unwrap_or(0) as f32;
    let deficit = expected_so_far - actual_so_far;
    if deficit > 0.0 {
        return (deficit * 0.28).min(0.35);
    }
    0.0
}

fn cluster_balance_boost(
    cluster_id: usize,
    step: usize,
    cluster_counts: &HashMap<usize, usize>,
    clusters: &[super::clustering::TasteCluster],
) -> f32 {
    if clusters.len() <= 1 {
        return 0.0;
    }
    let Some(cluster) = clusters.iter().find(|entry| entry.cluster_id == cluster_id) else {
        return 0.0;
    };
    let expected = cluster.weight * ((step + 1) as f32);
    let actual = cluster_counts.get(&cluster_id).copied().unwrap_or(0) as f32;
    let deficit = expected - actual;
    if deficit > 0.0 {
        return (deficit * 0.12).min(0.16);
    }
    0.0
}

fn candidate_dedup_key(track: &TrackMetadata) -> String {
    if let Some(mbid) = &track.recording_mbid {
        if !mbid.is_empty() {
            return format!("mbid:{mbid}");
        }
    }
    format!(
        "{}::{}",
        track.primary_artist_key(),
        track.title.trim().to_ascii_lowercase()
    )
}
