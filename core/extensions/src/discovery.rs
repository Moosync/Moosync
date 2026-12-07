use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use tokio::sync::Notify;

#[derive(Default)]
pub(crate) struct DiscoveryState {
    discovering: AtomicBool,
    notify: Notify,
}

pub(crate) struct DiscoveryGuard {
    state: Arc<DiscoveryState>,
}

impl Drop for DiscoveryGuard {
    fn drop(&mut self) {
        self.state.discovering.store(false, Ordering::Release);
        self.state.notify.notify_waiters();
    }
}

impl DiscoveryState {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new() -> Self { Self::default() }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn begin(self: &Arc<Self>) -> DiscoveryGuard {
        self.discovering.store(true, Ordering::Release);
        DiscoveryGuard {
            state: Arc::clone(self),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn wait(&self) {
        loop {
            let notified = self.notify.notified();
            if !self.discovering.load(Ordering::Acquire) {
                return;
            }
            notified.await;
        }
    }
}
