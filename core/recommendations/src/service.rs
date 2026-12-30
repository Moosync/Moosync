use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use database::{Database, models::LibraryCounts};
use extensions_proto::{
    moosync::types::{CustomRequest, CustomRequestResponse, GetListeningHistoryResponse},
    struct_proto::google::protobuf::{ListValue, Struct, Value, value::Kind},
};
use preferences::{
    keys::{
        PreferenceItemExt, RECOMMENDATION_ENGINE_MODE, RECOMMENDATION_EXPLORATION_RATIO,
        RECOMMENDATION_LANGUAGE_MODE, RECOMMENDATION_ONLINE_DISCOVERY,
        RECOMMENDATION_PREFERRED_GENRES, RECOMMENDATION_PREFERRED_LANGUAGES, RECOMMENDATION_VIBE,
    },
    preferences::PreferenceConfig,
};
use prost::Message;
use songs_proto::moosync::types::{Playlist, SearchResult, Song};

use crate::{
    backend::{RecommendationBackend, RecommendationError},
    covers::backfill_song_entity_covers,
    library::{LibrarySnapshot, without_lyrics, without_removed_songs},
    timezone::local_timezone_offset_minutes,
};

const MAX_SESSION_SONGS: usize = 20;
const MAX_ATTEMPTS: usize = 3;

const REQUEST_RUN: &str = "taste_explorer/run";
const REQUEST_POLL: &str = "taste_explorer/poll";
const MIME_RESULT: &str = "application/x-protobuf";
const MIME_PENDING: &str = "application/x-moosync-pending";
const MIME_NEED_LIBRARY: &str = "application/x-moosync-need-library";
const MIME_UNKNOWN_TASK: &str = "application/x-moosync-unknown-task";

type Fields = HashMap<String, Value>;

#[derive(Debug, Clone)]
pub struct SmartPlaylistInput {
    pub name: String,
    pub mood: String,
    pub languages: String,
    pub genres: String,
    pub seed_songs: String,
    pub seed_song_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SmartPlaylistResult {
    pub playlist_id: String,
    pub playlist_name: String,
    pub track_count: usize,
}

pub struct RecommendationService {
    backend: Arc<dyn RecommendationBackend>,
    recent_session_songs: Mutex<Vec<Song>>,
    /// Sent along with every request. The extension drops its cached Explore
    /// songs when this number grows, even if it was not running at the time.
    cache_epoch: AtomicU64,
}

impl RecommendationService {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(backend: Arc<dyn RecommendationBackend>) -> Self {
        Self {
            backend,
            recent_session_songs: Mutex::new(Vec::new()),
            cache_epoch: AtomicU64::new(0),
        }
    }

    /// Logs the currently playing track into the lightweight in-memory session
    /// seed buffer.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn record_session_song(&self, song: &Song) {
        let mut songs = self.recent_session_songs.lock().unwrap();
        songs.push(without_lyrics(song.clone()));
        if songs.len() > MAX_SESSION_SONGS {
            songs.remove(0);
        }
    }

    /// Makes subsequent requests re-score against fresh preferences, skips, or
    /// library changes instead of using cached recommendations. Taste Mixes
    /// stay the same until the time of day, the day or the settings change.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn invalidate_cache(&self) { self.cache_epoch.fetch_add(1, Ordering::SeqCst); }

