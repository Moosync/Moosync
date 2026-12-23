use std::{error::Error, path::PathBuf, sync::Arc};

use async_trait::async_trait;
use extensions::ExtensionHandler;
use extensions_proto::moosync::types::{
    ExtensionManifest, OauthCallbackRequest, OauthCallbackResponse, PerformAccountLoginRequest,
    PerformAccountLoginResponse,
};
use oauth::{OauthError, OauthExtensionDispatcher};

use super::Hook;
use crate::StateManager;

pub(crate) struct StateOauthDispatcher {
    extension_handler: Arc<ExtensionHandler>,
}

impl StateOauthDispatcher {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(extension_handler: Arc<ExtensionHandler>) -> Self {
        Self { extension_handler }
    }
}

#[async_trait]
impl OauthExtensionDispatcher for StateOauthDispatcher {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_manifest(&self, package_name: &str) -> Result<ExtensionManifest, OauthError> {
        self.extension_handler
            .get_extension(package_name)
            .map(|extension| extension.manifest.clone())
            .map_err(|err| OauthError::Extension(err.to_string()))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_extension_path(&self, package_name: &str) -> Result<PathBuf, OauthError> {
        self.extension_handler
            .get_extension(package_name)
            .map(|extension| extension.extension_path().to_path_buf())
            .map_err(|err| OauthError::Extension(err.to_string()))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn perform_account_login(
        &self,
        package_name: &str,
        request: PerformAccountLoginRequest,
    ) -> Result<PerformAccountLoginResponse, OauthError> {
        let extension = self
            .extension_handler
            .get_extension(package_name)
            .map_err(|err| OauthError::Extension(err.to_string()))?;
        extension
            .perform_account_login(request)
            .await
            .map_err(|err| OauthError::Extension(err.to_string()))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn oauth_callback(
        &self,
        package_name: &str,
        request: OauthCallbackRequest,
    ) -> Result<OauthCallbackResponse, OauthError> {
        let extension = self
            .extension_handler
            .get_extension(package_name)
            .map_err(|err| OauthError::Extension(err.to_string()))?;
        extension
            .oauth_callback(request)
            .await
            .map_err(|err| OauthError::Extension(err.to_string()))
    }
}

/// Wires `OauthManager` to `ExtensionHandler` during application startup.
pub struct OauthHook;

impl Default for OauthHook {
    fn default() -> Self { Self::new() }
}

impl OauthHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self }
}

#[async_trait]
impl Hook for OauthHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let dispatcher = Arc::new(StateOauthDispatcher::new(
            state_manager.plugins.get::<ExtensionHandler>(),
        ));
        state_manager.get_oauth_manager().set_dispatcher(dispatcher);
        Ok(())
    }
}
