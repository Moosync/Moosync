use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Stdio,
};

use libloading::{Library, Symbol};
use tokio::{io::AsyncWriteExt, process::Command, sync::oneshot};

use crate::{
    errors::OauthError,
    webview::models::{WebviewLoginResult, WebviewLoginSpec},
};

pub const INTERNAL_WEBVIEW_LOGIN_FLAG: &str = "--internal-webview-login";

#[cfg(target_os = "linux")]
const WEBVIEW_LIBRARY_NAME: &str = "libmoosync_webview.so";
#[cfg(target_os = "macos")]
const WEBVIEW_LIBRARY_NAME: &str = "libmoosync_webview.dylib";
#[cfg(target_os = "windows")]
const WEBVIEW_LIBRARY_NAME: &str = "moosync_webview.dll";

/// Returns prioritized candidate paths for loading the desktop WebView shared
/// library.
#[tracing::instrument(level = "debug", skip_all)]
pub fn resolve_webview_library_candidates(exe_path: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(exe_dir) = exe_path.parent() {
        candidates.push(exe_dir.join(WEBVIEW_LIBRARY_NAME));
        #[cfg(target_os = "linux")]
        candidates.push(exe_dir.join("../lib/moosync").join(WEBVIEW_LIBRARY_NAME));
        #[cfg(target_os = "macos")]
        candidates.push(exe_dir.join("../Frameworks").join(WEBVIEW_LIBRARY_NAME));
    }
    if let Some(exe_name) = exe_path.file_name() {
        let mut runfiles_name = exe_name.to_os_string();
        runfiles_name.push(".runfiles");
        if let Some(exe_dir) = exe_path.parent() {
            candidates.push(
                exe_dir
                    .join(runfiles_name)
                    .join("_main/core/oauth")
                    .join(WEBVIEW_LIBRARY_NAME),
            );
        }
    }
    candidates.push(PathBuf::from(WEBVIEW_LIBRARY_NAME));
    candidates
}

#[tracing::instrument(level = "debug", skip_all)]
fn write_helper_error(message: String) -> i32 {
    let payload = WebviewLoginResult::Failed { message };
    match serde_json::to_string(&payload) {
        Ok(json) => {
            let mut stdout = io::stdout().lock();
            if let Err(err) = writeln!(stdout, "{json}").and_then(|()| stdout.flush()) {
                tracing::error!("Failed to write WebView helper error to stdout: {:?}", err);
                return 1;
            }
            0
        }
        Err(err) => {
            tracing::error!("Failed to serialize WebView helper error: {:?}", err);
            1
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn load_webview_library(candidates: &[PathBuf]) -> Result<(PathBuf, Library), String> {
    let mut existing_errors = Vec::new();
    let mut missing_errors = Vec::new();

    for candidate in candidates {
        match unsafe { Library::new(candidate) } {
            Ok(library) => return Ok((candidate.clone(), library)),
            Err(err) => {
                tracing::debug!(
                    "Failed to load WebView library candidate '{}': {}",
                    candidate.display(),
                    err
                );
                let entry = format!("{}: {err}", candidate.display());
                if fs::symlink_metadata(candidate).is_ok() {
                    existing_errors.push(entry);
                } else {
                    missing_errors.push(entry);
                }
            }
        }
    }

    let details = if !existing_errors.is_empty() {
        existing_errors.join("; ")
    } else if !missing_errors.is_empty() {
        missing_errors.join("; ")
    } else {
        "no candidate paths configured".to_string()
    };

    let message =
        format!("WebView runtime library ({WEBVIEW_LIBRARY_NAME}) could not be loaded ({details})");
    tracing::error!("{message}");
    Err(message)
}

/// Dynamically loads `libmoosync_webview` and runs the isolated WebView login
/// helper over stdio.
#[tracing::instrument(level = "debug", skip_all)]
pub fn run_desktop_helper_from_stdio() -> i32 {
    let exe_path = match env::current_exe() {
        Ok(path) => path,
        Err(err) => {
            return write_helper_error(format!("Failed to resolve current executable: {err}"));
        }
    };
    let candidates = resolve_webview_library_candidates(&exe_path);

    let (candidate, library) = match load_webview_library(&candidates) {
        Ok(loaded) => loaded,
        Err(message) => return write_helper_error(message),
    };

    let symbol_result: Result<Symbol<unsafe extern "C" fn() -> i32>, _> =
        unsafe { library.get(b"moosync_run_webview_login_stdio") };
    match symbol_result {
        Ok(entrypoint) => unsafe { entrypoint() },
        Err(err) => {
            let message = format!(
                "WebView library '{}' is missing entrypoint: {err}",
                candidate.display()
            );
            tracing::error!("{message}");
            write_helper_error(message)
        }
    }
}

/// Spawns `current_exe() --internal-webview-login` and exchanges
/// `WebviewLoginSpec`/result over stdio.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn run_webview_login(
    spec: &WebviewLoginSpec,
    cancel_rx: oneshot::Receiver<()>,
) -> Result<WebviewLoginResult, OauthError> {
    let exe_path = env::current_exe()
        .map_err(|err| OauthError::WebviewFailed(format!("Failed to find executable: {err}")))?;
    let spec_json = serde_json::to_string(spec)
        .map_err(|err| OauthError::WebviewFailed(format!("Failed to serialize spec: {err}")))?;

    let mut child = Command::new(exe_path)
        .arg(INTERNAL_WEBVIEW_LOGIN_FLAG)
        .kill_on_drop(true)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| {
            OauthError::WebviewFailed(format!("Failed to spawn WebView helper: {err}"))
        })?;

    if let Some(mut stdin) = child.stdin.take() {
        let mut payload = spec_json.into_bytes();
        payload.push(b'\n');
        stdin.write_all(&payload).await.map_err(|err| {
            OauthError::WebviewFailed(format!("Failed to send spec to WebView helper: {err}"))
        })?;
        stdin.shutdown().await.map_err(|err| {
            OauthError::WebviewFailed(format!("Failed to close WebView helper stdin: {err}"))
        })?;
    }

    let output = tokio::select! {
        wait_result = child.wait_with_output() => {
            wait_result.map_err(|err| {
                OauthError::WebviewFailed(format!("Failed waiting for WebView helper: {err}"))
            })?
        }
        _ = cancel_rx => {
            return Ok(WebviewLoginResult::Cancelled);
        }
    };

    if !output.stderr.is_empty() {
        tracing::debug!(
            "WebView helper stderr: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let last_line = stdout
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or_default();
    if last_line.is_empty() {
        return Err(OauthError::WebviewFailed(format!(
            "WebView helper exited with status {} and no output",
            output.status
        )));
    }

    serde_json::from_str::<WebviewLoginResult>(last_line).map_err(|err| {
        OauthError::WebviewFailed(format!("Failed to parse WebView helper output: {err}"))
    })
}
