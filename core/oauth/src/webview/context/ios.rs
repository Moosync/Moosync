use std::collections::HashMap;

use ios_bridge::webview;
use tokio::sync::oneshot;

use crate::{
    errors::OauthError,
    webview::{
        models::{WebviewLoginResult, WebviewLoginSpec},
        script::build_storage_capture_script,
    },
};

const POST_EXPRESSION: &str = "window.webkit.messageHandlers.moosync.postMessage(payload)";

/// Maps each allowlisted origin to the script capturing its storage keys.
#[tracing::instrument(level = "debug", skip_all)]
fn build_capture_scripts(spec: &WebviewLoginSpec) -> HashMap<&str, String> {
    spec.allowed_keys
        .iter()
        .filter_map(|rule| {
            let origin = rule.origin.as_str();
            build_storage_capture_script(origin, &spec.allowed_keys, "capture", POST_EXPRESSION)
                .map(|script| (origin, script))
        })
        .collect()
}

/// Presents the login page in a `WKWebView` and awaits its JSON result.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn run_webview_login(
    spec: &WebviewLoginSpec,
    cancel_rx: oneshot::Receiver<()>,
) -> Result<WebviewLoginResult, OauthError> {
    let to_error =
        |err| OauthError::WebviewFailed(format!("Failed to serialize WebView login: {err}"));
    let spec_json = serde_json::to_string(spec).map_err(to_error)?;
    let scripts_json = serde_json::to_string(&build_capture_scripts(spec)).map_err(to_error)?;

    let (result_tx, result_rx) = oneshot::channel();
    webview::login(
        &spec_json,
        &scripts_json,
        Box::new(move |json| {
            if result_tx.send(json).is_err() {
                tracing::debug!("WebView login finished after it was abandoned");
            }
        }),
    );

    let raw_json = tokio::select! {
        result = result_rx => {
            result.map_err(|_| OauthError::WebviewFailed("WebView was closed".to_string()))?
        }
        _ = cancel_rx => {
            webview::cancel();
            return Ok(WebviewLoginResult::Cancelled);
        }
    };
    serde_json::from_str(&raw_json).map_err(|err| {
        OauthError::WebviewFailed(format!("Failed to parse iOS WebView result: {err}"))
    })
}
