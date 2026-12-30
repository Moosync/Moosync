use async_trait::async_trait;
use extensions::{ExtensionError, ExtensionHandler};
use extensions_proto::moosync::types::{CustomRequest, CustomRequestResponse};
use tracing::Instrument;

/// Package name of the extension that generates all recommendations.
pub const TASTE_EXPLORER_PACKAGE: &str = "app.moosync.taste_explorer";

#[derive(Debug, thiserror::Error)]
pub enum RecommendationError {
    #[error(
        "The Taste Explorer extension is not installed. You can install it in Settings → Extensions"
    )]
    NotInstalled,

    #[error("Taste Explorer failed: {0}")]
    Extension(#[from] ExtensionError),

    #[error("Taste Explorer sent an unexpected response: {0}")]
    InvalidResponse(String),

    #[error("Taste Explorer restarted too often while working on the request")]
    Interrupted,
}

/// Delivers a single request to the Taste Explorer extension.
#[async_trait]
pub trait RecommendationBackend: Send + Sync {
    async fn request(
        &self,
        request: CustomRequest,
    ) -> Result<CustomRequestResponse, RecommendationError>;
}

#[async_trait]
impl RecommendationBackend for ExtensionHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn request(
        &self,
        request: CustomRequest,
    ) -> Result<CustomRequestResponse, RecommendationError> {
        self.wait_for_discovery().await;
        let extension = self
            .get_extension(TASTE_EXPLORER_PACKAGE)
            .map_err(|_| RecommendationError::NotInstalled)?;
        // Dropping a running call restarts the extension, which would also
        // abort everyone else's requests. Its own task lets the call
        // finish if the caller is cancelled.
        let call =
            tokio::spawn(async move { extension.custom_request(request).await }.in_current_span());
        match call.await {
            Ok(response) => Ok(response?),
            Err(error) => Err(RecommendationError::InvalidResponse(error.to_string())),
        }
    }
}
