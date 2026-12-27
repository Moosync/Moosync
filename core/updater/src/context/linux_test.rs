use std::{
    fs,
    path::{Path, PathBuf},
};

use rstest::rstest;
use tempdir::TempDir;
use tracing_test::traced_test;
use zip_extensions::zip_writer::zip_create_from_directory;

use crate::{
    context::linux::{
        LinuxEnvProbe, PORTABLE_MARKER_FILE, classify_linux_install, cleanup_linux_artifacts,
        replace_appimage, replace_linux_portable,
    },
    models::InstallKind,
};

#[rstest]
#[case(
    "/app/bin/moosync",
    LinuxEnvProbe { flatpak_id: Some("app.moosync.moosync".to_string()), ..Default::default() },
    InstallKind::ManagedByPackageManager { manager: "Flatpak".to_string() }
)]
#[case(
    "/usr/bin/moosync",
    LinuxEnvProbe { has_flatpak_info: true, ..Default::default() },
    InstallKind::ManagedByPackageManager { manager: "Flatpak".to_string() }
)]
#[case(
    "/snap/moosync/current/moosync",
    LinuxEnvProbe { snap: Some("moosync".to_string()), ..Default::default() },
    InstallKind::ManagedByPackageManager { manager: "Snap".to_string() }
)]
#[case(
    "/tmp/.mount_abc/moosync",
    LinuxEnvProbe { appimage: Some(PathBuf::from("/home/u/Moosync.AppImage")), ..Default::default() },
    InstallKind::LinuxAppImage { appimage_path: PathBuf::from("/home/u/Moosync.AppImage") }
)]
#[case(
    "/nix/store/abc-moosync/bin/moosync",
    LinuxEnvProbe::default(),
    InstallKind::ManagedByPackageManager { manager: "Nix".to_string() }
)]
#[case(
    "/home/u/apps/moosync/moosync",
    LinuxEnvProbe { has_portable_marker: true, ..Default::default() },
    InstallKind::LinuxPortable { install_dir: PathBuf::from("/home/u/apps/moosync") }
)]
#[case(
    "/usr/bin/moosync",
    LinuxEnvProbe::default(),
    InstallKind::ManagedByPackageManager { manager: "System Package Manager".to_string() }
)]
#[case(
    "/home/u/projects/Moosync/bazel-bin/ui/slint/slint_app",
    LinuxEnvProbe::default(),
    InstallKind::Unsupported { reason: "Development build".to_string() }
)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_classify_linux_install(
    #[case] exe_path: &str,
    #[case] probe: LinuxEnvProbe,
    #[case] expected: InstallKind,
) {
    let result = classify_linux_install(Path::new(exe_path), &probe);

    assert_eq!(result, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_replace_appimage_and_cleanup() {
    let temp = TempDir::new("linux_appimage_test").unwrap();
    let appimage_path = temp.path().join("Moosync.AppImage");
    let new_path = temp.path().join("Moosync-new.AppImage");
    fs::write(&appimage_path, b"old-image").unwrap();
    fs::write(&new_path, b"new-image").unwrap();

    let replace = replace_appimage(&appimage_path, &new_path);
    let cleanup = cleanup_linux_artifacts(&InstallKind::LinuxAppImage {
        appimage_path: appimage_path.clone(),
    });

    assert!(replace.is_ok());
    assert!(cleanup.is_ok());
    assert_eq!(fs::read(&appimage_path).unwrap(), b"new-image");
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_replace_linux_portable_and_cleanup() {
    let temp = TempDir::new("linux_portable_test").unwrap();
    let install_dir = temp.path().join("portable");
    fs::create_dir_all(&install_dir).unwrap();
    fs::write(install_dir.join("moosync"), b"old-bin").unwrap();
    fs::write(install_dir.join("libmoosync_webview.so"), b"old-so").unwrap();
    fs::write(install_dir.join(PORTABLE_MARKER_FILE), b"portable=1\n").unwrap();

    let src_dir = temp.path().join("zip_src");
    fs::create_dir_all(&src_dir).unwrap();
    fs::write(src_dir.join("moosync"), b"new-bin").unwrap();
    fs::write(src_dir.join("libmoosync_webview.so"), b"new-so").unwrap();
    fs::write(src_dir.join(PORTABLE_MARKER_FILE), b"portable=1\n").unwrap();
    let zip_path = temp.path().join("portable.zip");
    zip_create_from_directory(&zip_path, &src_dir).unwrap();

    let replace = replace_linux_portable(&install_dir, &zip_path);
    let cleanup = cleanup_linux_artifacts(&InstallKind::LinuxPortable {
        install_dir: install_dir.clone(),
    });

    assert!(replace.is_ok());
    assert!(cleanup.is_ok());
    assert_eq!(fs::read(install_dir.join("moosync")).unwrap(), b"new-bin");
    assert_eq!(
        fs::read(install_dir.join("libmoosync_webview.so")).unwrap(),
        b"new-so"
    );
    assert!(!install_dir.join("moosync.old").exists());
}
