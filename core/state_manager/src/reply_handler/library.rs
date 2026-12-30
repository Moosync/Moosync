use std::time::{SystemTime, UNIX_EPOCH};

use extensions::ExtensionError;
use extensions_proto::moosync::types::{
    DeletePlaylistRequest, DeletePlaylistResponse, ExtensionProviderScope,
    RemoveFromPlaylistRequest, RemoveFromPlaylistResponse, RenamePlaylistRequest,
    RenamePlaylistResponse, TriggerScanRequest, TriggerScanResponse,
};
use songs_proto::moosync::types::{Album, Artist, Genre, GetSongOptions, Playlist, Song};
use tracing::{Instrument, error};
use types::prelude::SongsExt;

use super::StateReplyHandler;

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_song(
    handler: &StateReplyHandler,
    options: GetSongOptions,
) -> Result<Vec<Song>, ExtensionError> {
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(async move { database.get_songs_by_options(options).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_albums(
    handler: &StateReplyHandler,
    options: Album,
    inclusive: bool,
) -> Result<Vec<Album>, ExtensionError> {
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(async move { database.get_albums(options, inclusive).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_artists(
    handler: &StateReplyHandler,
    options: Artist,
    inclusive: bool,
) -> Result<Vec<Artist>, ExtensionError> {
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(async move { database.get_artists(options, inclusive).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_genres(
    handler: &StateReplyHandler,
    options: Genre,
    inclusive: bool,
) -> Result<Vec<Genre>, ExtensionError> {
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(async move { database.get_genres(options, inclusive).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_playlists(
    handler: &StateReplyHandler,
    options: Playlist,
    inclusive: bool,
) -> Result<Vec<Playlist>, ExtensionError> {
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(async move { database.get_playlists(options, inclusive).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn add_songs(
    handler: &StateReplyHandler,
    songs: Vec<Song>,
) -> Result<Vec<Song>, ExtensionError> {
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(async move { database.insert_songs(songs).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn remove_song(handler: &StateReplyHandler, song: Song) -> Result<bool, ExtensionError> {
    let Some(song_id) = song.get_id().map(|id| id.as_ref().to_string()) else {
        return Ok(false);
    };
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(async move { database.remove_songs(&[song_id]).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(true)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn update_song(handler: &StateReplyHandler, song: Song) -> Result<Song, ExtensionError> {
    if let Some(inner) = song.song.as_ref() {
        let database = handler.state_manager.get_database();
        let inner_clone = inner.clone();
        handler
            .runtime
            .block_on(async move { database.update_song(&inner_clone).await }.in_current_span())
            .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    }
    Ok(song)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn add_playlist(
    handler: &StateReplyHandler,
    playlist: Playlist,
) -> Result<String, ExtensionError> {
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(async move { database.create_playlist(playlist).await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn add_to_playlist(
    handler: &StateReplyHandler,
    playlist_id: String,
    songs: Vec<Song>,
) -> Result<bool, ExtensionError> {
    let database = handler.state_manager.get_database();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    handler.runtime.block_on(
        async move {
            let added = database
                .add_to_playlist(&playlist_id, &songs)
                .await
                .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
            for song in added {
                if let Err(err) = database.record_playlist_add(&song, now).await {
                    error!("Failed to record playlist add analytics: {:?}", err);
                }
            }
            Ok(true)
        }
        .in_current_span(),
    )
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn delete_playlist(
    handler: &StateReplyHandler,
    package_name: &str,
    request: DeletePlaylistRequest,
) -> Result<DeletePlaylistResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::LibraryControls)?;
    if request.playlist_id.is_empty() {
        return Err(ExtensionError::MissingPlaylist);
    }
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(
            async move { database.remove_playlist(&request.playlist_id).await }.in_current_span(),
        )
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(DeletePlaylistResponse { success: true })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn rename_playlist(
    handler: &StateReplyHandler,
    package_name: &str,
    request: RenamePlaylistRequest,
) -> Result<RenamePlaylistResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::LibraryControls)?;
    if request.playlist_id.is_empty() || request.name.trim().is_empty() {
        return Err(ExtensionError::MissingPlaylist);
    }
    let database = handler.state_manager.get_database();
    let playlist_id = request.playlist_id;
    let new_name = request.name;
    handler.runtime.block_on(
        async move {
            let matches = database
                .get_playlists(
                    Playlist {
                        playlist_id: Some(playlist_id.clone()),
                        ..Default::default()
                    },
                    false,
                )
                .await
                .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
            let mut playlist = matches.into_iter().next().ok_or_else(|| {
                ExtensionError::Sanitize(format!("Playlist '{playlist_id}' not found"))
            })?;
            playlist.playlist_name = new_name;
            database
                .update_playlist(playlist)
                .await
                .map_err(|error| ExtensionError::Sanitize(error.to_string()))
        }
        .in_current_span(),
    )?;
    Ok(RenamePlaylistResponse { success: true })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn remove_from_playlist(
    handler: &StateReplyHandler,
    package_name: &str,
    request: RemoveFromPlaylistRequest,
) -> Result<RemoveFromPlaylistResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::LibraryControls)?;
    if request.playlist_id.is_empty() {
        return Err(ExtensionError::MissingPlaylist);
    }
    let database = handler.state_manager.get_database();
    handler
        .runtime
        .block_on(
            async move {
                database
                    .remove_from_playlist(&request.playlist_id, &request.song_ids)
                    .await
            }
            .in_current_span(),
        )
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(RemoveFromPlaylistResponse { success: true })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn trigger_scan(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: TriggerScanRequest,
) -> Result<TriggerScanResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::LibraryControls)?;
    let scanner = handler.state_manager.get_scanner_holder();
    handler
        .runtime
        .block_on(async move { scanner.start_scan().await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(TriggerScanResponse { success: true })
}
