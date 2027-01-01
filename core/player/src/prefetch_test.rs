use std::{
    collections::HashSet,
    error::Error,
    io::{Cursor, Read, Result as IoResult, Seek, SeekFrom},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use extensions_proto::moosync::types::{
    PlaybackDetailsRequestedResponse, PlayerState, player_event::Event as PlayerEvent,
};
use songs_proto::moosync::types::{InnerSong, PlaybackUrl, Song};
use tokio::sync::{Notify, mpsc::UnboundedSender};
use types::{
    player::{AudioCacheContext, CachedStream},
    prelude::SongsExt,
    subscription::SubscriberList,
};

use crate::{
    autoplay::AutoplayHandler,
    cache::NoopAudioCacheContext,
    context::{AudioPlayerContext, DummyAudioPlayerContext, DummyPersistContext},
    error::PlayerError,
    mux_player::MuxPlayer,
    player_data_state::PlayerDataState,
    prefetch::PrefetchHandler,
    source::{FallbackResolution, SourceResolver, ValidSrc},
};

struct MockPrefetchResolver {
    calls: AtomicUsize,
    fallback_calls: AtomicUsize,
    order: Mutex<Vec<String>>,
    fail_for: Mutex<HashSet<String>>,
    fallback_url_for: Mutex<Option<String>>,
    empty_url: Mutex<bool>,
}

impl MockPrefetchResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(fail_for: &[&str]) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            fallback_calls: AtomicUsize::new(0),
            order: Mutex::new(Vec::new()),
            fail_for: Mutex::new(fail_for.iter().map(|s| (*s).to_string()).collect()),
            fallback_url_for: Mutex::new(None),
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
        if let Some(id) = song.get_id() {
            self.order.lock().unwrap().push(id.into_owned());
        }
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

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_fallback_excluding(
        &self,
        _song: &Song,
        _is_prefetch: bool,
        _excluded_extensions: &[String],
    ) -> Result<FallbackResolution, Box<dyn Error + Send + Sync>> {
        self.fallback_calls.fetch_add(1, Ordering::SeqCst);
        let Some(url) = self.fallback_url_for.lock().unwrap().clone() else {
            return Err("no fallback".into());
        };
        Ok(FallbackResolution {
            extension: Some("app.moosync.apple.music".to_string()),
            response: PlaybackDetailsRequestedResponse {
                url,
                cache_key: Some("apple_music:fallback".to_string()),
                ..Default::default()
            },
        })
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
fn make_player(resolver: Arc<dyn SourceResolver>) -> MuxPlayer {
    let mux = MuxPlayer::new_with_contexts(
        SubscriberList::new(),
        vec![Arc::new(DummyAudioPlayerContext::new())],
    );
    mux.set_resolver(resolver);
    mux
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_blocks_after_two_failures() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&["youtube"]));
    let player = make_player(resolver.clone());
    let yt_song = make_song("yt_1", "youtube");

    let first = prefetch.prefetch_song(&player, &yt_song).await;
    let second = prefetch.prefetch_song(&player, &yt_song).await;
    let third = prefetch.prefetch_song(&player, &yt_song).await;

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
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&["youtube"]));
    let player = make_player(resolver.clone());
    let yt_song = make_song("yt_1", "youtube");

    let _ = prefetch.prefetch_song(&player, &yt_song).await;
    resolver.fail_for.lock().unwrap().clear();
    let recovered = prefetch.prefetch_song(&player, &yt_song).await;
    resolver
        .fail_for
        .lock()
        .unwrap()
        .insert("youtube".to_string());
    let _ = prefetch.prefetch_song(&player, &yt_song).await;

    assert!(recovered.is_some());
    assert!(!prefetch.is_blocked(&yt_song));
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_reset_for_song_unblocks_provider() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&["youtube"]));
    let player = make_player(resolver.clone());
    let yt_song = make_song("yt_1", "youtube");

    let _ = prefetch.prefetch_song(&player, &yt_song).await;
    let _ = prefetch.prefetch_song(&player, &yt_song).await;
    prefetch.reset_for_song(&yt_song);
    resolver.fail_for.lock().unwrap().clear();
    let after_reset = prefetch.prefetch_song(&player, &yt_song).await;

    assert!(!prefetch.is_blocked(&yt_song));
    assert!(after_reset.is_some());
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_empty_url_counts_as_failure() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    *resolver.empty_url.lock().unwrap() = true;
    let player = make_player(resolver.clone());
    let yt_song = make_song("yt_1", "youtube");

    let first = prefetch.prefetch_song(&player, &yt_song).await;
    let second = prefetch.prefetch_song(&player, &yt_song).await;

    assert!(first.is_none());
    assert!(second.is_none());
    assert!(prefetch.is_blocked(&yt_song));
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_handler_skips_valid_src() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let player = make_player(resolver.clone());
    let mut yt_song = make_song("yt_1", "youtube");
    yt_song.song.as_mut().unwrap().playback_url = Some(PlaybackUrl {
        url: "https://example.com/cached.mp3".to_string(),
        ..Default::default()
    });

    let result = prefetch.prefetch_song(&player, &yt_song).await;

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
    let prefetch = PrefetchHandler::new(state.clone(), AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let player = make_player(resolver.clone());

    prefetch.prefetch_upcoming(&player).await;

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
                url: "https://example.com/audio.mp3".to_string(),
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
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let resolver = Arc::new(BlockingActiveResolver {
        started: Arc::clone(&started),
        release: Arc::clone(&release),
        prefetch_calls: AtomicUsize::new(0),
    });
    let player = Arc::new(make_player(resolver.clone()));

    let holder_for_active = player.get_resolver();
    let active_task = tokio::spawn(async move { holder_for_active.resolve(&current, false).await });
    started.notified().await;

    assert!(player.get_resolver().is_resolving_active());
    prefetch.prefetch_upcoming(&player).await;
    assert_eq!(resolver.prefetch_calls.load(Ordering::SeqCst), 0);

    release.notify_one();
    assert!(active_task.await.unwrap().is_ok());
    assert!(!player.get_resolver().is_resolving_active());
    prefetch.prefetch_upcoming(&player).await;
    assert_eq!(resolver.prefetch_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_song_uses_fallback_when_origin_fails() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let yt_song = make_song("yt_fb", "youtube");
    state.clear_and_set(vec![yt_song.clone()]);
    let prefetch = PrefetchHandler::new(state.clone(), AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&["youtube"]));
    *resolver.fallback_url_for.lock().unwrap() =
        Some("https://example.com/apple_fallback.m3u8".to_string());
    let player = make_player(resolver.clone());

    let result = prefetch.prefetch_song(&player, &yt_song).await;

    assert!(result.is_some());
    assert_eq!(
        result.unwrap().url,
        "https://example.com/apple_fallback.m3u8"
    );
    assert!(!prefetch.is_blocked(&yt_song));
    assert_eq!(resolver.fallback_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        state
            .song_at(0)
            .and_then(|s| s.song)
            .and_then(|s| s.playback_url)
            .map(|pb| pb.url),
        Some("https://example.com/apple_fallback.m3u8".to_string())
    );
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_upcoming_interleaves_queue_and_autoplay_and_updates_both() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let current = make_song("curr", "youtube");
    let q1 = make_song("q1", "youtube");
    let q2 = make_song("q2", "youtube");
    let a1 = make_song("a1", "apple_music");
    let a2 = make_song("a2", "apple_music");
    state.clear_and_set(vec![current, q1, q2]);
    let autoplay = AutoplayHandler::new_with_queue(vec![a1, a2]);
    let prefetch = PrefetchHandler::new(state.clone(), autoplay.clone());
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let player = make_player(resolver.clone());

    prefetch.prefetch_upcoming(&player).await;

    assert_eq!(
        *resolver.order.lock().unwrap(),
        vec!["q1", "a1", "q2", "a2"]
    );
    assert_eq!(
        state
            .song_at(1)
            .and_then(|s| s.song)
            .and_then(|s| s.playback_url)
            .map(|pb| pb.url),
        Some("https://example.com/q1.mp3".to_string())
    );
    assert_eq!(
        autoplay.get_queue()[0]
            .song
            .as_ref()
            .and_then(|s| s.playback_url.as_ref())
            .map(|pb| pb.url.as_str()),
        Some("https://example.com/a1.mp3")
    );
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_upcoming_caches_verified_can_play_across_ticks() {
    struct CountingCanPlayPlayer {
        can_play_calls: AtomicUsize,
    }

    #[async_trait]
    impl AudioPlayerContext for CountingCanPlayPlayer {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_id(&self) -> &str { "extension:app.moosync.spotify" }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn play(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn pause(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn stop(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_volume(&self, _volume: u8) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(100) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn seek(&self, _pos: Duration) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(Duration::ZERO) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
            Ok(PlayerState::Stopped)
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn can_play(&self, src: &ValidSrc<'_>) -> bool {
            self.can_play_calls.fetch_add(1, Ordering::SeqCst);
            src.inner().starts_with("spotify:track:")
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_src<'a>(
            &self,
            _src: ValidSrc<'a>,
            _events_tx: UnboundedSender<PlayerEvent>,
        ) -> Result<(), PlayerError> {
            Ok(())
        }
    }

    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let current = make_song("curr", "youtube");
    let mut spotify_song = make_song("sp_1", "app.moosync.spotify");
    spotify_song.song.as_mut().unwrap().playback_url = Some(PlaybackUrl {
        url: "spotify:track:123".to_string(),
        ..Default::default()
    });
    state.clear_and_set(vec![current, spotify_song]);
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let counting_player = Arc::new(CountingCanPlayPlayer {
        can_play_calls: AtomicUsize::new(0),
    });
    let player = MuxPlayer::new_with_contexts(SubscriberList::new(), vec![counting_player.clone()]);
    player.set_resolver(resolver.clone());

    prefetch.prefetch_upcoming(&player).await;
    prefetch.prefetch_upcoming(&player).await;
    prefetch.prefetch_upcoming(&player).await;

    assert_eq!(counting_player.can_play_calls.load(Ordering::SeqCst), 1);
    assert_eq!(resolver.calls.load(Ordering::SeqCst), 0);
}

struct MockCachedStream {
    inner: Cursor<Vec<u8>>,
}

impl Read for MockCachedStream {
    #[tracing::instrument(level = "trace", skip_all)]
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> { self.inner.read(buf) }
}

impl Seek for MockCachedStream {
    #[tracing::instrument(level = "trace", skip_all)]
    fn seek(&mut self, pos: SeekFrom) -> IoResult<u64> { self.inner.seek(pos) }
}

impl CachedStream for MockCachedStream {
    #[tracing::instrument(level = "trace", skip_all)]
    fn total_size(&self) -> Option<u64> { Some(self.inner.get_ref().len() as u64) }
}

struct RecordingPreloadCache {
    opened_urls: Mutex<Vec<String>>,
}

impl RecordingPreloadCache {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new() -> Self {
        Self {
            opened_urls: Mutex::new(Vec::new()),
        }
    }
}

impl AudioCacheContext for RecordingPreloadCache {
    #[tracing::instrument(level = "debug", skip_all)]
    fn register_key(&self, _url: &str, _cache_key: &str) {}

    #[tracing::instrument(level = "debug", skip_all)]
    fn open_stream(
        &self,
        url: &str,
        _decryption_key: Option<&str>,
    ) -> IoResult<Box<dyn CachedStream>> {
        self.opened_urls.lock().unwrap().push(url.to_string());
        Ok(Box::new(MockCachedStream {
            inner: Cursor::new(vec![1, 2, 3, 4]),
        }))
    }
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_and_preload_prioritizes_upcoming_and_deduplicates_preload() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let current = make_song("curr", "youtube");
    let upcoming = make_song("up_1", "youtube");
    state.clear_and_set(vec![current, upcoming]);
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let cache = Arc::new(RecordingPreloadCache::new());
    let player = make_player(resolver.clone());
    player.set_audio_cache_context(cache.clone());
    let p1 = make_song("p1", "youtube");
    let p2 = make_song("p2", "youtube");

    prefetch.schedule_preload(vec![p1.clone(), p2, p1]);
    prefetch.prefetch_and_preload(&player).await;

    assert_eq!(
        *resolver.order.lock().unwrap(),
        vec!["up_1", "p1", "p2"]
    );
    assert_eq!(
        *cache.opened_urls.lock().unwrap(),
        vec![
            "https://example.com/p1.mp3".to_string(),
            "https://example.com/p2.mp3".to_string()
        ]
    );
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_and_preload_skips_when_audio_cache_disabled() {
    let state = PlayerDataState::new(Box::new(DummyPersistContext {}));
    let prefetch = PrefetchHandler::new(state, AutoplayHandler::new());
    let resolver = Arc::new(MockPrefetchResolver::new(&[]));
    let player = make_player(resolver.clone());
    player.set_audio_cache_context(Arc::new(NoopAudioCacheContext));
    let p1 = make_song("p1", "youtube");

    prefetch.schedule_preload(vec![p1]);
    prefetch.prefetch_and_preload(&player).await;

    assert_eq!(resolver.calls.load(Ordering::SeqCst), 0);
}
