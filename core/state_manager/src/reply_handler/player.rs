use std::time::Duration;

use extensions::ExtensionError;
use extensions_proto::moosync::types::{
    AddToQueueNextRequest, AddToQueueNextResponse, AddToQueueRequest, AddToQueueResponse,
    ClearQueueRequest, ClearQueueResponse, ExtensionProviderScope, GetRepeatModeRequest,
    GetRepeatModeResponse, MoveQueueItemRequest, MoveQueueItemResponse, NextSongRequest,
    NextSongResponse, NotifyPlayerEventRequest, NotifyPlayerEventResponse, PauseRequest,
    PauseResponse, PlayPauseRequest, PlayPauseResponse, PlayQueueIndexRequest,
    PlayQueueIndexResponse, PlayRequest, PlayResponse, PlaySongRequest, PlaySongResponse,
    PlayerState, PreloadSongsRequest, PreloadSongsResponse, PrevSongRequest, PrevSongResponse,
    RemoveFromQueueRequest,
    RemoveFromQueueResponse, SeekRequest, SeekResponse, SetRepeatRequest, SetRepeatResponse,
    SetVolumeRequest, SetVolumeResponse, ShuffleQueueRequest, ShuffleQueueResponse, StopRequest,
    StopResponse,
};
use player::PlayerHandler;
use player_proto::moosync::types::RepeatMode;
use songs_proto::moosync::types::Song;
use tracing::Instrument;

