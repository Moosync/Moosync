use assertables::assert_ok;
use rstest::{fixture, rstest};
use tempdir::TempDir;
use tracing_test::traced_test;
use types::plugin::PluginContext;

use crate::{
    StateManager,
    hooks::{Hook, extensions::ExtensionsHook},
};

struct TestSmContext {
    pub _temp_dir: TempDir,
    pub sm: StateManager,
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn sm_context() -> TestSmContext {
    let temp_dir = TempDir::new("moosync_sm_ext_test").expect("failed to create temp dir");
    let test_dir = temp_dir.path().to_path_buf();
    let context = PluginContext {
        data_dir: test_dir.clone(),
        cache_dir: test_dir.clone(),
        tmp_dir: test_dir.clone(),
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    };
    let sm = StateManager::new_with_context(context).expect("failed to create state manager");
    TestSmContext {
        _temp_dir: temp_dir,
        sm,
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_hook_on_startup(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = ExtensionsHook::new();
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let _handle = sm
        .get_extension_handler()
        .on_extensions_updated
        .listen(move |_| {
            let _ = tx.try_send(());
        });

    assert_ok!(hook.on_startup(&sm).await);

    let received = tokio::time::timeout(std::time::Duration::from_millis(500), rx.recv()).await;
    assert!(received.is_ok());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_hook_on_songs_added_listener(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = ExtensionsHook::new();
    assert_ok!(hook.on_startup(&sm).await);

    let song = songs_proto::moosync::types::Song {
        song: Some(songs_proto::moosync::types::InnerSong {
            id: Some("hook_song_1".into()),
            title: Some("Hook Song".into()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let inserted = sm.get_database().insert_songs(vec![song]).await;
    assert_ok!(inserted);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_hook_on_exit(sm_context: TestSmContext) {
    let TestSmContext { sm, .. } = sm_context;
    let hook = ExtensionsHook::new();
    assert_ok!(hook.on_startup(&sm).await);

    let res = hook.on_exit(&sm).await;

    assert_ok!(res);
}

#[tracing::instrument(level = "debug", skip_all)]
fn find_sample_extension_dir() -> std::path::PathBuf {
    let runfiles_dir = std::env::var("TEST_SRCDIR").unwrap_or_else(|_| ".".to_string());
    let candidates = [
        std::path::PathBuf::from(&runfiles_dir).join("_main/sample_extensions/default"),
        std::path::PathBuf::from(&runfiles_dir).join("moosync/sample_extensions/default"),
        std::path::PathBuf::from("sample_extensions/default"),
    ];
    candidates
        .into_iter()
        .find(|p| p.join("sample_extension.wasm").exists())
        .expect("sample_extension directory not found in runfiles")
}

#[tracing::instrument(level = "debug", skip_all)]
fn find_sample_extension_manifest(sample_dir: &std::path::Path) -> std::path::PathBuf {
    let candidates = [
        sample_dir.join("sample_extension_manifest_pb/manifest.pb"),
        sample_dir.join("manifest.pb"),
    ];
    candidates
        .into_iter()
        .find(|p| p.exists())
        .expect("manifest.pb not found in sample extension directory")
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_extensions_hook_get_extensions_with_scope_waits_for_discovery(
    sm_context: TestSmContext,
) {
    use extensions::ExtensionGroupExt;
    use extensions_proto::moosync::types::ExtensionProviderScope;
    use futures::StreamExt;

    let TestSmContext { sm, .. } = sm_context;
    let ext_handler = sm.get_extension_handler();
    let sample_src = find_sample_extension_dir();
    let target_dir = ext_handler.extensions_dir.join("app.moosync.sample");
    std::fs::create_dir_all(&target_dir).unwrap();
    std::fs::copy(
        sample_src.join("sample_extension.wasm"),
        target_dir.join("sample_extension.wasm"),
    )
    .unwrap();
    let manifest_path = target_dir.join("manifest.pb");
    std::fs::copy(find_sample_extension_manifest(&sample_src), &manifest_path).unwrap();

    let hook = ExtensionsHook::new();
    assert_ok!(hook.on_startup(&sm).await);

    let group = ext_handler
        .get_extensions_with_scope(ExtensionProviderScope::Search)
        .await;
    let mut stream = group.with(|ext| async move { ext.get_package_name().to_string() });
    let pending_timeout =
        tokio::time::timeout(std::time::Duration::from_millis(100), stream.next()).await;
    assert!(pending_timeout.is_err());

    ext_handler
        .load_extension(&manifest_path, true)
        .await
        .unwrap();
    let found = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
        .await
        .expect("stream timed out waiting for approved extension");
    assert_eq!(found.as_deref(), Some("app.moosync.sample"));
}
