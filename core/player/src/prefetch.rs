use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use songs_proto::moosync::types::{PlaybackUrl, Song};
use types::{prelude::SongsExt, subscription::SubscriberList};

use crate::{
    mux_player::playback_url_from_response,
    player_data_state::PlayerDataState,
    source::{SourceResolverHolder, get_valid_src},
};

const MAX_PREFETCH_FAILURES: u32 = 2;

#[derive(Default)]
struct PrefetchFailureTracker {
    failures: Mutex<HashMap<String, u32>>,
}

impl PrefetchFailureTracker {
    #[tracing::instrument(level = "debug", skip_all)]
    fn is_blocked(&self, provider: &str) -> bool {
        let failures = self.failures.lock().unwrap();
        failures.get(provider).copied().unwrap_or(0) >= MAX_PREFETCH_FAILURES
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn record_failure(&self, provider: &str) {
        let mut failures = self.failures.lock().unwrap();
        let count = failures.entry(provider.to_string()).or_insert(0);
        *count = count.saturating_add(1);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn reset(&self, provider: &str) { self.failures.lock().unwrap().remove(provider); }
}

struct PrefetchingGuard {
    song_id: String,
    active_ids: Arc<Mutex<HashSet<String>>>,
    on_changed: SubscriberList<HashSet<String>>,
}

impl PrefetchingGuard {
    #[tracing::instrument(level = "debug", skip_all)]
    fn enter(
        song_id: String,
        active_ids: &Arc<Mutex<HashSet<String>>>,
        on_changed: &SubscriberList<HashSet<String>>,
    ) -> Self {
        let snapshot = {
            let mut guard = active_ids.lock().unwrap();
            guard.insert(song_id.clone());
            guard.clone()
        };
        on_changed.emit(snapshot);
        Self {
            song_id,
            active_ids: Arc::clone(active_ids),
            on_changed: on_changed.clone(),
        }
    }
}

impl Drop for PrefetchingGuard {
    fn drop(&mut self) {
        let snapshot = {
            let mut guard = self.active_ids.lock().unwrap();
            guard.remove(&self.song_id);
            guard.clone()
        };
        self.on_changed.emit(snapshot);
    }
}

pub(crate) struct PrefetchHandler {
    player_data: PlayerDataState,
    failures: PrefetchFailureTracker,
    prefetching_song_ids: Arc<Mutex<HashSet<String>>>,
    pub(crate) on_prefetching_changed: SubscriberList<HashSet<String>>,
}

impl PrefetchHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(player_data: PlayerDataState) -> Self {
        Self {
            player_data,
            failures: PrefetchFailureTracker::default(),
            prefetching_song_ids: Arc::new(Mutex::new(HashSet::new())),
            on_prefetching_changed: SubscriberList::new(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn get_prefetching_song_ids(&self) -> HashSet<String> {
        self.prefetching_song_ids.lock().unwrap().clone()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn song_provider(song: &Song) -> Option<&str> {
        song.song
            .as_ref()
            .and_then(|s| s.extension.as_deref())
            .filter(|ext| !ext.is_empty())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn is_blocked(&self, song: &Song) -> bool {
        Self::song_provider(song).is_some_and(|provider| self.failures.is_blocked(provider))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn reset_for_song(&self, song: &Song) {
        if let Some(provider) = Self::song_provider(song) {
            self.failures.reset(provider);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn prefetch_upcoming(&self, resolver: &SourceResolverHolder) {
        if resolver.is_resolving_active() {
            return;
        }
        for song in self.player_data.upcoming_songs_to_prefetch() {
            if resolver.is_resolving_active() {
                return;
            }
            self.prefetch_song(resolver, &song).await;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn prefetch_song(
        &self,
        resolver: &SourceResolverHolder,
        song: &Song,
    ) -> Option<PlaybackUrl> {
        if get_valid_src(song).is_ok() {
            return None;
        }
        let provider = Self::song_provider(song);
        if let Some(provider) = provider
            && self.failures.is_blocked(provider)
        {
            return None;
        }
        let _guard = song.get_id().map(|id| {
            PrefetchingGuard::enter(
                id.into_owned(),
                &self.prefetching_song_ids,
                &self.on_prefetching_changed,
            )
        });
        let resp = match resolver.resolve(song, true).await {
            Ok(resp) if !resp.url.is_empty() => resp,
            Ok(_) | Err(_) => {
                if let Some(provider) = provider {
                    self.failures.record_failure(provider);
                }
                return None;
            }
        };
        if let Some(provider) = provider {
            self.failures.reset(provider);
        }
        let new_pb = playback_url_from_response(&resp);
        if let Some(song_id) = song.get_id() {
            self.player_data
                .update_prefetched_playback_url(song_id.as_ref(), new_pb.clone());
        }
        Some(new_pb)
    }
}
