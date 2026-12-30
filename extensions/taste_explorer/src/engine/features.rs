//! Song representations, vector math, and the two ML embedding models.
//!
//! Think of an **embedding** as a song's GPS coordinates on a giant music map:
//! songs that sound or feel similar sit close together, even if they are by
//! completely different artists.
//!
//! This module implements both models you can toggle in Settings:
//! 1. **Option 1 (`EngineMode::AudioMl`)**: `AudioEmbeddingEncoder` — combines
//!    16 acoustic descriptors (from AcousticBrainz Essentia or metadata
//!    estimates) with 16 style/tag signals and passes them through a tiny
//!    2-layer neural network with ReLU + residual skip connection (32 dims).
//! 2. **Option 3 (`EngineMode::MetadataLite`)**: `MetadataEmbeddingEncoder` —
//!    ultra-fast signed feature hashing over tags, language, vibe, artist,
//!    title, and decade (64 dims). Runs effortlessly on slower devices.

use super::{
    config::EngineMode,
    context::{EnergyVibe, classify_vibe, detect_language},
};

/// Output size of the Option 1 Audio ML neural embedding vector.
pub const AUDIO_EMBEDDING_DIM: usize = 32;

/// Output size of the Option 3 Metadata-Lite hashed embedding vector.
pub const METADATA_EMBEDDING_DIM: usize = 64;

const ACOUSTIC_FEATURE_COUNT: usize = 16;

/// Normalized `[0.0, 1.0]` acoustic properties describing how a track sounds.
///
/// When available, these come directly from AcousticBrainz (Essentia models).
/// When offline or unavailable, `estimate_from_metadata` produces a sensible
/// fallback estimate from genres, tags, duration, and release year.
#[derive(Debug, Clone, PartialEq)]
pub struct AcousticFeatures {
    pub energy: f32,
    pub danceability: f32,
    pub valence_happy: f32,
    pub mood_sad: f32,
    pub mood_aggressive: f32,
    pub mood_relaxed: f32,
    pub mood_party: f32,
    pub acousticness: f32,
    pub electronicness: f32,
    pub instrumentalness: f32,
    pub timbre_bright: f32,
    pub tempo_norm: f32,
    pub duration_norm: f32,
    pub era_norm: f32,
    pub popularity_norm: f32,
    pub collaborative_affinity: f32,
}

impl AcousticFeatures {
    /// Returns a middle-of-the-road baseline vector when nothing is known.
    pub fn neutral() -> Self {
        Self {
            energy: 0.50,
            danceability: 0.50,
            valence_happy: 0.50,
            mood_sad: 0.25,
            mood_aggressive: 0.20,
            mood_relaxed: 0.45,
            mood_party: 0.30,
            acousticness: 0.35,
            electronicness: 0.35,
            instrumentalness: 0.15,
            timbre_bright: 0.50,
            tempo_norm: 0.55,
            duration_norm: 0.35,
            era_norm: 0.75,
            popularity_norm: 0.50,
            collaborative_affinity: 0.50,
        }
    }

    /// Packs all 16 acoustic features into a fixed-size array for math ops.
    pub fn to_array(&self) -> [f32; ACOUSTIC_FEATURE_COUNT] {
        [
            clamp_unit(self.energy),
            clamp_unit(self.danceability),
            clamp_unit(self.valence_happy),
            clamp_unit(self.mood_sad),
            clamp_unit(self.mood_aggressive),
            clamp_unit(self.mood_relaxed),
            clamp_unit(self.mood_party),
            clamp_unit(self.acousticness),
            clamp_unit(self.electronicness),
            clamp_unit(self.instrumentalness),
            clamp_unit(self.timbre_bright),
            clamp_unit(self.tempo_norm),
            clamp_unit(self.duration_norm),
            clamp_unit(self.era_norm),
            clamp_unit(self.popularity_norm),
            clamp_unit(self.collaborative_affinity),
        ]
    }

