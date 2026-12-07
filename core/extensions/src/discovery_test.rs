use std::{sync::Arc, time::Duration};

use tracing_test::traced_test;

use crate::discovery::DiscoveryState;

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_discovery_state_returns_immediately_when_idle() {
    let state = Arc::new(DiscoveryState::new());

    let res = tokio::time::timeout(Duration::from_millis(20), state.wait()).await;

    assert!(res.is_ok());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_discovery_state_waits_until_guard_dropped() {
    let state = Arc::new(DiscoveryState::new());
    let guard = state.begin();
    let waiter_state = Arc::clone(&state);
    let handle = tokio::spawn(async move { waiter_state.wait().await });

    let still_waiting = tokio::time::timeout(Duration::from_millis(30), handle).await;
    assert!(still_waiting.is_err());

    let state_after = Arc::clone(&state);
    let handle_after = tokio::spawn(async move { state_after.wait().await });
    {
        let _active = guard;
    }

    let completed = tokio::time::timeout(Duration::from_millis(100), handle_after).await;
    assert!(completed.is_ok());
}
