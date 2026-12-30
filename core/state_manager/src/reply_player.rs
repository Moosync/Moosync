use std::time::Duration;

use extensions::ExtensionError;
use extensions_proto::moosync::types::{
    AddToQueueNextRequest, AddToQueueNextResponse, AddToQueueRequest, AddToQueueResponse,
    ClearQueueRequest, ClearQueueResponse, ExtensionProviderScope, GetRepeatModeRequest,
    GetRepeatModeResponse, MoveQueueItemRequest, MoveQueueItemResponse, NextSongRequest,
    NextSongResponse, PauseRequest, PauseResponse, PlayPauseRequest, PlayPauseResponse,
    PlayQueueIndexRequest, PlayQueueIndexResponse, PlayRequest, PlayResponse, PlaySongRequest,
    PlaySongResponse, PlayerState, PrevSongRequest, PrevSongResponse, RemoveFromQueueRequest,
    RemoveFromQueueResponse, SeekRequest, SeekResponse, SetRepeatRequest, SetRepeatResponse,
    SetVolumeRequest, SetVolumeResponse, ShuffleQueueRequest, ShuffleQueueResponse, StopRequest,
    StopResponse,
};
use player_proto::moosync::types::RepeatMode;
use tracing::Instrument;

use crate::reply_handler::StateReplyHandler;

#[tracing::instrument(level = "debug", skip_all)]
fn validate_queue_index(index: u64, queue_len: usize) -> Result<usize, ExtensionError> {
    let parsed = usize::try_from(index).map_err(|_| {
        ExtensionError::Sanitize(format!(
            "Queue index {index} out of bounds (len {queue_len})"
        ))
    })?;
    if parsed >= queue_len {
        return Err(ExtensionError::Sanitize(format!(
            "Queue index {index} out of bounds (len {queue_len})"
        )));
    }
    Ok(parsed)
}

