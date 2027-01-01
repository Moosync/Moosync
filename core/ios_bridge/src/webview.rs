use std::{ffi::c_char, sync::Mutex};

use crate::{StringCallback, from_c_string, to_c_string};

type ResultHandler = Box<dyn FnOnce(String) + Send>;

unsafe extern "C" {
    fn moosync_ios_webview_login(
        spec_json: *const c_char,
        scripts_json: *const c_char,
        callback: StringCallback,
    );
    fn moosync_ios_webview_cancel();
}

static HANDLER: Mutex<Option<ResultHandler>> = Mutex::new(None);

#[tracing::instrument(level = "debug", skip_all)]
extern "C" fn on_result(json: *const c_char) {
    let handler = match HANDLER.lock() {
        Ok(mut guard) => guard.take(),
        Err(err) => {
            tracing::error!("WebView login lock poisoned: {:?}", err);
            None
        }
    };
    if let Some(handler) = handler {
        handler(from_c_string(json));
    }
}

/// Presents a login page. `handler` receives the serialized
/// `WebviewLoginResult`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn login(spec_json: &str, scripts_json: &str, handler: ResultHandler) {
    match HANDLER.lock() {
        Ok(mut guard) => *guard = Some(handler),
        Err(err) => {
            tracing::error!("WebView login lock poisoned: {:?}", err);
            return;
        }
    }
    let spec = to_c_string(spec_json);
    let scripts = to_c_string(scripts_json);
    unsafe { moosync_ios_webview_login(spec.as_ptr(), scripts.as_ptr(), on_result) };
}

/// Closes the open login page, if any, reporting it as cancelled.
#[tracing::instrument(level = "debug", skip_all)]
pub fn cancel() { unsafe { moosync_ios_webview_cancel() }; }
