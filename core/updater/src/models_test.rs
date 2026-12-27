use std::path::PathBuf;

use rstest::rstest;
use tracing_test::traced_test;

use crate::models::{InstallKind, UpdaterConfig};

#[rstest]
#[case(InstallKind::WindowsInstaller { install_dir: PathBuf::from("C:/Moosync") }, "x86_64", Some("windows-x86_64"))]
#[case(InstallKind::WindowsPortable { exe_path: PathBuf::from("C:/Moosync.exe") }, "x86_64", Some("windows-x86_64-portable"))]
#[case(InstallKind::MacOsAppBundle { bundle_path: PathBuf::from("/Applications/Moosync.app") }, "x86_64", Some("darwin-x86_64"))]
#[case(InstallKind::MacOsAppBundle { bundle_path: PathBuf::from("/Applications/Moosync.app") }, "aarch64", Some("darwin-aarch64"))]
#[case(InstallKind::LinuxAppImage { appimage_path: PathBuf::from("/home/u/Moosync.AppImage") }, "x86_64", Some("linux-x86_64-appimage"))]
#[case(InstallKind::LinuxAppImage { appimage_path: PathBuf::from("/home/u/Moosync.AppImage") }, "aarch64", Some("linux-aarch64-appimage"))]
#[case(InstallKind::LinuxPortable { install_dir: PathBuf::from("/home/u/moosync") }, "x86_64", Some("linux-x86_64-portable"))]
#[case(InstallKind::LinuxPortable { install_dir: PathBuf::from("/home/u/moosync") }, "aarch64", Some("linux-aarch64-portable"))]
#[case(InstallKind::AndroidManual, "aarch64", Some("android-aarch64"))]
#[case(InstallKind::AndroidManual, "x86_64", Some("android-x86_64"))]
#[case(InstallKind::ManagedByPackageManager { manager: "Flatpak".to_string() }, "x86_64", None)]
#[case(InstallKind::Unsupported { reason: "Dev".to_string() }, "x86_64", None)]
#[case(InstallKind::WindowsInstaller { install_dir: PathBuf::from("C:/Moosync") }, "aarch64", None)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_install_kind_platform_key(
    #[case] kind: InstallKind,
    #[case] arch: &str,
    #[case] expected: Option<&str>,
) {
    let key = kind.platform_key(arch);

    assert_eq!(key, expected);
}

#[rstest]
#[case(InstallKind::WindowsInstaller { install_dir: PathBuf::from("C:/Moosync") }, true, "Windows Installer")]
#[case(InstallKind::WindowsPortable { exe_path: PathBuf::from("C:/Moosync.exe") }, true, "Portable")]
#[case(InstallKind::MacOsAppBundle { bundle_path: PathBuf::from("/Applications/Moosync.app") }, true, "macOS App")]
#[case(InstallKind::LinuxAppImage { appimage_path: PathBuf::from("/tmp/Moosync.AppImage") }, true, "AppImage")]
#[case(InstallKind::LinuxPortable { install_dir: PathBuf::from("/tmp/moosync") }, true, "Portable")]
#[case(InstallKind::AndroidManual, true, "Manual APK")]
#[case(InstallKind::ManagedByPackageManager { manager: "Google Play".to_string() }, false, "Google Play")]
#[case(InstallKind::Unsupported { reason: "Development build".to_string() }, false, "Development build")]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_install_kind_supported_and_label(
    #[case] kind: InstallKind,
    #[case] expected_supported: bool,
    #[case] expected_label: &str,
) {
    let supported = kind.is_supported();
    let label = kind.source_label();

    assert_eq!(supported, expected_supported);
    assert_eq!(label, expected_label);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_updater_config_production_defaults() {
    let config = UpdaterConfig::production();

    assert!(config.require_https);
    assert!(config.stable_manifest_url.ends_with("/latest.json"));
    assert!(config.stable_signature_url.ends_with("/latest.json.asc"));
    assert!(config.allowed_hosts.contains(&"github.com".to_string()));
}
