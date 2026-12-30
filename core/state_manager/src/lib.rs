use std::sync::Arc;

use cache::{CacheCrypto, CacheError};
use database::Database;
use extensions::ExtensionHandler;
use file_scanner::ScannerHolder;
use lan_sync::LanSyncService;
use logging::LogController;
use player::PlayerHandler;
use preferences::{
    PreferenceConfig,
    keys::{LOG_COMPONENT_PREFS, LOG_CUSTOM_FILTER, LOG_LEVEL, PreferenceItemExt, TRACY_PROFILING},
};
use recommendations::RecommendationService;
use tokio::runtime::Handle;
#[cfg(target_os = "android")]
use types::android::AndroidJNIContext;
use types::{
    ScanProgress,
    plugin::{PluginContext, PluginRegistry},
};

pub mod error;
pub use crate::error::StateManagerError;

#[cfg(target_os = "android")]
pub mod android;

pub mod hooks;
pub mod interceptors;
mod network;
pub mod oauth_handler;
pub mod playlist_cache;
mod reply_handler;

#[cfg(test)]
mod lib_test;
#[cfg(test)]
mod network_test;
#[cfg(test)]
mod oauth_test;
#[cfg(test)]
mod playlist_cache_test;

plugin_macro::generate_plugin_system!(
    preferences::preferences::PreferenceConfig,
    database::Database,
    file_scanner::ScannerHolder,
    extensions::ExtensionHandler,
    player::PlayerHandler,
    themes::themes::ThemeHolder,
    mpris::MprisHolder,
    oauth::OauthManager,
    logging::LogController,
    updater::UpdaterHandler
);

#[derive(Clone)]
pub struct StateManager {
    pub(crate) plugins: Arc<PluginRegistry>,
    pub interceptors: Arc<Interceptors>,
    pub context: PluginContext,
    recommendations: Arc<RecommendationService>,
    lan_sync: Arc<LanSyncService>,

    runtime: Handle,
    pub hooks: Arc<tokio::sync::Mutex<Vec<Arc<dyn hooks::Hook>>>>,
}

struct PreferenceCacheCrypto(Arc<PreferenceConfig>);

