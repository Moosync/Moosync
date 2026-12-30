//! HTTP client for Spotify's free web-player API using Moosync's host runner.

use std::collections::HashMap;

use moosync_edk::{
    api::{host_get_cache, host_set_cache, unix_timestamp},
    handler::MoosyncError,
    http::{HttpRequest, request},
    serde_json::{self, Value, json},
    types::{
        Album, Artist, Duration, GetCacheRequest, InnerSong, Playlist, SetCacheRequest, Song,
        SongType,
    },
    warn,
};

use crate::protocol::{
    LIKED_SONGS_PLAYLIST_ID, SpotifyPlaylistMeta, SpotifyTrackMeta, decode_totp_secret,
    extract_app_server_config, extract_query_hashes, extract_totp_secret,
    extract_web_player_js_urls, generate_totp, parse_library_tracks, parse_library_v3_playlists,
    parse_playlist_contents, parse_playlist_metadata,
};

const OPEN_SPOTIFY_URL: &str = "https://open.spotify.com/";
const TOKEN_URL: &str = "https://open.spotify.com/api/token";
const CLIENT_TOKEN_URL: &str = "https://clienttoken.spotify.com/v1/clienttoken";
const PATHFINDER_URL: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const BUNDLE_CACHE_KEY: &str = "spotify_free::bundle_v2";
const BUNDLE_CACHE_TTL_SECS: u64 = 6 * 3_600;
const PLAYLIST_CACHE_TTL_SECS: u64 = 300;
const PAGE_LIMIT: usize = 50;
const HTTP_TIMEOUT_MS: u64 = 10_000;

#[derive(Debug, Clone)]
struct BundleInfo {
    client_version: String,
    totp_secret: String,
    totp_version: u32,
    query_hashes: HashMap<String, String>,
}

impl BundleInfo {
    fn to_json(&self) -> Value {
        json!({
            "client_version": self.client_version,
            "totp_secret": self.totp_secret,
            "totp_version": self.totp_version,
            "query_hashes": self.query_hashes,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        let client_version = value.get("client_version")?.as_str()?.to_string();
        let totp_secret = value.get("totp_secret")?.as_str()?.to_string();
        let totp_version = value.get("totp_version")?.as_u64()? as u32;
        let query_hashes = value
            .get("query_hashes")
            .and_then(Value::as_object)
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        Some(Self {
            client_version,
            totp_secret,
            totp_version,
            query_hashes,
        })
    }
}

#[derive(Debug, Clone)]
struct AuthTokens {
    access_token: String,
    client_token: String,
    expires_at_secs: u64,
    is_anonymous: bool,
    client_version: String,
}

#[derive(Default)]
pub struct SpotifyWebClient {
    cached_tokens: Option<AuthTokens>,
}

impl SpotifyWebClient {
    pub fn new() -> Self { Self::default() }

    pub fn clear_auth_cache(&mut self) {
        self.cached_tokens = None;
        let _ = host_set_cache(SetCacheRequest {
            key: "spotify_free::playlists".to_string(),
            data: Vec::new(),
            ttl_seconds: Some(1),
        });
    }

    fn now_secs() -> u64 { unix_timestamp().unwrap_or(1_704_535_200) }

    fn load_bundle_info() -> Result<BundleInfo, MoosyncError> {
        if let Ok(cached) = host_get_cache(GetCacheRequest {
            key: BUNDLE_CACHE_KEY.to_string(),
        }) {
            if let Some(bytes) = cached.data {
                if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                    if let Some(info) = BundleInfo::from_json(&value) {
                        if !info.totp_secret.is_empty() && !info.client_version.is_empty() {
                            return Ok(info);
                        }
                    }
                }
            }
        }

        let html_req = HttpRequest::get(OPEN_SPOTIFY_URL)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "text/html,application/xhtml+xml")
            .timeout_ms(HTTP_TIMEOUT_MS);
        let html_resp = request(&html_req)?;
        if !html_resp.is_success() {
            return Err(MoosyncError::String(format!(
                "Failed to load open.spotify.com ({})",
                html_resp.status_code
            )));
        }
        let html = html_resp
            .text()
            .map_err(|err| MoosyncError::String(err.to_string()))?;
        let (client_version, _build_version) =
            extract_app_server_config(&html).ok_or_else(|| {
                MoosyncError::String("Could not parse Spotify appServerConfig".to_string())
            })?;
        let js_urls = extract_web_player_js_urls(&html);
        let mut totp_secret_pair: Option<(String, u32)> = None;
        let mut query_hashes = HashMap::new();

        for url in js_urls.into_iter().take(6) {
            let js_req = HttpRequest::get(&url)
                .header("User-Agent", USER_AGENT)
                .timeout_ms(HTTP_TIMEOUT_MS);
            if let Ok(js_resp) = request(&js_req) {
                if js_resp.is_success() {
                    if let Ok(js_text) = js_resp.text() {
                        if totp_secret_pair.is_none() && url.contains("/web-player.") {
                            totp_secret_pair = extract_totp_secret(&js_text);
                        }
                        if totp_secret_pair.is_none() {
                            totp_secret_pair = extract_totp_secret(&js_text);
                        }
                        query_hashes.extend(extract_query_hashes(&js_text));
                    }
                }
            }
        }

        let (totp_secret, totp_version) = totp_secret_pair.ok_or_else(|| {
            MoosyncError::String("Could not find Spotify web-player TOTP secret".to_string())
        })?;
        let info = BundleInfo {
            client_version,
            totp_secret,
            totp_version,
            query_hashes,
        };
        if let Ok(bytes) = serde_json::to_vec(&info.to_json()) {
            let _ = host_set_cache(SetCacheRequest {
                key: BUNDLE_CACHE_KEY.to_string(),
                data: bytes,
                ttl_seconds: Some(BUNDLE_CACHE_TTL_SECS),
            });
        }
        Ok(info)
    }

