use std::error::Error;

use async_trait::async_trait;

use super::Hook;
use crate::StateManager;

/// Starts LAN sync once the app is up (so it never slows down launch) and
/// closes its sockets on exit.
pub struct LanSyncHook;

impl Default for LanSyncHook {
    #[tracing::instrument(level = "debug", skip_all)]
    fn default() -> Self { Self::new() }
}

impl LanSyncHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self { Self }
}

#[async_trait]
impl Hook for LanSyncHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_delayed_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        state_manager.get_lan_sync().initialize().await;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_exit(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        state_manager.get_lan_sync().stop();
        Ok(())
    }
}