impl StateReplyHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_play(
        &self,
        package_name: &str,
        _req: PlayRequest,
    ) -> Result<PlayResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(async move { player.play().await }.in_current_span())
            .map_err(|err| ExtensionError::Sanitize(err.to_string()))?;
        Ok(PlayResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_pause(
        &self,
        package_name: &str,
        _req: PauseRequest,
    ) -> Result<PauseResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(async move { player.pause().await }.in_current_span())
            .map_err(|err| ExtensionError::Sanitize(err.to_string()))?;
        Ok(PauseResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_play_pause(
        &self,
        package_name: &str,
        _req: PlayPauseRequest,
    ) -> Result<PlayPauseResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(
                async move {
                    if player.get_player_state().await == PlayerState::Playing as i32 {
                        player.pause().await
                    } else {
                        player.play().await
                    }
                }
                .in_current_span(),
            )
            .map_err(|err| ExtensionError::Sanitize(err.to_string()))?;
        Ok(PlayPauseResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_stop(
        &self,
        package_name: &str,
        _req: StopRequest,
    ) -> Result<StopResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(async move { player.stop().await }.in_current_span())
            .map_err(|err| ExtensionError::Sanitize(err.to_string()))?;
        Ok(StopResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_next_song(
        &self,
        package_name: &str,
        _req: NextSongRequest,
    ) -> Result<NextSongResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(async move { player.next().await }.in_current_span());
        Ok(NextSongResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_prev_song(
        &self,
        package_name: &str,
        _req: PrevSongRequest,
    ) -> Result<PrevSongResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(async move { player.prev().await }.in_current_span());
        Ok(PrevSongResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_seek(
        &self,
        package_name: &str,
        req: SeekRequest,
    ) -> Result<SeekResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        if !req.position.is_finite() || req.position < 0.0 {
            return Err(ExtensionError::Sanitize(format!(
                "Invalid seek position: {}",
                req.position
            )));
        }
        let player = self.state_manager.get_player_handler();
        let target = Duration::from_secs_f64(req.position);
        self.runtime
            .block_on(async move { player.seek(target).await }.in_current_span());
        Ok(SeekResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_set_volume(
        &self,
        package_name: &str,
        req: SetVolumeRequest,
    ) -> Result<SetVolumeResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        if !req.volume.is_finite() || !(0.0..=100.0).contains(&req.volume) {
            return Err(ExtensionError::Sanitize(format!(
                "Volume must be between 0 and 100, got {}",
                req.volume
            )));
        }
        let player = self.state_manager.get_player_handler();
        let volume = req.volume.round() as u8;
        self.runtime
            .block_on(async move { player.set_volume(volume).await }.in_current_span());
        Ok(SetVolumeResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_get_repeat_mode(
        &self,
        package_name: &str,
        _req: GetRepeatModeRequest,
    ) -> Result<GetRepeatModeResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let repeat_mode = self
            .state_manager
            .get_player_handler()
            .player_data
            .get_repeat_mode();
        Ok(GetRepeatModeResponse {
            repeat_mode: repeat_mode as i32,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_set_repeat(
        &self,
        package_name: &str,
        req: SetRepeatRequest,
    ) -> Result<SetRepeatResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let mode = RepeatMode::try_from(req.repeat_mode).map_err(|_| {
            ExtensionError::Sanitize(format!("Invalid repeat mode: {}", req.repeat_mode))
        })?;
        self.state_manager
            .get_player_handler()
            .player_data
            .set_repeat_mode(mode);
        Ok(SetRepeatResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_shuffle_queue(
        &self,
        package_name: &str,
        _req: ShuffleQueueRequest,
    ) -> Result<ShuffleQueueResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        self.state_manager
            .get_player_handler()
            .player_data
            .shuffle();
        Ok(ShuffleQueueResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_play_song(
        &self,
        package_name: &str,
        req: PlaySongRequest,
    ) -> Result<PlaySongResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        if req.songs.is_empty() {
            return Err(ExtensionError::MissingSong);
        }
        let player = self.state_manager.get_player_handler();
        self.runtime.block_on(
            async move {
                if req.clear_queue {
                    player.clear_and_play(req.songs).await;
                } else {
                    player.play_now(req.songs).await;
                }
            }
            .in_current_span(),
        );
        Ok(PlaySongResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_add_to_queue(
        &self,
        package_name: &str,
        req: AddToQueueRequest,
    ) -> Result<AddToQueueResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        if req.songs.is_empty() {
            return Err(ExtensionError::MissingSong);
        }
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(async move { player.add_to_queue(req.songs).await }.in_current_span());
        Ok(AddToQueueResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_add_to_queue_next(
        &self,
        package_name: &str,
        req: AddToQueueNextRequest,
    ) -> Result<AddToQueueNextResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        if req.songs.is_empty() {
            return Err(ExtensionError::MissingSong);
        }
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(async move { player.play_next(req.songs).await }.in_current_span());
        Ok(AddToQueueNextResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_remove_from_queue(
        &self,
        package_name: &str,
        req: RemoveFromQueueRequest,
    ) -> Result<RemoveFromQueueResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        let index = validate_queue_index(req.index, player.player_data.queue_len())?;
        self.runtime
            .block_on(async move { player.remove_from_queue(index).await }.in_current_span());
        Ok(RemoveFromQueueResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_move_queue_item(
        &self,
        package_name: &str,
        req: MoveQueueItemRequest,
    ) -> Result<MoveQueueItemResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        let queue_len = player.player_data.queue_len();
        let from_index = validate_queue_index(req.from_index, queue_len)?;
        let to_index = validate_queue_index(req.to_index, queue_len)?;
        player.player_data.reorder(from_index, to_index);
        Ok(MoveQueueItemResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_clear_queue(
        &self,
        package_name: &str,
        _req: ClearQueueRequest,
    ) -> Result<ClearQueueResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        self.runtime
            .block_on(async move { player.clear_queue().await }.in_current_span());
        Ok(ClearQueueResponse {})
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn handle_play_queue_index(
        &self,
        package_name: &str,
        req: PlayQueueIndexRequest,
    ) -> Result<PlayQueueIndexResponse, ExtensionError> {
        self.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
        let player = self.state_manager.get_player_handler();
        let index = validate_queue_index(req.index, player.player_data.queue_len())?;
        self.runtime
            .block_on(async move { player.play_index(index).await }.in_current_span());
        Ok(PlayQueueIndexResponse {})
    }
}
