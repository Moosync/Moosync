use std::{ffi::c_char, sync::Mutex};

use crate::{StringCallback, from_c_string, to_c_string};

unsafe extern "C" {
    fn moosync_ios_pick_folder(callback: StringCallback);
    fn moosync_ios_pick_file(extensions: *const c_char, callback: StringCallback);
    fn moosync_ios_restore_folder_access();
}

static HANDLER: Mutex<Option<fn(String)>> = Mutex::new(None);

#[tracing::instrument(level = "debug", skip_all)]
extern "C" fn on_picked(path: *const c_char) {
    let handler = match HANDLER.lock() {
        Ok(mut guard) => guard.take(),
        Err(err) => {
            tracing::error!("Document picker lock poisoned: {:?}", err);
            None
        }
    };
    if let Some(handler) = handler {
        handler(from_c_string(path));
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn set_handler(handler: fn(String)) {
    match HANDLER.lock() {
        Ok(mut guard) => *guard = Some(handler),
        Err(err) => tracing::error!("Document picker lock poisoned: {:?}", err),
    }
}

/// Shows the system folder picker. `handler` runs on the main thread, and only
/// when the user picks something. Access to the folder survives relaunches.
#[tracing::instrument(level = "debug", skip_all)]
pub fn pick_folder(handler: fn(String)) {
    set_handler(handler);
    unsafe { moosync_ios_pick_folder(on_picked) };
}

/// Shows the system file picker, limited to a comma-separated list of
/// extensions. The picked file is copied into the app's container.
#[tracing::instrument(level = "debug", skip_all)]
pub fn pick_file(extensions: &str, handler: fn(String)) {
    set_handler(handler);
    unsafe { moosync_ios_pick_file(to_c_string(extensions).as_ptr(), on_picked) };
}

/// Regains access to the folders picked in earlier launches.
#[tracing::instrument(level = "debug", skip_all)]
pub fn restore_folder_access() { unsafe { moosync_ios_restore_folder_access() }; }
