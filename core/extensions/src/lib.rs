use std::{
    any::Any,
    collections::{HashMap, HashSet},
    env, fs,
    io::Error as IoError,
    path::{Path, PathBuf},
    sync::{
        Arc, LazyLock, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use discovery::DiscoveryState;
use ext_runner::ExtensionHandlerInner;
pub use extension_group::ExtensionGroup;
pub use extensions_proto::moosync::types::ExtensionLockData;
use extensions_proto::moosync::types::{
    AppExitRequest, ExtensionDetail, ExtensionManifest, ExtensionProviderScope, PackageName,
    PreferenceArgs, PreferenceChangedRequest,
};
use icon::ExtensionIconResolver;
use regex::{Captures, Regex};
use tracing::Span;
use types::{prelude::ScopeListExt, subscription::SubscriberList};

pub use crate::{
    errors::ExtensionError,
    extension::{Extension, ExtensionGroupExt},
};

pub mod cache;
#[cfg(test)]
mod cache_test;
mod context;
pub use context::ReplyHandler;
mod discovery;
#[cfg(test)]
mod discovery_test;
mod errors;
pub mod event_sink;
#[cfg(test)]
mod event_sink_test;
mod ext_runner;
pub mod extension;
mod extension_group;
pub mod http;
#[cfg(test)]
mod http_test;
mod icon;
#[cfg(test)]
mod icon_test;
pub mod models;
mod platform;
pub mod process;
#[cfg(test)]
mod process_test;
mod remote;
pub mod socket;
#[cfg(test)]
mod socket_test;
pub mod websocket;
#[cfg(test)]
mod websocket_test;
pub use ext_runner::UnsignedExtension;
pub use remote::{DEFAULT_EXTENSION_REGISTRY, RemoteExtensions};
pub mod sanitize;
pub mod signing;
pub use signing::{
    APPROVED_UNSIGNED_FILE, InspectedPackage, MANIFEST_SIGNATURE_FILE, PackageVerification,
    RegistryKeyStorage, SignatureStatus, compute_unsigned_extension_fingerprint,
    is_unsigned_extension_approved, read_signing_key_fingerprint,
    record_approved_unsigned_extension, remove_approved_unsigned_extension, validate_package_name,
    verify_package_contents,
};

pub const MANIFEST_FILE: &str = "manifest.pb";
pub const EXTENSION_LOCK_FILE: &str = "extension.lock";

static ENV_VAR_REGEX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([A-Z_][A-Z0-9_]*)\}").unwrap());

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn panic_payload_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        return (*msg).to_string();
    }
    if let Some(msg) = payload.downcast_ref::<String>() {
        return msg.clone();
    }
    "unknown panic payload".to_string()
}

/// Computes the persistent user-data directory for an extension next to
/// `extensions/<package_name>`.
#[tracing::instrument(level = "debug", skip_all)]
pub fn extension_data_dir(ext_dir: &Path, package_name: &str) -> Option<PathBuf> {
    Some(
        ext_dir
            .parent()?
            .parent()?
            .join("extension_data")
            .join(package_name),
    )
}

/// Resolves `{CACHE_DIR}`, `{EXT_DIR}`, `{DATA_DIR}`, and `{ENV_VAR}`
/// placeholders in extension paths or binary names.
#[tracing::instrument(level = "debug", skip_all)]
pub fn resolve_path_vars(
    input: &str,
    ext_cache_dir: &Path,
    ext_dir: Option<&Path>,
    ext_data_dir: Option<&Path>,
) -> String {
    ENV_VAR_REGEX
        .replace_all(input, |caps: &Captures| {
            let var_name = &caps[1];
            if var_name == "CACHE_DIR" {
                return ext_cache_dir.to_string_lossy().to_string();
            }
            if var_name == "EXT_DIR"
                && let Some(dir) = ext_dir
            {
                return dir.to_string_lossy().to_string();
            }
            if var_name == "DATA_DIR"
                && let Some(dir) = ext_data_dir
            {
                return dir.to_string_lossy().to_string();
            }
            env::var(var_name).unwrap_or_default()
        })
        .to_string()
}

