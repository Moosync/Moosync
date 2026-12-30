use extensions::{ExtensionError, ExtensionGroupExt};
use extensions_proto::moosync::types::{
    ExtensionProviderScope, GetProviderAlbumSongsRequest, GetProviderAlbumSongsResponse,
    GetProviderArtistSongsRequest, GetProviderArtistSongsResponse, GetProviderLyricsRequest,
    GetProviderLyricsResponse, GetProviderPlaybackDetailsRequest,
    GetProviderPlaybackDetailsResponse, GetProviderPlaylistContentRequest,
    GetProviderPlaylistContentResponse, GetProviderPlaylistsRequest, GetProviderPlaylistsResponse,
    GetProviderRecommendationsRequest, GetProviderRecommendationsResponse, ListProvidersRequest,
    ListProvidersResponse, PlaybackDetailsRequestedRequest, ProviderStatus,
    RequestedAlbumSongsRequest, RequestedArtistSongsRequest, RequestedLyricsRequest,
    RequestedPlaylistSongsRequest, RequestedPlaylistsRequest, RequestedRecommendationsRequest,
    RequestedSearchResultRequest, SearchProvidersRequest, SearchProvidersResponse,
};
use futures::StreamExt;
use tracing::Instrument;
use types::prelude::ScopeListExt;

use super::StateReplyHandler;

