pub mod context;
pub mod models;
pub mod script;
pub mod validation;

#[cfg(test)]
mod models_test;
#[cfg(test)]
mod script_test;
#[cfg(test)]
mod validation_test;

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub use context::desktop::run_desktop_helper_from_stdio;
pub use models::{
    CapturedKeyRecord, WebviewKeyRule, WebviewLoginResult, WebviewLoginSpec, WebviewStorageType,
    WebviewThemeColors,
};
pub use validation::{
    filter_captured_keys, normalize_origin, resolve_login_spec, validate_manifest_webview_keys,
};
