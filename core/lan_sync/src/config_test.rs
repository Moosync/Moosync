use tempdir::TempDir;

use crate::config::{DEFAULT_CONFLICT_WINDOW_SECS, LanSyncConfig};

#[test]
fn creates_then_reloads_same_identity() {
    let dir = TempDir::new("lan_sync_config").unwrap();
    let path = LanSyncConfig::path(dir.path());

    let created = LanSyncConfig::load_or_create(&path).unwrap();
    let reloaded = LanSyncConfig::load_or_create(&path).unwrap();

    assert_eq!(created, reloaded);
    assert!(!created.enabled);
    assert!(created.auto_sync);
    assert_eq!(created.conflict_window_secs, DEFAULT_CONFLICT_WINDOW_SECS);
    assert!(created.device_name.starts_with("Moosync"));
}

#[test]
fn save_persists_changes() {
    let dir = TempDir::new("lan_sync_config").unwrap();
    let path = LanSyncConfig::path(dir.path());
    let mut config = LanSyncConfig::load_or_create(&path).unwrap();
    config.enabled = true;
    config.device_name = "Desk".to_string();
    config.save(&path).unwrap();

    let reloaded = LanSyncConfig::load_or_create(&path).unwrap();
    assert!(reloaded.enabled);
    assert_eq!(reloaded.device_name, "Desk");
    assert_eq!(
        reloaded.conflict_window_ms(),
        DEFAULT_CONFLICT_WINDOW_SECS as i64 * 1000
    );
}

#[test]
fn random_configs_have_distinct_ids() {
    assert_ne!(
        LanSyncConfig::new_random().device_id,
        LanSyncConfig::new_random().device_id
    );
}