#[tracing::instrument(level = "debug", skip_all)]
async fn collect_search_responses(
    group: &(impl ExtensionGroupExt + ?Sized),
    query: &str,
) -> SearchProvidersResponse {
    let mut combined = SearchProvidersResponse::default();
    let mut stream = group.with(|extension| {
        let query = query.to_string();
        async move {
            extension
                .get_search_result(RequestedSearchResultRequest { query })
                .await
        }
        .in_current_span()
    });
    while let Some(result) = stream.next().await {
        match result {
            Ok(search_result) => {
                combined.songs.extend(search_result.songs);
                combined.playlists.extend(search_result.playlists);
                combined.artists.extend(search_result.artists);
                combined.albums.extend(search_result.albums);
            }
            Err(error) => {
                tracing::error!("Provider search failed: {:?}", error);
            }
        }
    }
    combined
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn list_providers(
    handler: &StateReplyHandler,
    package_name: &str,
    request: ListProvidersRequest,
) -> Result<ListProvidersResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let required_scope = match request.scope {
        Some(raw) => Some(
            ExtensionProviderScope::try_from(raw)
                .map_err(|_| ExtensionError::Sanitize(format!("Invalid provider scope: {raw}")))?,
        ),
        None => None,
    };
    let providers = handler
        .state_manager
        .get_extension_handler()
        .get_active_extensions()
        .into_iter()
        .filter(|extension| {
            required_scope.is_none_or(|scope| extension.manifest.contains_scope(scope))
        })
        .map(|extension| {
            let scopes: Vec<i32> = extension
                .manifest
                .scopes
                .iter()
                .map(|scope_permission| scope_permission.scope)
                .collect();
            let account = extension.get_accounts().into_iter().next();
            let (logged_in, user_name, bg_color, account_id) = match account {
                Some(detail) => (
                    detail.logged_in,
                    detail.username,
                    detail.bg_color,
                    detail.id,
                ),
                None => (false, None, String::new(), String::new()),
            };
            ProviderStatus {
                key: extension.get_package_name().to_string(),
                name: extension.manifest.display_name.clone(),
                user_name,
                logged_in,
                bg_color,
                account_id,
                scopes,
            }
        })
        .collect();
    Ok(ListProvidersResponse { providers })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn search_providers(
    handler: &StateReplyHandler,
    package_name: &str,
    request: SearchProvidersRequest,
) -> Result<SearchProvidersResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let extension_handler = handler.state_manager.get_extension_handler();
    let query = request.query;
    let filter_providers = request.providers;
    let response = handler.runtime.block_on(
        async move {
            if filter_providers.is_empty() {
                let group = extension_handler
                    .get_extensions_with_scope(ExtensionProviderScope::Search)
                    .await;
                collect_search_responses(&group, &query).await
            } else {
                let selected: Vec<_> = extension_handler
                    .get_active_extensions()
                    .into_iter()
                    .filter(|extension| {
                        extension
                            .manifest
                            .contains_scope(ExtensionProviderScope::Search)
                            && filter_providers
                                .iter()
                                .any(|provider| provider == extension.get_package_name())
                    })
                    .collect();
                collect_search_responses(selected.as_slice(), &query).await
            }
        }
        .in_current_span(),
    );
    Ok(response)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_provider_playlists(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetProviderPlaylistsRequest,
) -> Result<GetProviderPlaylistsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let extension = handler.get_extension(&request.provider)?;
    let response = handler.runtime.block_on(
        async move {
            extension
                .get_playlists(RequestedPlaylistsRequest {
                    refresh: request.refresh,
                })
                .await
        }
        .in_current_span(),
    )?;
    Ok(GetProviderPlaylistsResponse {
        playlists: response.playlists,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_provider_playlist_content(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetProviderPlaylistContentRequest,
) -> Result<GetProviderPlaylistContentResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let extension = handler.get_extension(&request.provider)?;
    let response = handler.runtime.block_on(
        async move {
            extension
                .get_playlist_songs(RequestedPlaylistSongsRequest {
                    id: request.playlist_id,
                    refresh: request.refresh,
                    page_token: request.page_token,
                })
                .await
        }
        .in_current_span(),
    )?;
    Ok(GetProviderPlaylistContentResponse {
        songs: response.songs,
        next_page_token: response.next_page_token,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_provider_playback_details(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetProviderPlaybackDetailsRequest,
) -> Result<GetProviderPlaybackDetailsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let song = request.song.ok_or(ExtensionError::MissingSong)?;
    let extension = handler.get_extension(&request.provider)?;
    let details = handler.runtime.block_on(
        async move {
            extension
                .playback_details_requested(PlaybackDetailsRequestedRequest {
                    song: Some(song),
                    is_prefetch: request.is_prefetch,
                })
                .await
        }
        .in_current_span(),
    )?;
    Ok(GetProviderPlaybackDetailsResponse {
        details: Some(details),
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_provider_recommendations(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetProviderRecommendationsRequest,
) -> Result<GetProviderRecommendationsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let extension_handler = handler.state_manager.get_extension_handler();
    if let Some(provider) = request.provider {
        let extension = extension_handler.get_extension(&provider)?;
        let response = handler.runtime.block_on(
            async move {
                extension
                    .get_recommendations(RequestedRecommendationsRequest {
                        refresh: request.refresh,
                        related_songs: request.related_songs,
                        ..Default::default()
                    })
                    .await
            }
            .in_current_span(),
        )?;
        return Ok(GetProviderRecommendationsResponse {
            songs: response.songs,
        });
    }

    let songs = handler.runtime.block_on(
        async move {
            let extensions = extension_handler
                .get_extensions_with_scope(ExtensionProviderScope::Recommendations)
                .await;
            let mut combined = Vec::new();
            let mut stream = extensions.with(|extension| {
                let related_songs = request.related_songs.clone();
                async move {
                    extension
                        .get_recommendations(RequestedRecommendationsRequest {
                            refresh: request.refresh,
                            related_songs,
                            ..Default::default()
                        })
                        .await
                }
                .in_current_span()
            });
            while let Some(result) = stream.next().await {
                match result {
                    Ok(response) => combined.extend(response.songs),
                    Err(error) => {
                        tracing::error!("Provider recommendations failed: {:?}", error);
                    }
                }
            }
            combined
        }
        .in_current_span(),
    );
    Ok(GetProviderRecommendationsResponse { songs })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_provider_lyrics(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetProviderLyricsRequest,
) -> Result<GetProviderLyricsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let song = request.song.ok_or(ExtensionError::MissingSong)?;
    let extension_handler = handler.state_manager.get_extension_handler();
    if let Some(provider) = request.provider {
        let extension = extension_handler.get_extension(&provider)?;
        let response = handler.runtime.block_on(
            async move {
                extension
                    .get_lyrics(RequestedLyricsRequest { song: Some(song) })
                    .await
            }
            .in_current_span(),
        )?;
        return Ok(GetProviderLyricsResponse {
            lyrics: response.lyrics,
        });
    }

    let lyrics = handler.runtime.block_on(
        async move {
            let extensions = extension_handler
                .get_extensions_with_scope(ExtensionProviderScope::Lyrics)
                .await;
            let mut stream = extensions.with(|extension| {
                let song = song.clone();
                async move {
                    extension
                        .get_lyrics(RequestedLyricsRequest { song: Some(song) })
                        .await
                }
                .in_current_span()
            });
            while let Some(result) = stream.next().await {
                match result {
                    Ok(response) if response.lyrics.is_some() => return response.lyrics,
                    Ok(_) => {}
                    Err(error) => {
                        tracing::error!("Provider lyrics fetch failed: {:?}", error);
                    }
                }
            }
            None
        }
        .in_current_span(),
    );
    Ok(GetProviderLyricsResponse { lyrics })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_provider_artist_songs(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetProviderArtistSongsRequest,
) -> Result<GetProviderArtistSongsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let extension = handler.get_extension(&request.provider)?;
    let response = handler.runtime.block_on(
        async move {
            extension
                .get_artist_songs(RequestedArtistSongsRequest {
                    artist: request.artist,
                    page_token: request.page_token,
                })
                .await
        }
        .in_current_span(),
    )?;
    Ok(GetProviderArtistSongsResponse {
        songs: response.songs,
        next_page_token: response.next_page_token,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_provider_album_songs(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetProviderAlbumSongsRequest,
) -> Result<GetProviderAlbumSongsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::ProviderAccess)?;
    let extension = handler.get_extension(&request.provider)?;
    let response = handler.runtime.block_on(
        async move {
            extension
                .get_album_songs(RequestedAlbumSongsRequest {
                    album: request.album,
                    page_token: request.page_token,
                })
                .await
        }
        .in_current_span(),
    )?;
    Ok(GetProviderAlbumSongsResponse {
        songs: response.songs,
        next_page_token: response.next_page_token,
    })
}
