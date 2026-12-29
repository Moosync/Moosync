use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

use songs_proto::moosync::types::{PlaybackUrl, Song};
use types::prelude::SongsExt;

use crate::{autoplay::AutoplayHandler, mux_player::MuxPlayer, player_data_state::PlayerDataState};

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

pub(crate) struct PrefetchHandler {
    player_data: PlayerDataState,
    autoplay: AutoplayHandler,
    failures: PrefetchFailureTracker,
}

impl PrefetchHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(player_data: PlayerDataState, autoplay: AutoplayHandler) -> Self {
        Self {
            player_data,
            autoplay,
            failures: PrefetchFailureTracker::default(),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn song_provider(song: &Song) -> Option<&str> {
        song.song
            .as_ref()
            .and_then(|s| s.extension.as_deref())
            .filter(|ext| !ext.is_empty())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn reset_for_song(&self, song: &Song) {
        if let Some(provider) = Self::song_provider(song) {
            self.failures.reset(provider);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn collect_upcoming_songs(&self) -> Vec<Song> {
        let queue_songs = self.player_data.upcoming_songs_to_prefetch();
        let autoplay_songs = self.autoplay.upcoming_songs_to_prefetch();
        let max_len = queue_songs.len().max(autoplay_songs.len());
        let mut queue_iter = queue_songs.into_iter();
        let mut autoplay_iter = autoplay_songs.into_iter();
        let mut seen = HashSet::new();
        let mut combined = Vec::with_capacity(max_len * 2);

        for _ in 0..max_len {
            if let Some(song) = queue_iter.next() {
                Self::push_unique(&mut combined, &mut seen, song);
            }
            if let Some(song) = autoplay_iter.next() {
                Self::push_unique(&mut combined, &mut seen, song);
            }
        }
        combined
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn push_unique(combined: &mut Vec<Song>, seen: &mut HashSet<String>, song: Song) {
        let Some(song_id) = song.get_id().map(|id| id.into_owned()) else {
            combined.push(song);
            return;
        };
        if seen.insert(song_id) {
            combined.push(song);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn prefetch_upcoming(&self, player: &MuxPlayer) {
        let resolver = player.get_resolver();
        if resolver.is_resolving_active() {
            return;
        }
        for song in self.collect_upcoming_songs() {
            if resolver.is_resolving_active() {
                return;
            }
            self.prefetch_song(player, &song).await;
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn resolve_for_prefetch(
        &self,
        player: &MuxPlayer,
        song: &Song,
    ) -> Result<Option<PlaybackUrl>, ()> {
        if player.has_playable_existing_src(song).await {
            return Ok(None);
        }
        let provider = Self::song_provider(song);
        if let Some(provider) = provider
            && self.failures.is_blocked(provider)
        {
            return Err(());
        }
        let details = match player.resolve_song_for_prefetch(song).await {
            Ok(details) => details,
            Err(_) => {
                if let Some(provider) = provider {
                    self.failures.record_failure(provider);
                }
                return Err(());
            }
        };
        if let Some(provider) = provider {
            self.failures.reset(provider);
        }
        let Some(new_pb) = details.playback_url.filter(|pb| !pb.url.is_empty()) else {
            return Ok(None);
        };
        if let Some(song_id) = song.get_id() {
            self.player_data
                .update_prefetched_playback_url(song_id.as_ref(), new_pb.clone());
            self.autoplay
                .update_prefetched_playback_url(song_id.as_ref(), new_pb.clone());
        }
        Ok(Some(new_pb))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) async fn prefetch_song(
        &self,
        player: &MuxPlayer,
        song: &Song,
    ) -> Option<PlaybackUrl> {
        self.resolve_for_prefetch(player, song).await.ok().flatten()
    }
}

#[cfg(test)]
impl PrefetchHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn is_blocked(&self, song: &Song) -> bool {
        Self::song_provider(song).is_some_and(|provider| self.failures.is_blocked(provider))
    }
}