    /// Backfills missing album/artist covers and populates missing genres
    /// using online metadata lookup with lightweight language fallbacks. The
    /// genres need the extension, the covers do not.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn enrich_songs_metadata(&self, songs: &mut [Song]) {
        if songs.is_empty() {
            return;
        }
        for song in songs.iter_mut() {
            backfill_song_entity_covers(song);
        }
        let fields = fields([
            ("operation", text("enrich")),
            ("songs", encoded_songs(songs.to_vec())),
        ]);
        match Box::pin(self.run(None, fields)).await {
            Ok(result) if result.songs.len() == songs.len() => {
                songs.clone_from_slice(&result.songs);
            }
            Ok(result) => tracing::error!(
                "Expected {} enriched songs, got {}",
                songs.len(),
                result.songs.len()
            ),
            Err(error) => log_failure("add song metadata", &error),
        }
    }

    /// Lists the Taste Mixes that fit the current time of the week.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_taste_mix_playlists(&self, prefs: &PreferenceConfig) -> Vec<Playlist> {
        let mut fields = preference_fields(prefs);
        fields.insert("operation".to_string(), text("list_mixes"));
        match Box::pin(self.run(None, fields)).await {
            Ok(result) => result.playlists,
            Err(error) => {
                log_failure("list Taste Mixes", &error);
                Vec::new()
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_taste_mix_songs(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        playlist_id: &str,
    ) -> Vec<Song> {
        let mut fields = preference_fields(prefs);
        fields.insert("operation".to_string(), text("mix_songs"));
        fields.insert("playlist_id".to_string(), text(playlist_id));
        let songs = self.generate_songs(db, fields).await;
        without_removed_songs(db, songs).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_explore_recommendations(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
    ) -> Vec<Song> {
        let mut fields = preference_fields(prefs);
        fields.insert("operation".to_string(), text("explore"));
        self.generate_songs(db, fields).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn generate_queue_autoplay(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        queue_songs: &[Song],
    ) -> Vec<Song> {
        let queue = queue_songs.iter().cloned().map(without_lyrics).collect();
        let mut fields = preference_fields(prefs);
        fields.insert("operation".to_string(), text("autoplay"));
        fields.insert("songs".to_string(), encoded_songs(queue));
        self.generate_songs(db, fields).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn create_smart_playlist(
        &self,
        db: &Database,
        prefs: &PreferenceConfig,
        input: SmartPlaylistInput,
    ) -> Result<SmartPlaylistResult, String> {
        let seed_song_ids = input.seed_song_ids.iter().map(|id| text(id)).collect();
        let mut request = preference_fields(prefs);
        request.extend(fields([
            ("operation", text("smart_playlist")),
            ("name", text(&input.name)),
            ("mood", text(&input.mood)),
            ("languages", text(&input.languages)),
            ("genres", text(&input.genres)),
            ("seed_songs", text(&input.seed_songs)),
            (
                "seed_song_ids",
                value(Kind::ListValue(ListValue {
                    values: seed_song_ids,
                })),
            ),
        ]));
        let result = Box::pin(self.run(Some(db), request))
            .await
            .map_err(|error| error.to_string())?;
        let playlist = result
            .playlists
            .into_iter()
            .next()
            .ok_or("Taste Explorer returned no playlist")?;

        let playlist_name = playlist.playlist_name.clone();
        let playlist_id = db
            .create_playlist(playlist)
            .await
            .map_err(|error| error.to_string())?;
        if !result.songs.is_empty() {
            db.add_to_playlist(&playlist_id, &result.songs)
                .await
                .map_err(|error| error.to_string())?;
        }
        self.invalidate_cache();

        Ok(SmartPlaylistResult {
            playlist_id,
            playlist_name,
            track_count: result.songs.len(),
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn generate_songs(&self, db: &Database, fields: Fields) -> Vec<Song> {
        match Box::pin(self.run(Some(db), fields)).await {
            Ok(result) => result.songs,
            Err(error) => {
                log_failure("generate recommendations", &error);
                Vec::new()
            }
        }
    }

    /// Runs one operation to completion. The extension works in short steps so
    /// that several operations can make progress at the same time, and only
    /// asks for the library when the taste it saved is outdated.
    ///
    /// Callers box this future: it is awaited deep inside the player hooks,
    /// where its type would exceed the compiler's nesting limit.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn run(
        &self,
        database: Option<&Database>,
        mut fields: Fields,
    ) -> Result<SearchResult, RecommendationError> {
        let epoch = self.cache_epoch.load(Ordering::SeqCst);
        fields.insert("epoch".to_string(), number(epoch as f64));
        if let Some(database) = database {
            fields.extend(self.state_fields(database).await);
        }

        for _ in 0..MAX_ATTEMPTS {
            let mut response = self.request(REQUEST_RUN, fields.clone()).await?;
            if response.mime_type() == MIME_NEED_LIBRARY
                && let Some(database) = database
            {
                fields.extend(self.library_fields(database).await);
                response = self.request(REQUEST_RUN, fields.clone()).await?;
            }
            while response.mime_type() == MIME_PENDING {
                let task = String::from_utf8_lossy(response.data()).into_owned();
                response = self
                    .request(REQUEST_POLL, self::fields([("task", text(&task))]))
                    .await?;
            }
            match response.mime_type() {
                MIME_RESULT => {
                    return SearchResult::decode(response.data())
                        .map_err(|error| RecommendationError::InvalidResponse(error.to_string()));
                }
                MIME_UNKNOWN_TASK => {
                    tracing::warn!("Taste Explorer restarted during a request, starting over");
                }
                other => return Err(RecommendationError::InvalidResponse(format!("'{other}'"))),
            }
        }
        Err(RecommendationError::Interrupted)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn request(
        &self,
        request_id: &str,
        mut fields: Fields,
    ) -> Result<CustomRequestResponse, RecommendationError> {
        fields.insert("now".to_string(), number(current_unix_seconds() as f64));
        self.backend
            .request(CustomRequest {
                request_id: request_id.to_string(),
                payload: Some(Struct { fields }),
            })
            .await
    }

    /// Tells the extension whether the library changed, and what was played
    /// last.
    #[tracing::instrument(level = "debug", skip_all)]
    async fn state_fields(&self, database: &Database) -> Fields {
        let counts = database.get_library_counts().await.unwrap_or_else(|error| {
            tracing::error!("Failed to count the library: {:?}", error);
            LibraryCounts::default()
        });
        let session = self.recent_session_songs.lock().unwrap().clone();
        fields([
            ("play_count", number(counts.plays as f64)),
            ("song_count", number(counts.songs as f64)),
            ("playlist_song_count", number(counts.playlist_songs as f64)),
            ("session", encoded_songs(session)),
        ])
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn library_fields(&self, database: &Database) -> Fields {
        let snapshot = LibrarySnapshot::load(database).await;
        let history = GetListeningHistoryResponse {
            entries: snapshot.history,
            ..Default::default()
        };
        fields([
            ("history", encoded(&history)),
            ("favorites", encoded_songs(snapshot.favorites)),
            ("playlist_songs", encoded_songs(snapshot.playlist_songs)),
            ("library", encoded_songs(snapshot.songs)),
        ])
    }
}

/// Reads the recommendation settings. Unset ones are left out, the extension
/// knows the defaults.
#[tracing::instrument(level = "debug", skip_all)]
fn preference_fields(prefs: &PreferenceConfig) -> Fields {
    let texts = [
        ("engine_mode", &RECOMMENDATION_ENGINE_MODE),
        ("vibe", &RECOMMENDATION_VIBE),
        ("language_mode", &RECOMMENDATION_LANGUAGE_MODE),
        ("preferred_languages", &RECOMMENDATION_PREFERRED_LANGUAGES),
        ("preferred_genres", &RECOMMENDATION_PREFERRED_GENRES),
    ];
    let mut fields: Fields = texts
        .into_iter()
        .filter_map(|(key, preference)| {
            let value = prefs.load(preference).value::<String>()?;
            Some((key.to_string(), text(&value)))
        })
        .collect();
    if let Some(percent) = prefs.load(&RECOMMENDATION_EXPLORATION_RATIO).value::<f32>() {
        fields.insert(
            "exploration_percent".to_string(),
            number(f64::from(percent)),
        );
    }
    if let Some(enabled) = prefs.load(&RECOMMENDATION_ONLINE_DISCOVERY).value::<bool>() {
        fields.insert(
            "online_discovery".to_string(),
            value(Kind::BoolValue(enabled)),
        );
    }
    fields.insert(
        "timezone_offset_minutes".to_string(),
        number(f64::from(local_timezone_offset_minutes())),
    );
    fields
}

#[tracing::instrument(level = "trace", skip_all)]
fn log_failure(action: &str, error: &RecommendationError) {
    if matches!(error, RecommendationError::NotInstalled) {
        tracing::debug!("Cannot {}: {}", action, error);
    } else {
        tracing::error!("Failed to {}: {}", action, error);
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn fields<const N: usize>(entries: [(&str, Value); N]) -> Fields {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_string(), value))
        .collect()
}

#[tracing::instrument(level = "trace", skip_all)]
fn value(kind: Kind) -> Value { Value { kind: Some(kind) } }

#[tracing::instrument(level = "trace", skip_all)]
fn text(raw: &str) -> Value { value(Kind::StringValue(raw.to_string())) }

#[tracing::instrument(level = "trace", skip_all)]
fn number(raw: f64) -> Value { value(Kind::NumberValue(raw)) }

/// Requests can only carry JSON-like values, so messages are sent as base64.
#[tracing::instrument(level = "trace", skip_all)]
fn encoded(message: &impl Message) -> Value {
    value(Kind::StringValue(
        BASE64_STANDARD.encode(message.encode_to_vec()),
    ))
}

#[tracing::instrument(level = "trace", skip_all)]
fn encoded_songs(songs: Vec<Song>) -> Value {
    encoded(&SearchResult {
        songs,
        ..Default::default()
    })
}

#[tracing::instrument(level = "trace", skip_all)]
fn current_unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(1_704_535_200)
}
