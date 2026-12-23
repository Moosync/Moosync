use extensions_proto::moosync::types::{CapturedWebviewKey, WebviewStorageKind};
use serde::{Deserialize, Serialize};

/// Serde-friendly mirror of `WebviewStorageKind` for IPC with WebView runners.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WebviewStorageType {
    Cookie,
    LocalStorage,
    IndexedDb,
}

impl WebviewStorageType {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn from_proto(raw: i32) -> Self {
        match WebviewStorageKind::try_from(raw) {
            Ok(WebviewStorageKind::WebviewStorageLocalStorage) => Self::LocalStorage,
            Ok(WebviewStorageKind::WebviewStorageIndexedDb) => Self::IndexedDb,
            Ok(WebviewStorageKind::WebviewStorageCookie) | Err(_) => Self::Cookie,
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn to_proto(self) -> i32 {
        match self {
            Self::Cookie => WebviewStorageKind::WebviewStorageCookie as i32,
            Self::LocalStorage => WebviewStorageKind::WebviewStorageLocalStorage as i32,
            Self::IndexedDb => WebviewStorageKind::WebviewStorageIndexedDb as i32,
        }
    }
}

/// Validated manifest allowlist entry describing one capturable browser key.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WebviewKeyRule {
    pub storage: WebviewStorageType,
    pub origin: String,
    pub key: String,
    pub database: Option<String>,
    pub store: Option<String>,
    pub justification: String,
}

impl WebviewKeyRule {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn identity_key(&self) -> (WebviewStorageType, &str, Option<&str>, Option<&str>, &str) {
        (
            self.storage,
            self.origin.as_str(),
            self.database.as_deref(),
            self.store.as_deref(),
            self.key.as_str(),
        )
    }
}

/// Raw key-value entry emitted by a WebView runner prior to allowlist
/// filtering.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CapturedKeyRecord {
    pub storage: WebviewStorageType,
    pub origin: String,
    pub key: String,
    pub database: Option<String>,
    pub store: Option<String>,
    pub value: String,
}

impl CapturedKeyRecord {
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn into_proto(self, normalized_origin: String) -> CapturedWebviewKey {
        CapturedWebviewKey {
            storage: self.storage.to_proto(),
            origin: normalized_origin,
            key: self.key,
            database: self.database,
            store: self.store,
            value: self.value,
        }
    }
}

/// Active Moosync theme hex palette passed to native WebView host toolbars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebviewThemeColors {
    pub primary: String,
    pub secondary: String,
    pub tertiary: String,
    pub accent: String,
    pub text_primary: String,
    pub text_secondary: String,
    pub danger: String,
    pub divider: String,
}

impl Default for WebviewThemeColors {
    fn default() -> Self {
        Self {
            primary: "#1e1e2e".to_string(),
            secondary: "#282838".to_string(),
            tertiary: "#343446".to_string(),
            accent: "#65cb88".to_string(),
            text_primary: "#ffffff".to_string(),
            text_secondary: "#b8b8c8".to_string(),
            danger: "#e05252".to_string(),
            divider: "#3f3f52".to_string(),
        }
    }
}

/// Validated launch specification sent to the Desktop or Android WebView
/// runner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebviewLoginSpec {
    pub package_name: String,
    pub extension_name: String,
    pub login_url: String,
    pub completion_url_prefix: Option<String>,
    pub auto_complete_on_keys: bool,
    pub user_agent: Option<String>,
    pub allowed_keys: Vec<WebviewKeyRule>,
    pub theme: WebviewThemeColors,
}

/// Terminal outcome returned by the Desktop child process or Android Activity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum WebviewLoginResult {
    Completed {
        final_url: String,
        captured_keys: Vec<CapturedKeyRecord>,
    },
    Cancelled,
    Failed {
        message: String,
    },
}