    /// Estimates reasonable acoustic features when Essentia data is missing.
    pub fn estimate_from_metadata(track: &TrackMetadata) -> Self {
        let mut features = Self::neutral();
        let all_tags = track.combined_tags_lowercase();

        if let Some(duration) = track.duration_secs {
            features.duration_norm = clamp_unit(duration as f32 / 600.0);
        }
        if let Some(year) = track.year {
            features.era_norm = clamp_unit((year as f32 - 1950.0) / 80.0);
        }
        features.collaborative_affinity = clamp_unit(track.collaborative_score);

        if has_tag(&all_tags, &["punjabi", "bhangra"]) {
            features.energy = 0.78;
            features.danceability = 0.82;
            features.tempo_norm = 0.62;
            features.acousticness = 0.28;
            features.mood_party = 0.70;
        } else if has_tag(&all_tags, &["indian folk", "sufi", "ghazal"]) {
            features.acousticness = 0.82;
            features.energy = 0.38;
            features.mood_relaxed = 0.76;
            features.valence_happy = 0.48;
            features.timbre_bright = 0.44;
            features.electronicness = 0.14;
        } else if has_tag(
            &all_tags,
            &[
                "indian pop",
                "bollywood",
                "hindi",
                "indian",
                "filmi",
                "indipop",
            ],
        ) {
            features.acousticness = 0.52;
            features.energy = 0.54;
            features.danceability = 0.58;
            features.valence_happy = 0.56;
            features.mood_relaxed = 0.55;
            features.electronicness = 0.34;
        } else if has_tag(&all_tags, &["hip-hop", "hip hop", "rap", "trap"]) {
            features.energy = 0.76;
            features.danceability = 0.80;
            features.electronicness = 0.68;
            features.acousticness = 0.15;
            features.tempo_norm = 0.56;
        } else if has_tag(&all_tags, &["r&b", "soul", "neo-soul"]) {
            features.energy = 0.48;
            features.danceability = 0.68;
            features.mood_relaxed = 0.68;
            features.acousticness = 0.45;
            features.timbre_bright = 0.46;
        } else if has_tag(&all_tags, &["country", "americana"]) {
            features.acousticness = 0.74;
            features.energy = 0.52;
            features.valence_happy = 0.62;
            features.electronicness = 0.14;
        } else if has_tag(&all_tags, &["latin", "urbano", "urbano latino"]) {
            features.energy = 0.80;
            features.danceability = 0.86;
            features.mood_party = 0.78;
            features.tempo_norm = 0.62;
        } else if has_tag(
            &all_tags,
            &[
                "edm",
                "dance",
                "house",
                "techno",
                "club",
                "party",
                "reggaeton",
            ],
        ) {
            features.energy = 0.86;
            features.danceability = 0.88;
            features.mood_party = 0.85;
            features.electronicness = 0.82;
            features.acousticness = 0.12;
            features.mood_relaxed = 0.12;
            features.tempo_norm = 0.64;
        } else if has_tag(&all_tags, &["rock", "metal", "punk", "grunge", "hardcore"]) {
            features.energy = 0.88;
            features.mood_aggressive = 0.78;
            features.mood_relaxed = 0.12;
            features.timbre_bright = 0.65;
            features.acousticness = 0.18;
            features.tempo_norm = 0.68;
        } else if has_tag(
            &all_tags,
            &["lo-fi", "lofi", "ambient", "chill", "downtempo", "sleep"],
        ) {
            features.energy = 0.25;
            features.mood_relaxed = 0.88;
            features.danceability = 0.35;
            features.mood_party = 0.10;
            features.timbre_bright = 0.32;
            features.tempo_norm = 0.40;
            features.instrumentalness = 0.55;
        } else if has_tag(
            &all_tags,
            &["classical", "piano", "instrumental", "soundtrack", "score"],
        ) {
            features.instrumentalness = 0.90;
            features.acousticness = 0.82;
            features.electronicness = 0.08;
            features.mood_relaxed = 0.70;
            features.energy = 0.32;
            features.mood_party = 0.05;
        } else if has_tag(
            &all_tags,
            &["pop", "k-pop", "j-pop", "synthpop", "disco", "funk"],
        ) {
            features.energy = 0.76;
            features.danceability = 0.80;
            features.valence_happy = 0.78;
            features.mood_party = 0.66;
            features.timbre_bright = 0.74;
            features.tempo_norm = 0.60;
        } else if has_tag(
            &all_tags,
            &["acoustic", "folk", "indie", "singer-songwriter", "ballad"],
        ) {
            features.acousticness = 0.80;
            features.electronicness = 0.15;
            features.energy = 0.38;
            features.mood_relaxed = 0.72;
            features.mood_sad = 0.48;
            features.timbre_bright = 0.42;
        }

        if has_tag(
            &all_tags,
            &["sad", "melancholy", "heartbreak", "emo", "ghazal"],
        ) {
            features.mood_sad = (features.mood_sad + 0.40).min(1.0);
            features.valence_happy = (features.valence_happy - 0.25).max(0.0);
        }
        if has_tag(
            &all_tags,
            &["happy", "feel good", "summer", "upbeat", "joy"],
        ) {
            features.valence_happy = (features.valence_happy + 0.30).min(1.0);
            features.energy = (features.energy + 0.15).min(1.0);
        }

        features
    }
}

