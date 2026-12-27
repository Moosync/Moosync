use std::error::Error;

use async_trait::async_trait;
use preferences::keys::{
    AUTO_CHECK_UPDATES, PreferenceItemExt, SKIPPED_UPDATE_VERSION, UPDATE_INCLUDE_PRERELEASES,
};
use tracing::Instrument;

use super::Hook;
use crate::StateManager;

pub struct UpdaterHook;

impl Default for UpdaterHook {
    fn default() -> Self { Self::new() }
}

impl UpdaterHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self }
}

#[async_trait]
impl Hook for UpdaterHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        state_manager
            .get_updater_handler()
            .cleanup_previous_update();
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_delayed_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let updater = state_manager.get_updater_handler();
        if !updater.is_supported() {
            return Ok(());
        }

        let preferences = state_manager.get_preference_config();
        let auto_check = preferences
            .load(&AUTO_CHECK_UPDATES)
            .value::<bool>()
            .unwrap_or(true);
        if !auto_check {
            return Ok(());
        }

        let include_prereleases = preferences
            .load(&UPDATE_INCLUDE_PRERELEASES)
            .value::<bool>()
            .unwrap_or(false);
        let skipped_version = preferences
            .load(&SKIPPED_UPDATE_VERSION)
            .value::<String>()
            .unwrap_or_default();

        let state_manager_clone = state_manager.clone();
        tokio::spawn(
            async move {
                let updater = state_manager_clone.get_updater_handler();
                let skipped = if skipped_version.is_empty() {
                    None
                } else {
                    Some(skipped_version.as_str())
                };
                if let Err(err) = updater
                    .check_for_updates_with_skip(include_prereleases, skipped)
                    .await
                {
                    tracing::error!("Automatic startup update check failed: {:?}", err);
                }
            }
            .in_current_span(),
        );

        Ok(())
    }
}
