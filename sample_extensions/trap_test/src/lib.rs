#![no_main]

use moosync_edk::{
    MoosyncResult,
    api::{
        Accounts, ContextMenu, DatabaseEvents, Extension, PlayerEvents, PlayerProvider,
        PreferenceEvents, Provider, get_time, register_extension,
    },
    cache::{get_cache, set_cache},
    handler::MoosyncError,
    types::{
        ContextMenuActionRequest, ContextMenuActionResponse, CustomRequest, CustomRequestResponse,
        Duration, GetTimeRequest, OauthCallbackRequest, OauthCallbackResponse,
        PerformAccountLoginRequest, PerformAccountLoginResponse, PlaybackDetailsRequestedRequest,
        PlaybackDetailsRequestedResponse, RequestedAlbumSongsRequest, RequestedAlbumSongsResponse,
        RequestedArtistSongsRequest, RequestedArtistSongsResponse, RequestedCoverArtRequest,
        RequestedCoverArtResponse, RequestedLyricsRequest, RequestedLyricsResponse,
        RequestedPlaylistContextMenuRequest, RequestedPlaylistContextMenuResponse,
        RequestedPlaylistSongsRequest, RequestedPlaylistSongsResponse, RequestedPlaylistsRequest,
        RequestedPlaylistsResponse, RequestedRecommendationsRequest,
        RequestedRecommendationsResponse, RequestedSearchResultRequest,
        RequestedSearchResultResponse, RequestedSongContextMenuRequest,
        RequestedSongContextMenuResponse, RequestedSongFromIdRequest, RequestedSongFromIdResponse,
    },
};

struct TrapTestExtension;

impl PlayerProvider for TrapTestExtension {}
impl Extension for TrapTestExtension {}
impl DatabaseEvents for TrapTestExtension {}
impl PreferenceEvents for TrapTestExtension {}
impl PlayerEvents for TrapTestExtension {}

impl Accounts for TrapTestExtension {
    fn perform_account_login(
        &self,
        _req: PerformAccountLoginRequest,
    ) -> MoosyncResult<PerformAccountLoginResponse> {
        Ok(PerformAccountLoginResponse {
            url: String::new(),
            device_code: None,
            extra_content: None,
            webview: None,
        })
    }

    fn oauth_callback(&self, _req: OauthCallbackRequest) -> MoosyncResult<OauthCallbackResponse> {
        Ok(OauthCallbackResponse {
            extra_content: None,
        })
    }
}

impl Provider for TrapTestExtension {
    fn requested_playlists(
        &self,
        _req: RequestedPlaylistsRequest,
    ) -> MoosyncResult<RequestedPlaylistsResponse> {
        Ok(RequestedPlaylistsResponse { playlists: vec![] })
    }

    fn requested_playlist_songs(
        &self,
        _req: RequestedPlaylistSongsRequest,
    ) -> MoosyncResult<RequestedPlaylistSongsResponse> {
        Ok(RequestedPlaylistSongsResponse {
            songs: vec![],
            next_page_token: None,
        })
    }

    fn playback_details_requested(
        &self,
        _req: PlaybackDetailsRequestedRequest,
    ) -> MoosyncResult<PlaybackDetailsRequestedResponse> {
        Ok(PlaybackDetailsRequestedResponse {
            duration: Some(Duration {
                seconds: 0,
                nanos: 0,
            }),
            url: String::new(),
            decryption_key: None,
            ..Default::default()
        })
    }

    fn requested_search_result(
        &self,
        _req: RequestedSearchResultRequest,
    ) -> MoosyncResult<RequestedSearchResultResponse> {
        Ok(RequestedSearchResultResponse {
            songs: vec![],
            playlists: vec![],
            artists: vec![],
            albums: vec![],
        })
    }

    fn requested_recommendations(
        &self,
        _req: RequestedRecommendationsRequest,
    ) -> MoosyncResult<RequestedRecommendationsResponse> {
        Ok(RequestedRecommendationsResponse { songs: vec![] })
    }