/// Shared track description used by profiles, clustering, ranking, and
/// discovery.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackMetadata {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: Option<String>,
    pub genres: Vec<String>,
    pub tags: Vec<String>,
    pub year: Option<i32>,
    pub duration_secs: Option<f64>,
    pub language: Option<String>,
    pub recording_mbid: Option<String>,
    pub artist_mbid: Option<String>,
    pub acoustic: Option<AcousticFeatures>,
    pub collaborative_score: f32,
    pub is_local: bool,
    pub local_path: Option<String>,
    pub cover_url: Option<String>,
}

impl TrackMetadata {
    /// Returns all genres and tags joined as lowercase words for easy matching.
    pub fn combined_tags_lowercase(&self) -> Vec<String> {
        let mut combined = Vec::with_capacity(self.genres.len() + self.tags.len());
        for genre in &self.genres {
            combined.push(genre.trim().to_ascii_lowercase());
        }
        for tag in &self.tags {
            combined.push(tag.trim().to_ascii_lowercase());
        }
        combined
    }

    /// Returns the detected ISO-639-1 language code for this track.
    pub fn resolved_language(&self) -> String {
        let tags = self.combined_tags_lowercase();
        detect_language(self.language.as_deref(), &self.title, &self.artists, &tags)
    }

    /// Returns the classified energy vibe (`Upbeat`, `Lowkey`, `Focus`,
    /// `Balanced`).
    pub fn resolved_vibe(&self) -> EnergyVibe {
        let tags = self.combined_tags_lowercase();
        classify_vibe(self.acoustic.as_ref(), &tags, &self.title)
    }

    /// Returns a normalized artist key used to avoid repeating the same artist.
    pub fn primary_artist_key(&self) -> String {
        self.artists
            .first()
            .map(|name| name.trim().to_ascii_lowercase())
            .unwrap_or_default()
    }
}

/// Generates an embedding vector for a track using the selected engine mode.
pub fn embed_track(track: &TrackMetadata, mode: EngineMode) -> Vec<f32> {
    match mode {
        EngineMode::AudioMl => embed_audio_ml(track),
        EngineMode::MetadataLite => embed_metadata_lite(track),
    }
}

