use std::{
    collections::{HashMap, HashSet},
    env,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};

use extensions_proto::moosync::types::{ExtensionManifest, ExtensionRegistryManifest};
use futures::StreamExt;
use prost::Message;
use sha2::{Digest, Sha256};
use tokio::{fs::File, io::AsyncWriteExt};

use crate::{
    errors::ExtensionError,
    icon::resolve_remote_icon_url,
    platform::select_compatible_build,
    signing::{KeyStoreOutcome, RegistryKeyStorage, store_registry_key_checked},
};

pub const DEFAULT_EXTENSION_REGISTRY: &str =
    "https://github.com/Moosync/moosync-exts/releases/latest/download/manifest.pb";

#[tracing::instrument(level = "debug", skip_all)]
fn ensure_success_response(
    response: reqwest::Response,
) -> Result<reqwest::Response, ExtensionError> {
    if response.status().is_success() {
        return Ok(response);
    }
    let url = response.url().to_string();
    let response = response.error_for_status()?;
    Err(ExtensionError::HttpStatus {
        status: response.status().as_u16(),
        url,
    })
}

pub struct RemoteExtensions {
    tmp_dir: PathBuf,
    client: reqwest::Client,
    key_storage: Arc<OnceLock<Arc<dyn RegistryKeyStorage>>>,
    registry_urls: Mutex<HashMap<String, String>>,
    key_changed_registries: Mutex<HashSet<String>>,
}

