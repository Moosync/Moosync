use preferences::{PreferenceConfig, context::Keyring};
use tempdir::TempDir;

use crate::config::{DEFAULT_CONFLICT_WINDOW_SECS, LanSyncConfig};

struct FixedKeyring;

impl Keyring for FixedKeyring {
    #[tracing::instrument(level = "trace", skip_all)]
    fn set_secret(&self, _secret: &[u8]) -> Result<(), keyring::Error> { Ok(()) }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_secret(&self) -> Result<Vec<u8>, keyring::Error> { Ok(vec![0x42; 32]) }
}

#[tracing::instrument(level = "debug", skip_all)]
fn test_prefs(dir: &TempDir) -> PreferenceConfig {
    PreferenceConfig::new_with_context(dir.path().to_path_buf(), Box::new(FixedKeyring)).unwrap()
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn creates_then_reloads_same_identity() {
    let dir = TempDir::new("lan_sync_config").unwrap();
    let prefs = test_prefs(&dir);

    let created = LanSyncConfig::load_or_create(&prefs).unwrap();
    let reloaded = LanSyncConfig::load_or_create(&prefs).unwrap();

    assert_eq!(created, reloaded);
    assert!(!created.enabled);
    assert!(created.auto_sync);
    assert_eq!(created.conflict_window_secs, DEFAULT_CONFLICT_WINDOW_SECS);
    assert!(created.device_name.starts_with("Moosync"));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn save_persists_changes() {
    let dir = TempDir::new("lan_sync_config").unwrap();
    let prefs = test_prefs(&dir);
    let mut config = LanSyncConfig::load_or_create(&prefs).unwrap();
    config.enabled = true;
    config.device_name = "Desk".to_string();
    config.save(&prefs).unwrap();

    let reopened = test_prefs(&dir);
    let reloaded = LanSyncConfig::load_or_create(&reopened).unwrap();
    assert!(reloaded.enabled);
    assert_eq!(reloaded.device_name, "Desk");
    assert_eq!(
        reloaded.conflict_window_ms(),
        DEFAULT_CONFLICT_WINDOW_SECS as i64 * 1000
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn random_configs_have_distinct_ids() {
    assert_ne!(
        LanSyncConfig::new_random().device_id,
        LanSyncConfig::new_random().device_id
    );
}
