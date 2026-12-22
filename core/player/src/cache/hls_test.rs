use std::{io::Read, sync::Arc};

use cache::CacheManager;
use tempdir::TempDir;
use tokio::runtime::Runtime;
use types::player::CachedStream;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use super::{
    downloader::{CacheDownloader, ChunkCacheSession},
    hls::{
        HlsCacheDownloader, is_hls_url, parse_fmp4_vod_segments, parse_fmp4_vod_segments_with_key,
        parse_vod_segments,
    },
    reader::CachedHttpReader,
    sparse_file::hash_key,
};

#[test]
fn test_is_hls_url_matches_m3u8_paths() {
    let valid_plain = "https://manifest.googlevideo.com/playlist/index.m3u8";
    let valid_with_query = "https://example.com/AUDIO.M3U8?sig=abc";
    let not_hls = "https://example.com/track.mp3";
    let invalid = "not a url";

    let plain_ok = is_hls_url(valid_plain);
    let query_ok = is_hls_url(valid_with_query);
    let mp3_ok = is_hls_url(not_hls);
    let invalid_ok = is_hls_url(invalid);

    assert!(plain_ok);
    assert!(query_ok);
    assert!(!mp3_ok);
    assert!(!invalid_ok);
}

#[test]
fn test_parse_vod_segments_resolves_relative_and_absolute_urls() {
    let playlist_url = "https://cdn.example.com/hls/audio/index.m3u8";
    let body = "\
#EXTM3U
#EXT-X-VERSION:3
#EXT-X-TARGETDURATION:7
#EXTINF:7.0,
seg0.ts
#EXTINF:7.0,
https://other.example.com/seg1.ts
#EXT-X-ENDLIST
";

    let segments = parse_vod_segments(playlist_url, body);

    assert_eq!(
        segments,
        Some(vec![
            "https://cdn.example.com/hls/audio/seg0.ts".to_string(),
            "https://other.example.com/seg1.ts".to_string(),
        ])
    );
}

#[test]
fn test_parse_vod_segments_rejects_live_master_and_encrypted_playlists() {
    let url = "https://cdn.example.com/index.m3u8";
    let live = "#EXTM3U\n#EXTINF:5.0,\nseg0.ts\n";
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000\nlow.m3u8\n#EXT-X-ENDLIST\n";
    let encrypted =
        "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXTINF:5.0,\nseg0.ts\n#EXT-X-ENDLIST\n";
    let fmp4 = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";

    let live_res = parse_vod_segments(url, live);
    let master_res = parse_vod_segments(url, master);
    let encrypted_res = parse_vod_segments(url, encrypted);
    let fmp4_res = parse_vod_segments(url, fmp4);

    assert!(live_res.is_none());
    assert!(master_res.is_none());
    assert!(encrypted_res.is_none());
    assert!(fmp4_res.is_none());
}

