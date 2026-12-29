use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use assertables::{assert_gt, assert_ok};
use cache::{CacheCrypto, CacheError, CacheManager};
use extensions_proto::moosync::types::{PlaybackDetailsRequestedResponse, WidevineConfig};
use rodio::Source;
use tempdir::TempDir;
use tokio::runtime::Runtime;
use types::{
    player::{AudioCacheContext, AudioCacheStatus},
    subscription::SubscriberList,
};
use wiremock::{
    Mock, MockServer, Request, Respond, ResponseTemplate,
    matchers::{method, path},
};

use super::{
    DiskAudioCacheContext, NoopAudioCacheContext,
    downloader::ChunkCacheSession,
    open_in_memory_stream,
    reader::CachedHttpReader,
    sparse_file::{DEFAULT_CHUNK_SIZE, SparseCacheFile, hash_key},
};
use crate::rodio::decoder::FFMPEGDecoder;

fn test_mp3_bytes() -> Vec<u8> {
    fs::read("core/player/src/rodio/test_data/ff-16b-2c-44100hz.mp3")
        .expect("failed to read test mp3")
}

struct RangeResponder {
    data: Vec<u8>,
    hits: Arc<AtomicUsize>,
}

impl Respond for RangeResponder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        self.hits.fetch_add(1, Ordering::SeqCst);
        let total = self.data.len();

        if let Some(range_hdr) = req.headers.get("range").and_then(|v| v.to_str().ok())
            && let Some(spec) = range_hdr.strip_prefix("bytes=")
        {
            let (start_s, end_s) = spec.split_once('-').unwrap_or(("0", ""));
            let start = start_s.parse::<usize>().unwrap_or(0);
            let end = if end_s.is_empty() {
                total.saturating_sub(1)
            } else {
                end_s
                    .parse::<usize>()
                    .unwrap_or(total.saturating_sub(1))
                    .min(total.saturating_sub(1))
            };
            if start < total && start <= end {
                let slice = self.data[start..=end].to_vec();
                return ResponseTemplate::new(206)
                    .insert_header("Accept-Ranges", "bytes")
                    .insert_header("Content-Range", format!("bytes {start}-{end}/{total}"))
                    .insert_header("Content-Length", slice.len().to_string())
                    .insert_header("Content-Type", "audio/mpeg")
                    .set_body_bytes(slice);
            }
        }

        ResponseTemplate::new(200)
            .insert_header("Accept-Ranges", "bytes")
            .insert_header("Content-Length", total.to_string())
            .insert_header("Content-Type", "audio/mpeg")
            .set_body_bytes(self.data.clone())
    }
}

#[test]
fn test_noop_audio_cache_context_returns_unsupported() {
    let ctx = NoopAudioCacheContext;
    ctx.register_key("https://example.com/song.mp3", "k1");
    let res = ctx.open_stream("https://example.com/song.mp3", None);
    assert!(res.is_err());
}

#[test]
fn test_range_cache_and_offline_replay() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let mp3 = test_mp3_bytes();
    let cache_dir = TempDir::new("audio_cache_range").unwrap();
    let hits = Arc::new(AtomicUsize::new(0));

    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/song.mp3"))
            .respond_with(RangeResponder {
                data: mp3.clone(),
                hits: Arc::clone(&hits),
            })
            .mount(&server)
            .await;
        server
    });

    let url = format!("{}/song.mp3", server.uri());
    let cache_ctx = DiskAudioCacheContext::new(cache_dir.path().to_path_buf());
    cache_ctx.register_key(&url, "test-song-1");

    let decoder = FFMPEGDecoder::open(&url, None, 44100, Some(&cache_ctx))
        .expect("FFMPEGDecoder::open failed");
    let samples: Vec<f32> = decoder.collect();
    assert_gt!(samples.len(), 1000);
    assert_gt!(hits.load(Ordering::SeqCst), 0);

    rt.block_on(async { drop(server) });
    let offline_decoder = FFMPEGDecoder::open(&url, None, 44100, Some(&cache_ctx))
        .expect("offline FFMPEGDecoder::open failed");
    let offline_samples: Vec<f32> = offline_decoder.collect();
    assert_eq!(offline_samples.len(), samples.len());
}

