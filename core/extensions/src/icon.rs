use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    slice::from_ref,
    sync::{Arc, Mutex},
};

use extensions_proto::moosync::types::ExtensionManifest;
use tokio::runtime::Handle;
use tracing::Instrument;
use types::{
    image::{download_and_save_image, find_cached_or_local_path},
    subscription::SubscriberList,
};
use url::Url;

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn is_remote_url(value: &str) -> bool {
    value.starts_with("http://") || value.starts_with("https://")
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn resolve_remote_icon_url(registry_url: &str, base_url: &str, icon: &str) -> String {
    if icon.is_empty() {
        return String::new();
    }
    let registry_parsed = match Url::parse(registry_url) {
        Ok(url) => url,
        Err(error) => {
            tracing::error!("Failed to parse registry URL {}: {:?}", registry_url, error);
            return String::new();
        }
    };
    if is_remote_url(icon) {
        let icon_url = match Url::parse(icon) {
            Ok(url) => url,
            Err(error) => {
                tracing::error!("Failed to parse remote icon URL {}: {:?}", icon, error);
                return String::new();
            }
        };
        if icon_url.origin() == registry_parsed.origin() {
            return icon_url.to_string();
        }
        tracing::warn!(
            "Ignoring cross-origin remote extension icon URL {} for registry {}",
            icon,
            registry_url
        );
        return String::new();
    }

    let base_parsed = match Url::parse(base_url) {
        Ok(url) => url,
        Err(error) => {
            tracing::error!(
                "Failed to parse registry base URL {}: {:?}",
                base_url,
                error
            );
            return String::new();
        }
    };
    let resolved = match base_parsed.join(icon.trim_start_matches('/')) {
        Ok(url) => url,
        Err(error) => {
            tracing::error!(
                "Failed to join remote icon path {} onto base URL {}: {:?}",
                icon,
                base_url,
                error
            );
            return String::new();
        }
    };
    if resolved.origin() == registry_parsed.origin()
        && resolved.as_str().starts_with(base_parsed.as_str())
    {
        return resolved.to_string();
    }
    tracing::warn!(
        "Ignoring remote extension icon path {} escaping base URL {}",
        icon,
        base_url
    );
    String::new()
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn resolve_local_icon_in_dir(base_dir: &Path, icon: &str) -> Option<PathBuf> {
    if icon.is_empty() || is_remote_url(icon) {
        return None;
    }

    let direct_candidate = base_dir.join(icon);
    let candidate = if direct_candidate.is_file() {
        direct_candidate
    } else {
        let file_name = Path::new(icon).file_name()?;
        let fallback = base_dir.join(file_name);
        if fallback.is_file() {
            fallback
        } else {
            return None;
        }
    };

    let canonical_base = match fs::canonicalize(base_dir) {
        Ok(path) => path,
        Err(error) => {
            tracing::error!(
                "Failed to canonicalize icon base dir {:?}: {:?}",
                base_dir,
                error
            );
            return None;
        }
    };
    let canonical_candidate = match fs::canonicalize(&candidate) {
        Ok(path) => path,
        Err(error) => {
            tracing::error!(
                "Failed to canonicalize icon candidate {:?}: {:?}",
                candidate,
                error
            );
            return None;
        }
    };
    if !canonical_candidate.starts_with(&canonical_base) {
        tracing::error!("Rejected icon path outside {:?}: {:?}", base_dir, icon);
        return None;
    }

    Some(canonical_candidate)
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn normalize_manifest_icon(manifest: &mut ExtensionManifest, parent: &Path) {
    if manifest.icon.is_empty() || is_remote_url(&manifest.icon) {
        return;
    }
    if let Some(resolved) = resolve_local_icon_in_dir(parent, &manifest.icon) {
        manifest.icon = resolved.to_string_lossy().to_string();
    } else {
        manifest.icon = parent.join(&manifest.icon).to_string_lossy().to_string();
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn persist_inspected_icon(
    inspect_dir: &Path,
    tmp_dir: &Path,
    package_name: &str,
    icon: &str,
) -> Option<String> {
    let canonical_candidate = resolve_local_icon_in_dir(inspect_dir, icon)?;
    let ext = canonical_candidate
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("png");
    let dest = tmp_dir.join(format!("inspect_icon_{package_name}.{ext}"));
    if let Err(error) = fs::copy(&canonical_candidate, &dest) {
        tracing::error!(
            "Failed to persist inspected icon from {:?} to {:?}: {:?}",
            canonical_candidate,
            dest,
            error
        );
        return None;
    }

    Some(dest.to_string_lossy().to_string())
}

pub(crate) struct ExtensionIconResolver {
    cache_dir: PathBuf,
    in_flight: Arc<Mutex<HashMap<String, HashSet<String>>>>,
    failed_urls: Arc<Mutex<HashSet<String>>>,
    on_icon_loaded: SubscriberList<String>,
}

impl ExtensionIconResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(cache_dir: PathBuf, on_icon_loaded: SubscriberList<String>) -> Self {
        Self {
            cache_dir,
            in_flight: Arc::new(Mutex::new(HashMap::new())),
            failed_urls: Arc::new(Mutex::new(HashSet::new())),
            on_icon_loaded,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn clear_failed_urls(&self) { self.failed_urls.lock().unwrap().clear(); }

    #[tracing::instrument(level = "debug", skip_all)]
    fn resolve_candidate(
        &self,
        icon: Option<&str>,
        extension_dir: Option<&Path>,
    ) -> Option<String> {
        let raw = icon.filter(|value| !value.is_empty())?;
        if is_remote_url(raw) {
            return Some(raw.to_string());
        }
        let path = Path::new(raw);
        if path.is_absolute() {
            return path.is_file().then(|| raw.to_string());
        }
        if let Some(dir) = extension_dir {
            return resolve_local_icon_in_dir(dir, raw)
                .map(|resolved| resolved.to_string_lossy().to_string());
        }
        path.is_file().then(|| raw.to_string())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn resolve(
        &self,
        package_name: &str,
        extension_dir: Option<&Path>,
        manifest_icon: Option<&str>,
    ) -> Option<PathBuf> {
        let candidate = self.resolve_candidate(manifest_icon, extension_dir)?;

        if let Some(cached_or_local) = find_cached_or_local_path(&candidate, &self.cache_dir) {
            return Some(cached_or_local);
        }

        if !is_remote_url(&candidate) {
            return None;
        }

        self.spawn_remote_fetch(package_name, candidate);
        None
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn spawn_remote_fetch(&self, package_name: &str, url: String) {
        if self.failed_urls.lock().unwrap().contains(&url) {
            return;
        }

        let mut in_flight_guard = self.in_flight.lock().unwrap();
        if let Some(waiters) = in_flight_guard.get_mut(&url) {
            waiters.insert(package_name.to_string());
            return;
        }

        let handle = match Handle::try_current() {
            Ok(handle) => handle,
            Err(error) => {
                tracing::debug!(
                    "No Tokio runtime available to download extension icon {}: {:?}",
                    url,
                    error
                );
                return;
            }
        };

        let mut waiters = HashSet::new();
        waiters.insert(package_name.to_string());
        in_flight_guard.insert(url.clone(), waiters);
        drop(in_flight_guard);

        let img_cache_dir = self.cache_dir.join("image_cache");
        let in_flight = Arc::clone(&self.in_flight);
        let failed_urls = Arc::clone(&self.failed_urls);
        let on_icon_loaded = self.on_icon_loaded.clone();

        handle.spawn(
            async move {
                let downloaded = download_and_save_image(from_ref(&url), &img_cache_dir).await;
                let waiters = in_flight.lock().unwrap().remove(&url).unwrap_or_default();
                if downloaded.is_some() {
                    for pkg in waiters {
                        on_icon_loaded.emit(pkg);
                    }
                } else {
                    failed_urls.lock().unwrap().insert(url);
                }
            }
            .in_current_span(),
        );
    }
}
