use std::sync::Mutex;

use jni::{
    Env, EnvUnowned, NativeMethod, jni_str,
    objects::{JClass, JString},
};
use tokio::sync::oneshot;
use types::android::AndroidJNIContext;

use crate::{
    errors::OauthError,
    webview::models::{WebviewLoginResult, WebviewLoginSpec},
};

const WEBVIEW_ACTIVITY_CLASS: &str = "app.moosync.android.WebViewLoginActivity";

static ACTIVE_WEBVIEW_TX: Mutex<Option<oneshot::Sender<String>>> = Mutex::new(None);

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn set_active_waiter(tx: oneshot::Sender<String>) {
    match ACTIVE_WEBVIEW_TX.lock() {
        Ok(mut guard) => {
            *guard = Some(tx);
        }
        Err(err) => {
            tracing::error!("ACTIVE_WEBVIEW_TX lock poisoned: {:?}", err);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn dispatch_webview_result(result_json: String) {
    match ACTIVE_WEBVIEW_TX.lock() {
        Ok(mut guard) => {
            if let Some(tx) = guard.take() {
                let _ = tx.send(result_json);
            }
        }
        Err(err) => {
            tracing::error!("ACTIVE_WEBVIEW_TX lock poisoned: {:?}", err);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub extern "system" fn native_on_webview_login_result(
    mut env: EnvUnowned,
    _class: JClass,
    result_json: JString,
) {
    let outcome = env.with_env(|env| -> Result<(), jni::errors::Error> {
        let json = result_json.try_to_string(env)?;
        dispatch_webview_result(json);
        Ok(())
    });
    outcome.resolve::<jni::errors::ThrowRuntimeExAndDefault>();
}

/// Registers the Android WebView login result callback on `NativeBridge`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn register_oauth_natives(env: &mut Env, class: &JClass) -> Result<(), jni::errors::Error> {
    let methods = [unsafe {
        NativeMethod::from_raw_parts(
            jni_str!("nativeOnWebviewLoginResult"),
            jni_str!("(Ljava/lang/String;)V"),
            native_on_webview_login_result as *mut _,
        )
    }];
    unsafe { env.register_native_methods(class, &methods) }
}

/// Launches `WebViewLoginActivity` directly via JNI and awaits its JSON result.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn run_webview_login(
    android_context: &AndroidJNIContext,
    spec: &WebviewLoginSpec,
    cancel_rx: oneshot::Receiver<()>,
) -> Result<WebviewLoginResult, OauthError> {
    let request_json = serde_json::to_string(spec)
        .map_err(|err| OauthError::WebviewFailed(format!("Failed to serialize spec: {err}")))?;
    let (result_tx, result_rx) = oneshot::channel();
    set_active_waiter(result_tx);

    android_context
        .call_static::<_, ()>(
            WEBVIEW_ACTIVITY_CLASS,
            "launch",
            (&android_context.activity, request_json.as_str()),
        )
        .map_err(|err| {
            OauthError::WebviewFailed(format!("Failed to launch WebViewLoginActivity: {err:?}"))
        })?;

    let raw_json = tokio::select! {
        res = result_rx => {
            res.map_err(|_| OauthError::WebviewFailed("WebView result channel dropped".to_string()))?
        }
        _ = cancel_rx => {
            if let Err(err) = android_context.call_static::<_, ()>(
                WEBVIEW_ACTIVITY_CLASS,
                "cancelActive",
                (),
            ) {
                tracing::error!("Failed to cancel active WebViewLoginActivity: {:?}", err);
            }
            return Ok(WebviewLoginResult::Cancelled);
        }
    };

    serde_json::from_str::<WebviewLoginResult>(&raw_json).map_err(|err| {
        OauthError::WebviewFailed(format!("Failed to parse Android WebView result: {err}"))
    })
}
