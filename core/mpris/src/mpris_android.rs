use std::{
    sync::{Mutex, OnceLock, mpsc::Sender},
    time::Duration,
};

use extensions_proto::moosync::types::PlayerState;
use jni::{
    Env, EnvUnowned, NativeMethod, jni_sig, jni_str,
    objects::{JClass, JValue},
};
use songs_proto::moosync::types::Song;
use tracing::{debug, error, warn};
use types::{android::AndroidJNIContext, prelude::SongsExt};

use crate::{MediaControlEvent, MediaPosition, context::MprisContext, error::MprisError};

static MPRIS_CALLBACK: OnceLock<Mutex<Option<Sender<MediaControlEvent>>>> = OnceLock::new();

#[tracing::instrument(level = "debug", skip_all)]
pub fn register_mpris_sender(sender: Sender<MediaControlEvent>) {
    if let Ok(mut lock) = MPRIS_CALLBACK.get_or_init(|| Mutex::new(None)).lock() {
        *lock = Some(sender);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn dispatch_event(event: MediaControlEvent) {
    debug!(
        "dispatch_event: JNI received media control event: {:?}",
        event
    );

    if let Ok(guard) = MPRIS_CALLBACK.get_or_init(|| Mutex::new(None)).lock() {
        if let Some(ref sender) = *guard {
            if let Err(e) = sender.send(event) {
                error!("dispatch_event: channel closed: {e}");
            } else {
                debug!("dispatch_event: successfully sent event to Rust mpsc channel");
            }
        } else {
            warn!("dispatch_event: no registered sender, dropping {:?}", event);
        }
    }
}

// ─────────────────────────────────────────────────────────────────────── //
//  AndroidMprisContext                                                     //
// ─────────────────────────────────────────────────────────────────────── //

#[derive(Debug)]
pub struct AndroidMprisContext {
    context: AndroidJNIContext,
}

impl From<jni::errors::Error> for MprisError {
    fn from(err: jni::errors::Error) -> Self {
        MprisError::InitFailed(format!("JNI error: {err:?}"))
    }
}

impl AndroidMprisContext {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(android_context: AndroidJNIContext) -> Self {
        Self {
            context: android_context,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn start_service(&self) -> Result<(), MprisError> {
        self.context
            .with_env(start_foreground_service)
            .map_err(|e| MprisError::InitFailed(format!("start_service JNI: {e:?}")))?;
        Ok(())
    }
}

impl MprisContext for AndroidMprisContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn attach(&mut self, sender: Sender<MediaControlEvent>) -> Result<(), MprisError> {
        register_mpris_sender(sender);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_metadata(&mut self, song: &Song) -> Result<(), MprisError> {
        update_metadata(&self.context, song)?;
        self.start_service()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_playback_state(&mut self, state: PlayerState, duration: u64) -> Result<(), MprisError> {
        if state == PlayerState::Stopped {
            return clear_notification(&self.context);
        }
        if state == PlayerState::Ended {
            return Ok(());
        }
        update_player_state(&self.context, state as i32, duration)?;
        self.start_service()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn set_repeat_mode(&mut self, mode: i32) -> Result<(), MprisError> {
        update_repeat_mode(&self.context, mode)
    }
}

// ─────────────────────────────────────────────────────────────────────── //
//  Helpers                                                                 //
// ─────────────────────────────────────────────────────────────────────── //

#[tracing::instrument(level = "debug", skip_all)]
fn start_foreground_service(
    env: &mut Env,
    context: &AndroidJNIContext,
) -> Result<(), jni::errors::Error> {
    let activity_lock = context.activity.read().unwrap();
    let activity = activity_lock.as_obj();
    let intent_class = env.find_class(jni_str!("android/content/Intent"))?;
    let service_class = context.service_class.as_obj();

    let intent = env.new_object(
        &intent_class,
        jni_sig!("(Landroid/content/Context;Ljava/lang/Class;)V"),
        &[JValue::Object(activity), JValue::Object(service_class)],
    )?;

    env.call_method(
        activity,
        jni_str!("startForegroundService"),
        jni_sig!("(Landroid/content/Intent;)Landroid/content/ComponentName;"),
        &[JValue::Object(&intent)],
    )?;
    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn update_metadata(context: &AndroidJNIContext, song: &Song) -> Result<(), MprisError> {
    let title_str = song.get_title();
    let artist_str = song.get_artist_string();
    let album_str = song.get_album_string();
    let thumb_str = song.get_cover_high().or_else(|| song.get_cover_low());
    let duration_ms = song.get_duration_or_default().as_millis() as i64;

    context
        .call_static::<_, ()>(
            "app.moosync.android.services.MoosyncService",
            "updateMetadata",
            (
                title_str.as_deref(),
                artist_str.as_deref(),
                album_str.as_deref(),
                duration_ms,
                thumb_str.as_deref(),
            ),
        )
        .map_err(|e| MprisError::SetMetadataFailed(format!("updateMetadata JNI: {e:?}")))?;

    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn update_player_state(
    context: &AndroidJNIContext,
    state: i32,
    duration: u64,
) -> Result<(), MprisError> {
    context
        .call_static::<_, ()>(
            "app.moosync.android.services.MoosyncService",
            "updatePlayerState",
            (state, duration as i64),
        )
        .map_err(|e| MprisError::SetPlaybackFailed(format!("updatePlayerState JNI: {e:?}")))?;

    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn update_repeat_mode(context: &AndroidJNIContext, mode: i32) -> Result<(), MprisError> {
    context
        .call_static::<_, ()>(
            "app.moosync.android.services.MoosyncService",
            "updateRepeatMode",
            mode,
        )
        .map_err(|e| MprisError::SetPlaybackFailed(format!("updateRepeatMode JNI: {e:?}")))?;

    Ok(())
}

#[tracing::instrument(level = "debug", skip_all)]
fn clear_notification(context: &AndroidJNIContext) -> Result<(), MprisError> {
    context
        .call_static::<_, ()>(
            "app.moosync.android.services.MoosyncService",
            "clearNotification",
            (),
        )
        .map_err(|e| MprisError::SetPlaybackFailed(format!("clearNotification JNI: {e:?}")))?;

    Ok(())
}

// ─────────────────────────────────────────────────────────────────────── //
//  Dynamic native callback implementations (No package names in Rust)     //
// ─────────────────────────────────────────────────────────────────────── //

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_play(_env: EnvUnowned, _class: JClass) {
    dispatch_event(MediaControlEvent::Play);
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_pause(_env: EnvUnowned, _class: JClass) {
    dispatch_event(MediaControlEvent::Pause);
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_stop(_env: EnvUnowned, _class: JClass) {
    dispatch_event(MediaControlEvent::Stop);
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_seek_to(_env: EnvUnowned, _class: JClass, pos_ms: i64) {
    dispatch_event(MediaControlEvent::SetPosition(MediaPosition(
        Duration::from_millis(pos_ms.max(0) as u64),
    )));
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_skip_to_next(_env: EnvUnowned, _class: JClass) {
    dispatch_event(MediaControlEvent::Next);
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_skip_to_previous(_env: EnvUnowned, _class: JClass) {
    dispatch_event(MediaControlEvent::Previous);
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_shuffle(_env: EnvUnowned, _class: JClass) {
    dispatch_event(MediaControlEvent::Shuffle);
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_repeat(_env: EnvUnowned, _class: JClass) {
    dispatch_event(MediaControlEvent::ToggleRepeat);
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn register_mpris_natives(env: &mut Env, class: &JClass) -> Result<(), jni::errors::Error> {
    let methods = [
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnPlay"),
                jni_str!("()V"),
                native_on_play as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnPause"),
                jni_str!("()V"),
                native_on_pause as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnStop"),
                jni_str!("()V"),
                native_on_stop as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnSeekTo"),
                jni_str!("(J)V"),
                native_on_seek_to as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnSkipToNext"),
                jni_str!("()V"),
                native_on_skip_to_next as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnSkipToPrevious"),
                jni_str!("()V"),
                native_on_skip_to_previous as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnShuffle"),
                jni_str!("()V"),
                native_on_shuffle as *mut _,
            )
        },
        unsafe {
            NativeMethod::from_raw_parts(
                jni_str!("nativeOnRepeat"),
                jni_str!("()V"),
                native_on_repeat as *mut _,
            )
        },
    ];
    unsafe { env.register_native_methods(class, &methods) }
}
