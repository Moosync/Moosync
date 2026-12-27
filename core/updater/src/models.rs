use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::verify::parse_armored_public_key_blocks;

pub const DEFAULT_STABLE_MANIFEST_URL: &str =
    "https://github.com/Moosync/Moosync/releases/latest/download/latest.json";
pub const DEFAULT_STABLE_SIGNATURE_URL: &str =
    "https://github.com/Moosync/Moosync/releases/latest/download/latest.json.asc";
pub const DEFAULT_RELEASES_API_URL: &str =
    "https://api.github.com/repos/Moosync/Moosync/releases?per_page=10";
pub const DEFAULT_ALLOWED_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

const EMBEDDED_RELEASE_PUBLIC_KEYS: &str = include_str!("release_public_key.asc");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallKind {
    WindowsInstaller { install_dir: PathBuf },
    WindowsPortable { exe_path: PathBuf },
    MacOsAppBundle { bundle_path: PathBuf },
    LinuxAppImage { appimage_path: PathBuf },
    LinuxPortable { install_dir: PathBuf },
    AndroidManual,
    ManagedByPackageManager { manager: String },
    Unsupported { reason: String },
}

impl InstallKind {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_supported(&self) -> bool {
        matches!(
            self,
            Self::WindowsInstaller { .. }
                | Self::WindowsPortable { .. }
                | Self::MacOsAppBundle { .. }
                | Self::LinuxAppImage { .. }
                | Self::LinuxPortable { .. }
                | Self::AndroidManual
        )
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn platform_key(&self, arch: &str) -> Option<&'static str> {
        match (self, arch) {
            (Self::WindowsInstaller { .. }, "x86_64") => Some("windows-x86_64"),
            (Self::WindowsPortable { .. }, "x86_64") => Some("windows-x86_64-portable"),
            (Self::MacOsAppBundle { .. }, "x86_64") => Some("darwin-x86_64"),
            (Self::MacOsAppBundle { .. }, "aarch64") => Some("darwin-aarch64"),
            (Self::LinuxAppImage { .. }, "x86_64") => Some("linux-x86_64-appimage"),
            (Self::LinuxAppImage { .. }, "aarch64") => Some("linux-aarch64-appimage"),
            (Self::LinuxPortable { .. }, "x86_64") => Some("linux-x86_64-portable"),
            (Self::LinuxPortable { .. }, "aarch64") => Some("linux-aarch64-portable"),
            (Self::AndroidManual, "aarch64") => Some("android-aarch64"),
            (Self::AndroidManual, "x86_64") => Some("android-x86_64"),
            _ => None,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn source_label(&self) -> String {
        match self {
            Self::WindowsInstaller { .. } => "Windows Installer".to_string(),
            Self::WindowsPortable { .. } => "Portable".to_string(),
            Self::MacOsAppBundle { .. } => "macOS App".to_string(),
            Self::LinuxAppImage { .. } => "AppImage".to_string(),
            Self::LinuxPortable { .. } => "Portable".to_string(),
            Self::AndroidManual => "Manual APK".to_string(),
            Self::ManagedByPackageManager { manager } => manager.clone(),
            Self::Unsupported { reason } => reason.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: String,
    pub pub_date: String,
    pub release_url: String,
    pub is_prerelease: bool,
    pub download_url: String,
    pub sha256: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdaterStatus {
    Idle,
    Checking,
    UpToDate,
    Available(UpdateInfo),
    Downloading {
        info: UpdateInfo,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    Verifying {
        info: UpdateInfo,
    },
    Installing {
        info: UpdateInfo,
    },
    NeedsPermission {
        info: UpdateInfo,
        downloaded_path: PathBuf,
    },
    ReadyToQuit {
        info: UpdateInfo,
    },
    Error {
        message: String,
        available_update: Option<UpdateInfo>,
    },
    Unsupported {
        label: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdaterSnapshot {
    pub current_version: String,
    pub install_kind: InstallKind,
    pub status: UpdaterStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateApplyResult {
    ReadyToQuit,
    HandedOffToSystem,
    NeedsPermission,
}

#[derive(Debug, Clone)]
pub struct UpdaterConfig {
    pub stable_manifest_url: String,
    pub stable_signature_url: String,
    pub releases_api_url: String,
    pub allowed_hosts: Vec<String>,
    pub require_https: bool,
    pub trusted_public_keys: Vec<Vec<u8>>,
}

impl UpdaterConfig {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn production() -> Self {
        Self {
            stable_manifest_url: DEFAULT_STABLE_MANIFEST_URL.to_string(),
            stable_signature_url: DEFAULT_STABLE_SIGNATURE_URL.to_string(),
            releases_api_url: DEFAULT_RELEASES_API_URL.to_string(),
            allowed_hosts: DEFAULT_ALLOWED_HOSTS
                .iter()
                .map(|host| (*host).to_string())
                .collect(),
            require_https: true,
            trusted_public_keys: parse_armored_public_key_blocks(
                EMBEDDED_RELEASE_PUBLIC_KEYS.as_bytes(),
            ),
        }
    }
}

impl Default for UpdaterConfig {
    fn default() -> Self { Self::production() }
}
