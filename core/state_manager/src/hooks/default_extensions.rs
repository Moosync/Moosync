use std::{
    collections::HashSet,
    error::Error,
    sync::{Arc, LazyLock},
    time::Duration,
};

use async_trait::async_trait;
use extensions::{DEFAULT_EXTENSION_REGISTRY, ExtensionError, ExtensionInfo};
use futures::FutureExt;
use preferences::keys::{
    EXTENSION_REGISTRIES, PLAYLIST_CACHE_EXTENSION_PROVISIONED, PreferenceItemExt,
    RECOMMENDATION_EXTENSION_PROVISIONED,
};
use preferences_proto::moosync::types::{PreferenceItem, PreferenceValue, preference_value::Value};
use recommendations::TASTE_EXPLORER_PACKAGE;
use tokio::{sync::Notify, time::sleep};
use tracing::Instrument;

use super::Hook;
use crate::{StateManager, playlist_cache::PLAYLIST_CACHE_PACKAGE};

const FIRST_RETRY_DELAY: Duration = Duration::from_secs(15);
const MAX_RETRY_DELAY: Duration = Duration::from_secs(15 * 60);

/// An extension that Moosync downloads by itself because it provides one of
/// Moosync's own features.
pub(crate) struct DefaultExtension {
    pub(crate) package_name: &'static str,
    /// Remembers that the extension was installed on this device before.
    pub(crate) provisioned: &'static LazyLock<PreferenceItem>,
}

/// Generates all recommendations.
pub(crate) const TASTE_EXPLORER: DefaultExtension = DefaultExtension {
    package_name: TASTE_EXPLORER_PACKAGE,
    provisioned: &RECOMMENDATION_EXTENSION_PROVISIONED,
};

/// Caches the songs of a playlist.
pub(crate) const PLAYLIST_CACHE: DefaultExtension = DefaultExtension {
    package_name: PLAYLIST_CACHE_PACKAGE,
    provisioned: &PLAYLIST_CACHE_EXTENSION_PROVISIONED,
};

const DEFAULT_EXTENSIONS: [DefaultExtension; 2] = [TASTE_EXPLORER, PLAYLIST_CACHE];

/// What is left to do to have a default extension on this device. Ordered by
/// urgency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ProvisionStatus {
    /// It is installed, or the user removed it on purpose.
    Done,
    /// Nothing to do until the available or installed extensions change.
    Waiting,
    /// The registry or the download was not reachable, or another install of it
    /// is still running.
    Retry,
}

/// Downloads each default extension once per device. An extension is not
/// installed again after the user removed it.
pub struct DefaultExtensionsHook;

impl Default for DefaultExtensionsHook {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl DefaultExtensionsHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self }

    #[tracing::instrument(level = "debug", skip_all)]
    fn mark_provisioned(state_manager: &StateManager, extension: &DefaultExtension) {
        let mut preference = PreferenceItem::clone(extension.provisioned);
        preference.value = Some(PreferenceValue {
            value: Some(Value::BoolValue(true)),
        });
        if let Err(error) = state_manager.get_preference_config().save(preference) {
            tracing::error!(
                "Failed to remember that {} was installed: {:?}",
                extension.package_name,
                error
            );
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn provision(
        state_manager: &StateManager,
        extension: &DefaultExtension,
    ) -> ProvisionStatus {
        let package_name = extension.package_name;
        let provisioned = state_manager
            .get_preference_config()
            .load(extension.provisioned)
            .value::<bool>()
            .unwrap_or(false);
        if provisioned {
            return ProvisionStatus::Done;
        }

        let extensions = state_manager.get_extension_handler();
        extensions.wait_for_discovery().await;
        if extensions.get_extension(package_name).is_ok() {
            Self::mark_provisioned(state_manager, extension);
            return ProvisionStatus::Done;
        }
        let awaits_approval = extensions
            .get_pending_unsigned_extensions()
            .iter()
            .any(|pending| pending.manifest.package_name == package_name);
        let is_installing = extensions.get_install_progress().contains_key(package_name);
        if awaits_approval {
            return ProvisionStatus::Waiting;
        }
        if is_installing {
            return ProvisionStatus::Retry;
        }
        let Some(manifest) = extensions.get_official_remote_extension(package_name) else {
            if extensions.has_fetched_official_registry() {
                tracing::warn!("The extension registry does not offer {}", package_name);
                return ProvisionStatus::Waiting;
            }
            if !Self::registries(state_manager).contains(DEFAULT_EXTENSION_REGISTRY) {
                return ProvisionStatus::Waiting;
            }
            return ProvisionStatus::Retry;
        };

        match extensions
            .install_extension(ExtensionInfo::Remote(manifest))
            .await
        {
            Ok(()) | Err(ExtensionError::DuplicateExtension(_)) => {
                Self::mark_provisioned(state_manager, extension);
                ProvisionStatus::Done
            }
            Err(error) => {
                tracing::error!("Failed to install {}: {:?}", package_name, error);
                ProvisionStatus::Retry
            }
        }
    }

    /// Works through all default extensions and returns the most urgent status.
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn provision_all(state_manager: &StateManager) -> ProvisionStatus {
        let mut status = ProvisionStatus::Done;
        for extension in &DEFAULT_EXTENSIONS {
            status = status.max(Self::provision(state_manager, extension).await);
        }
        status
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn registries(state_manager: &StateManager) -> HashSet<String> {
        state_manager
            .get_preference_config()
            .load(&EXTENSION_REGISTRIES)
            .value::<Vec<String>>()
            .unwrap_or_default()
            .into_iter()
            .collect()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn refresh_registries(state_manager: &StateManager) {
        let registries = Self::registries(state_manager);
        if let Err(error) = state_manager
            .get_extension_handler()
            .fetch_remote_manifests(registries)
            .await
        {
            tracing::error!("Failed to fetch extension registries: {:?}", error);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn provision_until_done(state_manager: StateManager) {
        let changed = Arc::new(Notify::new());
        let extensions = state_manager.get_extension_handler();
        let notify_registries = Arc::clone(&changed);
        let registries_listener = extensions
            .on_remote_manifests_updated
            .listen(move |_| notify_registries.notify_one());
        let notify_extensions = Arc::clone(&changed);
        let extensions_listener = extensions
            .on_extensions_updated
            .listen(move |_| notify_extensions.notify_one());

        let mut delay = FIRST_RETRY_DELAY;
        loop {
            match Self::provision_all(&state_manager).await {
                ProvisionStatus::Done => break,
                ProvisionStatus::Waiting => changed.notified().await,
                ProvisionStatus::Retry => {
                    tokio::select! {
                        _ = changed.notified() => {}
                        _ = sleep(delay) => {
                            delay = (delay * 2).min(MAX_RETRY_DELAY);
                            Self::refresh_registries(&state_manager).await;
                            // The refresh itself is no reason for another attempt.
                            let _ = changed.notified().now_or_never();
                        }
                    }
                }
            }
        }
        registries_listener.cancel();
        extensions_listener.cancel();
    }
}

#[async_trait]
impl Hook for DefaultExtensionsHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        tokio::spawn(Self::provision_until_done(state_manager.clone()).in_current_span());
        Ok(())
    }
}
