use extensions::ExtensionHandler;
use extensions_proto::moosync::types::CustomRequest;
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::{RecommendationBackend, RecommendationError};

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_request_without_extension_reports_not_installed() {
    let tmp = TempDir::new("recs_backend_test").unwrap();
    let path = tmp.path().to_path_buf();
    let handler = ExtensionHandler::new(path.join("extensions"), path.join("tmp"), path);

    let result = handler.request(CustomRequest::default()).await;

    assert!(matches!(result, Err(RecommendationError::NotInstalled)));
}
