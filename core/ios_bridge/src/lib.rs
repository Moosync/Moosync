//! Safe wrappers around the Objective-C code in `native/`, which reaches the
//! iOS frameworks that have no Rust counterpart in this project.

use std::{
    ffi::{CStr, CString, c_char},
    sync::OnceLock,
};

pub mod audio;
pub mod documents;
pub mod keychain;
pub mod webview;

pub(crate) type StringCallback = extern "C" fn(*const c_char);

unsafe extern "C" {
    fn moosync_ios_open_url(url: *const c_char) -> bool;
    fn moosync_ios_set_deep_link_callback(callback: StringCallback);
    fn moosync_ios_set_insets_callback(callback: extern "C" fn(f32, f32));
    fn moosync_ios_set_lifecycle_callback(callback: extern "C" fn(bool));
}

/// Converts to a C string, dropping interior NUL bytes that C cannot represent.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn to_c_string(value: &str) -> CString {
    CString::new(value.replace('\0', "")).unwrap_or_default()
}

/// Copies a string that native code passed to a callback.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn from_c_string(value: *const c_char) -> String {
    if value.is_null() {
        return String::new();
    }
    // SAFETY: native callers pass NUL-terminated strings that outlive the call.
    unsafe { CStr::from_ptr(value) }
        .to_string_lossy()
        .into_owned()
}

/// Opens a URL in the app that handles it. Returns whether the URL was valid.
#[tracing::instrument(level = "debug", skip_all)]
pub fn open_url(url: &str) -> bool { unsafe { moosync_ios_open_url(to_c_string(url).as_ptr()) } }

/// Registers the receiver of `moosync://` links, including the one that
/// launched the app.
#[tracing::instrument(level = "debug", skip_all)]
pub fn set_deep_link_handler(handler: fn(String)) {
    static HANDLER: OnceLock<fn(String)> = OnceLock::new();

    #[tracing::instrument(level = "debug", skip_all)]
    extern "C" fn on_link(link: *const c_char) {
        if let Some(handler) = HANDLER.get() {
            handler(from_c_string(link));
        }
    }

    if HANDLER.set(handler).is_ok() {
        unsafe { moosync_ios_set_deep_link_callback(on_link) };
    }
}

/// Registers the receiver of the top and bottom safe area insets, in points.
#[tracing::instrument(level = "debug", skip_all)]
pub fn set_insets_handler(handler: extern "C" fn(f32, f32)) {
    unsafe { moosync_ios_set_insets_callback(handler) };
}

/// Registers the receiver of foreground (`true`) and background (`false`)
/// lifecycle transitions.
#[tracing::instrument(level = "debug", skip_all)]
pub fn set_lifecycle_handler(handler: extern "C" fn(bool)) {
    unsafe { moosync_ios_set_lifecycle_callback(handler) };
}
