use oauth::OauthError;
use rstest::rstest;
use tempdir::TempDir;
use tracing_test::traced_test;
use types::plugin::PluginContext;

use crate::{
    StateManager,
    hooks::{Hook, oauth::OauthHook},
};

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_oauth_hook_wires_dispatcher_on_startup() {
    let temp_dir = TempDir::new("moosync_oauth_hook_test").unwrap();
    let dir = temp_dir.path().to_path_buf();
    let context = PluginContext {
        data_dir: dir.clone(),
        cache_dir: dir.clone(),
        tmp_dir: dir,
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    };
    let state_manager = StateManager::new_with_context(context).unwrap();
    state_manager
        .get_oauth_manager()
        .register_path("missing.ext".to_string(), "example.com".to_string());
    let hook = OauthHook::new();

    let before = state_manager
        .get_oauth_manager()
        .handle_oauth_callback("https://example.com/cb")
        .await;
    hook.on_startup(&state_manager).await.unwrap();
    let after = state_manager
        .get_oauth_manager()
        .handle_oauth_callback("https://example.com/cb")
        .await;

    assert!(matches!(before, Err(OauthError::DispatcherUnavailable)));
    assert!(matches!(after, Err(OauthError::Extension(_))));
}