#[test]
fn test_200_ok_without_range_support() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let mp3 = test_mp3_bytes();
    let cache_dir = TempDir::new("audio_cache_200").unwrap();

    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/stream.mp3"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Accept-Ranges", "none")
                    .insert_header("Content-Type", "audio/mpeg")
                    .set_body_bytes(mp3.clone()),
            )
            .mount(&server)
            .await;
        server
    });

    let url = format!("{}/stream.mp3", server.uri());
    let cache_ctx = DiskAudioCacheContext::new(cache_dir.path().to_path_buf());
    let decoder = FFMPEGDecoder::open(&url, None, 44100, Some(&cache_ctx))
        .expect("FFMPEGDecoder::open failed");
    let samples: Vec<f32> = decoder.take(1024).collect();
    assert_eq!(samples.len(), 1024);
}

#[test]
fn test_hls_manifest_handled_uniformly_via_cache_context() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let mp3 = test_mp3_bytes();
    let cache_dir = TempDir::new("audio_cache_hls").unwrap();

    let server = rt.block_on(async {
        let server = MockServer::start().await;
        let m3u8 = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:10\n#EXTINF:5.0,\n{}/seg0.mp3\n#EXT-X-ENDLIST\n",
            server.uri()
        );
        Mock::given(method("GET"))
            .and(path("/index.m3u8"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("Content-Type", "application/vnd.apple.mpegurl")
                    .set_body_string(m3u8),
            )
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/seg0.mp3"))
            .respond_with(RangeResponder {
                data: mp3.clone(),
                hits: Arc::new(AtomicUsize::new(0)),
            })
            .mount(&server)
            .await;
        server
    });

    let url = format!("{}/index.m3u8", server.uri());
    let cache_ctx = DiskAudioCacheContext::new(cache_dir.path().to_path_buf());
    let decoder = FFMPEGDecoder::open(&url, None, 44100, Some(&cache_ctx))
        .expect("HLS FFMPEGDecoder::open failed");
    let samples: Vec<f32> = decoder.take(1024).collect();
    assert_eq!(samples.len(), 1024);
}

#[test]
fn test_decryption_key_mismatch_resets_cache() {
    let cache_dir = TempDir::new("audio_cache_key_mismatch").unwrap();
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));
    let key1 = Some(hash_key("secret-key-1"));
    let key2 = Some(hash_key("secret-key-2"));

    let mut store = assert_ok!(SparseCacheFile::open_or_create(
        Arc::clone(&manager),
        "song-key-test",
        key1.clone()
    ));
    assert_ok!(store.write_chunk(0, b"encrypted-bytes"));
    assert_ok!(store.persist_meta());
    drop(store);

    let mut reopened_same = assert_ok!(SparseCacheFile::open_or_create(
        Arc::clone(&manager),
        "song-key-test",
        key1
    ));
    let mut buf = [0u8; 15];
    let n = assert_ok!(reopened_same.read_at(0, &mut buf));
    assert_eq!(&buf[..n], b"encrypted-bytes");
    drop(reopened_same);

    let mut reopened_changed = assert_ok!(SparseCacheFile::open_or_create(
        manager,
        "song-key-test",
        key2
    ));
    let mut empty_buf = [0u8; 15];
    let n_changed = assert_ok!(reopened_changed.read_at(0, &mut empty_buf));
    assert_eq!(n_changed, 0);
}

#[test]
fn test_decoder_open_with_cache_and_seek() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let mp3 = test_mp3_bytes();
    let cache_dir = TempDir::new("decoder_cache_seek").unwrap();

    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/track.mp3"))
            .respond_with(RangeResponder {
                data: mp3.clone(),
                hits: Arc::new(AtomicUsize::new(0)),
            })
            .mount(&server)
            .await;
        server
    });

    let url = format!("{}/track.mp3", server.uri());
    let cache_ctx = DiskAudioCacheContext::new(cache_dir.path().to_path_buf());
    cache_ctx.register_key(&url, "yt:track-seek");

    let mut decoder =
        FFMPEGDecoder::open(&url, None, 44100, Some(&cache_ctx)).expect("open failed");

    let samples_before: Vec<f32> = decoder.by_ref().take(1024).collect();
    assert_eq!(samples_before.len(), 1024);

    assert_ok!(decoder.try_seek(Duration::from_secs(2)));
    let samples_after: Vec<f32> = decoder.by_ref().take(1024).collect();
    assert_eq!(samples_after.len(), 1024);
}

