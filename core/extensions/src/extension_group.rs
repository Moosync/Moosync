use std::{collections::HashSet, future::Future, pin::Pin, sync::Arc};

use extensions_proto::moosync::types::ExtensionProviderScope;
use futures::{Stream, StreamExt, stream::FuturesUnordered};
use tokio::sync::Notify;
use tracing::Instrument;
use types::{prelude::ScopeListExt, subscription::CancelHandle};

use crate::{
    ext_runner::ExtensionHandlerInner,
    extension::{Extension, ExtensionGroupExt},
};

pub struct ExtensionGroup {
    pub(crate) extensions: Vec<Arc<Extension>>,
    pub(crate) scope: ExtensionProviderScope,
    pub(crate) inner: Arc<ExtensionHandlerInner>,
}

type LoadingFuture = Pin<Box<dyn Future<Output = Arc<Extension>> + Send>>;

struct ExtensionStreamState<F, Fut> {
    futures: FuturesUnordered<Fut>,
    loading_futures: FuturesUnordered<LoadingFuture>,
    seen: HashSet<String>,
    notify: Arc<Notify>,
    _cancel: CancelHandle,
    inner: Arc<ExtensionHandlerInner>,
    f: F,
}

impl ExtensionGroup {
    #[tracing::instrument(level = "debug", skip_all)]
    fn queue_extension<F, Fut>(
        ext: Arc<Extension>,
        f: &F,
        futures: &mut FuturesUnordered<Fut>,
        loading_futures: &mut FuturesUnordered<LoadingFuture>,
    ) where
        F: Fn(Arc<Extension>) -> Fut + Send + Sync,
    {
        if ext.is_context_settled() {
            futures.push(f(ext));
        } else {
            loading_futures.push(Box::pin(
                async move {
                    let _ = ext.wait_context().await;
                    ext
                }
                .in_current_span(),
            ));
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn enqueue_unseen<F, Fut>(
        state: &mut ExtensionStreamState<F, Fut>,
        scope: ExtensionProviderScope,
    ) where
        F: Fn(Arc<Extension>) -> Fut + Send + Sync,
    {
        for ext in state.inner.matching_unseen(scope, &mut state.seen) {
            Self::queue_extension(
                ext,
                &state.f,
                &mut state.futures,
                &mut state.loading_futures,
            );
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn next_item<F, Fut, R>(
        mut state: ExtensionStreamState<F, Fut>,
        scope: ExtensionProviderScope,
    ) -> Option<(R, ExtensionStreamState<F, Fut>)>
    where
        F: Fn(Arc<Extension>) -> Fut + Send + Sync,
        Fut: Future<Output = R> + Send,
        R: Send,
    {
        while !state.futures.is_empty()
            || !state.loading_futures.is_empty()
            || state.inner.has_pending_unsigned()
        {
            let notify = Arc::clone(&state.notify);
            let notified = notify.notified();
            Self::enqueue_unseen(&mut state, scope);

            tokio::select! {
                Some(item) = state.futures.next(), if !state.futures.is_empty() => {
                    return Some((item, state));
                }
                Some(ext) = state.loading_futures.next(), if !state.loading_futures.is_empty() => {
                    state.futures.push((state.f)(ext));
                }
                _ = notified, if state.inner.has_pending_unsigned() => {
                    Self::enqueue_unseen(&mut state, scope);
                }
            }
        }
        None
    }

    /// Resolves a single extension by package name within this scope, waiting
    /// for pending unsigned approval and extension loading if needed.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn get(&self, package_name: &str) -> Option<Arc<Extension>> {
        if let Some(ext) = self
            .extensions
            .iter()
            .find(|ext| ext.get_package_name() == package_name)
        {
            let _ = ext.wait_context().await;
            return Some(Arc::clone(ext));
        }

        if !self
            .inner
            .has_pending_unsigned_with_scope(package_name, self.scope)
        {
            return None;
        }

        let notify = Arc::new(Notify::new());
        let _cancel = self.inner.on_pending_changed.listen({
            let notify = Arc::clone(&notify);
            move |_| notify.notify_one()
        });

        loop {
            let notified = notify.notified();
            if let Ok(ext) = self.inner.get_extension(package_name)
                && ext.manifest.contains_scope(self.scope)
            {
                let _ = ext.wait_context().await;
                return Some(ext);
            }
            if !self
                .inner
                .has_pending_unsigned_with_scope(package_name, self.scope)
            {
                return None;
            }
            notified.await;
        }
    }
}

impl ExtensionGroupExt for ExtensionGroup {
    #[tracing::instrument(level = "debug", skip_all)]
    fn with<'a, F, Fut, R>(&'a self, f: F) -> Pin<Box<dyn Stream<Item = R> + Send + 'a>>
    where
        F: Fn(Arc<Extension>) -> Fut + Send + Sync + 'a,
        Fut: Future<Output = R> + Send + 'a,
        R: Send + 'a,
    {
        let mut futures = FuturesUnordered::new();
        let mut loading_futures = FuturesUnordered::new();
        for ext in &self.extensions {
            Self::queue_extension(Arc::clone(ext), &f, &mut futures, &mut loading_futures);
        }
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
            loading_futures,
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
