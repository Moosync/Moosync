use std::{
    collections::HashSet,
    error::Error,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use extensions_proto::moosync::types::PlaybackDetailsRequestedResponse;
use songs_proto::moosync::types::{InnerSong, PlaybackUrl, Song};
use tokio::sync::Notify;
use types::prelude::SongsExt;

use crate::{
    context::DummyPersistContext,
    player_data_state::PlayerDataState,
    prefetch::PrefetchHandler,
    source::{SourceResolver, SourceResolverHolder},
};

struct MockPrefetchResolver {
    calls: AtomicUsize,
    fail_for: Mutex<HashSet<String>>,
    empty_url: Mutex<bool>,
}

impl MockPrefetchResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(fail_for: &[&str]) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            fail_for: Mutex::new(fail_for.iter().map(|s| (*s).to_string()).collect()),
            empty_url: Mutex::new(false),
        }
    }
}

#[async_trait]
impl SourceResolver for MockPrefetchResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve(
        &self,
        song: &Song,
        _is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let provider = song
            .song
            .as_ref()
            .and_then(|s| s.extension.as_deref())
            .unwrap_or_default();
        if self.fail_for.lock().unwrap().contains(provider) {
            return Err("resolve failed".into());
        }
        let url = if *self.empty_url.lock().unwrap() {
            String::new()
        } else {
            format!(
                "https://example.com/{}.mp3",
                song.get_id().unwrap_or_default()
            )
        };
        Ok(PlaybackDetailsRequestedResponse {
            url,
            ..Default::default()
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_fallback(
        &self,
        _song: &Song,
        _is_prefetch: bool,
    ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
        Err("no fallback".into())
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn make_song(id: &str, provider: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(id.to_string()),
            extension: Some(provider.to_string()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn make_holder(resolver: Arc<MockPrefetchResolver>) -> SourceResolverHolder {
    let holder = SourceResolverHolder::new();
    holder.set_resolver(resolver);
    holder
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_blocks_after_two_failures() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state);
    let resolver = Arc::new(MockPrefetchResolver::new(&["youtube"]));
    let wrapper = make_holder(resolver.clone());
    let yt_song = make_song("yt_1", "youtube");

    let first = prefetch.prefetch_song(&wrapper, &yt_song).await;
    let second = prefetch.prefetch_song(&wrapper, &yt_song).await;
    let third = prefetch.prefetch_song(&wrapper, &yt_song).await;

    assert!(first.is_none());
    assert!(second.is_none());
    assert!(third.is_none());
    assert!(prefetch.is_blocked(&yt_song));
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_resets_after_single_failure_then_success() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state);
    let resolver = Arc::new(MockPrefetchResolver::new(&["youtube"]));
    let wrapper = make_holder(resolver.clone());
    let yt_song = make_song("yt_1", "youtube");

    let _ = prefetch.prefetch_song(&wrapper, &yt_song).await;
    resolver.fail_for.lock().unwrap().clear();
    let recovered = prefetch.prefetch_song(&wrapper, &yt_song).await;
    resolver
        .fail_for
        .lock()
        .unwrap()
        .insert("youtube".to_string());
    let _ = prefetch.prefetch_song(&wrapper, &yt_song).await;

    assert!(recovered.is_some());
    assert!(!prefetch.is_blocked(&yt_song));
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_reset_for_song_unblocks_provider() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state);
    let resolver = Arc::new(MockPrefetchResolver::new(&["youtube"]));
    let wrapper = make_holder(resolver.clone());
    let yt_song = make_song("yt_1", "youtube");

    let _ = prefetch.prefetch_song(&wrapper, &yt_song).await;
    let _ = prefetch.prefetch_song(&wrapper, &yt_song).await;
    prefetch.reset_for_song(&yt_song);
    resolver.fail_for.lock().unwrap().clear();
    let after_reset = prefetch.prefetch_song(&wrapper, &yt_song).await;

    assert!(!prefetch.is_blocked(&yt_song));
    assert!(after_reset.is_some());
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_empty_url_counts_as_failure() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state);
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    *resolver.empty_url.lock().unwrap() = true;
    let wrapper = make_holder(resolver.clone());
    let yt_song = make_song("yt_1", "youtube");

    let first = prefetch.prefetch_song(&wrapper, &yt_song).await;
    let second = prefetch.prefetch_song(&wrapper, &yt_song).await;

    assert!(first.is_none());
    assert!(second.is_none());
    assert!(prefetch.is_blocked(&yt_song));
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_skips_valid_src() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state);
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let wrapper = make_holder(resolver.clone());
    let mut yt_song = make_song("yt_1", "youtube");
    yt_song.song.as_mut().unwrap().playback_url = Some(PlaybackUrl {
        url: "https://example.com/cached.mp3".to_string(),
        ..Default::default()
    });

    let result = prefetch.prefetch_song(&wrapper, &yt_song).await;

    assert!(result.is_none());
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_upcoming_resolves_queued_songs() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let current = make_song("curr", "youtube");
    let next = make_song("next", "youtube");
    state.clear_and_set(vec![current, next]);
    let prefetch = PrefetchHandler::new(state.clone());
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let wrapper = make_holder(resolver.clone());

    prefetch.prefetch_upcoming(&wrapper).await;

    assert!(
        state
            .peek_next_song()
            .and_then(|s| s.song)
            .and_then(|s| s.playback_url)
            .is_some()
    );
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_tracks_active_prefetching_ids() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state);
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let wrapper = make_holder(resolver);
    let yt_song = make_song("yt_active", "youtube");
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen);
    let _handle = prefetch.on_prefetching_changed.listen(move |ids| {
        seen_clone.lock().unwrap().push(ids);
    });

    let result = prefetch.prefetch_song(&wrapper, &yt_song).await;

    assert!(result.is_some());
    assert!(prefetch.get_prefetching_song_ids().is_empty());
    let recorded = seen.lock().unwrap();
    assert_eq!(recorded.len(), 2);
    assert!(recorded[0].contains("yt_active"));
    assert!(recorded[1].is_empty());
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_upcoming_pauses_while_active_resolution_in_progress() {
    struct BlockingActiveResolver {
        started: Arc<Notify>,
        release: Arc<Notify>,
        prefetch_calls: AtomicUsize,
    }

    #[async_trait]
    impl SourceResolver for BlockingActiveResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
            if is_prefetch {
                self.prefetch_calls.fetch_add(1, Ordering::SeqCst);
            } else {
                self.started.notify_one();
                self.release.notified().await;
            }
            Ok(PlaybackDetailsRequestedResponse {
                url: Some("https://example.com/audio.mp3".to_string()),
                ..Default::default()
            })
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn Error + Send + Sync>> {
            Ok(PlaybackDetailsRequestedResponse::default())
        }
    }

    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let current = make_song("curr", "youtube");
    let next = make_song("next", "youtube");
    state.clear_and_set(vec![current.clone(), next]);
    let prefetch = PrefetchHandler::new(state);
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let resolver = Arc::new(BlockingActiveResolver {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
        prefetch_calls: AtomicUsize::new(0),
    });
    let holder = Arc::new(SourceResolverHolder::new());
    holder.set_resolver(resolver.clone());

    let holder_for_active = Arc::clone(&holder);
    let active_task = tokio::spawn(async move { holder_for_active.resolve(&current, false).await });
    started.notified().await;

    assert!(holder.is_resolving_active());
    prefetch.prefetch_upcoming(&holder).await;
    assert_eq!(resolver.prefetch_calls.load(Ordering::SeqCst), 0);

    release.notify_one();
    assert!(active_task.await.unwrap().is_ok());
    assert!(!holder.is_resolving_active());
    prefetch.prefetch_upcoming(&holder).await;
    assert_eq!(resolver.prefetch_calls.load(Ordering::SeqCst), 1);
}
