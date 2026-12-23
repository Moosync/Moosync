use std::path::Path;

use tracing_test::traced_test;

use crate::webview::context::desktop::resolve_webview_library_candidates;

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
