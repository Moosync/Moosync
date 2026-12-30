use extensions::ExtensionError;
use extensions_proto::moosync::types::{
    DeletePlaylistRequest, DeletePlaylistResponse, ExtensionProviderScope,
    RemoveFromPlaylistRequest, RemoveFromPlaylistResponse, RenamePlaylistRequest,
    RenamePlaylistResponse, TriggerScanRequest, TriggerScanResponse,
};
use songs_proto::moosync::types::Playlist;
use tracing::Instrument;

use crate::reply_handler::StateReplyHandler;

impl StateReplyHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_delete_playlist(
        &self,
        package_name: &str,
        request: DeletePlaylistRequest,
    ) -> Result<DeletePlaylistResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::LibraryControls)?;
        if request.playlist_id.is_empty() {
            return Err(ExtensionError::MissingPlaylist);
        }
        let database = self.state_manager.get_database();
        self.runtime
            .block_on(
                async move { database.remove_playlist(&request.playlist_id).await }
                    .in_current_span(),
            )
            .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
        Ok(DeletePlaylistResponse { success: true })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_rename_playlist(
        &self,
        package_name: &str,
        request: RenamePlaylistRequest,
    ) -> Result<RenamePlaylistResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::LibraryControls)?;
        if request.playlist_id.is_empty() || request.name.trim().is_empty() {
            return Err(ExtensionError::MissingPlaylist);
        }
        let database = self.state_manager.get_database();
        let playlist_id = request.playlist_id;
        let new_name = request.name;
        self.runtime.block_on(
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
    pub(crate) fn handle_remove_from_playlist(
        &self,
        package_name: &str,
        request: RemoveFromPlaylistRequest,
    ) -> Result<RemoveFromPlaylistResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::LibraryControls)?;
        if request.playlist_id.is_empty() {
            return Err(ExtensionError::MissingPlaylist);
        }
        let database = self.state_manager.get_database();
        self.runtime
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
    pub(crate) fn handle_trigger_scan(
        &self,
        package_name: &str,
        _request: TriggerScanRequest,
    ) -> Result<TriggerScanResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::LibraryControls)?;
        let scanner = self.state_manager.get_scanner_holder();
        self.runtime
            .block_on(async move { scanner.start_scan().await }.in_current_span())
            .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
        Ok(TriggerScanResponse { success: true })
    }
}