    fn ensure_tokens(
        &mut self,
        sp_dc: Option<&str>,
    ) -> Result<(AuthTokens, BundleInfo), MoosyncError> {
        let bundle = Self::load_bundle_info()?;
        let now = Self::now_secs();
        if let Some(tokens) = &self.cached_tokens {
            let requires_auth = sp_dc.is_some();
            if tokens.expires_at_secs > now + 60 && (!requires_auth || !tokens.is_anonymous) {
                return Ok((tokens.clone(), bundle));
            }
        }

        let secret_bytes = decode_totp_secret(&bundle.totp_secret);
        let totp = generate_totp(&secret_bytes, now, 30, 6);
        let token_url = format!(
            "{TOKEN_URL}?reason=init&productType=web-player&totp={totp}&totpServer={totp}&totpVer={}",
            bundle.totp_version
        );
        let mut req = HttpRequest::get(&token_url)
            .header("User-Agent", USER_AGENT)
            .header("Origin", "https://open.spotify.com")
            .header("Referer", "https://open.spotify.com/")
            .timeout_ms(HTTP_TIMEOUT_MS);
        if let Some(cookie) = sp_dc {
            req = req.header("Cookie", format!("sp_dc={cookie}"));
        }
        let resp = request(&req)?;
        if !resp.is_success() {
            return Err(MoosyncError::String(format!(
                "Spotify token request failed ({}): check your sp_dc cookie",
                resp.status_code
            )));
        }
        let body: Value = resp
            .json()
            .map_err(|err| MoosyncError::String(err.to_string()))?;
        let access_token = body
            .get("accessToken")
            .and_then(Value::as_str)
            .ok_or_else(|| MoosyncError::String("Missing accessToken in response".to_string()))?
            .to_string();
        let client_id = body
            .get("clientId")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let expires_at_secs = body
            .get("accessTokenExpirationTimestampMs")
            .and_then(Value::as_u64)
            .map(|ms| ms / 1000)
            .unwrap_or(now + 1800);
        let is_anonymous = body
            .get("isAnonymous")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if sp_dc.is_some() && is_anonymous {
            return Err(MoosyncError::String(
                "Spotify rejected your sp_dc cookie (session downgraded to guest)".to_string(),
            ));
        }

        let client_token = self.fetch_client_token(&bundle.client_version, &client_id)?;
        let tokens = AuthTokens {
            access_token,
            client_token,
            expires_at_secs,
            is_anonymous,
            client_version: bundle.client_version.clone(),
        };
        self.cached_tokens = Some(tokens.clone());
        Ok((tokens, bundle))
    }

