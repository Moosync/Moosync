use std::{error::Error, sync::Mutex};

use async_trait::async_trait;
use lan_sync::LanSyncEvent;
use types::subscription::CancelHandle;

use super::Hook;
use crate::StateManager;

#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn should_invalidate_recommendations(event: &LanSyncEvent) -> bool {
    matches!(event, LanSyncEvent::SyncFinished { received, .. } if *received > 0)
}

/// Starts LAN sync once the app is up (so it never slows down launch) and
/// closes its sockets on exit.
pub struct LanSyncHook {
    event_listener: Mutex<Option<CancelHandle>>,
}

impl Default for LanSyncHook {
    fn default() -> Self { Self::new() }
}

impl LanSyncHook {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new() -> Self {
        Self {
            event_listener: Mutex::new(None),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn subscribe_events(&self, state_manager: &StateManager) {
        let state_manager_events = state_manager.clone();
        let handle = state_manager.get_lan_sync().events().listen(move |event| {
            if should_invalidate_recommendations(&event) {
                state_manager_events
                    .get_recommendation_service()
                    .invalidate_cache();
            }
        });
        let previous = self.event_listener.lock().unwrap().replace(handle);
        if let Some(previous) = previous {
            previous.cancel();
        }
    }
}

#[async_trait]
impl Hook for LanSyncHook {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_delayed_startup(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.subscribe_events(state_manager);
        state_manager.get_lan_sync().initialize().await;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn on_exit(
        &self,
        state_manager: &StateManager,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        if let Some(handle) = self.event_listener.lock().unwrap().take() {
            handle.cancel();
        }
        state_manager.get_lan_sync().stop();
        Ok(())
    }
}