impl CacheCrypto for PreferenceCacheCrypto {
    #[tracing::instrument(level = "debug", skip_all)]
    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, CacheError> {
        self.0
            .encrypt_bytes(plaintext)
            .map_err(|err| CacheError::Crypto(err.to_string()))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CacheError> {
        self.0
            .decrypt_bytes(ciphertext)
            .map_err(|err| CacheError::Crypto(err.to_string()))
    }
}

impl StateManager {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_recommendation_service(&self) -> Arc<RecommendationService> {
        Arc::clone(&self.recommendations)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_lan_sync(&self) -> Arc<LanSyncService> { Arc::clone(&self.lan_sync) }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_cache_dir(&self) -> std::path::PathBuf { self.context.cache_dir.clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_scanning(&self) -> bool { self.plugins.get::<ScannerHolder>().is_scanning() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn subscribe_scan_progress(&self) -> tokio::sync::mpsc::UnboundedReceiver<ScanProgress> {
        self.plugins.get::<ScannerHolder>().add_subscriber()
    }

    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_android_context(&self) -> AndroidJNIContext { self.context.android_context.clone() }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_dirs() -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        #[cfg(not(target_os = "android"))]
        let (data_dir, cache_dir) = {
            let platform = platform_dirs::AppDirs::new(Some("moosync"), false)
                .expect("Could not retrieve directory to store data");
            (platform.data_dir, platform.cache_dir)
        };

        #[cfg(target_os = "android")]
        let (data_dir, cache_dir) = {
            let data_dir = std::path::PathBuf::from("/data/data/app.moosync.android/files");
            let cache_dir = std::path::PathBuf::from("/data/data/app.moosync.android/cache");
            std::fs::create_dir_all(&data_dir).ok();
            std::fs::create_dir_all(&cache_dir).ok();
            (data_dir, cache_dir)
        };

        let tmp = tempdir::TempDir::new("moosync")
            .expect("Failed to create tmp dir")
            .into_path();

        (data_dir, cache_dir, tmp)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn generate_context(
        data_dir: std::path::PathBuf,
        cache_dir: std::path::PathBuf,
        tmp_dir: std::path::PathBuf,
        #[cfg(target_os = "android")] android_context: AndroidJNIContext,
    ) -> PluginContext {
        PluginContext {
            data_dir,
            cache_dir,
            tmp_dir,
            #[cfg(target_os = "android")]
            android_context,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(
        #[cfg(target_os = "android")] android_context: AndroidJNIContext,
    ) -> Result<Self, StateManagerError> {
        let (data_dir, cache_dir, tmp_dir) = Self::get_dirs();

        let context = Self::generate_context(
            data_dir,
            cache_dir,
            tmp_dir,
            #[cfg(target_os = "android")]
            android_context,
        );

        Self::new_with_context(context)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new_with_context(context: PluginContext) -> Result<Self, StateManagerError> {
        let mut plugins = PluginRegistry::new();
        init_all_plugins(&mut plugins, &context);
        cache::set_backend(plugins.get::<Database>());
        cache::set_crypto(Arc::new(PreferenceCacheCrypto(
            plugins.get::<PreferenceConfig>(),
        )));

        let interceptors = Interceptors::default();
        let runtime = Handle::current();
        let lan_sync = LanSyncService::new(
            plugins.get::<Database>(),
            plugins.get::<PreferenceConfig>(),
            plugins.get::<PlayerHandler>(),
            &context.data_dir,
        )
        .map_err(|err| StateManagerError::General(format!("LAN sync: {err}")))?;

        let recommendations = Arc::new(RecommendationService::new(
            plugins.get::<ExtensionHandler>(),
        ));

        let hooks_vec: Vec<Arc<dyn hooks::Hook>> = vec![
            Arc::new(hooks::registries::ExtensionRegistriesHook::new()),
            Arc::new(hooks::registries::ThemeRegistriesHook::new()),
            Arc::new(hooks::player::PlayerHook::new()),
            Arc::new(hooks::analytics::AnalyticsHook::new()),
            Arc::new(hooks::scrobble::ScrobbleHook::new()),
            Arc::new(hooks::scanner::ScannerHook::new()),
            Arc::new(hooks::mpris::MprisHook::new()),
            Arc::new(hooks::cover_art::CoverArtHook::new()),
            Arc::new(hooks::oauth::OauthHook::new()),
            Arc::new(hooks::extensions::ExtensionsHook::new()),
            Arc::new(hooks::default_extensions::DefaultExtensionsHook::new()),
            Arc::new(hooks::updater::UpdaterHook::new()),
            Arc::new(hooks::lan_sync::LanSyncHook::new()),
        ];
        let hooks = Arc::new(tokio::sync::Mutex::new(hooks_vec));

        Ok(Self {
            plugins: Arc::new(plugins),
            interceptors: Arc::new(interceptors),
            context,
            recommendations,
            lan_sync,
            runtime,
            hooks,
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn register_hook(&self, hook: Arc<dyn hooks::Hook>) {
        self.hooks.lock().await.push(hook);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn setup(&self) {
        for hook in self.hooks.lock().await.clone() {
            if let Err(e) = hook.on_startup(self).await {
                tracing::error!("Hook on_startup error: {:?}", e);
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn delayed_setup(&self) {
        for hook in self.hooks.lock().await.clone() {
            if let Err(e) = hook.on_delayed_startup(self).await {
                tracing::error!("Hook on_delayed_startup error: {:?}", e);
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn sync_logging_preferences(&self) {
        let preferences = self.get_preference_config();
        let global_level = preferences
            .load(&LOG_LEVEL)
            .value::<String>()
            .unwrap_or_else(|| "info".to_string());
        let custom_filter = preferences
            .load(&LOG_CUSTOM_FILTER)
            .value::<String>()
            .unwrap_or_default();
        let component_levels: Vec<(&str, String)> = LOG_COMPONENT_PREFS
            .iter()
            .map(|(crate_name, preference)| {
                let level = preferences
                    .load(preference)
                    .value::<String>()
                    .unwrap_or_else(|| "inherit".to_string());
                (*crate_name, level)
            })
            .collect();
        let component_refs: Vec<(&str, &str)> = component_levels
            .iter()
            .map(|(name, level)| (*name, level.as_str()))
            .collect();
        let filter =
            LogController::build_env_filter_string(&global_level, &component_refs, &custom_filter);
        let controller = self.get_log_controller();
        if let Err(error) = controller.set_log_level(&filter) {
            tracing::error!("Failed to apply log filter '{}': {}", filter, error);
        }
        let tracy_enabled = preferences
            .load(&TRACY_PROFILING)
            .value::<bool>()
            .unwrap_or(false);
        if let Err(error) = controller.set_tracy_profiling(tracy_enabled) {
            tracing::error!("Failed to sync Tracy profiling state: {}", error);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn shutdown(&self) {
        for hook in self.hooks.lock().await.clone() {
            if let Err(e) = hook.on_exit(self).await {
                tracing::error!("Hook on_exit error: {:?}", e);
            }
        }
        self.get_extension_handler().shutdown();
    }
}