#[test]
fn test_active_session_deduplication_reuses_shared_state() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let mp3 = test_mp3_bytes();
    let cache_dir = TempDir::new("session_dedup").unwrap();
    let hits = Arc::new(AtomicUsize::new(0));

    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/dedup.mp3"))
            .respond_with(RangeResponder {
                data: mp3.clone(),
                hits: Arc::clone(&hits),
            })
            .mount(&server)
            .await;
        server
    });

    let url = format!("{}/dedup.mp3", server.uri());
    let cache_ctx = DiskAudioCacheContext::new(cache_dir.path().to_path_buf());
    cache_ctx.register_key(&url, "dedup-key");

    let s1 = cache_ctx
        .acquire_session(&url, "dedup-key", None, false)
        .expect("acquire s1 failed");
    let s2 = cache_ctx
        .acquire_session(&url, "dedup-key", None, false)
        .expect("acquire s2 failed");
    assert!(Arc::ptr_eq(&s1.shared, &s2.shared));
    assert_eq!(s1.shared.state.lock().unwrap().active_readers, 2);

    drop(s1);
    assert_eq!(s2.shared.state.lock().unwrap().active_readers, 1);

    drop(s2);
    let s3 = cache_ctx
        .acquire_session(&url, "dedup-key", None, false)
        .expect("acquire s3 failed");
    assert_eq!(s3.shared.state.lock().unwrap().active_readers, 1);
}

