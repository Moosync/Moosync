use tempdir::TempDir;
use types::plugin::{Plugin, PluginContext};

use crate::UpdaterHandler;

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_updater_handler_plugin_init() {
    let temp = TempDir::new("updater_smoke").unwrap();
    let context = PluginContext {
        data_dir: temp.path().to_path_buf(),
        cache_dir: temp.path().to_path_buf(),
        tmp_dir: temp.path().to_path_buf(),
        #[cfg(target_os = "android")]
        android_context: types::android::AndroidJNIContext::default(),
    };

    let handler = UpdaterHandler::init(&context);

    assert!(!handler.current_version().is_empty());
}
