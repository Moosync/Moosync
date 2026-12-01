use std::{collections::HashSet, pin::Pin, sync::Arc};

use extensions_proto::moosync::types::ExtensionProviderScope;
use futures::{Stream, StreamExt, stream::FuturesUnordered};
use tokio::sync::Notify;
use types::subscription::CancelHandle;

use crate::{
    ext_runner::ExtensionHandlerInner,
    extension::{Extension, ExtensionGroupExt},
};

pub struct ExtensionGroup {
    pub(crate) extensions: Vec<Arc<Extension>>,
    pub(crate) scope: ExtensionProviderScope,
    pub(crate) inner: Arc<ExtensionHandlerInner>,
}

struct ExtensionStreamState<F, Fut> {
    futures: FuturesUnordered<Fut>,
    seen: HashSet<String>,
    notify: Arc<Notify>,
    _cancel: CancelHandle,
    inner: Arc<ExtensionHandlerInner>,
    f: F,
}

impl ExtensionGroup {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn next_item<F, Fut, R>(
        mut state: ExtensionStreamState<F, Fut>,
        scope: ExtensionProviderScope,
    ) -> Option<(R, ExtensionStreamState<F, Fut>)>
    where
        F: Fn(Arc<Extension>) -> Fut + Send + Sync,
        Fut: std::future::Future<Output = R> + Send,
        R: Send,
    {
        while !state.futures.is_empty() || state.inner.has_pending_unsigned() {
            let notify = Arc::clone(&state.notify);
            let notified = notify.notified();
            for ext in state.inner.matching_unseen(scope, &mut state.seen) {
                state.futures.push((state.f)(ext));
            }

            tokio::select! {
                Some(item) = state.futures.next(), if !state.futures.is_empty() => {
                    return Some((item, state));
                }
                _ = notified, if state.inner.has_pending_unsigned() => {
                    for ext in state.inner.matching_unseen(scope, &mut state.seen) {
                        state.futures.push((state.f)(ext));
                    }
                }
            }
        }
        None
    }
}

impl ExtensionGroupExt for ExtensionGroup {
    #[tracing::instrument(level = "debug", skip_all)]
    fn with<'a, F, Fut, R>(&'a self, f: F) -> Pin<Box<dyn Stream<Item = R> + Send + 'a>>
    where
        F: Fn(Arc<Extension>) -> Fut + Send + Sync + 'a,
        Fut: std::future::Future<Output = R> + Send + 'a,
        R: Send + 'a,
    {
        let futures: FuturesUnordered<Fut> = self
            .extensions
            .iter()
            .map(|ext| f(Arc::clone(ext)))
            .collect();
        let seen: HashSet<String> = self
            .extensions
            .iter()
            .map(|ext| ext.get_package_name().to_string())
            .collect();

        let notify = Arc::new(Notify::new());
        let cancel = self.inner.on_pending_changed.listen({
            let notify = Arc::clone(&notify);
            move |_| notify.notify_one()
        });

        let state = ExtensionStreamState {
            futures,
            seen,
            notify,
            _cancel: cancel,
            inner: Arc::clone(&self.inner),
            f,
        };
        let scope = self.scope;
        Box::pin(futures::stream::unfold(state, move |state| {
            Self::next_item(state, scope)
        }))
    }
}
