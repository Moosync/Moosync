use lan_sync::LanSyncEvent;
use rstest::rstest;
use tracing_test::traced_test;

use crate::hooks::lan_sync::should_invalidate_recommendations;

#[rstest]
#[case(LanSyncEvent::SyncFinished { peer_name: "Phone".to_string(), received: 1, sent: 0 }, true)]
#[case(LanSyncEvent::SyncFinished { peer_name: "Phone".to_string(), received: 0, sent: 3 }, false)]
#[case(LanSyncEvent::PeersChanged, false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_should_invalidate_recommendations(#[case] event: LanSyncEvent, #[case] expected: bool) {
    let actual = should_invalidate_recommendations(&event);

    assert_eq!(actual, expected);
}
