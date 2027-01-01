use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver},
    },
    time::Duration,
};

use extensions_proto::moosync::types::PlayerState;
use songs_proto::moosync::types::Song;
#[cfg(target_os = "android")]
use types::android::AndroidJNIContext;
use types::plugin::{Plugin, PluginContext};
pub mod error;
#[cfg(target_os = "ios")]
use crate::context::ios::IosMprisContext;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::context::{DummyContext, SouvlakiMprisContext};
use crate::{context::MprisContext, error::MprisError};

// ─────────────────────────────────────────────────────────────────────── //
//  Platform-agnostic MediaControlEvent.                                   //
//  On desktop, souvlaki re-exports the same type names so callers can     //
//  use them interchangeably.                                               //
// ─────────────────────────────────────────────────────────────────────── //

/// Events sent by the OS media controls.
///
/// Defined here (not re-exported from souvlaki) so Android builds compile
/// without the souvlaki dependency.
#[derive(Clone, PartialEq, Debug)]
pub enum MediaControlEvent {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Stop,

    /// Seek forward or backward by an undetermined amount.
    Seek(SeekDirection),
    /// Seek forward or backward by a certain amount.
    SeekBy(SeekDirection, Duration),
    /// Set the position/progress of the currently playing media item.
    SetPosition(MediaPosition),
    /// Sets the volume. The value is intended to be from 0.0 to 1.0.
    SetVolume(f64),
    /// Open the URI in the media player.
    OpenUri(String),
    /// Bring the media player's user interface to the front.
    Raise,
    /// Shut down the media player.
    Quit,
    /// Shuffle the current playback queue.
    Shuffle,
    /// Cycle the repeat mode.
    ToggleRepeat,
}

/// An instant in a media item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct MediaPosition(pub Duration);

/// The direction to seek in.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum SeekDirection {
    Forward,
    Backward,
}

// ─────────────────────────────────────────────────────────────────────── //
//  Platform-specific modules.                                              //
// ─────────────────────────────────────────────────────────────────────── //

#[cfg(target_os = "android")]
pub mod mpris_android;

#[cfg(test)]
mod lib_test;

mod context;

#[cfg(target_os = "windows")]
mod win32;

pub struct MprisHolder {
    context: Mutex<Option<Box<dyn MprisContext>>>,
    pub event_rx: Arc<Mutex<Receiver<crate::MediaControlEvent>>>,
    shutdown: Arc<std::sync::atomic::AtomicBool>,
    last_duration: Mutex<u64>,
    last_state: Mutex<PlayerState>,
}

#[plugin_macro::generate]
impl MprisHolder {
    #[tracing::instrument(level = "debug", skip_all)]
    #[cfg(target_os = "android")]
    pub fn new(android_context: AndroidJNIContext) -> Result<MprisHolder, MprisError> {
        let context = Box::new(mpris_android::AndroidMprisContext::new(android_context));
        Self::new_with_context(context)
    }

    #[cfg(target_os = "ios")]
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Result<MprisHolder, MprisError> {
        Self::new_with_context(Box::new(IosMprisContext))
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Result<MprisHolder, MprisError> {
        #[cfg(target_os = "windows")]
        {
            // If we cannot determine wine support, just default to assuming it
            // is wine
            let is_wine = is_wine::try_is_wine().unwrap_or(true);
            if is_wine {
                let context = Box::new(DummyContext {});
                return Self::new_with_context(context);
            }
        }

        let context: Box<dyn MprisContext> = match SouvlakiMprisContext::new() {
            Ok(ctx) => Box::new(ctx),
            Err(e) => {
                tracing::warn!(
                    "Failed to create SouvlakiMprisContext: {:?}, using dummy context",
                    e
                );
                Box::new(DummyContext {})
            }
        };

        match Self::new_with_context(context) {
            Ok(holder) => Ok(holder),
            Err(e) => {
                tracing::warn!(
                    "Failed to attach SouvlakiMprisContext: {:?}, using dummy context",
                    e
                );
                Self::new_with_context(Box::new(DummyContext {}))
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_context(mut context: Box<dyn MprisContext>) -> Result<MprisHolder, MprisError> {
        let (event_tx, event_rx) = mpsc::channel();
        context.attach(event_tx)?;

        Ok(MprisHolder {
            context: Mutex::new(Some(context)),
            event_rx: Arc::new(Mutex::new(event_rx)),
            shutdown: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            last_duration: Mutex::new(0),
            last_state: Mutex::new(PlayerState::Stopped),
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn shutdown(&self) {
        self.shutdown
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.context.lock().unwrap().take();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_shutdown(&self) -> bool { self.shutdown.load(std::sync::atomic::Ordering::SeqCst) }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_metadata(&self, song: &Song) -> Result<(), MprisError> {
        let mut guard = self.context.lock().unwrap();
        let Some(context) = guard.as_mut() else {
            return Ok(());
        };
        context.set_metadata(song)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_playback_state(&self, state: PlayerState) -> Result<(), MprisError> {
        let last_duration = self.last_duration.lock().unwrap();
        let duration = *last_duration;
        drop(last_duration);

        let mut guard = self.context.lock().unwrap();
        let Some(context) = guard.as_mut() else {
            return Ok(());
        };
        context.set_playback_state(state, duration)?;

        let mut last_state = self.last_state.lock().unwrap();
        *last_state = state;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_position(&self, duration: f64) -> Result<(), MprisError> {
        let mut last_duration = self.last_duration.lock().unwrap();
        *last_duration = (duration * 1000.0) as u64;
        drop(last_duration);

        #[allow(clippy::clone_on_copy)]
        let last_state = self.last_state.lock().unwrap().clone();
        self.set_playback_state(last_state)?;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_repeat_mode(&self, mode: i32) -> Result<(), MprisError> {
        let mut guard = self.context.lock().unwrap();
        let Some(context) = guard.as_mut() else {
            return Ok(());
        };
        context.set_repeat_mode(mode)
    }
}

impl Plugin for MprisHolder {
    #[tracing::instrument(level = "debug", skip_all)]
    fn init(_context: &PluginContext) -> Arc<Self> {
        Arc::new(
            MprisHolder::new(
                #[cfg(target_os = "android")]
                _context.android_context.clone(),
            )
            .expect("Failed to initialize MprisHolder"),
        )
    }
}
