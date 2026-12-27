use std::{fs, path::Path};

use rstest::rstest;
use tempdir::TempDir;
use tracing_test::traced_test;
use zip_extensions::zip_writer::zip_create_from_directory;

use crate::{
    context::macos::{classify_macos_install, cleanup_macos_staging, stage_and_swap_app_bundle},
    models::InstallKind,
};

#[rstest]
#[case(
    "/Applications/Moosync.app/Contents/MacOS/Moosync",
    None,
    InstallKind::MacOsAppBundle { bundle_path: Path::new("/Applications/Moosync.app").to_path_buf() }
)]
#[case(
    "/Applications/Moosync.app/Contents/MacOS/Moosync",
    Some("/opt/homebrew/Caskroom/moosync/12.0.0/Moosync.app"),
    InstallKind::ManagedByPackageManager { manager: "Homebrew".to_string() }
)]
#[case(
    "/tmp/dev/moosync",
    None,
    InstallKind::Unsupported { reason: "Not running from a macOS application bundle".to_string() }
)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_classify_macos_install(
    #[case] exe_path: &str,
    #[case] canonical: Option<&str>,
    #[case] expected: InstallKind,
) {
    let result = classify_macos_install(Path::new(exe_path), canonical.map(Path::new));

    assert_eq!(result, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_stage_and_swap_app_bundle_and_cleanup() {
    let temp = TempDir::new("mac_swap_test").unwrap();
    let bundle_path = temp.path().join("Moosync.app");
    fs::create_dir_all(bundle_path.join("Contents/MacOS")).unwrap();
    fs::write(bundle_path.join("Contents/MacOS/Moosync"), b"old-app").unwrap();

    let src_dir = temp.path().join("zip_src");
    fs::create_dir_all(src_dir.join("Moosync.app/Contents/MacOS")).unwrap();
    fs::write(
        src_dir.join("Moosync.app/Contents/MacOS/Moosync"),
        b"new-app",
    )
    .unwrap();
    fs::write(src_dir.join("Moosync.app/Contents/Info.plist"), b"<plist/>").unwrap();
    let zip_path = temp.path().join("update.zip");
    zip_create_from_directory(&zip_path, &src_dir).unwrap();

    let swap = stage_and_swap_app_bundle(&bundle_path, &zip_path);
    let cleanup = cleanup_macos_staging(&bundle_path);

    assert!(swap.is_ok());
    assert!(cleanup.is_ok());
    assert_eq!(
        fs::read(bundle_path.join("Contents/MacOS/Moosync")).unwrap(),
        b"new-app"
    );
    assert!(!bundle_path.with_extension("app.old").exists());
}