    fn fetch_client_token(
        &self,
        client_version: &str,
        client_id: &str,
    ) -> Result<String, MoosyncError> {
        let payload = json!({
            "client_data": {
                "client_version": client_version,
                "client_id": client_id,
                "js_sdk_data": {
                    "device_brand": "unknown",
                    "device_model": "unknown",
                    "os": "macos",
                    "os_version": "15",
                    "device_id": "moosync-spotify-free",
                    "device_type": "computer"
                }
            }
        });
        let req = HttpRequest::post(CLIENT_TOKEN_URL)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .json(&payload)
            .map_err(|err| MoosyncError::String(err.to_string()))?
            .timeout_ms(HTTP_TIMEOUT_MS);
        let resp = request(&req)?;
        if !resp.is_success() {
            return Err(MoosyncError::String(format!(
                "Spotify clienttoken request failed ({})",
                resp.status_code
            )));
        }
        let body: Value = resp
            .json()
            .map_err(|err| MoosyncError::String(err.to_string()))?;
        body.pointer("/granted_token/token")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| MoosyncError::String("Missing granted_token.token".to_string()))
    }

    fn pathfinder_query(
        &mut self,
        sp_dc: Option<&str>,
        operation: &str,
        variables: Value,
    ) -> Result<Value, MoosyncError> {
        let (tokens, bundle) = self.ensure_tokens(sp_dc)?;
        let Some(query_hash) = bundle.query_hashes.get(operation) else {
            return Err(MoosyncError::String(format!(
                "Spotify web-player bundle did not include query hash for '{operation}'"
            )));
        };
        let payload = json!({
            "variables": variables,
            "operationName": operation,
            "extensions": {
                "persistedQuery": {
                    "version": 1,
                    "sha256Hash": query_hash
                }
            }
        });
        let req = HttpRequest::post(PATHFINDER_URL)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/json")
            .header("Authorization", format!("Bearer {}", tokens.access_token))
            .header("client-token", tokens.client_token)
            .header("spotify-app-version", tokens.client_version)
            .header("app-platform", "WebPlayer")
            .header("Origin", "https://open.spotify.com")
            .header("Referer", "https://open.spotify.com/")
            .json(&payload)
            .map_err(|err| MoosyncError::String(err.to_string()))?
            .timeout_ms(HTTP_TIMEOUT_MS);
        let resp = request(&req)?;
        if !resp.is_success() {
            return Err(MoosyncError::String(format!(
                "Spotify Pathfinder '{operation}' failed ({})",
                resp.status_code
            )));
        }
        resp.json()
            .map_err(|err| MoosyncError::String(err.to_string()))
    }

    pub fn fetch_playlists(
        &mut self,
        sp_dc: Option<&str>,
        public_ids: &[String],
        refresh: bool,
    ) -> Result<Vec<Playlist>, MoosyncError> {
        let cache_key = "spotify_free::playlists";
        if !refresh {
            if let Ok(cached) = host_get_cache(GetCacheRequest {
                key: cache_key.to_string(),
            }) {
                if let Some(bytes) = cached.data {
                    if !bytes.is_empty() {
                        if let Ok(Value::Array(items)) = serde_json::from_slice::<Value>(&bytes) {
                            let list: Vec<Playlist> = items
                                .iter()
                                .filter_map(StoredPlaylist::from_json)
                                .map(Into::into)
                                .collect();
                            return Ok(list);
                        }
                    }
                }
            }
        }

        let mut playlists = Vec::new();
        if sp_dc.is_some() {
            playlists.push(Playlist {
                playlist_id: Some(LIKED_SONGS_PLAYLIST_ID.to_string()),
                playlist_name: "Spotify · Liked Songs".to_string(),
                playlist_desc: Some("Synced from your free Spotify account.".to_string()),
                library_item: Some(true),
                ..Default::default()
            });
            let variables = json!({
                "limit": 50,
                "offset": 0,
                "filters": [],
                "order": Value::Null,
                "textFilter": "",
                "features": [],
                "folderUri": Value::Null,
                "flatten": false,
                "expandedFolders": [],
                "includeFoldersWhenFlattening": true
            });
            match self.pathfinder_query(sp_dc, "libraryV3", variables) {
                Ok(json) => {
                    for meta in parse_library_v3_playlists(&json) {
                        playlists.push(playlist_meta_to_proto(meta));
                    }
                }
                Err(error) => {
                    warn!("Failed to fetch Spotify libraryV3 playlists: {:?}", error);
                }
            }
        }

        for id in public_ids {
            let variables = json!({ "uri": format!("spotify:playlist:{id}") });
            match self.pathfinder_query(sp_dc, "fetchPlaylistMetadata", variables) {
                Ok(json) => {
                    if let Some(meta) = parse_playlist_metadata(&json, id) {
                        if !playlists
                            .iter()
                            .any(|existing| existing.playlist_id.as_deref() == Some(&meta.id))
                        {
                            playlists.push(playlist_meta_to_proto(meta));
                        }
                    }
                }
                Err(error) => {
                    warn!("Failed to fetch public Spotify playlist {id}: {:?}", error);
                }
            }
        }

        let stored = Value::Array(
            playlists
                .iter()
                .map(|p| StoredPlaylist::from(p).to_json())
                .collect(),
        );
        if let Ok(bytes) = serde_json::to_vec(&stored) {
            let _ = host_set_cache(SetCacheRequest {
                key: cache_key.to_string(),
                data: bytes,
                ttl_seconds: Some(PLAYLIST_CACHE_TTL_SECS),
            });
        }
        Ok(playlists)
    }

    pub fn fetch_playlist_songs(
        &mut self,
        sp_dc: Option<&str>,
        playlist_id: &str,
        page_token: Option<&str>,
    ) -> Result<(Vec<Song>, Option<String>), MoosyncError> {
        let raw_id = playlist_id
            .strip_prefix("app.moosync.spotify_free:")
            .unwrap_or(playlist_id);
        let offset = page_token
            .and_then(|t| t.parse::<usize>().ok())
            .unwrap_or(0);

        let (tracks, next_offset) = if raw_id == LIKED_SONGS_PLAYLIST_ID {
            let variables = json!({ "limit": PAGE_LIMIT, "offset": offset });
            let json = self.pathfinder_query(sp_dc, "fetchLibraryTracks", variables)?;
            parse_library_tracks(&json)
        } else {
            let variables = json!({
                "uri": format!("spotify:playlist:{raw_id}"),
                "offset": offset,
                "limit": PAGE_LIMIT,
                "enableWatchFeedEntrypoint": false,
                "includeEpisodeContentRatingsV2": true
            });
            let json = self.pathfinder_query(sp_dc, "fetchPlaylistContents", variables)?;
            parse_playlist_contents(&json)
        };

        let songs = tracks.into_iter().map(track_meta_to_song).collect();
        Ok((songs, next_offset.map(|n| n.to_string())))
    }
}

