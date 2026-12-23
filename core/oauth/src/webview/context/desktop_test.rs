use std::{
    fs,
    path::{Path, PathBuf},
};

use tempdir::TempDir;
use tracing_test::traced_test;

use crate::webview::context::desktop::{load_webview_library, resolve_webview_library_candidates};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_resolve_webview_library_candidates_includes_exe_and_platform_paths() {
    let exe_path = Path::new("/usr/bin/moosync");

    let candidates = resolve_webview_library_candidates(exe_path);

    assert!(candidates.len() >= 3);
    #[cfg(target_os = "linux")]
    assert!(
        candidates
            .iter()
            .any(|path| path == Path::new("/usr/bin/../lib/moosync/libmoosync_webview.so"))
    );
    #[cfg(target_os = "macos")]
    assert!(
        candidates
            .iter()
            .any(|path| path == Path::new("/usr/bin/../Frameworks/libmoosync_webview.dylib"))
    );
    #[cfg(target_os = "windows")]
    assert!(
        candidates
            .iter()
            .any(|path| path == Path::new("/usr/bin/moosync_webview.dll"))
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_load_webview_library_preserves_error_from_existing_candidate() {
    let temp_dir = TempDir::new("webview_existing_candidate").unwrap();
    let existing_path = temp_dir.path().join("libmoosync_webview.so");
    fs::write(&existing_path, b"not a shared library").unwrap();
    let candidates = vec![
        existing_path.clone(),
        PathBuf::from("nonexistent_moosync_webview_fallback.so"),
    ];

    let result = load_webview_library(&candidates);

    assert!(result.is_err());
    let error = result.unwrap_err();
    assert!(error.contains(&existing_path.display().to_string()));
    assert!(!error.contains("nonexistent_moosync_webview_fallback.so"));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_load_webview_library_reports_all_missing_candidates_when_none_exist() {
    let temp_dir = TempDir::new("webview_missing_candidates").unwrap();
    let candidates = vec![
        temp_dir.path().join("first_missing.so"),
        PathBuf::from("second_missing.so"),
    ];

    let result = load_webview_library(&candidates);

    assert!(result.is_err());
    let error = result.unwrap_err();
    assert!(error.contains("first_missing.so"));
    assert!(error.contains("second_missing.so"));
}