use super::StateReplyHandler;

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

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_current_song(
    handler: &StateReplyHandler,
) -> Result<Option<Song>, ExtensionError> {
    let player_handler = handler.state_manager.get_player_handler();
    Ok(player_handler.player_data.current_song())
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_player_state(handler: &StateReplyHandler) -> Result<i32, ExtensionError> {
    let player_handler = handler.state_manager.get_player_handler();
    Ok(handler
        .runtime
        .block_on(async move { player_handler.get_player_state().await }.in_current_span()))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_volume(handler: &StateReplyHandler) -> Result<f64, ExtensionError> {
    let player_handler = handler.state_manager.get_player_handler();
    let volume = handler
        .runtime
        .block_on(async move { player_handler.get_volume().await }.in_current_span());
    Ok(f64::from(volume))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_time(handler: &StateReplyHandler) -> Result<f64, ExtensionError> {
    let player_handler = handler.state_manager.get_player_handler();
    let position = match player_handler.get_current_pos() {
        Ok(duration) => duration,
        Err(error) => {
            tracing::debug!("Unable to read current playback position: {:?}", error);
            Duration::ZERO
        }
    };
    Ok(position.as_secs_f64())
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_queue(handler: &StateReplyHandler) -> Result<(Vec<Song>, usize), ExtensionError> {
    let player_handler = handler.state_manager.get_player_handler();
    Ok((
        player_handler.player_data.get_queue().to_vec(),
        player_handler.player_data.get_current_idx(),
    ))
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn notify_player_event(
    handler: &StateReplyHandler,
    package_name: &str,
    request: NotifyPlayerEventRequest,
) -> Result<NotifyPlayerEventResponse, ExtensionError> {
    let extension = handler.get_extension(package_name)?;
    let active_player_id = handler
        .state_manager
        .plugins
        .get::<PlayerHandler>()
        .get_active_player_id();
    if active_player_id.as_deref() != Some(extension.get_player_id()) {
        tracing::debug!(
            "Ignoring player event from inactive extension {} (active player: {:?})",
            package_name,
            active_player_id
        );
        return Ok(NotifyPlayerEventResponse {});
    }
    extension.notify_player_event(request)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn play(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: PlayRequest,
) -> Result<PlayResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    handler
        .runtime
        .block_on(async move { player_handler.play().await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(PlayResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn pause(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: PauseRequest,
) -> Result<PauseResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    handler
        .runtime
        .block_on(async move { player_handler.pause().await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(PauseResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn play_pause(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: PlayPauseRequest,
) -> Result<PlayPauseResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    handler
        .runtime
        .block_on(
            async move {
                if player_handler.get_player_state().await == PlayerState::Playing as i32 {
                    player_handler.pause().await
                } else {
                    player_handler.play().await
                }
            }
            .in_current_span(),
        )
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(PlayPauseResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn stop(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: StopRequest,
) -> Result<StopResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    handler
        .runtime
        .block_on(async move { player_handler.stop().await }.in_current_span())
        .map_err(|error| ExtensionError::Sanitize(error.to_string()))?;
    Ok(StopResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn next_song(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: NextSongRequest,
) -> Result<NextSongResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    handler
        .runtime
        .block_on(async move { player_handler.next().await }.in_current_span());
    Ok(NextSongResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn prev_song(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: PrevSongRequest,
) -> Result<PrevSongResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    handler
        .runtime
        .block_on(async move { player_handler.prev().await }.in_current_span());
    Ok(PrevSongResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn seek(
    handler: &StateReplyHandler,
    package_name: &str,
    request: SeekRequest,
) -> Result<SeekResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    if !request.position.is_finite() || request.position < 0.0 {
        return Err(ExtensionError::Sanitize(format!(
            "Invalid seek position: {}",
            request.position
        )));
    }
    let player_handler = handler.state_manager.get_player_handler();
    let target = Duration::from_secs_f64(request.position);
    handler
        .runtime
        .block_on(async move { player_handler.seek(target).await }.in_current_span());
    Ok(SeekResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn set_volume(
    handler: &StateReplyHandler,
    package_name: &str,
    request: SetVolumeRequest,
) -> Result<SetVolumeResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    if !request.volume.is_finite() || !(0.0..=100.0).contains(&request.volume) {
        return Err(ExtensionError::Sanitize(format!(
            "Volume must be between 0 and 100, got {}",
            request.volume
        )));
    }
    let player_handler = handler.state_manager.get_player_handler();
    let volume = request.volume.round() as u8;
    handler
        .runtime
        .block_on(async move { player_handler.set_volume(volume).await }.in_current_span());
    Ok(SetVolumeResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn get_repeat_mode(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: GetRepeatModeRequest,
) -> Result<GetRepeatModeResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let repeat_mode = handler
        .state_manager
        .get_player_handler()
        .player_data
        .get_repeat_mode();
    Ok(GetRepeatModeResponse {
        repeat_mode: repeat_mode as i32,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn set_repeat(
    handler: &StateReplyHandler,
    package_name: &str,
    request: SetRepeatRequest,
) -> Result<SetRepeatResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let mode = RepeatMode::try_from(request.repeat_mode).map_err(|_| {
        ExtensionError::Sanitize(format!("Invalid repeat mode: {}", request.repeat_mode))
    })?;
    handler
        .state_manager
        .get_player_handler()
        .player_data
        .set_repeat_mode(mode);
    Ok(SetRepeatResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn shuffle_queue(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: ShuffleQueueRequest,
) -> Result<ShuffleQueueResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    handler
        .state_manager
        .get_player_handler()
        .player_data
        .shuffle();
    Ok(ShuffleQueueResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn play_song(
    handler: &StateReplyHandler,
    package_name: &str,
    request: PlaySongRequest,
) -> Result<PlaySongResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    if request.songs.is_empty() {
        return Err(ExtensionError::MissingSong);
    }
    let player_handler = handler.state_manager.get_player_handler();
    handler.runtime.block_on(
        async move {
            if request.clear_queue {
                player_handler.clear_and_play(request.songs).await;
            } else {
                player_handler.play_now(request.songs).await;
            }
        }
        .in_current_span(),
    );
    Ok(PlaySongResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn add_to_queue(
    handler: &StateReplyHandler,
    package_name: &str,
    request: AddToQueueRequest,
) -> Result<AddToQueueResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    if request.songs.is_empty() {
        return Err(ExtensionError::MissingSong);
    }
    let player_handler = handler.state_manager.get_player_handler();
    handler.runtime.block_on(
        async move { player_handler.add_to_queue(request.songs).await }.in_current_span(),
    );
    Ok(AddToQueueResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn add_to_queue_next(
    handler: &StateReplyHandler,
    package_name: &str,
    request: AddToQueueNextRequest,
) -> Result<AddToQueueNextResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    if request.songs.is_empty() {
        return Err(ExtensionError::MissingSong);
    }
    let player_handler = handler.state_manager.get_player_handler();
    handler
        .runtime
        .block_on(async move { player_handler.play_next(request.songs).await }.in_current_span());
    Ok(AddToQueueNextResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn remove_from_queue(
    handler: &StateReplyHandler,
    package_name: &str,
    request: RemoveFromQueueRequest,
) -> Result<RemoveFromQueueResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    let index = validate_queue_index(request.index, player_handler.player_data.queue_len())?;
    handler
        .runtime
        .block_on(async move { player_handler.remove_from_queue(index).await }.in_current_span());
    Ok(RemoveFromQueueResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn move_queue_item(
    handler: &StateReplyHandler,
    package_name: &str,
    request: MoveQueueItemRequest,
) -> Result<MoveQueueItemResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    let queue_len = player_handler.player_data.queue_len();
    let from_index = validate_queue_index(request.from_index, queue_len)?;
    let to_index = validate_queue_index(request.to_index, queue_len)?;
    player_handler.player_data.reorder(from_index, to_index);
    Ok(MoveQueueItemResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn clear_queue(
    handler: &StateReplyHandler,
    package_name: &str,
    _request: ClearQueueRequest,
) -> Result<ClearQueueResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    handler
        .runtime
        .block_on(async move { player_handler.clear_queue().await }.in_current_span());
    Ok(ClearQueueResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn play_queue_index(
    handler: &StateReplyHandler,
    package_name: &str,
    request: PlayQueueIndexRequest,
) -> Result<PlayQueueIndexResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    let player_handler = handler.state_manager.get_player_handler();
    let index = validate_queue_index(request.index, player_handler.player_data.queue_len())?;
    handler
        .runtime
        .block_on(async move { player_handler.play_index(index).await }.in_current_span());
    Ok(PlayQueueIndexResponse {})
}

#[tracing::instrument(level = "debug", skip_all)]
pub(super) fn preload_songs(
    handler: &StateReplyHandler,
    package_name: &str,
    request: PreloadSongsRequest,
) -> Result<PreloadSongsResponse, ExtensionError> {
    handler.require_scope(package_name, ExtensionProviderScope::PlayerControls)?;
    handler
        .state_manager
        .get_player_handler()
        .schedule_preload(request.songs);
    Ok(PreloadSongsResponse {})
}
