use lan_sync::{ConflictChoice, ConflictInfo};
use rstest::rstest;

use super::lan_sync::{
    choices_from_items, conflict_to_item, describe_change, describe_last_sync, format_relative,
    is_lan_sync_link, parse_conflict_window,
};

#[rstest]
#[case(0, "just now")]
#[case(59_000, "just now")]
#[case(60_000, "1 min ago")]
#[case(3_599_000, "59 min ago")]
#[case(3_600_000, "1 h ago")]
#[case(86_400_000, "1 day ago")]
#[case(3 * 86_400_000, "3 days ago")]
#[case(-5_000, "just now")]
#[tracing::instrument(level = "debug", skip_all)]
fn test_format_relative(#[case] elapsed_ms: i64, #[case] expected: &str) {
    assert_eq!(format_relative(elapsed_ms), expected);
}

#[rstest]
#[tracing::instrument(level = "debug", skip_all)]
fn test_describe_last_sync() {
    assert_eq!(describe_last_sync(None, 1_000_000), "Never synced");
    assert_eq!(
        describe_last_sync(Some(1_000_000 - 120_000), 1_000_000),
        "Synced 2 min ago"
    );
}

#[rstest]
#[tracing::instrument(level = "debug", skip_all)]
fn test_describe_change() {
    assert_eq!(describe_change(1_000, false, 1_000), "changed just now");
    assert_eq!(describe_change(1_000, true, 61_000), "deleted 1 min ago");
}

#[rstest]
#[tracing::instrument(level = "debug", skip_all)]
fn test_conflict_preselects_newer_version() {
    let newer_remote = ConflictInfo {
        label: "Playlist: Road trip".to_string(),
        local_updated_at: 1_000,
        remote_updated_at: 2_000,
        local_deleted: false,
        remote_deleted: false,
    };
    let newer_local = ConflictInfo {
        local_updated_at: 3_000,
        ..newer_remote.clone()
    };

    let items = vec![
        conflict_to_item(&newer_remote, 10_000),
        conflict_to_item(&newer_local, 10_000),
    ];
    assert!(items[0].keep_remote);
    assert!(!items[1].keep_remote);
    assert_eq!(items[0].label.as_str(), "Playlist: Road trip");
    assert_eq!(
        choices_from_items(&items),
        vec![ConflictChoice::KeepRemote, ConflictChoice::KeepLocal]
    );
}

#[rstest]
#[case("120", Some(120))]
#[case(" 30 ", Some(30))]
#[case("", None)]
#[case("abc", None)]
#[case("-5", None)]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_conflict_window(#[case] text: &str, #[case] expected: Option<u64>) {
    assert_eq!(parse_conflict_window(text), expected);
}

#[rstest]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_lan_sync_link() {
    assert!(is_lan_sync_link("moosync://lan-sync/pair?h=192.168.1.2"));
    assert!(!is_lan_sync_link("moosync://oauth/callback?code=1"));
}
