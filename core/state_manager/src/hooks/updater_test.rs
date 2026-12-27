use tempdir::TempDir;
use tracing_test::traced_test;
use types::plugin::PluginContext;

use crate::{
    StateManager,
    hooks::{Hook, updater::UpdaterHook},
};

#[tracing::instrument(level = "debug", skip_all)]
fn build_state_manager() -> (TempDir, StateManager) {
    let temp = TempDir::new("updater_hook_test").unwrap();
    let dir = temp.path().to_path_buf();
    let context = PluginContext {
        data_dir: dir.clone(),
        cache_dir: dir.clone(),
        tmp_dir: dir,
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    };
    let state_manager = StateManager::new_with_context(context).unwrap();
    (temp, state_manager)
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_updater_hook_on_startup_succeeds() {
    let (_temp, state_manager) = build_state_manager();
    let hook = UpdaterHook::new();

    let result = hook.on_startup(&state_manager).await;

    assert!(result.is_ok());
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_updater_hook_on_delayed_startup_skips_when_unsupported() {
    let (_temp, state_manager) = build_state_manager();
    let hook = UpdaterHook::new();

    let result = hook.on_delayed_startup(&state_manager).await;

    assert!(result.is_ok());
}
