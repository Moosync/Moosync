use std::sync::Arc;

use extensions::{Extension, ExtensionError, ReplyHandler};
use extensions_proto::{
    moosync::types::{
        AddToQueueNextRequest, AddToQueueNextResponse, AddToQueueRequest, AddToQueueResponse,
        BatchHttpRequest, BatchHttpResponse, ClearQueueRequest, ClearQueueResponse,
        DeletePlaylistRequest, DeletePlaylistResponse, ExtensionAccountDetail,
        ExtensionProviderScope, GetAnalyticsRequest, GetAnalyticsResponse,
        GetListeningHistoryRequest, GetListeningHistoryResponse, GetNetworkStatusResponse,
        GetProcessStatusRequest, GetProcessStatusResponse, GetProviderAlbumSongsRequest,
        GetProviderAlbumSongsResponse, GetProviderArtistSongsRequest,
        GetProviderArtistSongsResponse, GetProviderLyricsRequest, GetProviderLyricsResponse,
        GetProviderPlaybackDetailsRequest, GetProviderPlaybackDetailsResponse,
        GetProviderPlaylistContentRequest, GetProviderPlaylistContentResponse,
        GetProviderPlaylistsRequest, GetProviderPlaylistsResponse,
        GetProviderRecommendationsRequest, GetProviderRecommendationsResponse,
        GetRepeatModeRequest, GetRepeatModeResponse, GetSettingRequest, GetSettingResponse,
        GetTopArtistsRequest, GetTopArtistsResponse, GetTopGenresRequest, GetTopGenresResponse,
        KillProcessRequest, KillProcessResponse, ListAllAccountsRequest, ListAllAccountsResponse,
        ListProvidersRequest, ListProvidersResponse, ListSettingsRequest, ListSettingsResponse,
        MoveQueueItemRequest, MoveQueueItemResponse, NextSongRequest, NextSongResponse,
        NotifyPlayerEventRequest, NotifyPlayerEventResponse, OpenClientFdRequest,
        OpenClientFdResponse, PauseRequest, PauseResponse, PerformAccountLogoutRequest,
        PerformAccountLogoutResponse, PlayPauseRequest, PlayPauseResponse, PlayQueueIndexRequest,
        PlayQueueIndexResponse, PlayRequest, PlayResponse, PlaySongRequest, PlaySongResponse,
        PreloadSongsRequest, PreloadSongsResponse, PrevSongRequest, PrevSongResponse,
        ReadProcessStdoutRequest, ReadProcessStdoutResponse,
        ReadSockRequest, ReadSockResponse, RemoveFromPlaylistRequest, RemoveFromPlaylistResponse,
        RemoveFromQueueRequest, RemoveFromQueueResponse, RenamePlaylistRequest,
        RenamePlaylistResponse, ResetSettingRequest, ResetSettingResponse, SearchProvidersRequest,
        SearchProvidersResponse, SeekRequest, SeekResponse, SetRepeatRequest, SetRepeatResponse,
        SetSettingRequest, SetSettingResponse, SetVolumeRequest, SetVolumeResponse,
        ShuffleQueueRequest, ShuffleQueueResponse, SpawnProcessRequest, SpawnProcessResponse,
        StartAccountLoginRequest, StartAccountLoginResponse, StopRequest, StopResponse,
        SubmitOauthCallbackRequest, SubmitOauthCallbackResponse, SystemTimeRequest,
        SystemTimeResponse, TriggerScanRequest, TriggerScanResponse, WriteProcessStdinRequest,
        WriteProcessStdinResponse, WriteSockRequest, WriteSockResponse, WsCloseRequest,
        WsCloseResponse, WsConnectRequest, WsConnectResponse, WsSendRequest, WsSendResponse,
    },
    struct_proto::google::protobuf::Value as StructValue,
};
use preferences_proto::moosync::types::PreferenceItem;
use songs_proto::moosync::types::{Album, Artist, Genre, GetSongOptions, Playlist, Song};
use tokio::runtime::Handle;
use types::prelude::ScopeListExt;

use crate::{
    StateManager,
    network::{NetworkStatusProvider, SystemNetworkStatusProvider},
};

