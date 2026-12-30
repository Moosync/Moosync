use extensions::ExtensionError;
use extensions_proto::moosync::types::{
    ExtensionProviderScope, GetAnalyticsRequest, GetAnalyticsResponse, GetListeningHistoryRequest,
    GetListeningHistoryResponse, GetTopArtistsRequest, GetTopArtistsResponse, GetTopGenresRequest,
    GetTopGenresResponse,
};
use tracing::Instrument;

use super::StateReplyHandler;

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_analytics(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetAnalyticsRequest,
) -> Result<GetAnalyticsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::Analytics)?;
    let database = handler.state_manager.get_database();
    let options = request.options.unwrap_or_default();
    let paged = handler
        .runtime
        .block_on(async move { database.get_song_analytics(options).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(GetAnalyticsResponse {
        total_listen_time: paged.total_listen_time,
        songs: paged.songs,
        next_page_token: paged.next_page_token,
        total_count: paged.total_count,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_top_artists(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetTopArtistsRequest,
) -> Result<GetTopArtistsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::Analytics)?;
    let database = handler.state_manager.get_database();
    let options = request.options.unwrap_or_default();
    let paged = handler
        .runtime
        .block_on(async move { database.get_top_artists(options).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(GetTopArtistsResponse {
        artists: paged.artists,
        next_page_token: paged.next_page_token,
        total_count: paged.total_count,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_top_genres(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetTopGenresRequest,
) -> Result<GetTopGenresResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::Analytics)?;
    let database = handler.state_manager.get_database();
    let options = request.options.unwrap_or_default();
    let paged = handler
        .runtime
        .block_on(async move { database.get_top_genres(options).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(GetTopGenresResponse {
        genres: paged.genres,
        next_page_token: paged.next_page_token,
        total_count: paged.total_count,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_listening_history(
    handler: &StateReplyHandler,
    package_name: &str,
    request: GetListeningHistoryRequest,
) -> Result<GetListeningHistoryResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::Analytics)?;
    let database = handler.state_manager.get_database();
    let options = request.options.unwrap_or_default();
    let paged = handler
        .runtime
        .block_on(async move { database.get_listening_history(options).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(GetListeningHistoryResponse {
        entries: paged.entries,
        next_page_token: paged.next_page_token,
        total_count: paged.total_count,
    })
}
