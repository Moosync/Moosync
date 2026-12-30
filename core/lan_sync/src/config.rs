use std::{
    env::consts::OS,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::LanSyncError;

pub const DEFAULT_CONFLICT_WINDOW_SECS: u64 = 120;

/// Device-local settings for LAN sync. Stored in its own file (not in
/// preferences) because none of it may ever be synced to other devices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanSyncConfig {
    pub device_id: String,
    pub device_name: String,
    pub enabled: bool,
    pub auto_sync: bool,
    /// If both devices changed the same item within this many seconds of each
    /// other, the user is asked which version to keep. Otherwise the newer
    /// change wins automatically.
    pub conflict_window_secs: u64,
}

#[tracing::instrument(level = "trace", skip_all)]
fn default_device_name(device_id: &str) -> String {
    let platform = match OS {
        "android" => "Android",
        "ios" => "iPhone",
        "macos" => "Mac",
        "windows" => "Windows PC",
        "linux" => "Linux PC",
        other => other,
    };
    let suffix: String = device_id.chars().take(4).collect();
    format!("Moosync {platform} ({suffix})")
}

impl LanSyncConfig {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_random() -> Self {
        let device_id = Uuid::new_v4().to_string();
        Self {
            device_name: default_device_name(&device_id),
            device_id,
            enabled: false,
            auto_sync: true,
            conflict_window_secs: DEFAULT_CONFLICT_WINDOW_SECS,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn path(data_dir: &Path) -> PathBuf { data_dir.join("lan_sync").join("config.json") }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn load_or_create(path: &Path) -> Result<Self, LanSyncError> {
        if path.exists() {
            let bytes = fs::read(path)?;
            return Ok(serde_json::from_slice(&bytes)?);
        }
        let config = Self::new_random();
        config.save(path)?;
        Ok(config)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn save(&self, path: &Path) -> Result<(), LanSyncError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(&tmp, path)?;
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn conflict_window_ms(&self) -> i64 {
        (self.conflict_window_secs as i64).saturating_mul(1000)
    }
}