/// **Option 1 (`AudioMl`)**: 2-layer residual neural encoder (32 dimensions).
///
/// Layer 1 combines 16 acoustic measurements with 16 hashed tag/language
/// context features, multiplies by deterministic orthogonal-like weights, and
/// applies ReLU (`max(0.0, x)`). Layer 2 refines the vector with a residual
/// skip connection so original sonic details stay sharp.
pub fn embed_audio_ml(track: &TrackMetadata) -> Vec<f32> {
    let acoustic = match &track.acoustic {
        Some(existing) => existing.clone(),
        None => AcousticFeatures::estimate_from_metadata(track),
    };
    let acoustic_values = acoustic.to_array();
    let mut input = [0.0_f32; AUDIO_EMBEDDING_DIM];

    for index in 0..ACOUSTIC_FEATURE_COUNT {
        input[index] = acoustic_values[index];
    }

    let language = track.resolved_language();
    let vibe = track.resolved_vibe();
    add_hashed_token(
        &mut input[ACOUSTIC_FEATURE_COUNT..],
        &format!("lang:{language}"),
        2.2,
    );
    if matches!(language.as_str(), "hi" | "pa" | "ta" | "te" | "bn") {
        add_hashed_token(
            &mut input[ACOUSTIC_FEATURE_COUNT..],
            "region:south_asian",
            1.4,
        );
    }
    add_hashed_token(
        &mut input[ACOUSTIC_FEATURE_COUNT..],
        &format!("vibe:{}", vibe.key()),
        1.2,
    );
    let primary_artist = track.primary_artist_key();
    if !primary_artist.is_empty() {
        add_hashed_token(
            &mut input[ACOUSTIC_FEATURE_COUNT..],
            &format!("artist:{primary_artist}"),
            0.8,
        );
    }
    for tag in track.combined_tags_lowercase() {
        add_hashed_token(&mut input[ACOUSTIC_FEATURE_COUNT..], &tag, 1.4);
    }
    l2_normalize(&mut input[ACOUSTIC_FEATURE_COUNT..]);

    // Layer 1: linear projection + ReLU activation.
    let mut hidden = [0.0_f32; AUDIO_EMBEDDING_DIM];
    for row in 0..AUDIO_EMBEDDING_DIM {
        let mut sum = 0.0_f32;
        for col in 0..AUDIO_EMBEDDING_DIM {
            sum += layer_weight(row, col, 1) * input[col];
        }
        hidden[row] = sum.max(0.0);
    }

    // Layer 2: residual refinement so acoustic measurements stay dominant.
    let mut output = vec![0.0_f32; AUDIO_EMBEDDING_DIM];
    for row in 0..AUDIO_EMBEDDING_DIM {
        let mut projected = 0.0_f32;
        for col in 0..AUDIO_EMBEDDING_DIM {
            projected += layer_weight(row, col, 2) * hidden[col];
        }
        output[row] = 0.65 * input[row] + 0.35 * projected;
    }

    l2_normalize(&mut output);
    output
}

/// **Option 3 (`MetadataLite`)**: signed feature hashing (64 dimensions).
///
/// This avoids heavy neural layers entirely so slower phones and laptops stay
/// snappy while still grouping similar genres, languages, vibes, and artists.
pub fn embed_metadata_lite(track: &TrackMetadata) -> Vec<f32> {
    let mut vector = vec![0.0_f32; METADATA_EMBEDDING_DIM];
    let tags = track.combined_tags_lowercase();
    let language = track.resolved_language();
    let vibe = track.resolved_vibe();

    for tag in &tags {
        add_hashed_token(&mut vector, &format!("tag:{tag}"), 2.5);
    }
    add_hashed_token(&mut vector, &format!("lang:{language}"), 2.0);
    add_hashed_token(&mut vector, &format!("vibe:{}", vibe.key()), 1.8);

    for artist in &track.artists {
        let clean_artist = artist.trim().to_ascii_lowercase();
        if !clean_artist.is_empty() {
            add_hashed_token(&mut vector, &format!("artist:{clean_artist}"), 1.5);
            add_character_trigrams(&mut vector, &clean_artist, 0.35);
        }
    }

    for word in track.title.split_whitespace() {
        let clean_word = word
            .trim_matches(|ch: char| !ch.is_alphanumeric())
            .to_lowercase();
        if clean_word.len() >= 3 {
            add_hashed_token(&mut vector, &format!("title:{clean_word}"), 0.8);
        }
    }

    if let Some(year) = track.year {
        let decade = (year / 10) * 10;
        add_hashed_token(&mut vector, &format!("decade:{decade}"), 0.7);
    }

    l2_normalize(&mut vector);
    vector
}

