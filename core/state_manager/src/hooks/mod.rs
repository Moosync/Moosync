use std::error::Error;

use async_trait::async_trait;

use crate::StateManager;

pub mod analytics;
pub mod cover_art;
pub mod default_extensions;
pub mod extensions;
pub mod lan_sync;
pub mod mpris;
pub mod oauth;
pub mod player;
pub mod registries;
pub mod scanner;
pub mod scrobble;
pub mod updater;

#[cfg(test)]
mod analytics_test;
#[cfg(test)]
mod cover_art_integration_test;
#[cfg(test)]
mod cover_art_test;
#[cfg(test)]
mod default_extensions_test;
#[cfg(test)]
mod extensions_test;
#[cfg(test)]
mod lan_sync_test;
#[cfg(test)]
mod mod_test;
#[cfg(test)]
mod mpris_test;
#[cfg(test)]
mod oauth_test;
#[cfg(test)]
mod player_test;
#[cfg(test)]
mod registries_test;
#[cfg(test)]
mod scrobble_test;
#[cfg(test)]
mod updater_test;

#[async_trait]
pub trait Hook: Send + Sync {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_startup(
        &self,
        _state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_delayed_startup(
        &self,
        _state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_exit(
        &self,
        _state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        Ok(())
    }
}
