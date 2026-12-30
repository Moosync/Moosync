//! Hand-off of the now playing song and queue to another device. This never
//! happens automatically: only when the user presses "Send now playing".

use std::time::Duration;

use player::PlayerHandler;
use player_proto::moosync::types::RepeatMode;
use prost::Message as ProstMessage;
use songs_proto::moosync::types::Song;

use crate::{
    error::LanSyncError,
    protocol::{QueuePayload, QueueSong},
    store::SyncStore,
};

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn strip_cached_playback_url(mut song: Song) -> Song {
    if let Some(inner) = song.song.as_mut() {
        inner.playback_url = None;
    }
    song
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn snapshot(player: &PlayerHandler) -> QueuePayload {
    let position_ms = match player.get_current_pos() {
        Ok(position) => position.as_millis() as u64,
        Err(err) => {
            tracing::debug!("No playback position to send: {:?}", err);
            0
        }
    };
    QueuePayload {
        songs: player
            .player_data
            .get_queue()
            .into_iter()
            .map(|song| QueueSong {
                song: strip_cached_playback_url(song).encode_to_vec(),
            })
            .collect(),
        autoplay_songs: player
            .autoplay
            .get_queue()
            .into_iter()
            .map(|song| QueueSong {
                song: strip_cached_playback_url(song).encode_to_vec(),
            })
            .collect(),
        current_idx: player.player_data.get_current_idx() as u64,
        position_ms,
        is_playing: player.player_data.is_playing(),
        repeat_mode: player.player_data.get_repeat_mode() as i32,
    }
}

/// Keeps the songs this device can play and works out where the current song
/// ended up. If the current song itself is missing, playback continues with
/// the next playable one.
#[tracing::instrument(level = "debug", skip_all)]
pub fn remap_index(kept: &[bool], current_idx: usize) -> Option<usize> {
    let total_kept = kept.iter().filter(|keep| **keep).count();
    if total_kept == 0 {
        return None;
    }
    let before = kept.iter().take(current_idx).filter(|keep| **keep).count();
    Some(before.min(total_kept - 1))
}

/// Replaces this device's queue with the received one and continues playback
/// from the same song and position. Returns how many songs were queued.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn apply(
    player: &PlayerHandler,
    store: &SyncStore,
    payload: QueuePayload,
) -> Result<usize, LanSyncError> {
    let mut songs: Vec<Song> = Vec::with_capacity(payload.songs.len());
    let mut kept: Vec<bool> = Vec::with_capacity(payload.songs.len());
    for entry in payload.songs {
        let resolved = match Song::decode(entry.song.as_slice()) {
            Ok(song) => store
                .resolve_queue_song(strip_cached_playback_url(song))
                .await?
                .map(strip_cached_playback_url),
            Err(err) => {
                tracing::warn!("Dropping undecodable queue entry: {:?}", err);
                None
            }
        };
        kept.push(resolved.is_some());
        songs.extend(resolved);
    }

    let mut autoplay_songs: Vec<Song> = Vec::with_capacity(payload.autoplay_songs.len());
    for entry in payload.autoplay_songs {
        match Song::decode(entry.song.as_slice()) {
            Ok(song) => {
                if let Some(resolved) = store
                    .resolve_queue_song(strip_cached_playback_url(song))
                    .await?
                {
                    autoplay_songs.push(strip_cached_playback_url(resolved));
                }
            }
            Err(err) => tracing::warn!("Dropping undecodable autoplay entry: {:?}", err),
        }
    }

    let Some(index) = remap_index(&kept, payload.current_idx as usize) else {
        return Ok(0);
    };
    let count = songs.len();
    let resumes_same_song = kept
        .get(payload.current_idx as usize)
        .copied()
        .unwrap_or(false);
    let position = if resumes_same_song && payload.position_ms > 0 {
        Duration::from_millis(payload.position_ms)
    } else {
        Duration::ZERO
    };

    match RepeatMode::try_from(payload.repeat_mode) {
        Ok(mode) => player.player_data.set_repeat_mode(mode),
        Err(err) => tracing::warn!("Ignoring unknown repeat mode: {:?}", err),
    }
    player
        .apply_transferred_queue(songs, autoplay_songs, index, position, payload.is_playing)
        .await;
    tracing::info!("Applied transferred queue with {} songs", count);
    Ok(count)
}
