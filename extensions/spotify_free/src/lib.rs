#![no_main]
//! Spotify Sync (Free Account) — syncs your Spotify playlists and Liked Songs
//! using Spotify's web-player API (`sp_dc` cookie or public playlist URLs),
//! requiring no Spotify Premium plan and no Spotify Developer API app.
//!
//! Tracks play automatically through whichever streaming extension you have
//! installed (YouTube, Tidal, SoundCloud, etc.).

mod client;
mod protocol;

use std::sync::Mutex;

use client::SpotifyWebClient;
use moosync_edk::{
    MoosyncResult,
    api::{
        Accounts, ContextMenu, DatabaseEvents, Extension, PlayerEvents, PlayerProvider,
        PreferenceEvents, Provider, register_extension, register_user_preference,
    },
    preferences::{get_trimmed_pref, text_input_pref},
    types::{
        PreferenceChangedRequest, RegisterUserPreferenceRequest, RequestedPlaylistSongsRequest,
        RequestedPlaylistSongsResponse, RequestedPlaylistsRequest, RequestedPlaylistsResponse,
    },
    warn,
};
use protocol::{normalize_sp_dc_cookie, parse_public_playlist_ids};

const PREF_SP_DC_COOKIE: &str = "sp_dc_cookie";
const PREF_PUBLIC_PLAYLIST_URLS: &str = "public_playlist_urls";

struct SpotifyFreeExtension {
    client: Mutex<SpotifyWebClient>,
}

impl SpotifyFreeExtension {
    fn new() -> Self {
        Self {
            client: Mutex::new(SpotifyWebClient::new()),
        }
    }

    fn load_credentials() -> (Option<String>, Vec<String>) {
        let sp_dc =
            get_trimmed_pref(PREF_SP_DC_COOKIE).and_then(|raw| normalize_sp_dc_cookie(&raw));
        let public_ids = get_trimmed_pref(PREF_PUBLIC_PLAYLIST_URLS)
            .map(|raw| parse_public_playlist_ids(&raw))
            .unwrap_or_default();
        (sp_dc, public_ids)
    }
}

impl Extension for SpotifyFreeExtension {}
impl Accounts for SpotifyFreeExtension {}
impl ContextMenu for SpotifyFreeExtension {}
impl DatabaseEvents for SpotifyFreeExtension {}
impl PlayerEvents for SpotifyFreeExtension {}
impl PlayerProvider for SpotifyFreeExtension {}

impl PreferenceEvents for SpotifyFreeExtension {
    fn preference_changed(&self, _req: PreferenceChangedRequest) -> MoosyncResult<()> {
        self.client
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear_auth_cache();
        Ok(())
    }
}

impl Provider for SpotifyFreeExtension {
    fn requested_playlists(
        &self,
        req: RequestedPlaylistsRequest,
    ) -> MoosyncResult<RequestedPlaylistsResponse> {
        let (sp_dc, public_ids) = Self::load_credentials();
        if sp_dc.is_none() && public_ids.is_empty() {
            return Ok(RequestedPlaylistsResponse {
                playlists: Vec::new(),
            });
        }
        let playlists = self
            .client
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .fetch_playlists(sp_dc.as_deref(), &public_ids, req.refresh)?;
        Ok(RequestedPlaylistsResponse { playlists })
    }

    fn requested_playlist_songs(
        &self,
        req: RequestedPlaylistSongsRequest,
    ) -> MoosyncResult<RequestedPlaylistSongsResponse> {
        let (sp_dc, _public_ids) = Self::load_credentials();
        let (songs, next_page_token) = self
            .client
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .fetch_playlist_songs(sp_dc.as_deref(), &req.id, req.page_token.as_deref())?;
        Ok(RequestedPlaylistSongsResponse {
            songs,
            next_page_token,
        })
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn init() {
    if let Err(error) = register_extension(Box::new(SpotifyFreeExtension::new())) {
        warn!("Failed to register Spotify Sync extension: {:?}", error);
        return;
    }
    let prefs = vec![
        text_input_pref(
            PREF_SP_DC_COOKIE,
            "Spotify sp_dc Cookie (Free Account)",
            "Log in to open.spotify.com, press F12 -> Application -> Cookies -> open.spotify.com -> copy the sp_dc value. Syncs private playlists & Liked Songs on free accounts.",
            Some(""),
        ),
        text_input_pref(
            PREF_PUBLIC_PLAYLIST_URLS,
            "Public Playlist URLs (Optional, No Login Needed)",
            "Comma- or newline-separated Spotify playlist links (e.g. https://open.spotify.com/playlist/...).",
            Some(""),
        ),
    ];
    if let Err(error) = register_user_preference(RegisterUserPreferenceRequest { prefs }) {
        warn!("Failed to register Spotify Sync preferences: {:?}", error);
    }
}
