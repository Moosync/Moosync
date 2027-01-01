use std::env::consts::OS;

use preferences::PreferenceConfig;
use preferences_proto::moosync::types::{
    PreferenceItem, PreferenceValue, preference_value::Value as RawPreferenceValue,
};
use uuid::Uuid;

use crate::error::LanSyncError;

pub const DEFAULT_CONFLICT_WINDOW_SECS: u64 = 120;

const KEY_DEVICE_ID: &str = "lan_sync.device_id";
const KEY_DEVICE_NAME: &str = "lan_sync.device_name";
const KEY_ENABLED: &str = "lan_sync.enabled";
const KEY_AUTO_SYNC: &str = "lan_sync.auto_sync";
const KEY_CONFLICT_WINDOW_SECS: &str = "lan_sync.conflict_window_secs";

/// Device-local settings for LAN sync stored in `PreferenceConfig` under
/// `lan_sync.*` keys (which are excluded from peer synchronization).
#[derive(Debug, Clone, PartialEq, Eq)]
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

#[tracing::instrument(level = "trace", skip_all)]
fn read_string_pref(prefs: &PreferenceConfig, key: &str) -> Option<String> {
    match prefs.get(key)?.value?.value? {
        RawPreferenceValue::StringValue(value) if !value.is_empty() => Some(value),
        _ => None,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn read_bool_pref(prefs: &PreferenceConfig, key: &str) -> Option<bool> {
    match prefs.get(key)?.value?.value? {
        RawPreferenceValue::BoolValue(value) => Some(value),
        _ => None,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn read_u64_pref(prefs: &PreferenceConfig, key: &str) -> Option<u64> {
    match prefs.get(key)?.value?.value? {
        RawPreferenceValue::NumberValue(value) if value.is_finite() && value >= 0.0 => {
            Some(value as u64)
        }
        _ => None,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn save_pref(
    prefs: &PreferenceConfig,
    key: &str,
    value: RawPreferenceValue,
) -> Result<(), LanSyncError> {
    prefs.save(PreferenceItem {
        id: key.to_string(),
        value: Some(PreferenceValue { value: Some(value) }),
        ..Default::default()
    })?;
    Ok(())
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
    pub fn load_or_create(prefs: &PreferenceConfig) -> Result<Self, LanSyncError> {
        let Some(device_id) = read_string_pref(prefs, KEY_DEVICE_ID) else {
            let config = Self::new_random();
            config.save(prefs)?;
            return Ok(config);
        };
        let device_name =
            read_string_pref(prefs, KEY_DEVICE_NAME).unwrap_or_else(|| default_device_name(&device_id));
        let enabled = read_bool_pref(prefs, KEY_ENABLED).unwrap_or(false);
        let auto_sync = read_bool_pref(prefs, KEY_AUTO_SYNC).unwrap_or(true);
        let conflict_window_secs =
            read_u64_pref(prefs, KEY_CONFLICT_WINDOW_SECS).unwrap_or(DEFAULT_CONFLICT_WINDOW_SECS);
        Ok(Self {
            device_id,
            device_name,
            enabled,
            auto_sync,
            conflict_window_secs,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn save(&self, prefs: &PreferenceConfig) -> Result<(), LanSyncError> {
        save_pref(
            prefs,
            KEY_DEVICE_ID,
            RawPreferenceValue::StringValue(self.device_id.clone()),
        )?;
        save_pref(
            prefs,
            KEY_DEVICE_NAME,
            RawPreferenceValue::StringValue(self.device_name.clone()),
        )?;
        save_pref(prefs, KEY_ENABLED, RawPreferenceValue::BoolValue(self.enabled))?;
        save_pref(
            prefs,
            KEY_AUTO_SYNC,
            RawPreferenceValue::BoolValue(self.auto_sync),
        )?;
        save_pref(
            prefs,
            KEY_CONFLICT_WINDOW_SECS,
            RawPreferenceValue::NumberValue(self.conflict_window_secs as f32),
        )?;
        Ok(())
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn conflict_window_ms(&self) -> i64 {
        (self.conflict_window_secs as i64).saturating_mul(1000)
    }
}
