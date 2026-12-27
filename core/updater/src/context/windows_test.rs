use std::{fs, path::Path};

use rstest::rstest;
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::{
    context::windows::{classify_windows_install, cleanup_windows_backup, stage_portable_swap},
    models::InstallKind,
};

#[rstest]
#[case(
    r"C:\Program Files\Moosync\Moosync.exe",
    true,
    InstallKind::WindowsInstaller { install_dir: Path::new(r"C:\Program Files\Moosync").to_path_buf() }
)]
#[case(
    r"C:\Downloads\Moosync.exe",
    false,
    InstallKind::WindowsPortable { exe_path: Path::new(r"C:\Downloads\Moosync.exe").to_path_buf() }
)]
#[case(
    r"C:\Program Files\WindowsApps\Moosync_12.0\Moosync.exe",
    false,
    InstallKind::ManagedByPackageManager { manager: "Microsoft Store".to_string() }
)]
#[case(
    r"C:\Users\alice\scoop\apps\moosync\current\Moosync.exe",
    false,
    InstallKind::ManagedByPackageManager { manager: "Scoop".to_string() }
)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_classify_windows_install(
    #[case] exe_path: &str,
    #[case] has_uninstaller: bool,
    #[case] expected: InstallKind,
) {
    let path = Path::new(exe_path);

    let result = classify_windows_install(path, has_uninstaller);

    assert_eq!(result, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_stage_portable_swap_and_cleanup() {
    let temp = TempDir::new("win_swap_test").unwrap();
    let exe_path = temp.path().join("Moosync.exe");
    let artifact_path = temp.path().join("Moosync-new.exe");
    fs::write(&exe_path, b"old-binary").unwrap();
    fs::write(&artifact_path, b"new-binary").unwrap();

    let backup = stage_portable_swap(&exe_path, &artifact_path).unwrap();
    let cleanup = cleanup_windows_backup(&exe_path);

    assert!(cleanup.is_ok());
    assert_eq!(fs::read(&exe_path).unwrap(), b"new-binary");
    assert!(!backup.exists());
}