/// Returns the dot product of two equal-length vectors.
pub fn dot_product(first: &[f32], second: &[f32]) -> f32 {
    first
        .iter()
        .zip(second.iter())
        .map(|(left, right)| left * right)
        .sum()
}

/// Returns the Euclidean length (L2 norm) of a vector.
pub fn l2_norm(values: &[f32]) -> f32 {
    values.iter().map(|value| value * value).sum::<f32>().sqrt()
}

/// Scales a vector in place so its length equals `1.0`.
///
/// L2 normalization lets cosine similarity compare *direction* (musical vibe)
/// fairly, regardless of how many tags a song happens to have.
pub fn l2_normalize(values: &mut [f32]) {
    let norm = l2_norm(values);
    if norm <= f32::EPSILON {
        return;
    }
    for value in values.iter_mut() {
        *value /= norm;
    }
}

/// Measures how similar two vectors are (`1.0` identical, `0.0` unrelated).
pub fn cosine_similarity(first: &[f32], second: &[f32]) -> f32 {
    if first.is_empty() || second.is_empty() || first.len() != second.len() {
        return 0.0;
    }
    let denominator = l2_norm(first) * l2_norm(second);
    if denominator <= f32::EPSILON {
        return 0.0;
    }
    (dot_product(first, second) / denominator).clamp(-1.0, 1.0)
}

/// Computes squared Euclidean distance between two vectors (used by K-Means++).
pub fn euclidean_distance_sq(first: &[f32], second: &[f32]) -> f32 {
    first
        .iter()
        .zip(second.iter())
        .map(|(left, right)| {
            let diff = left - right;
            diff * diff
        })
        .sum()
}

/// Averages several vectors according to their weights and L2-normalizes the
/// result.
pub fn weighted_average(entries: &[(&[f32], f32)]) -> Vec<f32> {
    let Some((first, _)) = entries.first() else {
        return Vec::new();
    };
    let dimensions = first.len();
    let mut sum = vec![0.0_f32; dimensions];
    let mut total_weight = 0.0_f32;

    for (vector, weight) in entries {
        if vector.len() != dimensions || *weight <= 0.0 {
            continue;
        }
        for index in 0..dimensions {
            sum[index] += vector[index] * weight;
        }
        total_weight += weight;
    }

    if total_weight <= f32::EPSILON {
        return Vec::new();
    }
    l2_normalize(&mut sum);
    sum
}

/// Deterministic, non-cryptographic FNV-1a hash used ONLY for bucketing tokens
/// into ML embedding vectors (never for security or passwords).
fn hash_token(token: &str) -> u64 {
    let mut hash = 14_695_981_039_346_656_037_u64;
    for byte in token.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(1_099_511_628_211_u64);
    }
    hash
}

fn add_hashed_token(target: &mut [f32], token: &str, weight: f32) {
    if target.is_empty() || token.is_empty() {
        return;
    }
    let hashed = hash_token(token);
    let bucket = (hashed as usize) % target.len();
    let sign = if (hashed >> 63) == 0 {
        1.0_f32
    } else {
        -1.0_f32
    };
    target[bucket] += sign * weight;
}

fn add_character_trigrams(target: &mut [f32], text: &str, weight: f32) {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() < 3 {
        return;
    }
    for window in chars.windows(3) {
        let mut gram = String::with_capacity(12);
        for character in window {
            gram.push(*character);
        }
        add_hashed_token(target, &format!("tri:{gram}"), weight);
    }
}

/// Deterministic weight matrix entry for the tiny 2-layer Audio ML encoder.
fn layer_weight(row: usize, col: usize, layer: usize) -> f32 {
    if row == col {
        return 0.72;
    }
    let angle = ((row * 17 + col * 31 + layer * 13) as f32) * 0.37;
    0.18 * angle.sin()
}

fn clamp_unit(value: f32) -> f32 {
    if !value.is_finite() {
        return 0.5;
    }
    value.clamp(0.0, 1.0)
}

fn has_tag(tags: &[String], keywords: &[&str]) -> bool {
    tags.iter()
        .any(|tag| keywords.iter().any(|keyword| tag.contains(keyword)))
}
