use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{
    ExtensionManifest, OauthCallbackRequest, OauthCallbackResponse, PerformAccountLoginRequest,
    PerformAccountLoginResponse,
};
use plugin_macro::generate;
use tokio::sync::oneshot;
#[cfg(target_os = "android")]
use types::android::AndroidJNIContext;
use types::plugin::{Plugin, PluginContext};
use url::Url;
use uuid::Uuid;

pub mod errors;
pub mod webview;

#[cfg(test)]
mod lib_test;

pub use errors::OauthError;
use webview::{
    models::{WebviewLoginResult, WebviewLoginSpec, WebviewThemeColors},
    validation::{filter_captured_keys, resolve_login_spec, validate_manifest_webview_keys},
};

/// Result of forwarding an OAuth callback to an extension.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProcessedOauthResponse {
    pub extra_content: Option<String>,
    pub extension_path: PathBuf,
}

/// Authentication UI flow selected by `OauthManager::start_account_login`.
#[derive(Debug, Clone, PartialEq)]
pub enum LoginFlow {
    ExternalBrowser {
        package_name: String,
        url: String,
        device_code: Option<String>,
    },
    ExtraContent {
        package_name: String,
        markdown: String,
        extension_path: PathBuf,
    },
    WebviewConsentRequired {
        session_id: String,
        spec: Box<WebviewLoginSpec>,
    },
}

/// Bridge implemented by `core/state_manager` hooks to invoke extension
/// operations.
#[async_trait]
pub trait OauthExtensionDispatcher: Send + Sync + 'static {
    fn get_manifest(&self, package_name: &str) -> Result<ExtensionManifest, OauthError>;
    fn get_extension_path(&self, package_name: &str) -> Result<PathBuf, OauthError>;
    async fn perform_account_login(
        &self,
        package_name: &str,
        request: PerformAccountLoginRequest,
    ) -> Result<PerformAccountLoginResponse, OauthError>;
    async fn oauth_callback(
        &self,
        package_name: &str,
        request: OauthCallbackRequest,
    ) -> Result<OauthCallbackResponse, OauthError>;
}

struct PendingWebviewSession {
    spec: WebviewLoginSpec,
}

type ActiveCancelSlot = Arc<Mutex<Option<(String, oneshot::Sender<()>)>>>;

#[derive(Clone, Default)]
pub struct OauthManager {
    routes: Arc<RwLock<HashMap<String, String>>>,
    dispatcher: Arc<RwLock<Option<Arc<dyn OauthExtensionDispatcher>>>>,
    pending_webview: Arc<Mutex<HashMap<String, PendingWebviewSession>>>,
    active_cancel: ActiveCancelSlot,
    #[cfg(target_os = "android")]
    android_context: Arc<RwLock<Option<AndroidJNIContext>>>,
}