impl RemoteExtensions {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(tmp_dir: PathBuf) -> Self {
        Self {
            tmp_dir,
            client: reqwest::Client::new(),
            key_storage: Arc::new(OnceLock::new()),
            registry_urls: Mutex::new(HashMap::new()),
            key_changed_registries: Mutex::new(HashSet::new()),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn set_key_storage(&self, storage: Arc<dyn RegistryKeyStorage>) {
        let _ = self.key_storage.set(storage);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn list_registry_keys(&self) -> Result<Vec<Vec<u8>>, ExtensionError> {
        match self.key_storage.get() {
            Some(storage) => storage.list_registry_keys(),
            None => Ok(Vec::new()),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn remove_registry_key(&self, registry_url: &str) -> Result<(), ExtensionError> {
        self.key_changed_registries
            .lock()
            .unwrap()
            .remove(registry_url);
        if let Some(storage) = self.key_storage.get() {
            storage.remove_registry_key(registry_url)?;
        }
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn has_fetched_official_registry(&self) -> bool {
        self.registry_urls
            .lock()
            .unwrap()
            .values()
            .any(|url| url == DEFAULT_EXTENSION_REGISTRY)
    }

    /// Whether `manifest` came from Moosync's own registry.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn is_official(&self, manifest: &ExtensionManifest) -> bool {
        let Some(registry_name) = manifest.registry.as_deref() else {
            return false;
        };
        self.registry_urls
            .lock()
            .unwrap()
            .get(registry_name)
            .is_some_and(|url| url == DEFAULT_EXTENSION_REGISTRY)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn get_registry_key(&self, registry_name: &str) -> Result<Option<Vec<u8>>, ExtensionError> {
        let url = self
            .registry_urls
            .lock()
            .unwrap()
            .get(registry_name)
            .cloned()
            .unwrap_or_else(|| registry_name.to_string());
        if self.key_changed_registries.lock().unwrap().contains(&url) {
            return Err(ExtensionError::InvalidSignature(format!(
                "Registry public key changed for {url}; remove and re-add the registry to trust the new key"
            )));
        }
        let Some(storage) = self.key_storage.get() else {
            return Ok(None);
        };
        storage.get_registry_key(&url)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get_extension_manifest(
        &self,
        registries: &HashSet<String>,
    ) -> Result<Vec<ExtensionManifest>, ExtensionError> {
        tracing::info!(
            "Getting extension manifests from registries: {:?}",
            registries
        );
        let mut ret = Vec::new();

        for registry_url in registries {
            match self.fetch_registry(&self.client, registry_url).await {
                Ok(manifests) => {
                    ret.extend(manifests);
                }
                Err(err) => {
                    tracing::error!(
                        "Failed to fetch extension manifest from registry {}: {:?}",
                        registry_url,
                        err
                    );
                }
            }
        }

        Ok(ret)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_registry(
        &self,
        client: &reqwest::Client,
        registry_url: &str,
    ) -> Result<Vec<ExtensionManifest>, ExtensionError> {
        let res = ensure_success_response(
            client
                .get(registry_url)
                .header(
                    "User-Agent",
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/58.0.3029.110 Safari/537.3",
                )
                .header("Accept", "application/x-protobuf, application/octet-stream, */*")
                .send()
                .await?,
        )?;

        let bytes = res.bytes().await?;
        let parsed = ExtensionRegistryManifest::decode(bytes)?;

        let registry_name = parsed.name;
        self.registry_urls
            .lock()
            .unwrap()
            .insert(registry_name.clone(), registry_url.to_string());

        if let Some(public_key) = parsed.public_key
            && !public_key.is_empty()
            && let Some(storage) = self.key_storage.get()
        {
            match store_registry_key_checked(storage.as_ref(), registry_url, &public_key) {
                Ok(KeyStoreOutcome::Changed {
                    old_fingerprint,
                    new_fingerprint,
                }) => {
                    tracing::error!(
                        "Registry {} ({}) public key changed ({} -> {}); refusing extensions until registry is removed and re-added",
                        registry_name,
                        registry_url,
                        old_fingerprint,
                        new_fingerprint
                    );
                    self.key_changed_registries
                        .lock()
                        .unwrap()
                        .insert(registry_url.to_string());
                }
                Ok(_) => {
                    self.key_changed_registries
                        .lock()
                        .unwrap()
                        .remove(registry_url);
                }
                Err(err) => {
                    tracing::error!(
                        "Failed to store OpenPGP public key for registry {}: {:?}",
                        registry_url,
                        err
                    );
                }
            }
        }

        let base_url = if let Some(idx) = registry_url.rfind('/') {
            &registry_url[..=idx]
        } else {
            registry_url
        };

        let mut list = Vec::new();
        for mut item in parsed.extensions {
            if !item.version.is_empty() && !item.package_name.is_empty() {
                for build in &mut item.builds {
                    if let Some(url) = build.url.as_ref()
                        && !url.is_empty()
                        && !url.starts_with("http://")
                        && !url.starts_with("https://")
                    {
                        build.url = Some(format!("{}{}", base_url, url.trim_start_matches('/')));
                    }
                }
                item.icon = resolve_remote_icon_url(registry_url, base_url, &item.icon);

                if item.registry.is_none() || item.registry.as_deref() == Some("") {
                    item.registry = Some(registry_name.clone());
                }

                match select_compatible_build(
                    &item.builds,
                    env::consts::OS,
                    env::consts::ARCH,
                    &item.package_name,
                ) {
                    Ok(Some(matched)) => {
                        item.builds = vec![matched.clone()];
                        list.push(item);
                    }
                    Ok(None) => {
                        tracing::debug!(
                            "Skipping {} — no compatible build for {}/{}",
                            item.package_name,
                            env::consts::OS,
                            env::consts::ARCH
                        );
                    }
                    Err(err) => {
                        tracing::error!(
                            "Skipping {} due to invalid platform metadata: {:?}",
                            item.package_name,
                            err
                        );
                    }
                }
            }
        }

        Ok(list)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn download_extension(
        &self,
        ext_manifest: ExtensionManifest,
    ) -> Result<PathBuf, ExtensionError> {
        self.download_extension_with_progress(ext_manifest, |_| {})
            .await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn download_extension_with_progress<F>(
        &self,
        ext_manifest: ExtensionManifest,
        mut on_progress: F,
    ) -> Result<PathBuf, ExtensionError>
    where
        F: FnMut(Option<f32>) + Send,
    {
        let matched_build = select_compatible_build(
            &ext_manifest.builds,
            env::consts::OS,
            env::consts::ARCH,
            &ext_manifest.package_name,
        )?
        .ok_or_else(|| ExtensionError::IncompatiblePlatform {
            package_name: ext_manifest.package_name.clone(),
            host_os: env::consts::OS.to_string(),
            host_arch: env::consts::ARCH.to_string(),
        })?;
        let parsed_url = matched_build
            .url
            .as_deref()
            .filter(|url| !url.is_empty())
            .ok_or(ExtensionError::InvalidResponse)?;
        let expected_sha256 = matched_build.sha256.clone();
        let file_path = self.tmp_dir.join(format!(
            "{}-{}.msox",
            ext_manifest.package_name,
            uuid::Uuid::new_v4()
        ));

        tracing::info!("parsed url {}. Saving at {:?}", parsed_url, file_path);

        let response = ensure_success_response(self.client.get(parsed_url).send().await?)?;
        let total_bytes = response.content_length().filter(|&len| len > 0);
        if total_bytes.is_some() {
            on_progress(Some(0.0));
        }
        let mut stream = response.bytes_stream();
        let mut file = File::create(file_path.clone()).await?;
        let mut hasher = Sha256::new();
        let mut downloaded_bytes: u64 = 0;
        let mut last_percent: Option<u64> = total_bytes.map(|_| 0);

        while let Some(chunk_result) = stream.next().await {
            let chunk = chunk_result?;
            hasher.update(&chunk);
            file.write_all(&chunk).await?;
            downloaded_bytes += chunk.len() as u64;
            if let Some(total) = total_bytes {
                let percent = ((downloaded_bytes * 100) / total).min(100);
                if last_percent != Some(percent) {
                    last_percent = Some(percent);
                    on_progress(Some(
                        (downloaded_bytes as f32 / total as f32).clamp(0.0, 1.0),
                    ));
                }
            }
        }
        file.flush().await?;

        let actual_sha256 = hex::encode(hasher.finalize());
        if let Some(expected_sha256) = expected_sha256.as_ref()
            && !expected_sha256.is_empty()
            && actual_sha256 != expected_sha256.to_lowercase()
        {
            let _ = tokio::fs::remove_file(&file_path).await;
            return Err(ExtensionError::HashMismatch {
                expected: expected_sha256.clone(),
                actual: actual_sha256,
            });
        }

        tracing::info!("Wrote file");

        Ok(file_path)
    }
}
