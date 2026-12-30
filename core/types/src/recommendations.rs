use std::collections::{HashMap, HashSet, VecDeque};

use rand::{rng, seq::SliceRandom};
use songs_proto::moosync::types::{PlaybackSource, Song};

use crate::prelude::SongsExt;

/// Default per-artist cap applied when blending multi-provider recommendations.
pub const DEFAULT_MAX_PER_ARTIST: usize = 2;

/// Normalizes a metadata string by trimming, collapsing whitespace, and
/// lowercasing.
#[tracing::instrument(level = "trace", skip_all)]
pub fn normalize_metadata_text(input: &str) -> String {
    input
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Normalizes a genre name/slug for cross-provider merging.
#[tracing::instrument(level = "trace", skip_all)]
pub fn normalize_genre_key(input: &str) -> String {
    let spaced: String = input
        .chars()
        .map(|ch| match ch {
            '-' | '_' | '/' => ' ',
            other => other,
        })
        .collect();
    normalize_metadata_text(&spaced)
}

/// Returns the normalized primary artist name, or an empty string if absent.
#[tracing::instrument(level = "trace", skip_all)]
pub fn song_primary_artist_norm(song: &Song) -> String {
    song.artists
        .iter()
        .filter_map(|artist| artist.artist_name.as_deref())
        .map(normalize_metadata_text)
        .find(|name| !name.is_empty())
        .unwrap_or_default()
}

/// Builds a `lowercase_title|lowercase_primary_artist` key, returning `None`
/// when the title is empty.
#[tracing::instrument(level = "trace", skip_all)]
pub fn song_title_artist_key(song: &Song) -> Option<String> {
    let title = song
        .get_title()
        .map(|t| normalize_metadata_text(t.as_ref()))
        .unwrap_or_default();
    if title.is_empty() {
        return None;
    }
    let artist = song_primary_artist_norm(song);
    Some(format!("{title}|{artist}"))
}

/// Converts a `PlaybackSource` proto enum into its SQLite string value.
#[tracing::instrument(level = "trace", skip_all)]
pub fn playback_source_to_str(source: PlaybackSource) -> &'static str {
    match source {
        PlaybackSource::Unknown => "unknown",
        PlaybackSource::Manual => "manual",
        PlaybackSource::Playlist => "playlist",
        PlaybackSource::Album => "album",
        PlaybackSource::Artist => "artist",
        PlaybackSource::Search => "search",
        PlaybackSource::Explore => "explore",
        PlaybackSource::Autoplay => "autoplay",
        PlaybackSource::Queue => "queue",
    }
}

/// Parses a SQLite playback source string back into `PlaybackSource`.
#[tracing::instrument(level = "trace", skip_all)]
pub fn playback_source_from_str(source: &str) -> PlaybackSource {
    match source {
        "manual" => PlaybackSource::Manual,
        "playlist" => PlaybackSource::Playlist,
        "album" => PlaybackSource::Album,
        "artist" => PlaybackSource::Artist,
        "search" => PlaybackSource::Search,
        "explore" => PlaybackSource::Explore,
        "autoplay" => PlaybackSource::Autoplay,
        "queue" => PlaybackSource::Queue,
        _ => PlaybackSource::Unknown,
    }
}

/// Incrementally deduplicates, artist-caps, shuffles, and interleaves
/// recommendation batches across providers.
#[derive(Debug, Clone)]
pub struct RecommendationBlender {
    seen_ids: HashSet<String>,
    seen_keys: HashSet<String>,
    artist_counts: HashMap<String, usize>,
    max_per_artist: usize,
}

impl RecommendationBlender {
    /// Creates a blender seeded with excluded song IDs and normalized
    /// `title|artist` keys.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(
        excluded_ids: HashSet<String>,
        excluded_title_artists: HashSet<String>,
        max_per_artist: usize,
    ) -> Self {
        let seen_keys = excluded_title_artists
            .into_iter()
            .filter(|key| !key.is_empty() && key != "|")
            .collect();
        Self {
            seen_ids: excluded_ids,
            seen_keys,
            artist_counts: HashMap::new(),
            max_per_artist: max_per_artist.max(1),
        }
    }

    /// Checks whether a song is allowed and records its ID, key, and artist
    /// count if accepted.
    #[tracing::instrument(level = "trace", skip_all)]
    fn try_accept(&mut self, song: &Song) -> bool {
        let song_id = song
            .get_id()
            .map(|id| id.into_owned())
            .filter(|id| !id.is_empty());
        if let Some(ref id) = song_id
            && self.seen_ids.contains(id)
        {
            return false;
        }

        let key = song_title_artist_key(song);
        if let Some(ref title_artist) = key
            && self.seen_keys.contains(title_artist)
        {
            return false;
        }

        let artist = song_primary_artist_norm(song);
        if !artist.is_empty()
            && self.artist_counts.get(&artist).copied().unwrap_or(0) >= self.max_per_artist
        {
            return false;
        }

        if let Some(id) = song_id {
            self.seen_ids.insert(id);
        }
        if let Some(title_artist) = key {
            self.seen_keys.insert(title_artist);
        }
        if !artist.is_empty() {
            *self.artist_counts.entry(artist).or_insert(0) += 1;
        }
        true
    }

    /// Shuffles a single provider batch and returns newly accepted songs
    /// without altering previously emitted items.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn ingest_batch(&mut self, mut batch: Vec<Song>) -> Vec<Song> {
        let mut generator = rng();
        batch.shuffle(&mut generator);
        let mut accepted = Vec::with_capacity(batch.len());
        for song in batch {
            if self.try_accept(&song) {
                accepted.push(song);
            }
        }
        accepted
    }

    /// Returns newly accepted songs from an already ranked batch, preserving
    /// its order.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn filter_ranked(&mut self, batch: Vec<Song>) -> Vec<Song> {
        batch
            .into_iter()
            .filter(|song| self.try_accept(song))
            .collect()
    }

    /// Shuffles each provider batch, randomizes provider order, and
    /// round-robin interleaves accepted songs.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn ingest_batches(&mut self, batches: Vec<Vec<Song>>) -> Vec<Song> {
        let mut generator = rng();
        let mut queues: Vec<VecDeque<Song>> = batches
            .into_iter()
            .filter(|batch| !batch.is_empty())
            .map(|mut batch| {
                batch.shuffle(&mut generator);
                VecDeque::from(batch)
            })
            .collect();
        queues.shuffle(&mut generator);

        let mut blended = Vec::new();
        loop {
            let mut progressed = false;
            for queue in &mut queues {
                while let Some(song) = queue.pop_front() {
                    if self.try_accept(&song) {
                        blended.push(song);
                        progressed = true;
                        break;
                    }
                }
            }
            if !progressed {
                break;
            }
        }
        blended
    }
}

/// Shuffles a slice of songs in place using the thread-local RNG.
#[tracing::instrument(level = "debug", skip_all)]
pub fn shuffle_songs(songs: &mut [Song]) {
    let mut generator = rng();
    songs.shuffle(&mut generator);
}

/// Blends multi-provider recommendations with dedup, per-artist cap, shuffle,
/// and round-robin interleave.
#[tracing::instrument(level = "debug", skip_all)]
pub fn blend_recommendations(
    provider_batches: Vec<Vec<Song>>,
    excluded_ids: HashSet<String>,
    excluded_title_artists: HashSet<String>,
    max_per_artist: usize,
) -> Vec<Song> {
    let mut blender =
        RecommendationBlender::new(excluded_ids, excluded_title_artists, max_per_artist);
    blender.ingest_batches(provider_batches)
}