#[generate]
impl OauthManager {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self::default() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_dispatcher(&self, dispatcher: Arc<dyn OauthExtensionDispatcher>) {
        if let Ok(mut guard) = self.dispatcher.write() {
            *guard = Some(dispatcher);
        } else {
            tracing::error!("OauthManager dispatcher lock poisoned");
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn require_dispatcher(&self) -> Result<Arc<dyn OauthExtensionDispatcher>, OauthError> {
        self.dispatcher
            .read()
            .ok()
            .and_then(|guard| guard.clone())
            .ok_or(OauthError::DispatcherUnavailable)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn register_path(&self, package_name: String, url: String) {
        let host = if let Ok(parsed) = Url::parse(&url) {
            parsed.host_str().unwrap_or(&url).to_string()
        } else {
            url.trim_start_matches("://").trim_matches('/').to_string()
        };
        let mut routes = self.routes.write().unwrap();
        routes.insert(host, package_name);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn find_package_for_host(&self, host: &str) -> Option<String> {
        let routes = self.routes.read().unwrap();
        routes.get(host).cloned()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn find_host_for_package(&self, package_name: &str) -> Option<String> {
        let routes = self.routes.read().unwrap();
        routes
            .iter()
            .find(|(_, pkg)| pkg.as_str() == package_name)
            .map(|(host, _)| host.clone())
    }

    /// Calls `perform_account_login` and decides whether to run normal OAuth or
    /// require WebView consent.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn start_account_login(
        &self,
        package_name: &str,
        account_id: &str,
        theme: WebviewThemeColors,
    ) -> Result<LoginFlow, OauthError> {
        let dispatcher = self.require_dispatcher()?;
        let response = dispatcher
            .perform_account_login(
                package_name,
                PerformAccountLoginRequest {
                    account_id: account_id.to_string(),
                    login_status: true,
                },
            )
            .await?;

        if let Some(webview_config) = response.webview {
            let manifest = dispatcher.get_manifest(package_name)?;
            let spec = resolve_login_spec(&manifest, &response.url, &webview_config, theme)?;
            let session_id = Uuid::new_v4().to_string();
            if let Ok(mut pending) = self.pending_webview.lock() {
                pending.insert(
                    session_id.clone(),
                    PendingWebviewSession { spec: spec.clone() },
                );
            }
            return Ok(LoginFlow::WebviewConsentRequired {
                session_id,
                spec: Box::new(spec),
            });
        }

        if let Some(markdown) = response
            .extra_content
            .filter(|content| !content.trim().is_empty())
        {
            let extension_path = dispatcher.get_extension_path(package_name)?;
            return Ok(LoginFlow::ExtraContent {
                package_name: package_name.to_string(),
                markdown,
                extension_path,
            });
        }

        Ok(LoginFlow::ExternalBrowser {
            package_name: package_name.to_string(),
            url: response.url,
            device_code: response.device_code.filter(|code| !code.is_empty()),
        })
    }

    /// Launches the consented WebView session, re-filters captured keys, and
    /// invokes `oauth_callback`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn confirm_webview_login(
        &self,
        session_id: &str,
    ) -> Result<Option<ProcessedOauthResponse>, OauthError> {
        let session = self
            .pending_webview
            .lock()
            .ok()
            .and_then(|mut pending| pending.remove(session_id))
            .ok_or_else(|| OauthError::SessionNotFound(session_id.to_string()))?;

        let (cancel_tx, cancel_rx) = oneshot::channel();
        if let Ok(mut guard) = self.active_cancel.lock() {
            *guard = Some((session_id.to_string(), cancel_tx));
        }

        let launch_result = self.execute_webview_login(&session.spec, cancel_rx).await;

        if let Ok(mut guard) = self.active_cancel.lock()
            && guard
                .as_ref()
                .is_some_and(|(active_id, _)| active_id == session_id)
        {
            guard.take();
        }

        let webview_result = launch_result?;
        let (final_url, raw_captured) = match webview_result {
            WebviewLoginResult::Cancelled => return Ok(None),
            WebviewLoginResult::Failed { message } => {
                return Err(OauthError::WebviewFailed(message));
            }
            WebviewLoginResult::Completed {
                final_url,
                captured_keys,
            } => (final_url, captured_keys),
        };

        let dispatcher = self.require_dispatcher()?;
        let manifest = dispatcher.get_manifest(&session.spec.package_name)?;
        let declared_permissions = manifest
            .permissions
            .as_ref()
            .map(|permissions| permissions.webview_keys.as_slice())
            .unwrap_or(&[]);
        let manifest_rules = validate_manifest_webview_keys(declared_permissions)?;
        let session_filtered = filter_captured_keys(&session.spec.allowed_keys, raw_captured);
        let session_records = session_filtered
            .into_iter()
            .map(|entry| webview::models::CapturedKeyRecord {
                storage: webview::models::WebviewStorageType::from_proto(entry.storage),
                origin: entry.origin,
                key: entry.key,
                database: entry.database,
                store: entry.store,
                value: entry.value,
            })
            .collect();
        let captured_keys = filter_captured_keys(&manifest_rules, session_records);

        let callback_response = dispatcher
            .oauth_callback(
                &session.spec.package_name,
                OauthCallbackRequest {
                    callback_uri: final_url,
                    captured_keys,
                },
            )
            .await?;

        let extra_content = callback_response
            .extra_content
            .filter(|raw| !raw.trim().is_empty());
        let extension_path = dispatcher.get_extension_path(&session.spec.package_name)?;

        Ok(Some(ProcessedOauthResponse {
            extra_content,
            extension_path,
        }))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn cancel_webview_login(&self, session_id: &str) {
        if let Ok(mut pending) = self.pending_webview.lock() {
            pending.remove(session_id);
        }
        if let Ok(mut active) = self.active_cancel.lock()
            && active
                .as_ref()
                .is_some_and(|(active_id, _)| active_id == session_id)
            && let Some((_, tx)) = active.take()
        {
            let _ = tx.send(());
        }
    }

    /// Routes an external OAuth redirect URI or pasted authorization code to
    /// the registered extension.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn handle_oauth_callback(
        &self,
        callback_url: &str,
    ) -> Result<ProcessedOauthResponse, OauthError> {
        let parsed_url = Url::parse(callback_url).map_err(|err| {
            OauthError::InvalidCallbackUrl(callback_url.to_string(), err.to_string())
        })?;
        let host = parsed_url
            .host_str()
            .ok_or_else(|| OauthError::MissingCallbackHost(callback_url.to_string()))?;
        let package_name = self
            .find_package_for_host(host)
            .ok_or_else(|| OauthError::UnregisteredHost(host.to_string()))?;

        let dispatcher = self.require_dispatcher()?;
        let response = dispatcher
            .oauth_callback(
                &package_name,
                OauthCallbackRequest {
                    callback_uri: callback_url.to_string(),
                    captured_keys: Vec::new(),
                },
            )
            .await?;

        let extra_content = response.extra_content.filter(|raw| !raw.trim().is_empty());
        let extension_path = dispatcher.get_extension_path(&package_name)?;

        Ok(ProcessedOauthResponse {
            extra_content,
            extension_path,
        })
    }

    #[cfg(target_os = "ios")]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn execute_webview_login(
        &self,
        spec: &WebviewLoginSpec,
        cancel_rx: oneshot::Receiver<()>,
    ) -> Result<WebviewLoginResult, OauthError> {
        webview::context::ios::run_webview_login(spec, cancel_rx).await
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn execute_webview_login(
        &self,
        spec: &WebviewLoginSpec,
        cancel_rx: oneshot::Receiver<()>,
    ) -> Result<WebviewLoginResult, OauthError> {
        webview::context::desktop::run_webview_login(spec, cancel_rx).await
    }

    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "debug", skip_all)]
    async fn execute_webview_login(
        &self,
        spec: &WebviewLoginSpec,
        cancel_rx: oneshot::Receiver<()>,
    ) -> Result<WebviewLoginResult, OauthError> {
        let context = self
            .android_context
            .read()
            .ok()
            .and_then(|guard| guard.clone())
            .ok_or_else(|| {
                OauthError::WebviewFailed("Android JNI context not initialized".to_string())
            })?;
        webview::context::android::run_webview_login(&context, spec, cancel_rx).await
    }
}

impl Plugin for OauthManager {
    #[tracing::instrument(level = "debug", skip_all)]
    fn init(context: &PluginContext) -> Arc<Self> {
        let manager = OauthManager::new();
        #[cfg(target_os = "android")]
        if let Ok(mut guard) = manager.android_context.write() {
            *guard = Some(context.android_context.clone());
        }
        let _ = context;
        Arc::new(manager)
    }
}
