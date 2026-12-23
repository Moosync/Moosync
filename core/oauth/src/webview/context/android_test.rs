use tokio::sync::oneshot;
use tracing_test::traced_test;

use crate::webview::context::android::{dispatch_webview_result, set_active_waiter};

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_dispatch_webview_result_delivers_to_waiter() {
    let (tx, rx) = oneshot::channel();
    set_active_waiter(tx);

    dispatch_webview_result("{\"status\":\"cancelled\"}".to_string());

    assert_eq!(rx.await.unwrap(), "{\"status\":\"cancelled\"}");
}