struct StoredPlaylist {
    id: String,
    name: String,
    description: Option<String>,
    cover_url: Option<String>,
    song_count: f64,
    library_item: bool,
}

impl StoredPlaylist {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "description": self.description,
            "cover_url": self.cover_url,
            "song_count": self.song_count,
            "library_item": self.library_item,
        })
    }

    fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            id: value.get("id")?.as_str()?.to_string(),
            name: value.get("name")?.as_str()?.to_string(),
            description: value
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
            cover_url: value
                .get("cover_url")
                .and_then(Value::as_str)
                .map(str::to_string),
            song_count: value
                .get("song_count")
                .and_then(Value::as_f64)
                .unwrap_or(0.0),
            library_item: value
                .get("library_item")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}

impl From<&Playlist> for StoredPlaylist {
    fn from(playlist: &Playlist) -> Self {
        Self {
            id: playlist.playlist_id.clone().unwrap_or_default(),
            name: playlist.playlist_name.clone(),
            description: playlist.playlist_desc.clone(),
            cover_url: playlist.playlist_coverpath.clone(),
            song_count: playlist.playlist_song_count,
            library_item: playlist.library_item.unwrap_or(false),
        }
    }
}

impl From<StoredPlaylist> for Playlist {
    fn from(stored: StoredPlaylist) -> Self {
        Self {
            playlist_id: Some(stored.id),
            playlist_name: stored.name,
            playlist_desc: stored.description,
            playlist_coverpath: stored.cover_url,
            playlist_song_count: stored.song_count,
            library_item: Some(stored.library_item),
            ..Default::default()
        }
    }
}

fn playlist_meta_to_proto(meta: SpotifyPlaylistMeta) -> Playlist {
    Playlist {
        playlist_id: Some(meta.id),
        playlist_name: meta.name,
        playlist_desc: meta.description,
        playlist_coverpath: meta.cover_url,
        playlist_song_count: f64::from(meta.song_count),
        library_item: Some(true),
        ..Default::default()
    }
}

fn track_meta_to_song(track: SpotifyTrackMeta) -> Song {
    let duration = (track.duration_ms > 0).then(|| Duration {
        seconds: (track.duration_ms / 1000) as i64,
        nanos: ((track.duration_ms % 1000) * 1_000_000) as i32,
    });
    let primary_artist = track.artists.first().cloned();
    let cover_url = track.cover_url;
    Song {
        song: Some(InnerSong {
            id: Some(format!("spotify_free:track:{}", track.id)),
            title: Some(track.title),
            duration,
            r#type: SongType::Url as i32,
            song_cover_path_high: cover_url.clone(),
            song_cover_path_low: cover_url.clone(),
            extension: None,
            playback_url: None,
            ..Default::default()
        }),
        album: track.album.map(|name| Album {
            album_name: Some(name),
            album_artist: primary_artist,
            album_coverpath_high: cover_url.clone(),
            album_coverpath_low: cover_url.clone(),
            ..Default::default()
        }),
        artists: track
            .artists
            .into_iter()
            .map(|name| Artist {
                artist_name: Some(name),
                artist_coverpath: cover_url.clone(),
                ..Default::default()
            })
            .collect(),
        genre: Vec::new(),
    }
}
