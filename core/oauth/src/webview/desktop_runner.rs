#[cfg(target_os = "linux")]
use std::ffi::c_void;
use std::{
    collections::{HashMap, HashSet},
    io::{self, Read, Write},
    thread,
    time::Duration,
};

#[cfg(target_os = "linux")]
use gtk::{
    PackType,
    glib::object::ObjectType,
    prelude::{BoxExt, WidgetExt},
};
use oauth::webview::{
    models::{CapturedKeyRecord, WebviewLoginResult, WebviewLoginSpec, WebviewStorageType},
    script::build_storage_capture_script,
    validation::normalize_origin,
};
use serde::Deserialize;
#[cfg(target_os = "linux")]
use tao::platform::unix::WindowExtUnix;
use tao::{
    dpi::{LogicalPosition, LogicalSize, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    platform::run_return::EventLoopExtRunReturn,
    window::{Window, WindowBuilder},
};
use tempdir::TempDir;
use tracing::{debug, error, trace, warn};
use url::Url;
use wry::{Error as WryError, PageLoadEvent, Rect, WebContext, WebView, WebViewBuilder};
#[cfg(target_os = "linux")]
use wry::{WebViewBuilderExtUnix, WebViewExtUnix};

const TOOLBAR_HEIGHT: f64 = 56.0;
const DEFAULT_WIDTH: f64 = 960.0;
const DEFAULT_HEIGHT: f64 = 720.0;

#[derive(Debug)]
enum UserEvent {
    UrlChanged(String),
    PageLoaded,
    PollCapture,
    StorageCaptured(String),
    CompletionUrlReached(String),
    ManualCapture,
    Cancel,
}

#[derive(Deserialize)]
struct StoragePayload {
    entries: Vec<CapturedKeyRecord>,
}

#[tracing::instrument(level = "debug", skip_all)]
fn escape_html(input: &str) -> String {
    input
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

#[tracing::instrument(level = "debug", skip_all)]
fn build_toolbar_html(spec: &WebviewLoginSpec) -> String {
    let theme = &spec.theme;
    let ext_name = escape_html(&spec.extension_name);
    let initial_url = escape_html(&spec.login_url);
    let total_keys = spec.allowed_keys.len();

    format!(
        r#"<!doctype html>
<html>
<head>
<meta charset="utf-8" />
<style>
  * {{ box-sizing: border-box; margin: 0; padding: 0; }}
  body {{
    font-family: system-ui, -apple-system, sans-serif;
    background: {secondary};
    color: {text_primary};
    border-bottom: 1px solid {divider};
    height: {TOOLBAR_HEIGHT}px;
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 12px;
    overflow: hidden;
    user-select: none;
  }}
  .meta {{
    display: flex;
    flex-direction: column;
    min-width: 120px;
    max-width: 200px;
  }}
  .title {{
    font-size: 13px;
    font-weight: 700;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }}
  .status {{
    font-size: 11px;
    color: {text_secondary};
    white-space: nowrap;
  }}
  .url {{
    flex: 1;
    min-width: 0;
    background: {primary};
    color: {accent};
    border: 1px solid {divider};
    border-radius: 999px;
    padding: 6px 12px;
    font-size: 12px;
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }}
  button {{
    border-radius: 999px;
    padding: 7px 14px;
    font-size: 12px;
    font-weight: 600;
    cursor: pointer;
    white-space: nowrap;
    border: 1px solid transparent;
  }}
  .cancel {{
    background: transparent;
    color: {text_primary};
    border-color: {divider};
  }}
  .done {{
    background: {accent};
    color: #111111;
  }}
</style>
</head>
<body>
  <div class="meta">
    <div class="title">{ext_name}</div>
    <div class="status" id="status">0 / {total_keys} keys captured</div>
  </div>
  <div class="url" id="url">{initial_url}</div>
  <button class="cancel" onclick="window.ipc.postMessage('cancel')">Cancel</button>
  <button class="done" onclick="window.ipc.postMessage('capture')">Finish &amp; Capture</button>
  <script>
    window.moosyncUpdateToolbar = (url, captured, total) => {{
      const urlEl = document.getElementById('url');
      const statusEl = document.getElementById('status');
      if (urlEl) urlEl.textContent = url;
      if (statusEl) {{
        statusEl.textContent = total > 0
          ? `${{captured}} / ${{total}} keys captured`
          : 'Waiting for sign-in redirect...';
      }}
    }};
  </script>
</body>
</html>"#,
        secondary = theme.secondary,
        primary = theme.primary,
        accent = theme.accent,
        text_primary = theme.text_primary,
        text_secondary = theme.text_secondary,
        divider = theme.divider,
    )
}

#[tracing::instrument(level = "debug", skip_all)]
fn write_result(result: &WebviewLoginResult) -> i32 {
    match serde_json::to_string(result) {
        Ok(json) => {
            let mut stdout = io::stdout().lock();
            if let Err(err) = writeln!(stdout, "{json}").and_then(|()| stdout.flush()) {
                error!("Failed to write WebView result to stdout: {:?}", err);
                return 1;
            }
            0
        }
        Err(err) => {
            error!("Failed to serialize WebView result: {:?}", err);
            1
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn read_spec_from_stdin() -> Result<WebviewLoginSpec, String> {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .map_err(|err| format!("Failed to read WebView spec from stdin: {err}"))?;
    serde_json::from_str::<WebviewLoginSpec>(input.trim())
        .map_err(|err| format!("Failed to parse WebView spec JSON: {err}"))
}

#[tracing::instrument(level = "debug", skip_all)]
fn capture_cookies(
    login_webview: &WebView,
    spec: &WebviewLoginSpec,
    captured: &mut HashMap<String, CapturedKeyRecord>,
) {
    let mut origin_cookie_names: HashMap<&str, HashSet<&str>> = HashMap::new();
    for rule in &spec.allowed_keys {
        if rule.storage == WebviewStorageType::Cookie {
            origin_cookie_names
                .entry(rule.origin.as_str())
                .or_default()
                .insert(rule.key.as_str());
        }
    }

    for (origin, allowed_names) in origin_cookie_names {
        if let Ok(parsed_url) = Url::parse(origin) {
            match login_webview.cookies_for_url(parsed_url.as_str()) {
                Ok(cookies) => {
                    for cookie in cookies {
                        let name = cookie.name();
                        let value = cookie.value();
                        if allowed_names.contains(name) && !value.is_empty() {
                            let map_key = format!("cookie:{origin}:{name}");
                            captured.insert(
                                map_key,
                                CapturedKeyRecord {
                                    storage: WebviewStorageType::Cookie,
                                    origin: origin.to_string(),
                                    key: name.to_string(),
                                    database: None,
                                    store: None,
                                    value: value.to_string(),
                                },
                            );
                        }
                    }
                }
                Err(err) => {
                    debug!("Failed to read cookies for '{}': {:?}", origin, err);
                }
            }
        } else {
            warn!("Skipping invalid cookie origin '{}'", origin);
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn trigger_js_capture(login_webview: &WebView, current_url: &str, spec: &WebviewLoginSpec) {
    let origin = match normalize_origin(current_url) {
        Ok(origin) => origin,
        Err(err) => {
            trace!("Skipping JS capture for non-origin URL '{current_url}': {err:?}");
            return;
        }
    };
    if let Some(script) = build_storage_capture_script(
        &origin,
        &spec.allowed_keys,
        "capture",
        "window.ipc.postMessage(payload)",
    ) && let Err(err) = login_webview.evaluate_script(&script)
    {
        debug!("Failed to evaluate storage capture script: {:?}", err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn update_toolbar(toolbar: &WebView, current_url: &str, captured_count: usize, total_count: usize) {
    let url_json = serde_json::to_string(current_url).unwrap_or_else(|_| "\"\"".to_string());
    let script = format!(
        "window.moosyncUpdateToolbar && window.moosyncUpdateToolbar({url_json}, {captured_count}, {total_count});"
    );
    if let Err(err) = toolbar.evaluate_script(&script) {
        trace!("Failed to update toolbar WebView: {:?}", err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn rect_for(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        position: LogicalPosition::new(x, y).into(),
        size: LogicalSize::new(width.max(1.0), height.max(1.0)).into(),
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn is_completion_url(url: &str, spec: &WebviewLoginSpec) -> bool {
    if url.starts_with("moosync://") {
        return true;
    }
    spec.completion_url_prefix
        .as_deref()
        .is_some_and(|prefix| url.starts_with(prefix))
}

#[tracing::instrument(level = "debug", skip_all)]
fn is_allowed_navigation(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://")
        || url == "about:blank"
        || url.starts_with("moosync://")
}

#[cfg(target_os = "linux")]
#[tracing::instrument(level = "debug", skip_all)]
fn build_child_webview(builder: WebViewBuilder<'_>, window: &Window) -> Result<WebView, WryError> {
    let vbox = window.default_vbox().ok_or(WryError::MessageSender)?;
    builder.build_gtk(vbox)
}

#[cfg(target_os = "linux")]
#[tracing::instrument(level = "debug", skip_all)]
fn configure_toolbar_layout(toolbar_webview: &WebView, window: &Window) {
    let Some(vbox) = window.default_vbox() else {
        error!("WebView window missing default GTK vbox for toolbar layout");
        return;
    };
    let widget = toolbar_webview.webview();
    widget.set_size_request(-1, TOOLBAR_HEIGHT as i32);
    widget.set_vexpand(false);
    vbox.set_homogeneous(false);
    vbox.set_child_packing(&widget, false, true, 0, PackType::Start);
}

#[cfg(target_os = "linux")]
const WEBKIT_HARDWARE_ACCELERATION_POLICY_NEVER: i32 = 2;

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn webkit_web_view_get_settings(web_view: *mut c_void) -> *mut c_void;
    fn webkit_settings_set_hardware_acceleration_policy(settings: *mut c_void, policy: i32);
}

/// Disables WebKitGTK hardware-accelerated compositing to avoid runaway
/// `ThreadedCompositor` memory growth on complex login pages.
#[cfg(target_os = "linux")]
#[tracing::instrument(level = "debug", skip_all)]
fn disable_hardware_acceleration(webview: &WebView) {
    let widget = webview.webview();
    unsafe {
        let settings = webkit_web_view_get_settings(widget.as_ptr().cast::<c_void>());
        if settings.is_null() {
            warn!("WebKitWebView returned null settings");
            return;
        }
        webkit_settings_set_hardware_acceleration_policy(
            settings,
            WEBKIT_HARDWARE_ACCELERATION_POLICY_NEVER,
        );
    }
}

#[cfg(not(target_os = "linux"))]
#[tracing::instrument(level = "debug", skip_all)]
fn build_child_webview(builder: WebViewBuilder<'_>, window: &Window) -> Result<WebView, WryError> {
    builder.build_as_child(window)
}

#[tracing::instrument(level = "trace", skip_all)]
fn send_user_event(proxy: &EventLoopProxy<UserEvent>, event: UserEvent) {
    if let Err(err) = proxy.send_event(event) {
        trace!("WebView event loop closed before delivering event: {err:?}");
    }
}

/// Builds and initializes the top toolbar WebView displaying URL and capture
/// controls.
#[tracing::instrument(level = "debug", skip_all)]
fn build_toolbar_webview(
    spec: &WebviewLoginSpec,
    window: &Window,
    toolbar_proxy: EventLoopProxy<UserEvent>,
) -> Result<WebView, String> {
    let toolbar_builder = WebViewBuilder::new()
        .with_bounds(rect_for(0.0, 0.0, DEFAULT_WIDTH, TOOLBAR_HEIGHT))
        .with_ipc_handler(move |request| match request.body().as_str() {
            "cancel" => send_user_event(&toolbar_proxy, UserEvent::Cancel),
            "capture" => send_user_event(&toolbar_proxy, UserEvent::ManualCapture),
            _ => {}
        });
    #[cfg(target_os = "linux")]
    let toolbar_builder = toolbar_builder.with_visible(false);
    #[cfg(not(target_os = "linux"))]
    let toolbar_builder = toolbar_builder.with_html(build_toolbar_html(spec));

    let toolbar_webview = build_child_webview(toolbar_builder, window)
        .map_err(|err| format!("Failed to create WebView toolbar: {err}"))?;

    #[cfg(target_os = "linux")]
    {
        configure_toolbar_layout(&toolbar_webview, window);
        disable_hardware_acceleration(&toolbar_webview);
        toolbar_webview.set_visible(true).map_err(|err| {
            error!("Failed to show WebView toolbar: {:?}", err);
            format!("Failed to show WebView toolbar: {err}")
        })?;
        toolbar_webview
            .load_html(&build_toolbar_html(spec))
            .map_err(|err| {
                error!("Failed to load WebView toolbar HTML: {:?}", err);
                format!("Failed to load WebView toolbar HTML: {err}")
            })?;
    }

    Ok(toolbar_webview)
}

/// Builds and initializes the main login WebView bound to an isolated profile.
#[tracing::instrument(level = "debug", skip_all)]
fn build_login_webview(
    spec: &WebviewLoginSpec,
    window: &Window,
    web_context: &mut WebContext,
    nav_proxy: EventLoopProxy<UserEvent>,
    load_proxy: EventLoopProxy<UserEvent>,
    ipc_proxy: EventLoopProxy<UserEvent>,
) -> Result<WebView, String> {
    let spec_for_nav = spec.clone();
    let mut login_builder = WebViewBuilder::new_with_web_context(web_context)
        .with_bounds(rect_for(
            0.0,
            TOOLBAR_HEIGHT,
            DEFAULT_WIDTH,
            DEFAULT_HEIGHT - TOOLBAR_HEIGHT,
        ))
        .with_devtools(cfg!(debug_assertions))
        .with_navigation_handler(move |url| {
            send_user_event(&nav_proxy, UserEvent::UrlChanged(url.clone()));
            if is_completion_url(&url, &spec_for_nav) {
                send_user_event(&nav_proxy, UserEvent::CompletionUrlReached(url));
                return false;
            }
            is_allowed_navigation(&url)
        })
        .with_on_page_load_handler(move |event, _url| {
            if matches!(event, PageLoadEvent::Finished) {
                send_user_event(&load_proxy, UserEvent::PageLoaded);
            }
        })
        .with_ipc_handler(move |request| {
            send_user_event(
                &ipc_proxy,
                UserEvent::StorageCaptured(request.body().clone()),
            );
        });
    #[cfg(target_os = "linux")]
    {
        login_builder = login_builder.with_visible(false);
    }
    #[cfg(not(target_os = "linux"))]
    {
        login_builder = login_builder.with_url(&spec.login_url);
    }

    if let Some(ref user_agent) = spec.user_agent {
        login_builder = login_builder.with_user_agent(user_agent);
    }

    let login_webview = build_child_webview(login_builder, window)
        .map_err(|err| format!("Failed to create login WebView: {err}"))?;

    #[cfg(target_os = "linux")]
    {
        disable_hardware_acceleration(&login_webview);
        login_webview.set_visible(true).map_err(|err| {
            error!("Failed to show login WebView: {:?}", err);
            format!("Failed to show login WebView: {err}")
        })?;
        login_webview.load_url(&spec.login_url).map_err(|err| {
            error!("Failed to load login URL: {:?}", err);
            format!("Failed to load login URL: {err}")
        })?;
    }

    Ok(login_webview)
}

#[tracing::instrument(level = "debug", skip_all)]
fn spawn_capture_poller(poll_proxy: EventLoopProxy<UserEvent>) {
    thread::spawn(move || {
        loop {
            thread::sleep(Duration::from_secs(1));
            if poll_proxy.send_event(UserEvent::PollCapture).is_err() {
                break;
            }
        }
    });
}

#[tracing::instrument(level = "trace", skip_all)]
fn handle_window_resize(
    window: &Window,
    toolbar_webview: &WebView,
    login_webview: &WebView,
    size: PhysicalSize<u32>,
) {
    #[cfg(not(target_os = "linux"))]
    {
        let scale = window.scale_factor();
        let logical_w = (size.width as f64) / scale;
        let logical_h = (size.height as f64) / scale;
        if let Err(err) = toolbar_webview.set_bounds(rect_for(0.0, 0.0, logical_w, TOOLBAR_HEIGHT))
        {
            debug!("Failed to resize toolbar WebView: {:?}", err);
        }
        if let Err(err) = login_webview.set_bounds(rect_for(
            0.0,
            TOOLBAR_HEIGHT,
            logical_w,
            logical_h - TOOLBAR_HEIGHT,
        )) {
            debug!("Failed to resize login WebView: {:?}", err);
        }
    }
    #[cfg(target_os = "linux")]
    let _ = (window, toolbar_webview, login_webview, size);
}

#[tracing::instrument(level = "debug", skip_all)]
fn record_captured_entries(
    raw_json: &str,
    captured: &mut HashMap<String, CapturedKeyRecord>,
) -> bool {
    let payload = match serde_json::from_str::<StoragePayload>(raw_json) {
        Ok(payload) => payload,
        Err(err) => {
            debug!("Ignoring malformed WebView storage capture payload: {err:?}");
            return false;
        }
    };
    for entry in payload.entries {
        if !entry.value.is_empty() {
            let map_key = format!(
                "{:?}:{}:{:?}:{:?}:{}",
                entry.storage, entry.origin, entry.database, entry.store, entry.key
            );
            captured.insert(map_key, entry);
        }
    }
    true
}

#[tracing::instrument(level = "trace", skip_all)]
fn completed_result(
    final_url: String,
    captured: &HashMap<String, CapturedKeyRecord>,
) -> WebviewLoginResult {
    WebviewLoginResult::Completed {
        final_url,
        captured_keys: captured.values().cloned().collect(),
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn should_auto_complete(
    spec: &WebviewLoginSpec,
    captured: &HashMap<String, CapturedKeyRecord>,
) -> bool {
    let total_keys = spec.allowed_keys.len();
    spec.auto_complete_on_keys && total_keys > 0 && captured.len() >= total_keys
}

/// Runs the interactive desktop login window until sign-in completes or is
/// cancelled.
#[tracing::instrument(level = "debug", skip_all)]
fn run_login_window(spec: WebviewLoginSpec) -> WebviewLoginResult {
    let temp_dir = match TempDir::new("moosync_webview_login") {
        Ok(dir) => dir,
        Err(err) => {
            return WebviewLoginResult::Failed {
                message: format!("Failed to create temporary WebView profile: {err}"),
            };
        }
    };

    let mut event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let window = match WindowBuilder::new()
        .with_title(format!("Moosync Login — {}", spec.extension_name))
        .with_inner_size(LogicalSize::new(DEFAULT_WIDTH, DEFAULT_HEIGHT))
        .with_resizable(true)
        .build(&event_loop)
    {
        Ok(win) => win,
        Err(err) => {
            return WebviewLoginResult::Failed {
                message: format!("Failed to create WebView window: {err}"),
            };
        }
    };

    let toolbar_webview = match build_toolbar_webview(&spec, &window, event_loop.create_proxy()) {
        Ok(view) => view,
        Err(message) => return WebviewLoginResult::Failed { message },
    };

    let mut web_context = WebContext::new(Some(temp_dir.path().to_path_buf()));
    let login_webview = match build_login_webview(
        &spec,
        &window,
        &mut web_context,
        event_loop.create_proxy(),
        event_loop.create_proxy(),
        event_loop.create_proxy(),
    ) {
        Ok(view) => view,
        Err(message) => return WebviewLoginResult::Failed { message },
    };

    spawn_capture_poller(event_loop.create_proxy());

    let mut current_url = spec.login_url.clone();
    let mut captured: HashMap<String, CapturedKeyRecord> = HashMap::new();
    let mut final_result = WebviewLoginResult::Cancelled;
    let total_keys = spec.allowed_keys.len();

    event_loop.run_return(|event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                final_result = WebviewLoginResult::Cancelled;
                *control_flow = ControlFlow::Exit;
            }
            Event::WindowEvent {
                event: WindowEvent::Resized(size),
                ..
            } => {
                handle_window_resize(&window, &toolbar_webview, &login_webview, size);
            }
            Event::UserEvent(user_event) => match user_event {
                UserEvent::UrlChanged(url) => {
                    current_url = url;
                    update_toolbar(&toolbar_webview, &current_url, captured.len(), total_keys);
                }
                UserEvent::PageLoaded | UserEvent::PollCapture => {
                    capture_cookies(&login_webview, &spec, &mut captured);
                    trigger_js_capture(&login_webview, &current_url, &spec);
                    update_toolbar(&toolbar_webview, &current_url, captured.len(), total_keys);
                    if should_auto_complete(&spec, &captured) {
                        final_result = completed_result(current_url.clone(), &captured);
                        *control_flow = ControlFlow::Exit;
                    }
                }
                UserEvent::StorageCaptured(raw_json) => {
                    if record_captured_entries(&raw_json, &mut captured) {
                        update_toolbar(&toolbar_webview, &current_url, captured.len(), total_keys);
                        if should_auto_complete(&spec, &captured) {
                            final_result = completed_result(current_url.clone(), &captured);
                            *control_flow = ControlFlow::Exit;
                        }
                    }
                }
                UserEvent::CompletionUrlReached(url) => {
                    current_url = url.clone();
                    capture_cookies(&login_webview, &spec, &mut captured);
                    final_result = completed_result(url, &captured);
                    *control_flow = ControlFlow::Exit;
                }
                UserEvent::ManualCapture => {
                    capture_cookies(&login_webview, &spec, &mut captured);
                    final_result = completed_result(current_url.clone(), &captured);
                    *control_flow = ControlFlow::Exit;
                }
                UserEvent::Cancel => {
                    final_result = WebviewLoginResult::Cancelled;
                    *control_flow = ControlFlow::Exit;
                }
            },
            _ => {}
        }
    });

    final_result
}

/// Dynamic-library entrypoint executed inside the isolated
/// `--internal-webview-login` child process.
#[unsafe(no_mangle)]
#[tracing::instrument(level = "debug", skip_all)]
pub extern "C" fn moosync_run_webview_login_stdio() -> i32 {
    let spec = match read_spec_from_stdin() {
        Ok(spec) => spec,
        Err(message) => return write_result(&WebviewLoginResult::Failed { message }),
    };
    let result = run_login_window(spec);
    write_result(&result)
}