    fn custom_request(&self, req: CustomRequest) -> MoosyncResult<CustomRequestResponse> {
        match req.request_id.as_str() {
            "ping" => Ok(CustomRequestResponse {
                mime_type: Some("text/plain".to_string()),
                data: Some(b"pong".to_vec()),
                redirect_url: None,
            }),
            "trap" => {
                #[cfg(target_arch = "wasm32")]
                core::arch::wasm32::unreachable();
                #[cfg(not(target_arch = "wasm32"))]
                unreachable!("intentional trap");
            }
            "trap_once" => {
                let already_trapped = get_cache::<CustomRequestResponse>("trap_once_done")
                    .ok()
                    .flatten()
                    .is_some();
                if !already_trapped {
                    let _ = set_cache(
                        "trap_once_done",
                        &CustomRequestResponse {
                            data: Some(vec![1]),
                            ..Default::default()
                        },
                    );
                    #[cfg(target_arch = "wasm32")]
                    core::arch::wasm32::unreachable();
                    #[cfg(not(target_arch = "wasm32"))]
                    unreachable!("intentional one-shot trap");
                }
                Ok(CustomRequestResponse {
                    mime_type: Some("text/plain".to_string()),
                    data: Some(b"recovered".to_vec()),
                    redirect_url: None,
                })
            }
            "spin" => loop {
                core::hint::spin_loop();
            },
            "slow" => {
                let start = std::time::Instant::now();
                while start.elapsed() < std::time::Duration::from_millis(250) {
                    core::hint::spin_loop();
                }
                Ok(CustomRequestResponse {
                    mime_type: Some("text/plain".to_string()),
                    data: Some(b"done".to_vec()),
                    redirect_url: None,
                })
            }
            "app_error" => Err(MoosyncError::String("normal application error".to_string())),
            _ => Ok(CustomRequestResponse {
                mime_type: None,
                data: None,
                redirect_url: None,
            }),
        }
    }

    fn requested_artist_songs(
        &self,
        _req: RequestedArtistSongsRequest,
    ) -> MoosyncResult<RequestedArtistSongsResponse> {
        Ok(RequestedArtistSongsResponse {
            songs: vec![],
            next_page_token: None,
        })
    }

    fn requested_album_songs(
        &self,
        _req: RequestedAlbumSongsRequest,
    ) -> MoosyncResult<RequestedAlbumSongsResponse> {
        Ok(RequestedAlbumSongsResponse {
            songs: vec![],
            next_page_token: None,
        })
    }

    fn requested_song_from_id(
        &self,
        _req: RequestedSongFromIdRequest,
    ) -> MoosyncResult<RequestedSongFromIdResponse> {
        Ok(RequestedSongFromIdResponse { song: None })
    }

    fn requested_lyrics(
        &self,
        _req: RequestedLyricsRequest,
    ) -> MoosyncResult<RequestedLyricsResponse> {
        Ok(RequestedLyricsResponse { lyrics: None })
    }

    fn requested_cover_art(
        &self,
        _req: RequestedCoverArtRequest,
    ) -> MoosyncResult<RequestedCoverArtResponse> {
        Ok(RequestedCoverArtResponse { cover_urls: vec![] })
    }
}

impl ContextMenu for TrapTestExtension {
    fn requested_song_context_menu(
        &self,
        _req: RequestedSongContextMenuRequest,
    ) -> MoosyncResult<RequestedSongContextMenuResponse> {
        Ok(RequestedSongContextMenuResponse { menu: None })
    }

    fn requested_playlist_context_menu(
        &self,
        _req: RequestedPlaylistContextMenuRequest,
    ) -> MoosyncResult<RequestedPlaylistContextMenuResponse> {
        Ok(RequestedPlaylistContextMenuResponse { menu: None })
    }

    fn context_menu_action(
        &self,
        _req: ContextMenuActionRequest,
    ) -> MoosyncResult<ContextMenuActionResponse> {
        Ok(ContextMenuActionResponse {})
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn init() {
    register_extension(Box::new(TrapTestExtension)).unwrap();
    let _ = get_time(GetTimeRequest {});
}
