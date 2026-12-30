//! Pure URL builders and JSON parsers for open music discovery APIs.
//!
//! We use three free, open-source services instead of Spotify or YouTube:
//! - **ListenBrainz** (collaborative filtering: similar artists & recordings)
//! - **AcousticBrainz** (real Essentia audio features for Option 1 Audio ML)
//! - **MusicBrainz** (tags, release year, and language enrichment)
//!
//! Keeping URL building and JSON parsing free of network calls makes this
//! module super easy to read and 100% unit-testable offline.

use super::{
    features::{AcousticFeatures, TrackMetadata},
    ranker::{CandidateSource, CandidateTrack},
    serde_json::Value,
};

const LB_ALGORITHM: &str =
    "session_based_days_7500_session_300_contribution_5_threshold_10_limit_100_filter_true_skip_30";

/// Result of looking up a song on ListenBrainz metadata API.
#[derive(Debug, Clone, PartialEq)]
pub struct ListenBrainzLookup {
    pub recording_mbid: Option<String>,
    pub artist_mbids: Vec<String>,
    pub tags: Vec<String>,
    pub release_name: Option<String>,
    pub language: Option<String>,
}

/// Similar artist returned by ListenBrainz Labs collaborative filtering.
#[derive(Debug, Clone, PartialEq)]
pub struct SimilarArtist {
    pub artist_mbid: String,
    pub artist_name: String,
    pub score: f32,
}

/// Similar recording returned by ListenBrainz Labs collaborative filtering.
#[derive(Debug, Clone, PartialEq)]
pub struct SimilarRecording {
    pub recording_mbid: String,
    pub recording_name: String,
    pub artist_name: String,
    pub score: f32,
}

/// Extra tags, year, album, and language returned by MusicBrainz.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicBrainzEnrichment {
    pub tags: Vec<String>,
    pub language: Option<String>,
    pub year: Option<i32>,
    pub album: Option<String>,
}

