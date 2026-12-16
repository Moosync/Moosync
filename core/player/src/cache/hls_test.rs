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
    hls::{HlsCacheDownloader, is_hls_url, parse_vod_segments},
    reader::CachedHttpReader,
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