/// Resolves `{CACHE_DIR}` and `{ENV_VAR}` placeholders in extension paths or
/// binary names.
#[tracing::instrument(level = "debug", skip_all)]
pub fn resolve_env_vars(input: &str, ext_cache_dir: &Path) -> String {
    resolve_path_vars(input, ext_cache_dir, None, None)
}
pub use sanitize::Sanitize;

#[cfg(test)]
mod ext_runner_test;
#[cfg(test)]
mod extension_group_test;
#[cfg(test)]
mod extension_test;
#[cfg(test)]
mod lib_test;
#[cfg(test)]
mod lib_test_smoke;
#[cfg(test)]
mod models_test;
#[cfg(test)]
mod remote_test;
#[cfg(test)]
mod remote_test_smoke;
#[cfg(test)]
mod sanitize_test;
#[cfg(test)]
mod signing_test;

#[cfg(feature = "wasm_integration_tests")]
mod sample_tests;
#[cfg(feature = "wasm_integration_tests")]
mod tests;

#[derive(Debug, Clone)]
pub enum ExtensionInfo {
    Local(ExtensionDetail),
    Remote(ExtensionManifest),
    LocalPath(std::path::PathBuf),
}

impl ExtensionInfo {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn package_name(&self) -> &str {
        match self {
            ExtensionInfo::Local(detail) => &detail.package_name,
            ExtensionInfo::Remote(manifest) => &manifest.package_name,
            ExtensionInfo::LocalPath(_) => "",
        }
    }
}

impl std::hash::Hash for ExtensionInfo {
    #[tracing::instrument(level = "debug", skip_all)]
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) { self.package_name().hash(state); }
}

impl PartialEq for ExtensionInfo {
    #[tracing::instrument(level = "debug", skip_all)]
    fn eq(&self, other: &Self) -> bool { self.package_name() == other.package_name() }
}

impl Eq for ExtensionInfo {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionInstallStage {
    Downloading,
    Installing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionInstallProgress {
    pub package_name: String,
    pub stage: ExtensionInstallStage,
    pub progress: Option<f32>,
}

struct InstallProgressGuard<'a> {
    handler: &'a ExtensionHandler,
    package_name: Option<String>,
}

impl Drop for InstallProgressGuard<'_> {
    #[tracing::instrument(level = "debug", skip_all)]
    fn drop(&mut self) {
        if let Some(package_name) = self.package_name.take() {
            self.handler.clear_install_progress(&package_name);
        }
    }
}

struct RegistryFetchGuard<'a> {
    handler: &'a ExtensionHandler,
}

impl<'a> RegistryFetchGuard<'a> {
    #[tracing::instrument(level = "debug", skip_all)]
    fn enter(handler: &'a ExtensionHandler) -> Self {
        let prev = handler
            .fetching_registries_count
            .fetch_add(1, Ordering::AcqRel);
        if prev == 0 {
            handler.on_remote_manifests_fetching.emit(true);
        }
        Self { handler }
    }
}

impl Drop for RegistryFetchGuard<'_> {
    #[tracing::instrument(level = "debug", skip_all)]
    fn drop(&mut self) {
        let prev = self
            .handler
            .fetching_registries_count
            .fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            self.handler.on_remote_manifests_fetching.emit(false);
        }
    }
}

#[derive(Default)]
struct ExtensionConfig {
    remote_manifests: Vec<ExtensionManifest>,
    inspected_icons: HashMap<String, String>,
    has_updates: bool,
}

pub struct ExtensionHandler {
    pub extensions_dir: PathBuf,
    pub tmp_dir: PathBuf,
    pub cache_dir: PathBuf,
    inner: Arc<ExtensionHandlerInner>,
    reply_handler: OnceLock<Arc<dyn ReplyHandler>>,
    pub on_extensions_updated: SubscriberList<()>,
    pub on_remote_manifests_updated: SubscriberList<()>,
    pub on_remote_manifests_fetching: SubscriberList<bool>,
    pub on_accounts_updated: SubscriberList<Option<String>>,
    pub on_preferences_updated: SubscriberList<String>,
    pub on_unsigned_extension: SubscriberList<UnsignedExtension>,
    pub on_extension_install_progress: SubscriberList<ExtensionInstallProgress>,
    pub on_extension_icon_loaded: SubscriberList<String>,
    remote: Arc<RemoteExtensions>,
    icon_resolver: ExtensionIconResolver,
    config: Mutex<ExtensionConfig>,
    installing: Mutex<HashMap<String, ExtensionInstallProgress>>,
    fetching_registries_count: AtomicUsize,
    discovery: Arc<DiscoveryState>,
}

