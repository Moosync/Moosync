use thiserror::Error;

/// Errors returned by OAuth flow routing, WebView validation, and capture.
#[derive(Debug, Error)]
pub enum OauthError {
    #[error("OAuth dispatcher is not registered")]
    DispatcherUnavailable,

    #[error("Extension error: {0}")]
    Extension(String),

    #[error("Invalid OAuth callback URL '{0}': {1}")]
    InvalidCallbackUrl(String, String),

    #[error("No host found in OAuth callback URL: {0}")]
    MissingCallbackHost(String),

    #[error("No extension registered for OAuth host: {0}")]
    UnregisteredHost(String),

    #[error("Invalid WebView origin '{0}': expected an exact https:// or localhost URL")]
    InvalidOrigin(String),

    #[error("WebView key permission for origin '{0}' has an empty key name")]
    EmptyKey(String),

    #[error("WebView key permission '{key}' on '{origin}' is missing a justification")]
    MissingJustification { origin: String, key: String },

    #[error("IndexedDB WebView key '{0}' must specify both database and store")]
    MissingIndexedDbTarget(String),

    #[error("WebView key '{0}' must not specify database or store for non-IndexedDB storage")]
    UnexpectedIndexedDbTarget(String),

    #[error("Duplicate WebView key permission declared: {0}")]
    DuplicateKey(String),

    #[error("Extension requested undeclared WebView key '{key}' on '{origin}'")]
    UndeclaredWebviewKey { origin: String, key: String },

    #[error("WebView login must declare at least one key or a completion_url_prefix")]
    EmptyLoginSpec,

    #[error("Invalid completion URL prefix '{0}'")]
    InvalidCompletionUrlPrefix(String),

    #[error("WebView login session '{0}' was not found or has expired")]
    SessionNotFound(String),

    #[error("WebView login failed: {0}")]
    WebviewFailed(String),
}
