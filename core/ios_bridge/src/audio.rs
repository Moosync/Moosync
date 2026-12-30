use std::{
    ffi::c_char,
    sync::{Mutex, mpsc::Sender},
};

use crate::to_c_string;

unsafe extern "C" {
    fn moosync_ios_configure_audio_session() -> bool;
    fn moosync_ios_activate_audio_session();
    fn moosync_ios_take_output_stalled() -> bool;
    fn moosync_ios_observe_interruptions(callback: extern "C" fn(bool, bool));
    fn moosync_ios_observe_route_changes(callback: extern "C" fn());
    fn moosync_ios_attach_remote_commands(callback: extern "C" fn(i32, f64));
    fn moosync_ios_set_now_playing(
        title: *const c_char,
        artist: *const c_char,
        album: *const c_char,
        cover: *const c_char,
        duration: f64,
    );
    fn moosync_ios_set_playback(playing: bool, position: f64);
    fn moosync_ios_clear_now_playing();
}

/// A lock screen, Control Center or headset command. The numbering mirrors
/// `MoosyncCommand` in `now_playing.m`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RemoteCommand {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    SetPosition(f64),
}

impl RemoteCommand {
    #[tracing::instrument(level = "trace", skip_all)]
    fn from_raw(code: i32, value: f64) -> Option<Self> {
        match code {
            0 => Some(Self::Play),
            1 => Some(Self::Pause),
            2 => Some(Self::Toggle),
            3 => Some(Self::Next),
            4 => Some(Self::Previous),
            5 => Some(Self::SetPosition(value)),
            _ => None,
        }
    }
}

struct Listener {
    sender: Sender<RemoteCommand>,
    playing: bool,
    resume_after_interruption: bool,
}

static LISTENER: Mutex<Option<Listener>> = Mutex::new(None);

#[tracing::instrument(level = "debug", skip_all)]
fn with_listener(action: impl FnOnce(&mut Listener)) {
    match LISTENER.lock() {
        Ok(mut guard) => {
            if let Some(listener) = guard.as_mut() {
                action(listener);
            }
        }
        Err(err) => tracing::error!("Remote command listener lock poisoned: {:?}", err),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn send(listener: &Listener, command: RemoteCommand) {
    if let Err(err) = listener.sender.send(command) {
        tracing::error!("Failed to forward remote command: {:?}", err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
extern "C" fn on_command(code: i32, value: f64) {
    if let Some(command) = RemoteCommand::from_raw(code, value) {
        with_listener(|listener| send(listener, command));
    }
}

/// Pauses for a phone call or another app, and resumes afterwards when music
/// was playing before and iOS asks for it.
#[tracing::instrument(level = "debug", skip_all)]
extern "C" fn on_interruption(began: bool, should_resume: bool) {
    with_listener(|listener| {
        if began {
            listener.resume_after_interruption = listener.playing;
            if listener.playing {
                send(listener, RemoteCommand::Pause);
            }
            return;
        }
        if should_resume && listener.resume_after_interruption {
            send(listener, RemoteCommand::Play);
        }
        listener.resume_after_interruption = false;
    });
}

#[tracing::instrument(level = "debug", skip_all)]
extern "C" fn on_route_change() {
    with_listener(|listener| {
        if listener.playing {
            send(listener, RemoteCommand::Pause);
        }
    });
}

/// Lets playback continue in the background and with the silent switch on.
#[tracing::instrument(level = "debug", skip_all)]
pub fn configure_session() {
    if !unsafe { moosync_ios_configure_audio_session() } {
        tracing::error!("Failed to configure the iOS audio session");
    }
}

/// Whether the audio output has to be reopened after an interruption that iOS
/// did not resume. Reading it clears the flag.
#[tracing::instrument(level = "debug", skip_all)]
pub fn take_output_stalled() -> bool { unsafe { moosync_ios_take_output_stalled() } }

#[tracing::instrument(level = "debug", skip_all)]
pub fn attach_remote_commands(sender: Sender<RemoteCommand>) {
    match LISTENER.lock() {
        Ok(mut guard) => {
            *guard = Some(Listener {
                sender,
                playing: false,
                resume_after_interruption: false,
            });
        }
        Err(err) => {
            tracing::error!("Remote command listener lock poisoned: {:?}", err);
            return;
        }
    }
    unsafe {
        moosync_ios_observe_interruptions(on_interruption);
        moosync_ios_observe_route_changes(on_route_change);
        moosync_ios_attach_remote_commands(on_command);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn set_now_playing(title: &str, artist: &str, album: &str, cover: &str, duration: f64) {
    let title = to_c_string(title);
    let artist = to_c_string(artist);
    let album = to_c_string(album);
    let cover = to_c_string(cover);
    unsafe {
        moosync_ios_set_now_playing(
            title.as_ptr(),
            artist.as_ptr(),
            album.as_ptr(),
            cover.as_ptr(),
            duration,
        );
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn set_playback(playing: bool, position: f64) {
    let mut started = false;
    with_listener(|listener| {
        started = playing && !listener.playing;
        listener.playing = playing;
    });
    if started {
        unsafe { moosync_ios_activate_audio_session() };
    }
    unsafe { moosync_ios_set_playback(playing, position) };
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn clear_now_playing() {
    with_listener(|listener| listener.playing = false);
    unsafe { moosync_ios_clear_now_playing() };
}