#[plugin_macro::generate]
impl ExtensionHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(extensions_dir: PathBuf, tmp_dir: PathBuf, cache_dir: PathBuf) -> Self {
        let remote = Arc::new(RemoteExtensions::new(tmp_dir.clone()));
        let on_extension_icon_loaded = SubscriberList::new();
        let icon_resolver =
            ExtensionIconResolver::new(cache_dir.clone(), on_extension_icon_loaded.clone());
        let inner = Arc::new(ExtensionHandlerInner::new(
            extensions_dir.clone(),
            cache_dir.clone(),
        ));
        Self {
            inner,
            extensions_dir,
            tmp_dir,
            cache_dir,
            reply_handler: OnceLock::new(),
            on_extensions_updated: SubscriberList::new(),
            on_remote_manifests_updated: SubscriberList::new(),
            on_remote_manifests_fetching: SubscriberList::new(),
            on_accounts_updated: SubscriberList::new(),
            on_preferences_updated: SubscriberList::new(),
            on_unsigned_extension: SubscriberList::new(),
            on_extension_install_progress: SubscriberList::new(),
            on_extension_icon_loaded,
            remote,
            icon_resolver,
            config: Mutex::new(ExtensionConfig::default()),
            installing: Mutex::new(HashMap::new()),
            fetching_registries_count: AtomicUsize::new(0),
            discovery: Arc::new(DiscoveryState::new()),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn run_discovery_pass(
        inner: &ExtensionHandlerInner,
        reply_handler: Arc<dyn ReplyHandler>,
        remote: &RemoteExtensions,
        on_unsigned_extension: &SubscriberList<UnsignedExtension>,
    ) -> Result<(), ExtensionError> {
        let keys = remote.list_registry_keys()?;
        let discovered = inner.spawn_extensions(reply_handler, &keys);
        inner.add_pending_unsigned(&discovered);
        for unsigned in discovered {
            on_unsigned_extension.emit(unsigned);
        }
        Ok(())
    }

    /// Starts background extension discovery and notifies waiters once all
    /// installed extensions have been discovered.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn start_discovery(&self) {
        let reply_handler = self
            .reply_handler
            .get()
            .cloned()
            .expect("Reply handler not set");
        let guard = self.discovery.begin();
        let inner = Arc::clone(&self.inner);
        let remote = Arc::clone(&self.remote);
        let on_unsigned_extension = self.on_unsigned_extension.clone();
        let on_extensions_updated = self.on_extensions_updated.clone();
        let span = Span::current();
        tokio::task::spawn_blocking(move || {
            let _entered = span.enter();
            {
                let _guard = guard;
                if let Err(e) =
                    Self::run_discovery_pass(&inner, reply_handler, &remote, &on_unsigned_extension)
                {
                    tracing::error!("Failed to find new extensions: {:?}", e);
                }
            }
            on_extensions_updated.emit(());
        });
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_registry_key_storage(&self, storage: Arc<dyn RegistryKeyStorage>) {
        self.remote.set_key_storage(storage);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn has_updates(&self) -> bool { self.config.lock().unwrap().has_updates }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn check_for_updates(&self) -> bool {
        let updatables = self.get_updatable_extensions();
        let mut config = self.config.lock().unwrap();
        config.has_updates = !updatables.is_empty();
        config.has_updates
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_updatable_extensions(&self) -> Vec<ExtensionManifest> {
        let installed = self.get_installed_extensions();
        let config = self.config.lock().unwrap();
        let mut updatables = Vec::new();
        for inst in installed {
            let Some(remote) = config
                .remote_manifests
                .iter()
                .find(|r| r.package_name == inst.package_name)
            else {
                continue;
            };

            let Ok(remote_ver) = semver::Version::parse(&remote.version) else {
                continue;
            };
            let Ok(inst_ver) = semver::Version::parse(&inst.version) else {
                continue;
            };

            if remote_ver > inst_ver {
                updatables.push(remote.clone());
            }
        }
        updatables
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn update_all_extensions(&self) -> Result<(), ExtensionError> {
        self.config.lock().unwrap().has_updates = false;
        let updatables = self.get_updatable_extensions();
        let mut any_failed = false;
        for remote in updatables {
            let package_name = remote.package_name.clone();
            if let Err(e) = self.install_extension(ExtensionInfo::Remote(remote)).await {
                tracing::error!(
                    "update_all_extensions: Failed to update {}: {:?}",
                    package_name,
                    e
                );
                any_failed = true;
            }
        }
        self.check_for_updates();
        self.trigger_extensions_updated();
        if any_failed {
            return Err(ExtensionError::UpdateFailed(
                "Failed to update one or more extensions".to_string(),
            ));
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_remote_manifests(&self, manifests: Vec<ExtensionManifest>) {
        self.icon_resolver.clear_failed_urls();
        self.config.lock().unwrap().remote_manifests = manifests;
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_reply_handler(&self, reply_handler: Arc<dyn ReplyHandler>) {
        let _ = self.reply_handler.set(reply_handler);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn trigger_extensions_updated(&self) { self.on_extensions_updated.emit(()); }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn trigger_accounts_updated(&self, account_id: Option<String>) {
        self.on_accounts_updated.emit(account_id);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn trigger_preferences_updated(&self, package_name: String) {
        self.on_preferences_updated.emit(package_name);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn find_extension_icon_context(&self, package_name: &str) -> (Option<PathBuf>, Option<String>) {
        if let Ok(ext) = self.inner.get_extension(package_name) {
            return (
                Some(ext.extension_path().to_path_buf()),
                Some(ext.manifest.icon.clone()),
            );
        }
        if let Some(unsigned) = self
            .inner
            .pending_unsigned
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.manifest.package_name == package_name)
        {
            return (
                unsigned.manifest_path.parent().map(Path::to_path_buf),
                Some(unsigned.manifest.icon.clone()),
            );
        }
        let config = self.config.lock().unwrap();
        if let Some(inspected_icon) = config.inspected_icons.get(package_name) {
            return (None, Some(inspected_icon.clone()));
        }
        if let Some(manifest) = config
            .remote_manifests
            .iter()
            .find(|m| m.package_name == package_name)
        {
            return (None, Some(manifest.icon.clone()));
        }
        (None, None)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn resolve_extension_icon(&self, package_name: &str) -> Option<PathBuf> {
        let (extension_dir, manifest_icon) = self.find_extension_icon_context(package_name);
        self.icon_resolver.resolve(
            package_name,
            extension_dir.as_deref(),
            manifest_icon.as_deref(),
        )
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_extension(&self, package_name: &str) -> Result<Arc<Extension>, ExtensionError> {
        self.inner.get_extension(package_name)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_install_progress(&self) -> HashMap<String, ExtensionInstallProgress> {
        self.installing.lock().unwrap().clone()
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn set_install_progress(
        &self,
        package_name: &str,
        stage: ExtensionInstallStage,
        progress: Option<f32>,
    ) {
        let entry = ExtensionInstallProgress {
            package_name: package_name.to_string(),
            stage,
            progress,
        };
        self.installing
            .lock()
            .unwrap()
            .insert(package_name.to_string(), entry.clone());
        self.on_extension_install_progress.emit(entry);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn clear_install_progress(&self, package_name: &str) {
        self.installing.lock().unwrap().remove(package_name);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn install_extension(&self, info: ExtensionInfo) -> Result<(), ExtensionError> {
        let mut install_guard = InstallProgressGuard {
            handler: self,
            package_name: None,
        };
        let (ext_path, registry_name, should_cleanup_ext_path, expected_remote, registry_key) =
            match info {
                ExtensionInfo::Local(_) => {
                    return Ok(());
                }
                ExtensionInfo::Remote(manifest) => {
                    let package_name = manifest.package_name.clone();
                    install_guard.package_name = Some(package_name.clone());
                    self.set_install_progress(
                        &package_name,
                        ExtensionInstallStage::Downloading,
                        None,
                    );
                    let reg = manifest
                        .registry
                        .clone()
                        .unwrap_or_else(|| "remote".to_string());
                    let key = self.remote.get_registry_key(&reg)?;
                    let expected = (manifest.package_name.clone(), manifest.version.clone());
                    let downloaded = self
                        .remote
                        .download_extension_with_progress(manifest, |progress| {
                            self.set_install_progress(
                                &package_name,
                                ExtensionInstallStage::Downloading,
                                progress,
                            );
                        })
                        .await?;
                    self.set_install_progress(
                        &package_name,
                        ExtensionInstallStage::Installing,
                        None,
                    );
                    (downloaded, reg, true, Some(expected), key)
                }
                ExtensionInfo::LocalPath(path) => (path, "local".to_string(), false, None, None),
            };

        let is_remote = expected_remote.is_some();
        tracing::debug!("ext path {:?}", ext_path);

        let tmp_dir = self
            .tmp_dir
            .join(format!("moosync_ext_{}", uuid::Uuid::new_v4()));
        let extensions_dir = self.extensions_dir.clone();
        let stage_path = ext_path.clone();
        let all_keys = self.remote.list_registry_keys()?;
        let keys = if let Some(key) = registry_key {
            vec![key]
        } else {
            all_keys.clone()
        };

        let stage_res = tokio::task::spawn_blocking(move || {
            Extension::stage_package(
                &stage_path,
                tmp_dir,
                &extensions_dir,
                is_remote,
                &keys,
                &all_keys,
            )
        })
        .await
        .map_err(|e| ExtensionError::Io(std::io::Error::other(e)));

        if should_cleanup_ext_path && ext_path.exists() {
            let _ = tokio::fs::remove_file(&ext_path).await;
        }

        let staged = match stage_res? {
            Ok(staged) => staged,
            Err(ExtensionError::DuplicateExtension(package_name)) => {
                drop(install_guard);
                self.spawn_if_unloaded(&package_name).await;
                return Err(ExtensionError::DuplicateExtension(package_name));
            }
            Err(err) => return Err(err),
        };

        if let Some((expected_pkg, expected_ver)) = expected_remote
            && (staged.package_manifest.package_name != expected_pkg
                || staged.package_manifest.version != expected_ver)
        {
            return Err(ExtensionError::InvalidSignature(format!(
                "Package manifest mismatch: expected {}@{}, got {}@{}",
                expected_pkg,
                expected_ver,
                staged.package_manifest.package_name,
                staged.package_manifest.version
            )));
        }

        if staged.should_remove_old {
            let _ = self.send_remove_extension(PackageName {
                package_name: staged.package_manifest.package_name.clone(),
            });
        }

        let installed_manifest_path =
            tokio::task::spawn_blocking(move || Extension::finalize_install(staged, registry_name))
                .await
                .map_err(|e| ExtensionError::Io(std::io::Error::other(e)))??;

        if is_remote {
            self.find_new_extensions().await?;
        } else {
            self.load_extension(&installed_manifest_path, true).await?;
        }
        drop(install_guard);
        self.trigger_extensions_updated();

        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn remove_extension(&self, package_name: String) -> Result<(), ExtensionError> {
        let ext_path = self
            .get_extension(&package_name)
            .map(|ext| ext.extension_path().to_path_buf())
            .unwrap_or_else(|_| self.extensions_dir.join(&package_name));
        if ext_path != self.extensions_dir
            && ext_path.exists()
            && let Err(err) = fs::remove_dir_all(&ext_path)
        {
            tracing::error!(
                "Failed to remove extension directory {:?}: {:?}",
                ext_path,
                err
            );
        }
        self.send_remove_extension(PackageName {
            package_name: package_name.clone(),
        })?;
        self.config
            .lock()
            .unwrap()
            .inspected_icons
            .remove(&package_name);
        self.inner.remove_pending_by_package(&package_name);
        remove_approved_unsigned_extension(&self.extensions_dir, &package_name);
        self.find_new_extensions().await?;
        self.trigger_extensions_updated();
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn toggle_extension(&self, info: ExtensionInfo) -> Result<(), ExtensionError> {
        if let ExtensionInfo::Local(detail) = info {
            self.remove_extension(detail.package_name).await
        } else {
            Err(ExtensionError::NoExtensionFound)
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_all_extensions(&self) -> Vec<ExtensionInfo> {
        let installed = self.get_installed_extensions();
        let config = self.config.lock().unwrap();
        let remote = &config.remote_manifests;

        let mut seen_packages = HashSet::with_capacity(installed.len() + remote.len());
        let mut ret = Vec::with_capacity(installed.len() + remote.len());

        for inst in installed {
            seen_packages.insert(inst.package_name.clone());
            ret.push(ExtensionInfo::Local(inst));
        }

        for rem in remote {
            if !seen_packages.contains(&rem.package_name) {
                seen_packages.insert(rem.package_name.clone());
                ret.push(ExtensionInfo::Remote(rem.clone()));
            }
        }

        ret
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn notify_app_exit(&self) {
        let extensions = self.inner.get_active_extensions();
        for ext in extensions {
            match tokio::time::timeout(Duration::from_secs(2), ext.app_exit(AppExitRequest {}))
                .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => {
                    tracing::debug!(
                        "Failed to send app_exit to {}: {:?}",
                        ext.get_package_name(),
                        e
                    );
                }
                Err(_) => {
                    tracing::debug!(
                        "App exit notification timed out for {}",
                        ext.get_package_name()
                    );
                }
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn notify_preference_changed(&self, package_name: &str, key: &str) {
        let extension = match self.get_extension(package_name) {
            Ok(extension) => extension,
            Err(error) => {
                tracing::debug!(
                    "Skipping preference change notification for unloaded extension '{}': {:?}",
                    package_name,
                    error
                );
                return;
            }
        };
        if let Err(error) = extension
            .preference_changed(PreferenceChangedRequest {
                preference: Some(PreferenceArgs {
                    key: key.to_string(),
                    value: Default::default(),
                }),
            })
            .await
        {
            tracing::error!(
                "Failed to notify extension '{}' of preference '{}': {:?}",
                package_name,
                key,
                error
            );
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn shutdown(&self) { self.inner.shutdown(); }

    #[tracing::instrument(level = "debug", skip_all)]
    fn send_remove_extension(&self, package_name: PackageName) -> Result<(), ExtensionError> {
        self.inner.remove_extension(&package_name.package_name);
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_pending_unsigned_extensions(&self) -> Vec<UnsignedExtension> {
        self.inner.pending_unsigned.lock().unwrap().clone()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn reject_unsigned_extension(&self, package_name: &str) {
        let removed = self.inner.remove_pending_by_package(package_name);
        let ext_path = removed
            .as_ref()
            .and_then(|unsigned| unsigned.manifest_path.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| self.extensions_dir.join(package_name));
        if ext_path != self.extensions_dir
            && ext_path.starts_with(&self.extensions_dir)
            && ext_path.exists()
            && let Err(err) = fs::remove_dir_all(&ext_path)
        {
            tracing::error!(
                "Failed to remove rejected unsigned extension directory {:?}: {:?}",
                ext_path,
                err
            );
        }
        self.config
            .lock()
            .unwrap()
            .inspected_icons
            .remove(package_name);
        self.trigger_extensions_updated();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn spawn_if_unloaded(&self, package_name: &str) {
        if self.get_extension(package_name).is_ok() {
            return;
        }
        tracing::info!(
            "Extension {} exists on disk but is not loaded; attempting to spawn",
            package_name
        );
        match self.find_new_extensions().await {
            Ok(()) => self.trigger_extensions_updated(),
            Err(err) => {
                tracing::error!(
                    "Failed to spawn existing extension {}: {:?}",
                    package_name,
                    err
                );
            }
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn find_new_extensions(&self) -> Result<(), ExtensionError> {
        self.icon_resolver.clear_failed_urls();
        let guard = self.discovery.begin();
        let reply_handler = self
            .reply_handler
            .get()
            .cloned()
            .expect("Reply handler not set");
        let inner = Arc::clone(&self.inner);
        let remote = Arc::clone(&self.remote);
        let on_unsigned_extension = self.on_unsigned_extension.clone();
        let span = Span::current();
        tokio::task::spawn_blocking(move || {
            let _entered = span.enter();
            let _guard = guard;
            Self::run_discovery_pass(&inner, reply_handler, &remote, &on_unsigned_extension)
        })
        .await
        .map_err(|e| ExtensionError::Io(IoError::other(e)))?
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn load_extension(
        &self,
        manifest_path: &Path,
        allow_unsigned: bool,
    ) -> Result<(), ExtensionError> {
        self.icon_resolver.clear_failed_urls();
        let reply_handler = self
            .reply_handler
            .get()
            .cloned()
            .expect("Reply handler not set");
        let inner = Arc::clone(&self.inner);
        let remote = Arc::clone(&self.remote);
        let extensions_dir = self.extensions_dir.clone();
        let manifest_path = manifest_path.to_path_buf();
        let span = Span::current();
        tokio::task::spawn_blocking(move || -> Result<(), ExtensionError> {
            let _entered = span.enter();
            let keys = remote.list_registry_keys()?;
            inner.spawn_single_extension(&manifest_path, reply_handler, &keys, allow_unsigned)?;
            if allow_unsigned
                && let Ok(manifest) = Extension::read_manifest(&manifest_path)
                && let Err(err) = record_approved_unsigned_extension(
                    &extensions_dir,
                    &manifest.package_name,
                    &manifest_path,
                )
            {
                tracing::warn!(
                    "Failed to persist unsigned approval for {}: {:?}",
                    manifest.package_name,
                    err
                );
            }
            inner.remove_pending_by_manifest_path(&manifest_path);
            Ok(())
        })
        .await
        .map_err(|e| ExtensionError::Io(IoError::other(e)))??;
        self.trigger_extensions_updated();
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_installed_extensions(&self) -> Vec<ExtensionDetail> {
        self.inner.get_installed_extensions()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_active_extensions(&self) -> Vec<Arc<Extension>> {
        self.get_installed_extensions()
            .into_iter()
            .filter_map(|d| {
                if d.has_started && d.error.is_none() {
                    self.get_extension(&d.package_name).ok()
                } else {
                    None
                }
            })
            .collect()
    }

    /// Waits until a running discovery pass has registered all installed
    /// extensions.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn wait_for_discovery(&self) { self.discovery.wait().await; }

    /// Finds an extension that is offered by Moosync's own registry. Other
    /// registries may use the same package name, so they are not considered.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_official_remote_extension(&self, package_name: &str) -> Option<ExtensionManifest> {
        let config = self.config.lock().unwrap();
        config
            .remote_manifests
            .iter()
            .find(|manifest| {
                manifest.package_name == package_name && self.remote.is_official(manifest)
            })
            .cloned()
    }

    /// Whether Moosync's own registry was reached since the app started.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn has_fetched_official_registry(&self) -> bool {
        self.remote.has_fetched_official_registry()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_extensions_with_scope(&self, scope: ExtensionProviderScope) -> ExtensionGroup {
        self.discovery.wait().await;
        let extensions = {
            let extensions_map = self.inner.extensions_map.read().unwrap();
            extensions_map
                .values()
                .filter(|ext| ext.manifest.contains_scope(scope))
                .cloned()
                .collect()
        };
        ExtensionGroup {
            extensions,
            scope,
            inner: Arc::clone(&self.inner),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn inspect_extension_package(
        &self,
        ext_path: &Path,
    ) -> Result<InspectedPackage, ExtensionError> {
        let keys = self.remote.list_registry_keys()?;
        let inspected = Extension::inspect_package(ext_path, &self.tmp_dir, &keys)?;
        if !inspected.manifest.icon.is_empty() {
            self.config.lock().unwrap().inspected_icons.insert(
                inspected.manifest.package_name.clone(),
                inspected.manifest.icon.clone(),
            );
            self.icon_resolver.clear_failed_urls();
        }
        Ok(inspected)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_registry_key(&self, registry_url: &str) -> Result<(), ExtensionError> {
        self.remote.remove_registry_key(registry_url)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_fetching_remote_manifests(&self) -> bool {
        self.fetching_registries_count.load(Ordering::Acquire) > 0
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn fetch_remote_manifests(
        &self,
        registries: HashSet<String>,
    ) -> Result<(), ExtensionError> {
        let _guard = RegistryFetchGuard::enter(self);
        let manifests = self.remote.get_extension_manifest(&registries).await?;
        self.set_remote_manifests(manifests);
        self.check_for_updates();
        self.on_remote_manifests_updated.emit(());
        Ok(())
    }
}

impl types::plugin::Plugin for ExtensionHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    fn init(context: &types::plugin::PluginContext) -> Arc<Self> {
        let handler = ExtensionHandler::new(
            context.data_dir.join("extensions"),
            context.tmp_dir.clone(),
            context.cache_dir.clone(),
        );
        Arc::new(handler)
    }
}
