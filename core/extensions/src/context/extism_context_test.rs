use std::{
    env, fs,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::mpsc,
    thread,
    time::Duration,
};

use assertables::assert_some;
use extensions_proto::moosync::types::{ManifestPermissions, PathPermission};
use rstest::rstest;
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::context::extism_context::{
    CompileSlotGuard, ExtismContext, MAX_CONCURRENT_COMPILATIONS, PluginFailureKind,
    classify_extism_error,
};

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_get_allowed_paths() {
    let temp_dir = TempDir::new("test_allowed_paths").unwrap();
    let cache_dir = temp_dir.path().join("cache");
    let existing_sub = cache_dir.join("sub_dir");
    fs::create_dir_all(&existing_sub).unwrap();
    let env_sub = temp_dir.path().join("env_dir");
    fs::create_dir_all(&env_sub).unwrap();
    unsafe {
        env::set_var("MOOSYNC_TEST_PATH_VAR", &env_sub);
    }
    let paths = vec![
        PathPermission {
            source: format!("{}/sub_dir", "{CACHE_DIR}"),
            target: "/guest/cache_sub".to_string(),
            justification: "Cache sub dir".to_string(),
        },
        PathPermission {
            source: "{MOOSYNC_TEST_PATH_VAR}".to_string(),
            target: "/guest/env_dir".to_string(),
            justification: "Env dir".to_string(),
        },
        PathPermission {
            source: "/non/existent/path/for/sure".to_string(),
            target: "/guest/invalid".to_string(),
            justification: "Invalid dir".to_string(),
        },
    ];
    let permissions = ManifestPermissions {
        paths,
        hosts: vec![],
        binaries: vec![],
        webview_keys: vec![],
    };

    let allowed = ExtismContext::get_allowed_paths(&permissions, &cache_dir, None, None);

    assert_some!(allowed.get(&existing_sub.to_string_lossy().to_string()));
    assert_some!(allowed.get(&env_sub.to_string_lossy().to_string()));
    assert_eq!(allowed.len(), 2);
}

#[rstest]
#[case(134, true, PluginFailureKind::Interrupted)]
#[case(134, false, PluginFailureKind::Trapped)]
#[case(1, false, PluginFailureKind::Trapped)]
#[case(-1, false, PluginFailureKind::ApplicationError)]
#[case(-1, true, PluginFailureKind::ApplicationError)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_classify_extism_error(
    #[case] exit_code: i32,
    #[case] was_cancelled: bool,
    #[case] expected: PluginFailureKind,
) {
    let actual = classify_extism_error(exit_code, was_cancelled);

    assert_eq!(actual, expected);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_compile_slot_guard_releases_slot_on_panic() {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for _ in 0..=MAX_CONCURRENT_COMPILATIONS {
            let _ = catch_unwind(AssertUnwindSafe(|| {
                let _guard = CompileSlotGuard::acquire();
                panic!("simulated compile panic");
            }));
        }
        let _ = tx.send(());
    });

    let completed = rx.recv_timeout(Duration::from_secs(5));

    assert!(completed.is_ok());
}