#[test]
fn test_reader_preloads_two_chunks_and_discards_on_seek() {
    let cache_dir = TempDir::new("reader_preload").unwrap();
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));
    let mut store = assert_ok!(SparseCacheFile::open_or_create(
        Arc::clone(&manager),
        "preload-key",
        None
    ));
    let total_chunks = 6usize;
    store.meta.total_size = Some((total_chunks * DEFAULT_CHUNK_SIZE) as u64);
    for idx in 0..total_chunks {
        let payload = vec![idx as u8; DEFAULT_CHUNK_SIZE];
        assert_ok!(store.write_chunk(idx, &payload));
    }
    store.meta.check_complete();
    assert_ok!(store.persist_meta());
    drop(store);

    let session = ChunkCacheSession::open(
        "http://127.0.0.1:0/unused.mp3".to_string(),
        manager,
        "preload-key".to_string(),
        None,
    )
    .unwrap_or_else(|e| panic!("open session failed: {e}"));
    let mut reader = CachedHttpReader::new(session);

    let mut buf = [0u8; 64];
    let n = assert_ok!(reader.read(&mut buf));
    assert_eq!(n, 64);
    assert!(buf.iter().all(|&b| b == 0));
    let preloaded_indices: Vec<usize> = reader.prefetched.iter().map(|c| c.index).collect();
    assert_eq!(preloaded_indices, vec![0, 1, 2]);

    assert_ok!(reader.seek(SeekFrom::Start(DEFAULT_CHUNK_SIZE as u64)));
    let kept_indices: Vec<usize> = reader.prefetched.iter().map(|c| c.index).collect();
    assert_eq!(kept_indices, vec![1, 2]);

    assert_ok!(reader.seek(SeekFrom::Start((4 * DEFAULT_CHUNK_SIZE) as u64)));
    assert!(reader.prefetched.is_empty());

    let n_after = assert_ok!(reader.read(&mut buf));
    assert_eq!(n_after, 64);
    assert!(buf.iter().all(|&b| b == 4));
    let reloaded_indices: Vec<usize> = reader.prefetched.iter().map(|c| c.index).collect();
    assert_eq!(reloaded_indices, vec![4, 5]);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_completely_cached_tracks_completion_and_key_match() {
    let cache_dir = TempDir::new("cache_complete_check").unwrap();
    let cache_ctx = DiskAudioCacheContext::new(cache_dir.path().to_path_buf());
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));

    assert!(!cache_ctx.is_completely_cached("https://example.com/1.mp3", Some("key-1"), None));

    let mut incomplete = assert_ok!(SparseCacheFile::open_or_create(
        Arc::clone(&manager),
        "key-incomplete",
        None
    ));
    assert_ok!(incomplete.write_chunk(0, b"partial"));
    incomplete.meta.total_size = Some(1024);
    assert_ok!(incomplete.persist_meta());
    drop(incomplete);

    assert!(!cache_ctx.is_completely_cached(
        "https://example.com/2.mp3",
        Some("key-incomplete"),
        None
    ));

    let mut complete = assert_ok!(SparseCacheFile::open_or_create(
        Arc::clone(&manager),
        "key-complete",
        Some(hash_key("secret"))
    ));
    assert_ok!(complete.write_chunk(0, b"full"));
    complete.meta.total_size = Some(4);
    assert!(complete.meta.check_complete());
    assert_ok!(complete.persist_meta());
    drop(complete);

    assert!(cache_ctx.is_completely_cached(
        "https://example.com/3.mp3",
        Some("key-complete"),
        Some("secret")
    ));
    assert!(!cache_ctx.is_completely_cached(
        "https://example.com/3.mp3",
        Some("key-complete"),
        Some("wrong")
    ));
    assert!(!cache_ctx.is_completely_cached(
        "https://example.com/3.mp3",
        Some("key-complete"),
        None
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cache_status_tracks_downloading_and_cached() {
    let payload = test_mp3_bytes();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/status.mp3"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("Content-Length", payload.len().to_string().as_str())
                .set_body_bytes(payload.clone()),
        )
        .mount(&server)
        .await;
    let cache_dir = TempDir::new("cache_status_test").unwrap();
    let cache_ctx = DiskAudioCacheContext::new(cache_dir.path().to_path_buf());
    let url = format!("{}/status.mp3", server.uri());
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen_clone = Arc::clone(&seen);
    let _handle = cache_ctx
        .on_cache_status_changed()
        .unwrap()
        .listen(move |(key, status)| {
            seen_clone.lock().unwrap().push((key, status));
        });

    let mut stream = cache_ctx
        .open_stream(&url, None)
        .unwrap_or_else(|e| panic!("open_stream failed: {e}"));
    let mut buf = [0u8; 64];
    let _ = assert_ok!(stream.read(&mut buf));
    for _ in 0..50 {
        if cache_ctx.cache_status(&url, None, None) == AudioCacheStatus::Cached {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert_eq!(
        cache_ctx.cache_status(&url, None, None),
        AudioCacheStatus::Cached
    );
    let recorded = seen.lock().unwrap().clone();
    assert!(recorded.contains(&(url.clone(), AudioCacheStatus::Downloading)));
    assert!(recorded.contains(&(url, AudioCacheStatus::Cached)));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_disk_audio_cache_sabr_stream_and_offline_replay() {
    use prost::Message;
    use sabr::{
        proto::{FormatId, FormatInitializationMetadata, MediaHeader},
        ump::{PartType, write_part},
    };

    let tmp = TempDir::new("sabr_cache_test").unwrap();
    let audio_bytes = test_mp3_bytes();
    let split = audio_bytes.len() / 2;
    let mut ump_body = Vec::new();
    write_part(
        PartType::FORMAT_INITIALIZATION_METADATA,
        &FormatInitializationMetadata {
            format_id: Some(FormatId {
                itag: Some(140),
                last_modified: Some(1000),
                xtags: None,
            }),
            end_segment_num: Some(1),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut ump_body,
    )
    .unwrap();
    write_part(
        PartType::MEDIA_HEADER,
        &MediaHeader {
            header_id: Some(1),
            itag: Some(140),
            lmt: Some(1000),
            is_initialization_segment: Some(true),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut ump_body,
    )
    .unwrap();
    let mut init_data = vec![1u8];
    init_data.extend_from_slice(&audio_bytes[..split]);
    write_part(PartType::MEDIA, &init_data, &mut ump_body).unwrap();
    write_part(PartType::MEDIA_END, &[1u8], &mut ump_body).unwrap();
    write_part(
        PartType::MEDIA_HEADER,
        &MediaHeader {
            header_id: Some(2),
            itag: Some(140),
            lmt: Some(1000),
            is_initialization_segment: Some(false),
            segment_num: Some(1),
            start_ms: Some(0),
            duration_ms: Some(1000),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut ump_body,
    )
    .unwrap();
    let mut seg_data = vec![2u8];
    seg_data.extend_from_slice(&audio_bytes[split..]);
    write_part(PartType::MEDIA, &seg_data, &mut ump_body).unwrap();
    write_part(PartType::MEDIA_END, &[2u8], &mut ump_body).unwrap();
    write_part(PartType::END_OF_TRACK, &[], &mut ump_body).unwrap();

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(ump_body))
        .mount(&server)
        .await;
    let sabr_url = format!(
        "sabr://stream?url={}%2Fsabr&ustreamer_config=AQID&itag=140&lmt=1000&mime=audio%2Fmpeg",
        server.uri().replace(':', "%3A").replace('/', "%2F")
    );
    let cache = DiskAudioCacheContext::new(tmp.path().to_path_buf());
    cache.register_key(&sabr_url, "youtube:sabr_test_vid");

    let mut stream = cache
        .open_stream(&sabr_url, None)
        .unwrap_or_else(|e| panic!("open_stream failed: {e}"));
    let mut downloaded = Vec::new();
    assert_ok!(stream.read_to_end(&mut downloaded));
    drop(stream);
    drop(server);
    let offline_stream_res = cache.open_stream(&sabr_url, None);
    let mut offline_stream =
        offline_stream_res.unwrap_or_else(|e| panic!("offline open_stream failed: {e}"));
    let mut replayed = Vec::new();
    assert_ok!(offline_stream.read_to_end(&mut replayed));

    let persisted = SparseCacheFile::open_or_create(
        Arc::clone(&cache.cache_manager),
        "youtube:sabr_test_vid",
        None,
    )
    .unwrap();

    assert_eq!(downloaded, audio_bytes);
    assert!(persisted.meta.complete);
    assert_eq!(replayed, audio_bytes);
}

#[test]
fn test_in_memory_sparse_cache_file_zero_copy_chunks() {
    let mut store = SparseCacheFile::in_memory();
    let payload = Arc::new(b"zero-copy-audio-chunk".to_vec());
    let ptr = payload.as_ptr();

    assert_ok!(store.write_chunk_arc(0, Arc::clone(&payload)));
    let loaded = store.read_chunk(0).unwrap().unwrap();
    let len = store.file_len().unwrap();
    let persist_res = store.persist_meta();

    assert!(store.is_in_memory());
    assert_eq!(loaded.as_ptr(), ptr);
    assert_eq!(len, payload.len() as u64);
    assert_ok!(persist_res);
}

#[test]
fn test_open_in_memory_stream_downloads_without_disk() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let payload = b"in-memory-http-audio-stream".to_vec();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/mem.mp3"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(payload.clone()))
            .mount(&server)
            .await;
        server
    });
    let url = format!("{}/mem.mp3", server.uri());

    let mut stream = open_in_memory_stream(&url, 0, None).expect("open_in_memory_stream failed");
    let mut out = Vec::new();
    assert_ok!(stream.read_to_end(&mut out));

    assert_eq!(out, payload);
}

struct XorTestCrypto(u8);

impl CacheCrypto for XorTestCrypto {
    fn encrypt(&self, plaintext: &[u8]) -> Result<Vec<u8>, CacheError> {
        Ok(plaintext.iter().map(|b| b ^ self.0).collect())
    }

    fn decrypt(&self, ciphertext: &[u8]) -> Result<Vec<u8>, CacheError> {
        Ok(ciphertext.iter().map(|b| b ^ self.0).collect())
    }
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_widevine_persistent_license_and_encrypted_sidecar_roundtrip() {
    let cache_dir = TempDir::new("audio_cache_wv_roundtrip").unwrap();
    let manager = Arc::new(CacheManager::with_crypto(
        cache_dir.path().to_path_buf(),
        None,
        Arc::new(XorTestCrypto(0x5a)),
    ));
    let cache_ctx = DiskAudioCacheContext {
        cache_manager: Arc::clone(&manager),
        url_keys: RwLock::new(HashMap::new()),
        active_sessions: Mutex::new(HashMap::new()),
        on_status_changed: SubscriberList::new(),
    };
    let resp = PlaybackDetailsRequestedResponse {
        url: "https://cdn.example.com/track.m3u8".to_string(),
        cache_key: Some("ext:track-1".to_string()),
        widevine: Some(WidevineConfig {
            license_url: "https://lic.example.com/wv".to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };

    cache_ctx.set_persistent_license("ext:track-1", Some("persisted-session-42"));
    let loaded_license = cache_ctx.get_persistent_license("ext:track-1");
    cache_ctx.store_prefetched_widevine("song-1", &resp);
    let sidecar_path = cache_ctx.widevine_sidecar_path("song-1");
    let raw_disk_bytes = fs::read(&sidecar_path).unwrap();
    let loaded_prefetched = cache_ctx.load_prefetched_widevine("song-1");
    let offline_before_complete = cache_ctx.load_offline_widevine_src("song-1");
    let mut sparse =
        SparseCacheFile::open_or_create(Arc::clone(&manager), "ext:track-1", None).unwrap();
    sparse.meta.complete = true;
    sparse.persist_meta().unwrap();
    drop(sparse);
    let offline_after_complete = cache_ctx.load_offline_widevine_src("song-1");

    assert_eq!(loaded_license.as_deref(), Some("persisted-session-42"));
    assert!(!raw_disk_bytes.windows(10).any(|w| w == b"cdn.exampl"));
    assert_eq!(
        loaded_prefetched.as_ref().map(|r| r.url.as_str()),
        Some("https://cdn.example.com/track.m3u8")
    );
    assert!(offline_before_complete.is_none());
    assert!(offline_after_complete.is_some());
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_http_cache_fmp4_fragment_seeks_avoid_range_thrashing() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let total_size = 1536 * 1024;
    let payload: Vec<u8> = (0..total_size).map(|i| (i % 251) as u8).collect();
    let cache_dir = TempDir::new("audio_cache_fmp4_seeks").unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/track.mp4"))
            .respond_with(RangeResponder {
                data: payload.clone(),
                hits: Arc::clone(&hits),
            })
            .mount(&server)
            .await;
        server
    });
    let url = format!("{}/track.mp4", server.uri());
    let cache_ctx = DiskAudioCacheContext::new(cache_dir.path().to_path_buf());
    cache_ctx.register_key(&url, "fmp4-probe-1");
    let mut stream = cache_ctx
        .open_stream(&url, None)
        .expect("open_stream failed");
    let offsets = [
        320 * 1024u64,
        640 * 1024,
        960 * 1024,
        1280 * 1024,
        1440 * 1024,
    ];
    let mut reads = Vec::new();
    let mut buf = [0u8; 32];

    for offset in offsets {
        stream.seek(SeekFrom::Start(offset)).unwrap();
        stream.read_exact(&mut buf).unwrap();
        reads.push((offset as usize, buf));
    }
    stream.seek(SeekFrom::Start(32 * 1024)).unwrap();
    stream.read_exact(&mut buf).unwrap();
    reads.push((32 * 1024, buf));

    for (offset, actual) in reads {
        assert_eq!(&actual[..], &payload[offset..offset + 32]);
    }
    assert!(
        hits.load(Ordering::SeqCst) <= 2,
        "expected <= 2 HTTP requests, got {}",
        hits.load(Ordering::SeqCst)
    );
}