#[test]
fn test_hls_cache_downloader_caches_concatenated_vod_segments() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let cache_dir = TempDir::new("hls_cache_vod").unwrap();
    let seg0 = b"SEGMENT-ZERO-BYTES-";
    let seg1 = b"SEGMENT-ONE-BYTES!";
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        let playlist = format!(
            "#EXTM3U\n#EXT-X-VERSION:3\n#EXTINF:5.0,\n{}/seg0.ts\n#EXTINF:5.0,\n{}/seg1.ts\n#EXT-X-ENDLIST\n",
            server.uri(),
            server.uri()
        );
        Mock::given(method("GET"))
            .and(path("/playlist.m3u8"))
            .respond_with(ResponseTemplate::new(200).set_body_string(playlist))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/seg0.ts"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(seg0.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/seg1.ts"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(seg1.to_vec()))
            .mount(&server)
            .await;
        server
    });
    let url = format!("{}/playlist.m3u8", server.uri());
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));

    let session = ChunkCacheSession::open(url.clone(), manager, "hls-test-key".to_string(), None)
        .expect("open session");
    let mut reader = CachedHttpReader::new(session);
    let mut output = Vec::new();
    reader.read_to_end(&mut output).expect("read cached HLS");

    assert!(HlsCacheDownloader.can_download(&url));
    assert!(reader.is_seekable());
    assert_eq!(output, [seg0.as_slice(), seg1.as_slice()].concat());
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_fmp4_vod_segments_prepends_init_map_uri() {
    let playlist_url = "https://cdn.example.com/hls/aac_96k/playlist.m3u8";
    let relative_body = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-PLAYLIST-TYPE:VOD
#EXT-X-MAP:URI=\"init.mp4\"
#EXTINF:10.0,
data000.m4s
#EXTINF:10.0,
https://other.example.com/data001.m4s
#EXT-X-ENDLIST
";
    let absolute_body = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI=\"https://other.example.com/init.mp4?sig=1\"
#EXTINF:10.0,
data000.m4s
#EXTINF:10.0,
https://other.example.com/data001.m4s
#EXT-X-ENDLIST
";

    let relative_segments = parse_fmp4_vod_segments(playlist_url, relative_body);
    let absolute_segments = parse_fmp4_vod_segments(playlist_url, absolute_body);

    assert_eq!(
        relative_segments,
        Some(vec![
            "https://cdn.example.com/hls/aac_96k/init.mp4".to_string(),
            "https://cdn.example.com/hls/aac_96k/data000.m4s".to_string(),
            "https://other.example.com/data001.m4s".to_string(),
        ])
    );
    assert_eq!(
        absolute_segments,
        Some(vec![
            "https://other.example.com/init.mp4?sig=1".to_string(),
            "https://cdn.example.com/hls/aac_96k/data000.m4s".to_string(),
            "https://other.example.com/data001.m4s".to_string(),
        ])
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_fmp4_vod_segments_rejects_invalid_and_unsupported_playlists() {
    let url = "https://cdn.example.com/playlist.m3u8";
    let encrypted = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";
    let byterange = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"600@0\"\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000\n#EXT-X-MAP:URI=\"init.mp4\"\nlow.m3u8\n#EXT-X-ENDLIST\n";
    let live = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:5.0,\nseg0.m4s\n";
    let no_map = "#EXTM3U\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";
    let multi_map = "#EXTM3U\n#EXT-X-MAP:URI=\"init0.mp4\"\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-MAP:URI=\"init1.mp4\"\n#EXTINF:5.0,\nseg1.m4s\n#EXT-X-ENDLIST\n";
    let no_segments = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXT-X-ENDLIST\n";

    let encrypted_res = parse_fmp4_vod_segments(url, encrypted);
    let byterange_res = parse_fmp4_vod_segments(url, byterange);
    let master_res = parse_fmp4_vod_segments(url, master);
    let live_res = parse_fmp4_vod_segments(url, live);
    let no_map_res = parse_fmp4_vod_segments(url, no_map);
    let multi_map_res = parse_fmp4_vod_segments(url, multi_map);
    let no_segments_res = parse_fmp4_vod_segments(url, no_segments);

    assert!(encrypted_res.is_none());
    assert!(byterange_res.is_none());
    assert!(master_res.is_none());
    assert!(live_res.is_none());
    assert!(no_map_res.is_none());
    assert!(multi_map_res.is_none());
    assert!(no_segments_res.is_none());
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_hls_cache_downloader_not_seekable_while_downloading() {
    let seekable = HlsCacheDownloader.seekable_while_downloading();

    assert!(!seekable);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_hls_cache_downloader_caches_fmp4_init_and_segments() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let cache_dir = TempDir::new("hls_cache_fmp4_vod").unwrap();
    let init_bytes = b"FTYP-INIT-MP4-";
    let seg0_bytes = b"MOOF-SEG-ZERO-";
    let seg1_bytes = b"MOOF-SEG-ONE!";
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        let playlist = format!(
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"{}/init.mp4\"\n#EXTINF:10.0,\n{}/seg0.m4s\n#EXTINF:10.0,\n{}/seg1.m4s\n#EXT-X-ENDLIST\n",
            server.uri(),
            server.uri(),
            server.uri()
        );
        Mock::given(method("GET"))
            .and(path("/playlist.m3u8"))
            .respond_with(ResponseTemplate::new(200).set_body_string(playlist))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/init.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(init_bytes.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/seg0.m4s"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(seg0_bytes.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/seg1.m4s"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(seg1_bytes.to_vec()))
            .mount(&server)
            .await;
        server
    });
    let url = format!("{}/playlist.m3u8", server.uri());
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));

    let session =
        ChunkCacheSession::open(url.clone(), manager, "hls-fmp4-test-key".to_string(), None)
            .expect("open session");
    let mut reader = CachedHttpReader::new(session);
    let mut output = Vec::new();
    reader
        .read_to_end(&mut output)
        .expect("read cached fMP4 HLS");

    assert!(HlsCacheDownloader.can_download(&url));
    assert!(reader.is_seekable());
    assert_eq!(
        output,
        [
            init_bytes.as_slice(),
            seg0_bytes.as_slice(),
            seg1_bytes.as_slice()
        ]
        .concat()
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_fmp4_vod_segments_allows_sample_aes_ctr_only_when_enabled() {
    let url = "https://cdn.example.com/playlist.m3u8";
    let ctr_playlist = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI=\"data:text/plain;base64,AAAA\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:10.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";
    let cbcs_playlist = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"skd://fairplay\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:10.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";
    let aes128_playlist = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=AES-128,URI=\"https://cdn.example.com/key\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:10.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";

    let ctr_disabled = parse_fmp4_vod_segments_with_key(url, ctr_playlist, false);
    let ctr_enabled = parse_fmp4_vod_segments_with_key(url, ctr_playlist, true);
    let cbcs_enabled = parse_fmp4_vod_segments_with_key(url, cbcs_playlist, true);
    let aes128_enabled = parse_fmp4_vod_segments_with_key(url, aes128_playlist, true);

    assert!(ctr_disabled.is_none());
    assert_eq!(
        ctr_enabled,
        Some(vec![
            "https://cdn.example.com/init.mp4".to_string(),
            "https://cdn.example.com/seg0.m4s".to_string(),
        ])
    );
    assert!(cbcs_enabled.is_none());
    assert!(aes128_enabled.is_none());
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_hls_cache_downloader_caches_cenc_ctr_fmp4_when_decryption_key_set() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let cache_dir = TempDir::new("hls_cache_cenc_ctr").unwrap();
    let init_bytes = b"FTYP-CENC-INIT-";
    let seg0_bytes = b"MOOF-CENC-SEG0!";
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        let playlist = format!(
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI=\"data:text/plain;base64,AAAA\"\n#EXT-X-MAP:URI=\"{}/init.mp4\"\n#EXTINF:10.0,\n{}/seg0.m4s\n#EXT-X-ENDLIST\n",
            server.uri(),
            server.uri()
        );
        Mock::given(method("GET"))
            .and(path("/playlist.m3u8"))
            .respond_with(ResponseTemplate::new(200).set_body_string(playlist))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/init.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(init_bytes.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/seg0.m4s"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(seg0_bytes.to_vec()))
            .mount(&server)
            .await;
        server
    });
    let url = format!("{}/playlist.m3u8", server.uri());
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));
    let key_hash = Some(hash_key("00112233445566778899aabbccddeeff"));

    let session = ChunkCacheSession::open(
        url.clone(),
        manager,
        "hls-cenc-ctr-key".to_string(),
        key_hash,
    )
    .expect("open session");
    let mut reader = CachedHttpReader::new(session);
    let mut output = Vec::new();
    reader
        .read_to_end(&mut output)
        .expect("read cached cenc ctr HLS");

    assert!(HlsCacheDownloader.can_download(&url));
    assert!(reader.is_seekable());
    assert_eq!(
        output,
        [init_bytes.as_slice(), seg0_bytes.as_slice()].concat()
    );
}
