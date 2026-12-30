use std::{
    sync::mpsc::{Sender, channel},
    thread::Builder,
    time::Duration,
};

use extensions_proto::moosync::types::PlayerState;
use ios_bridge::audio::{self, RemoteCommand};
use songs_proto::moosync::types::Song;

use super::MprisContext;
use crate::{MediaControlEvent, MediaPosition, error::MprisError};

/// Shows the current song on the lock screen and in Control Center.
#[derive(Debug)]
pub struct IosMprisContext;

#[tracing::instrument(level = "debug", skip_all)]
fn to_media_event(command: RemoteCommand) -> MediaControlEvent {
    match command {
        RemoteCommand::Play => MediaControlEvent::Play,
        RemoteCommand::Pause => MediaControlEvent::Pause,
        RemoteCommand::Toggle => MediaControlEvent::Toggle,
        RemoteCommand::Next => MediaControlEvent::Next,
        RemoteCommand::Previous => MediaControlEvent::Previous,
        RemoteCommand::SetPosition(seconds) => MediaControlEvent::SetPosition(MediaPosition(
            Duration::try_from_secs_f64(seconds).unwrap_or_default(),
        )),
    }
}

impl MprisContext for IosMprisContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn attach(&mut self, sender: Sender<MediaControlEvent>) -> Result<(), MprisError> {
        let (command_tx, command_rx) = channel();
        Builder::new()
            .name("ios-remote-commands".to_string())
            .spawn(move || {
                for command in command_rx {
                    if let Err(err) = sender.send(to_media_event(command)) {
                        tracing::error!("Failed to forward remote command: {:?}", err);
                        return;
                    }
                }
            })
            .map_err(|err| MprisError::AttachFailed(err.to_string()))?;
        audio::attach_remote_commands(command_tx);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_metadata(&mut self, song: &Song) -> Result<(), MprisError> {
        let inner = song.song.as_ref();
        let duration = inner
            .and_then(|inner| inner.duration.as_ref())
            .map(|duration| duration.seconds as f64 + f64::from(duration.nanos) / 1e9)
            .unwrap_or_default();
        let title = inner
            .and_then(|inner| inner.title.as_deref())
            .unwrap_or_default();
        let album = song
            .album
            .as_ref()
            .and_then(|album| album.album_name.as_deref())
            .unwrap_or_default();
        let artist = song
            .artists
            .iter()
            .filter_map(|artist| artist.artist_name.as_deref())
            .collect::<Vec<_>>()
            .join(", ");
        let cover = inner
            .and_then(|inner| {
                inner
                    .song_cover_path_high
                    .as_deref()
                    .or(inner.song_cover_path_low.as_deref())
            })
            .unwrap_or_default();
        audio::set_now_playing(title, &artist, album, cover, duration);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_playback_state(&mut self, state: PlayerState, duration: u64) -> Result<(), MprisError> {
        let position = duration as f64 / 1000.0;
        match state {
            PlayerState::Playing => audio::set_playback(true, position),
            PlayerState::Paused | PlayerState::Loading => audio::set_playback(false, position),
            PlayerState::Stopped => audio::clear_now_playing(),
            PlayerState::Ended => {}
        }
        Ok(())
    }
}