/// Percent-encodes text so it is safe to put inside a URL query string.
pub fn encode_url_component(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len() + 8);
    for byte in input.bytes() {
        let is_safe = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~');
        if is_safe {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// Builds the ListenBrainz metadata lookup URL for `(artist, recording)`.
pub fn build_lb_lookup_url(artist: &str, recording: &str) -> String {
    format!(
        "https://api.listenbrainz.org/1/metadata/lookup/?artist_name={}&recording_name={}&metadata=true&inc=artist+tag+release",
        encode_url_component(artist),
        encode_url_component(recording)
    )
}

/// Builds the ListenBrainz Labs similar-artists URL for seed artist MBIDs.
pub fn build_lb_similar_artists_url(artist_mbids: &[String]) -> String {
    let joined = artist_mbids.join(",");
    format!(
        "https://labs.api.listenbrainz.org/similar-artists/json?artist_mbids={}&algorithm={LB_ALGORITHM}",
        encode_url_component(&joined)
    )
}

/// Builds the ListenBrainz Labs similar-recordings URL for seed track MBIDs.
pub fn build_lb_similar_recordings_url(recording_mbids: &[String]) -> String {
    let joined = recording_mbids.join(",");
    format!(
        "https://labs.api.listenbrainz.org/similar-recordings/json?recording_mbids={}&algorithm={LB_ALGORITHM}",
        encode_url_component(&joined)
    )
}

/// Builds the ListenBrainz top recordings URL for a discovered similar artist.
pub fn build_lb_artist_top_recordings_url(artist_mbid: &str) -> String {
    format!(
        "https://api.listenbrainz.org/1/popularity/top-recordings-for-artist/{}",
        encode_url_component(artist_mbid)
    )
}

/// Builds the AcousticBrainz Essentia high-level features URL for Option 1.
pub fn build_acousticbrainz_highlevel_url(recording_mbid: &str) -> String {
    format!(
        "https://acousticbrainz.org/api/v1/{}/high-level",
        encode_url_component(recording_mbid)
    )
}

/// Builds the MusicBrainz recording lookup URL for tags, year, and language.
pub fn build_musicbrainz_recording_url(recording_mbid: &str) -> String {
    format!(
        "https://musicbrainz.org/ws/2/recording/{}?inc=artists+tags+releases+work-rels&fmt=json",
        encode_url_component(recording_mbid)
    )
}

/// Builds a MusicBrainz tag search URL used for Smart Playlists and cold-start
/// recommendations when listening history is short or empty.
pub fn build_musicbrainz_tag_search_url(tags: &[String], limit: usize) -> String {
    let clamped_limit = limit.clamp(1, 50);
    let clauses: Vec<String> = tags
        .iter()
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty())
        .map(|tag| format!("tag:\"{tag}\""))
        .collect();
    let query = if clauses.is_empty() {
        "tag:\"pop\"".to_string()
    } else {
        clauses.join(" OR ")
    };
    format!(
        "https://musicbrainz.org/ws/2/recording?query={}&limit={clamped_limit}&fmt=json",
        encode_url_component(&query)
    )
}

/// Parses JSON from ListenBrainz `/1/metadata/lookup/`.
pub fn parse_lb_lookup(json_bytes: &[u8]) -> Option<ListenBrainzLookup> {
    let value: Value = super::serde_json::from_slice(json_bytes).ok()?;
    let recording_mbid = value
        .get("recording_mbid")
        .and_then(Value::as_str)
        .map(str::to_string);
    let artist_mbids = extract_string_array(value.get("artist_mbids"));
    let release_name = value
        .get("release_name")
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut tags = Vec::new();
    if let Some(recording_tags) = value
        .get("metadata")
        .and_then(|meta| meta.get("tag"))
        .and_then(|tag_obj| tag_obj.get("recording"))
        .and_then(Value::as_array)
    {
        for tag in recording_tags {
            if let Some(name) = tag.get("tag").and_then(Value::as_str) {
                tags.push(name.to_string());
            }
        }
    }
    let language = value
        .get("metadata")
        .and_then(|meta| meta.get("language"))
        .and_then(Value::as_str)
        .map(str::to_string);

    Some(ListenBrainzLookup {
        recording_mbid,
        artist_mbids,
        tags,
        release_name,
        language,
    })
}

/// Parses JSON from ListenBrainz Labs `similar-artists/json`.
pub fn parse_lb_similar_artists(json_bytes: &[u8]) -> Vec<SimilarArtist> {
    let Ok(value) = super::serde_json::from_slice::<Value>(json_bytes) else {
        return Vec::new();
    };
    let Some(array) = value.as_array() else {
        return Vec::new();
    };

    let mut artists = Vec::new();
    for entry in array {
        let Some(mbid) = entry.get("artist_mbid").and_then(Value::as_str) else {
            continue;
        };
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Unknown Artist");
        let raw_score = entry.get("score").and_then(Value::as_f64).unwrap_or(50.0) as f32;
        artists.push(SimilarArtist {
            artist_mbid: mbid.to_string(),
            artist_name: name.to_string(),
            score: normalize_lb_score(raw_score),
        });
    }
    artists
}

/// Parses JSON from ListenBrainz Labs `similar-recordings/json`.
pub fn parse_lb_similar_recordings(json_bytes: &[u8]) -> Vec<SimilarRecording> {
    let Ok(value) = super::serde_json::from_slice::<Value>(json_bytes) else {
        return Vec::new();
    };
    let Some(array) = value.as_array() else {
        return Vec::new();
    };

    let mut recordings = Vec::new();
    for entry in array {
        let Some(mbid) = entry.get("recording_mbid").and_then(Value::as_str) else {
            continue;
        };
        let Some(name) = entry.get("recording_name").and_then(Value::as_str) else {
            continue;
        };
        let artist_name = entry
            .get("artist_credit_name")
            .and_then(Value::as_str)
            .unwrap_or("Unknown Artist");
        let raw_score = entry.get("score").and_then(Value::as_f64).unwrap_or(50.0) as f32;
        recordings.push(SimilarRecording {
            recording_mbid: mbid.to_string(),
            recording_name: name.to_string(),
            artist_name: artist_name.to_string(),
            score: normalize_lb_score(raw_score),
        });
    }
    recordings
}

/// Parses top recordings for a similar artist into ready-to-rank candidates.
pub fn parse_lb_artist_top_recordings(
    json_bytes: &[u8],
    artist_name: &str,
    artist_mbid: &str,
    similarity_score: f32,
) -> Vec<CandidateTrack> {
    let Ok(value) = super::serde_json::from_slice::<Value>(json_bytes) else {
        return Vec::new();
    };
    let Some(array) = value.as_array() else {
        return Vec::new();
    };

    let mut candidates = Vec::new();
    for entry in array.iter().take(6) {
        let Some(title) = entry.get("recording_name").and_then(Value::as_str) else {
            continue;
        };
        let recording_mbid = entry
            .get("recording_mbid")
            .and_then(Value::as_str)
            .map(str::to_string);
        let album = entry
            .get("release_name")
            .and_then(Value::as_str)
            .map(str::to_string);
        let duration_secs = entry
            .get("length")
            .and_then(Value::as_f64)
            .map(|milliseconds| milliseconds / 1000.0);
        let id = recording_mbid
            .as_ref()
            .map(|mbid| format!("taste_explorer:mbid:{mbid}"))
            .unwrap_or_else(|| format!("taste_explorer:artist:{artist_mbid}:{title}"));

        let metadata = TrackMetadata {
            id,
            title: title.to_string(),
            artists: vec![artist_name.to_string()],
            album,
            genres: Vec::new(),
            tags: Vec::new(),
            year: None,
            duration_secs,
            language: None,
            recording_mbid,
            artist_mbid: Some(artist_mbid.to_string()),
            acoustic: None,
            collaborative_score: similarity_score,
            is_local: false,
            local_path: None,
            cover_url: None,
        };
        candidates.push(CandidateTrack {
            metadata,
            source: CandidateSource::ListenBrainzSimilarArtist,
            collaborative_score: similarity_score,
        });
    }
    candidates
}

/// Parses Essentia probabilities from AcousticBrainz `/high-level` JSON.
pub fn parse_acousticbrainz_highlevel(json_bytes: &[u8]) -> Option<AcousticFeatures> {
    let value: Value = super::serde_json::from_slice(json_bytes).ok()?;
    let highlevel = value.get("highlevel")?;

    let mut features = AcousticFeatures::neutral();
    features.danceability =
        extract_class_prob(highlevel, "danceability", "danceable").unwrap_or(features.danceability);
    features.valence_happy =
        extract_class_prob(highlevel, "mood_happy", "happy").unwrap_or(features.valence_happy);
    features.mood_sad =
        extract_class_prob(highlevel, "mood_sad", "sad").unwrap_or(features.mood_sad);
    features.mood_aggressive = extract_class_prob(highlevel, "mood_aggressive", "aggressive")
        .unwrap_or(features.mood_aggressive);
    features.mood_relaxed =
        extract_class_prob(highlevel, "mood_relaxed", "relaxed").unwrap_or(features.mood_relaxed);
    features.mood_party =
        extract_class_prob(highlevel, "mood_party", "party").unwrap_or(features.mood_party);
    features.acousticness =
        extract_class_prob(highlevel, "mood_acoustic", "acoustic").unwrap_or(features.acousticness);
    features.electronicness = extract_class_prob(highlevel, "mood_electronic", "electronic")
        .unwrap_or(features.electronicness);
    features.instrumentalness = extract_class_prob(highlevel, "voice_instrumental", "instrumental")
        .unwrap_or(features.instrumentalness);
    features.timbre_bright =
        extract_class_prob(highlevel, "timbre", "bright").unwrap_or(features.timbre_bright);
    features.energy = (0.45 * features.danceability
        + 0.35 * features.mood_party
        + 0.20 * features.mood_aggressive)
        .clamp(0.0, 1.0);

    Some(features)
}

/// Parses MusicBrainz recording JSON for tags, language, release year, and
/// album.
pub fn parse_musicbrainz_recording(json_bytes: &[u8]) -> Option<MusicBrainzEnrichment> {
    let value: Value = super::serde_json::from_slice(json_bytes).ok()?;
    let mut tags = Vec::new();
    if let Some(tag_array) = value.get("tags").and_then(Value::as_array) {
        for tag in tag_array {
            if let Some(name) = tag.get("name").and_then(Value::as_str) {
                tags.push(name.to_string());
            }
        }
    }

    let album = value
        .get("releases")
        .and_then(Value::as_array)
        .and_then(|releases| releases.first())
        .and_then(|release| release.get("title"))
        .and_then(Value::as_str)
        .map(str::to_string);

    let year = value
        .get("first-release-date")
        .and_then(Value::as_str)
        .and_then(|date| date.get(0..4))
        .and_then(|year_str| year_str.parse::<i32>().ok());

    let language = value
        .get("relations")
        .and_then(Value::as_array)
        .and_then(|relations| {
            relations.iter().find_map(|rel| {
                rel.get("work")
                    .and_then(|work| work.get("languages"))
                    .and_then(Value::as_array)
                    .and_then(|langs| langs.first())
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        });

    Some(MusicBrainzEnrichment {
        tags,
        language,
        year,
        album,
    })
}

/// Parses MusicBrainz tag-search JSON into discovery `CandidateTrack` items.
pub fn parse_musicbrainz_tag_search(
    json_bytes: &[u8],
    requested_tags: &[String],
) -> Vec<CandidateTrack> {
    let Ok(value) = super::serde_json::from_slice::<Value>(json_bytes) else {
        return Vec::new();
    };
    let Some(recordings) = value.get("recordings").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut candidates = Vec::new();
    for entry in recordings {
        let title = match entry.get("title").and_then(Value::as_str) {
            Some(text) if !text.trim().is_empty() => text.trim().to_string(),
            _ => continue,
        };
        let mbid = entry.get("id").and_then(Value::as_str).map(str::to_string);
        let artist_credit = entry.get("artist-credit").and_then(Value::as_array);
        let artists: Vec<String> = artist_credit
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| {
                        item.get("name")
                            .and_then(Value::as_str)
                            .or_else(|| {
                                item.get("artist")
                                    .and_then(|artist| artist.get("name"))
                                    .and_then(Value::as_str)
                            })
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let artist_mbid = artist_credit.and_then(|items| {
            items.first().and_then(|item| {
                item.get("artist")
                    .and_then(|artist| artist.get("id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
        });
        let duration_secs = entry
            .get("length")
            .and_then(Value::as_f64)
            .map(|millis| millis / 1000.0);
        let album = entry
            .get("releases")
            .and_then(Value::as_array)
            .and_then(|releases| releases.first())
            .and_then(|release| release.get("title"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let year = entry
            .get("first-release-date")
            .and_then(Value::as_str)
            .and_then(|date| date.get(0..4))
            .and_then(|prefix| prefix.parse::<i32>().ok());
        let mut tags: Vec<String> = entry
            .get("tags")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|tag| tag.get("name").and_then(Value::as_str).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        for tag in requested_tags {
            let lowered = tag.trim().to_ascii_lowercase();
            if !lowered.is_empty()
                && !tags
                    .iter()
                    .any(|existing| existing.eq_ignore_ascii_case(&lowered))
            {
                tags.push(lowered);
            }
        }
        let raw_score = entry
            .get("score")
            .and_then(Value::as_f64)
            .map(|score| normalize_lb_score(score as f32))
            .unwrap_or(0.65);

        let id = mbid
            .as_ref()
            .map(|id| format!("mb:{id}"))
            .unwrap_or_else(|| format!("mb_tag::{}::{title}", artists.join(",")));

        candidates.push(CandidateTrack {
            metadata: TrackMetadata {
                id,
                title,
                artists,
                album,
                genres: requested_tags.to_vec(),
                tags,
                year,
                duration_secs,
                language: None,
                recording_mbid: mbid,
                artist_mbid,
                acoustic: None,
                collaborative_score: raw_score,
                is_local: false,
                local_path: None,
                cover_url: None,
            },
            source: CandidateSource::ListenBrainzSimilarRecording,
            collaborative_score: raw_score,
        });
    }
    candidates
}

fn extract_string_array(value: Option<&Value>) -> Vec<String> {
    let Some(array) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

fn extract_class_prob(highlevel: &Value, classifier: &str, class_name: &str) -> Option<f32> {
    highlevel
        .get(classifier)
        .and_then(|entry| entry.get("all"))
        .and_then(|all| all.get(class_name))
        .and_then(Value::as_f64)
        .map(|prob| (prob as f32).clamp(0.0, 1.0))
}

fn normalize_lb_score(raw_score: f32) -> f32 {
    if raw_score > 1.0 {
        return (raw_score / 100.0).clamp(0.0, 1.0);
    }
    raw_score.clamp(0.0, 1.0)
}