mod accounts;
mod analytics;
mod io;
mod library;
mod player;
mod preferences;
mod providers;
mod settings;

#[cfg(test)]
mod reply_handler_test;

pub struct StateReplyHandler {
    pub(super) state_manager: StateManager,
    pub(super) runtime: Handle,
    pub(super) network_status: Arc<dyn NetworkStatusProvider>,
}

impl StateReplyHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(state_manager: StateManager) -> Self {
        let runtime = state_manager.runtime.clone();
        #[cfg(target_os = "android")]
        let network_status = Arc::new(SystemNetworkStatusProvider::new(
            state_manager.get_android_context(),
        ));
        #[cfg(not(target_os = "android"))]
        let network_status = Arc::new(SystemNetworkStatusProvider::new());
        Self {
            state_manager,
            runtime,
            network_status,
        }
    }

    #[cfg(test)]
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn with_network_status(
        state_manager: StateManager,
        network_status: Arc<dyn NetworkStatusProvider>,
    ) -> Self {
        let runtime = state_manager.runtime.clone();
        Self {
            state_manager,
            runtime,
            network_status,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(super) fn get_extension(
        &self,
        package_name: &str,
    ) -> Result<Arc<Extension>, ExtensionError> {
        self.state_manager
            .get_extension_handler()
            .get_extension(package_name)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(super) fn require_scope(
        &self,
        package_name: &str,
        scope: ExtensionProviderScope,
    ) -> Result<(), ExtensionError> {
        let extension = self.get_extension(package_name)?;
        if !extension.manifest.contains_scope(scope) {
            return Err(ExtensionError::MissingScope {
                package_name: package_name.to_string(),
                scope,
            });
        }
        Ok(())
    }
}

macro_rules! delegate_reply {
    ($( $module:ident :: $method:ident ( $req:ty ) -> $resp:ty );* $(;)?) => {
        $(
            #[tracing::instrument(level = "debug", skip_all)]
            fn $method(&self, package_name: &str, request: $req) -> Result<$resp, ExtensionError> {
                $module::$method(self, package_name, request)
            }
        )*
    };
}

impl ReplyHandler for StateReplyHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_song(
        &self,
        _package_name: &str,
        options: GetSongOptions,
    ) -> Result<Vec<Song>, ExtensionError> {
        library::get_song(self, options)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_albums(
        &self,
        _package_name: &str,
        options: Album,
        inclusive: bool,
    ) -> Result<Vec<Album>, ExtensionError> {
        library::get_albums(self, options, inclusive)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_artists(
        &self,
        _package_name: &str,
        options: Artist,
        inclusive: bool,
    ) -> Result<Vec<Artist>, ExtensionError> {
        library::get_artists(self, options, inclusive)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_genres(
        &self,
        _package_name: &str,
        options: Genre,
        inclusive: bool,
    ) -> Result<Vec<Genre>, ExtensionError> {
        library::get_genres(self, options, inclusive)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_playlists(
        &self,
        _package_name: &str,
        options: Playlist,
        inclusive: bool,
    ) -> Result<Vec<Playlist>, ExtensionError> {
        library::get_playlists(self, options, inclusive)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn add_songs(
        &self,
        _package_name: &str,
        songs: Vec<Song>,
    ) -> Result<Vec<Song>, ExtensionError> {
        library::add_songs(self, songs)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn remove_song(&self, _package_name: &str, song: Song) -> Result<bool, ExtensionError> {
        library::remove_song(self, song)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn update_song(&self, _package_name: &str, song: Song) -> Result<Song, ExtensionError> {
        library::update_song(self, song)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn add_playlist(
        &self,
        _package_name: &str,
        playlist: Playlist,
    ) -> Result<String, ExtensionError> {
        library::add_playlist(self, playlist)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn add_to_playlist(
        &self,
        _package_name: &str,
        playlist_id: String,
        songs: Vec<Song>,
    ) -> Result<bool, ExtensionError> {
        library::add_to_playlist(self, playlist_id, songs)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_song(&self, _package_name: &str) -> Result<Option<Song>, ExtensionError> {
        player::get_current_song(self)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_player_state(&self, _package_name: &str) -> Result<i32, ExtensionError> {
        player::get_player_state(self)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_volume(&self, _package_name: &str) -> Result<f64, ExtensionError> {
        player::get_volume(self)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_time(&self, _package_name: &str) -> Result<f64, ExtensionError> {
        player::get_time(self)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_queue(&self, _package_name: &str) -> Result<(Vec<Song>, usize), ExtensionError> {
        player::get_queue(self)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_preference(
        &self,
        package_name: &str,
        key: &str,
    ) -> Result<Option<StructValue>, ExtensionError> {
        preferences::get_preference(self, package_name, key)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_preference(
        &self,
        package_name: &str,
        key: &str,
        value: StructValue,
    ) -> Result<bool, ExtensionError> {
        preferences::set_preference(self, package_name, key, value)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_secure(
        &self,
        package_name: &str,
        key: &str,
    ) -> Result<Option<StructValue>, ExtensionError> {
        preferences::get_secure(self, package_name, key)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_secure(
        &self,
        package_name: &str,
        key: &str,
        value: StructValue,
    ) -> Result<bool, ExtensionError> {
        preferences::set_secure(self, package_name, key, value)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn register_user_preference(
        &self,
        package_name: &str,
        items: Vec<PreferenceItem>,
    ) -> Result<bool, ExtensionError> {
        preferences::register_user_preference(self, package_name, items)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn unregister_user_preference(
        &self,
        package_name: &str,
        keys: Vec<String>,
    ) -> Result<bool, ExtensionError> {
        preferences::unregister_user_preference(self, package_name, keys)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_cache(&self, package_name: &str, key: &str) -> Result<Option<Vec<u8>>, ExtensionError> {
        preferences::get_cache(self, package_name, key)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_cache(
        &self,
        package_name: &str,
        key: &str,
        data: Vec<u8>,
        ttl_seconds: Option<u64>,
    ) -> Result<bool, ExtensionError> {
        preferences::set_cache(self, package_name, key, data, ttl_seconds)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn register_oauth(&self, package_name: &str, url: String) -> Result<bool, ExtensionError> {
        accounts::register_oauth(self, package_name, url)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_account(
        &self,
        package_name: &str,
        account: ExtensionAccountDetail,
    ) -> Result<bool, ExtensionError> {
        accounts::set_account(self, package_name, account)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_external_url(&self, _package_name: &str, url: String) -> Result<bool, ExtensionError> {
        io::open_external_url(self, url)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn extensions_updated(&self, _package_name: &str) -> Result<(), ExtensionError> {
        io::extensions_updated(self)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_app_version(&self, _package_name: &str) -> Result<String, ExtensionError> {
        io::get_app_version()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_network_status(
        &self,
        _package_name: &str,
    ) -> Result<GetNetworkStatusResponse, ExtensionError> {
        io::get_network_status(self)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_runtime_handle(&self) -> Option<Handle> { Some(self.runtime.clone()) }

    delegate_reply! {
        // Player events and controls
        player::notify_player_event(NotifyPlayerEventRequest) -> NotifyPlayerEventResponse;
        player::play(PlayRequest) -> PlayResponse;
        player::pause(PauseRequest) -> PauseResponse;
        player::play_pause(PlayPauseRequest) -> PlayPauseResponse;
        player::stop(StopRequest) -> StopResponse;
        player::next_song(NextSongRequest) -> NextSongResponse;
        player::prev_song(PrevSongRequest) -> PrevSongResponse;
        player::seek(SeekRequest) -> SeekResponse;
        player::set_volume(SetVolumeRequest) -> SetVolumeResponse;
        player::get_repeat_mode(GetRepeatModeRequest) -> GetRepeatModeResponse;
        player::set_repeat(SetRepeatRequest) -> SetRepeatResponse;
        player::shuffle_queue(ShuffleQueueRequest) -> ShuffleQueueResponse;
        player::play_song(PlaySongRequest) -> PlaySongResponse;
        player::add_to_queue(AddToQueueRequest) -> AddToQueueResponse;
        player::add_to_queue_next(AddToQueueNextRequest) -> AddToQueueNextResponse;
        player::remove_from_queue(RemoveFromQueueRequest) -> RemoveFromQueueResponse;
        player::move_queue_item(MoveQueueItemRequest) -> MoveQueueItemResponse;
        player::clear_queue(ClearQueueRequest) -> ClearQueueResponse;
        player::play_queue_index(PlayQueueIndexRequest) -> PlayQueueIndexResponse;
        player::preload_songs(PreloadSongsRequest) -> PreloadSongsResponse;

        // Library controls
        library::delete_playlist(DeletePlaylistRequest) -> DeletePlaylistResponse;
        library::rename_playlist(RenamePlaylistRequest) -> RenamePlaylistResponse;
        library::remove_from_playlist(RemoveFromPlaylistRequest) -> RemoveFromPlaylistResponse;
        library::trigger_scan(TriggerScanRequest) -> TriggerScanResponse;

        // Provider access
        providers::list_providers(ListProvidersRequest) -> ListProvidersResponse;
        providers::search_providers(SearchProvidersRequest) -> SearchProvidersResponse;
        providers::get_provider_playlists(GetProviderPlaylistsRequest) -> GetProviderPlaylistsResponse;
        providers::get_provider_playlist_content(GetProviderPlaylistContentRequest) -> GetProviderPlaylistContentResponse;
        providers::get_provider_playback_details(GetProviderPlaybackDetailsRequest) -> GetProviderPlaybackDetailsResponse;
        providers::get_provider_recommendations(GetProviderRecommendationsRequest) -> GetProviderRecommendationsResponse;
        providers::get_provider_lyrics(GetProviderLyricsRequest) -> GetProviderLyricsResponse;
        providers::get_provider_artist_songs(GetProviderArtistSongsRequest) -> GetProviderArtistSongsResponse;
        providers::get_provider_album_songs(GetProviderAlbumSongsRequest) -> GetProviderAlbumSongsResponse;

        // Account management
        accounts::list_all_accounts(ListAllAccountsRequest) -> ListAllAccountsResponse;
        accounts::start_account_login(StartAccountLoginRequest) -> StartAccountLoginResponse;
        accounts::perform_account_logout(PerformAccountLogoutRequest) -> PerformAccountLogoutResponse;
        accounts::submit_oauth_callback(SubmitOauthCallbackRequest) -> SubmitOauthCallbackResponse;

        // Settings controls
        settings::list_settings(ListSettingsRequest) -> ListSettingsResponse;
        settings::get_setting(GetSettingRequest) -> GetSettingResponse;
        settings::set_setting(SetSettingRequest) -> SetSettingResponse;
        settings::reset_setting(ResetSettingRequest) -> ResetSettingResponse;

        // Analytics
        analytics::get_analytics(GetAnalyticsRequest) -> GetAnalyticsResponse;
        analytics::get_top_artists(GetTopArtistsRequest) -> GetTopArtistsResponse;
        analytics::get_top_genres(GetTopGenresRequest) -> GetTopGenresResponse;
        analytics::get_listening_history(GetListeningHistoryRequest) -> GetListeningHistoryResponse;

        // Processes, websockets, sockets, HTTP, and system time
        io::spawn_process(SpawnProcessRequest) -> SpawnProcessResponse;
        io::write_process_stdin(WriteProcessStdinRequest) -> WriteProcessStdinResponse;
        io::read_process_stdout(ReadProcessStdoutRequest) -> ReadProcessStdoutResponse;
        io::kill_process(KillProcessRequest) -> KillProcessResponse;
        io::get_process_status(GetProcessStatusRequest) -> GetProcessStatusResponse;
        io::ws_connect(WsConnectRequest) -> WsConnectResponse;
        io::ws_send(WsSendRequest) -> WsSendResponse;
        io::ws_close(WsCloseRequest) -> WsCloseResponse;
        io::open_client_fd(OpenClientFdRequest) -> OpenClientFdResponse;
        io::write_sock(WriteSockRequest) -> WriteSockResponse;
        io::read_sock(ReadSockRequest) -> ReadSockResponse;
        io::batch_http_request(BatchHttpRequest) -> BatchHttpResponse;
        io::system_time(SystemTimeRequest) -> SystemTimeResponse;
    }
}
