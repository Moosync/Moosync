use std::{io::Read, sync::Arc};

use base64::{Engine, engine::general_purpose::STANDARD};
use cache::CacheManager;
use tempdir::TempDir;
use tokio::runtime::Runtime;
use types::player::CachedStream;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{header, method, path},
};

use super::{
    downloader::{CacheDownloader, ChunkCacheSession},
    hls::{
        HlsByteRange, HlsCacheDownloader, HlsSegment, is_hls_url, parse_vod_playlist,
        resolve_master_playlist_url,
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

    let segments = parse_vod_playlist(playlist_url, body, false);

    assert_eq!(
        segments,
        Some(vec![
            HlsSegment {
                url: "https://cdn.example.com/hls/audio/seg0.ts".to_string(),
                byte_range: None,
            },
            HlsSegment {
                url: "https://other.example.com/seg1.ts".to_string(),
                byte_range: None,
            },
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

    let live_res = parse_vod_playlist(url, live, false);
    let master_res = parse_vod_playlist(url, master, false);
    let encrypted_res = parse_vod_playlist(url, encrypted, false);

    assert!(live_res.is_none());
    assert!(master_res.is_none());
    assert!(encrypted_res.is_none());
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

    let relative_segments = parse_vod_playlist(playlist_url, relative_body, false);
    let absolute_segments = parse_vod_playlist(playlist_url, absolute_body, false);

    assert_eq!(
        relative_segments,
        Some(vec![
            HlsSegment {
                url: "https://cdn.example.com/hls/aac_96k/init.mp4".to_string(),
                byte_range: None,
            },
            HlsSegment {
                url: "https://cdn.example.com/hls/aac_96k/data000.m4s".to_string(),
                byte_range: None,
            },
            HlsSegment {
                url: "https://other.example.com/data001.m4s".to_string(),
                byte_range: None,
            },
        ])
    );
    assert_eq!(
        absolute_segments,
        Some(vec![
            HlsSegment {
                url: "https://other.example.com/init.mp4?sig=1".to_string(),
                byte_range: None,
            },
            HlsSegment {
                url: "https://cdn.example.com/hls/aac_96k/data000.m4s".to_string(),
                byte_range: None,
            },
            HlsSegment {
                url: "https://other.example.com/data001.m4s".to_string(),
                byte_range: None,
            },
        ])
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_fmp4_vod_segments_rejects_invalid_and_unsupported_playlists() {
    let url = "https://cdn.example.com/playlist.m3u8";
    let encrypted = "#EXTM3U\n#EXT-X-KEY:METHOD=AES-128,URI=\"k\"\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";
    let zero_byterange = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"0@0\"\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";
    let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=128000\n#EXT-X-MAP:URI=\"init.mp4\"\nlow.m3u8\n#EXT-X-ENDLIST\n";
    let live = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:5.0,\nseg0.m4s\n";
    let multi_map = "#EXTM3U\n#EXT-X-MAP:URI=\"init0.mp4\"\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-MAP:URI=\"init1.mp4\"\n#EXTINF:5.0,\nseg1.m4s\n#EXT-X-ENDLIST\n";
    let no_segments = "#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXT-X-ENDLIST\n";
    let cenc_without_map = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI=\"data:text/plain;base64,AAAA\"\n#EXTINF:5.0,\nseg0.m4s\n#EXT-X-ENDLIST\n";

    let encrypted_res = parse_vod_playlist(url, encrypted, false);
    let zero_byterange_res = parse_vod_playlist(url, zero_byterange, false);
    let master_res = parse_vod_playlist(url, master, false);
    let live_res = parse_vod_playlist(url, live, false);
    let multi_map_res = parse_vod_playlist(url, multi_map, false);
    let no_segments_res = parse_vod_playlist(url, no_segments, false);
    let cenc_without_map_res = parse_vod_playlist(url, cenc_without_map, true);

    assert!(encrypted_res.is_none());
    assert!(zero_byterange_res.is_none());
    assert!(master_res.is_none());
    assert!(live_res.is_none());
    assert!(multi_map_res.is_none());
    assert!(no_segments_res.is_none());
    assert!(cenc_without_map_res.is_none());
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

    let ctr_disabled = parse_vod_playlist(url, ctr_playlist, false);
    let ctr_enabled = parse_vod_playlist(url, ctr_playlist, true);
    let cbcs_enabled = parse_vod_playlist(url, cbcs_playlist, true);
    let aes128_enabled = parse_vod_playlist(url, aes128_playlist, true);

    assert!(ctr_disabled.is_none());
    assert_eq!(
        ctr_enabled,
        Some(vec![
            HlsSegment {
                url: "https://cdn.example.com/init.mp4".to_string(),
                byte_range: None,
            },
            HlsSegment {
                url: "https://cdn.example.com/seg0.m4s".to_string(),
                byte_range: None,
            },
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

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_playlist_supports_iso_23001_7_and_collapses_contiguous_byterange() {
    let url = "https://aod-ssl.itunes.apple.com/assets/track.m3u8";
    let playlist = "\
#EXTM3U
#EXT-X-TARGETDURATION:10
#EXT-X-VERSION:7
#EXT-X-PLAYLIST-TYPE:VOD
#EXT-X-KEY:METHOD=ISO-23001-7,URI=\"data:;base64,AAAA\"
#EXT-X-MAP:URI=\"track.mp4\",BYTERANGE=\"1006@0\"
#EXTINF:9.98,
#EXT-X-BYTERANGE:344598@1006
track.mp4
#EXTINF:9.98,
#EXT-X-BYTERANGE:363229@345604
track.mp4
#EXT-X-ENDLIST
";

    let disabled = parse_vod_playlist(url, playlist, false);
    let enabled = parse_vod_playlist(url, playlist, true);

    assert!(disabled.is_none());
    assert_eq!(
        enabled,
        Some(vec![HlsSegment {
            url: "https://aod-ssl.itunes.apple.com/assets/track.mp4".to_string(),
            byte_range: Some(HlsByteRange {
                start: 0,
                end: 708832,
            }),
        }])
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_playlist_preserves_non_contiguous_byterange_segments() {
    let url = "https://cdn.example.com/assets/track.m3u8";
    let playlist = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI=\"init.mp4\",BYTERANGE=\"100@0\"
#EXTINF:10.0,
#EXT-X-BYTERANGE:200@500
track.mp4
#EXTINF:10.0,
#EXT-X-BYTERANGE:150@800
track.mp4
#EXT-X-ENDLIST
";

    let segments = parse_vod_playlist(url, playlist, false);

    assert_eq!(
        segments,
        Some(vec![
            HlsSegment {
                url: "https://cdn.example.com/assets/init.mp4".to_string(),
                byte_range: Some(HlsByteRange { start: 0, end: 99 }),
            },
            HlsSegment {
                url: "https://cdn.example.com/assets/track.mp4".to_string(),
                byte_range: Some(HlsByteRange {
                    start: 500,
                    end: 699,
                }),
            },
            HlsSegment {
                url: "https://cdn.example.com/assets/track.mp4".to_string(),
                byte_range: Some(HlsByteRange {
                    start: 800,
                    end: 949,
                }),
            },
        ])
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_playlist_resolves_implicit_byterange_offsets() {
    let url = "https://cdn.example.com/assets/track.m3u8";
    let playlist = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-MAP:URI=\"track.mp4\",BYTERANGE=\"100@0\"
#EXTINF:10.0,
#EXT-X-BYTERANGE:200
track.mp4
#EXTINF:10.0,
#EXT-X-BYTERANGE:50
track.mp4
#EXT-X-ENDLIST
";

    let segments = parse_vod_playlist(url, playlist, false);

    assert_eq!(
        segments,
        Some(vec![HlsSegment {
            url: "https://cdn.example.com/assets/track.mp4".to_string(),
            byte_range: Some(HlsByteRange { start: 0, end: 349 }),
        }])
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_hls_cache_downloader_caches_iso_23001_7_byterange_fmp4() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let cache_dir = TempDir::new("hls_cache_iso_23001_7").unwrap();
    let init_bytes = b"FTYP-INIT!";
    let seg0_bytes = b"MOOF-SEG-0";
    let seg1_bytes = b"MOOF-SEG-1";
    let full_bytes = [
        init_bytes.as_slice(),
        seg0_bytes.as_slice(),
        seg1_bytes.as_slice(),
    ]
    .concat();
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        let playlist = format!(
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=ISO-23001-7,URI=\"data:;base64,AAAA\"\n#EXT-X-MAP:URI=\"{}/track.mp4\",BYTERANGE=\"10@0\"\n#EXTINF:5.0,\n#EXT-X-BYTERANGE:10@10\n{}/track.mp4\n#EXTINF:5.0,\n#EXT-X-BYTERANGE:10@20\n{}/track.mp4\n#EXT-X-ENDLIST\n",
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
            .and(path("/track.mp4"))
            .and(header("Range", "bytes=0-29"))
            .respond_with(ResponseTemplate::new(206).set_body_bytes(full_bytes.clone()))
            .expect(1)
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
        "hls-iso-23001-7-key".to_string(),
        key_hash,
    )
    .expect("open session");
    let mut reader = CachedHttpReader::new(session);
    let mut output = Vec::new();
    reader
        .read_to_end(&mut output)
        .expect("read cached ISO-23001-7 HLS");

    assert!(HlsCacheDownloader.can_download(&url));
    assert_eq!(output, full_bytes);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_hls_url_matches_inline_base64_data_uris() {
    let encoded = STANDARD.encode("#EXTM3U\n#EXT-X-ENDLIST\n");
    let apple = format!("data:application/vnd.apple.mpegurl;base64,{encoded}");
    let x_mpeg = format!("data:application/x-mpegurl;base64,{encoded}");
    let audio = format!("data:audio/mpegurl;base64,{encoded}");
    let bad = "data:application/vnd.apple.mpegurl;base64,!!!";

    let apple_ok = is_hls_url(&apple);
    let x_mpeg_ok = is_hls_url(&x_mpeg);
    let audio_ok = is_hls_url(&audio);
    let bad_ok = is_hls_url(bad);

    assert!(apple_ok);
    assert!(x_mpeg_ok);
    assert!(audio_ok);
    assert!(!bad_ok);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_hls_cache_downloader_caches_inline_base64_cenc_ctr_playlist() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let cache_dir = TempDir::new("hls_cache_inline_b64").unwrap();
    let init_bytes = b"B64-INIT!";
    let seg0_bytes = b"B64-SEG-0";
    let server = rt.block_on(async {
        let server = MockServer::start().await;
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
    let playlist = format!(
        "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-KEY:METHOD=SAMPLE-AES-CTR,URI=\"data:;base64,AAAA\"\n#EXT-X-MAP:URI=\"{}/init.mp4\"\n#EXTINF:5.0,\n{}/seg0.m4s\n#EXT-X-ENDLIST\n",
        server.uri(),
        server.uri()
    );
    let data_url = format!(
        "data:application/vnd.apple.mpegurl;base64,{}",
        STANDARD.encode(playlist)
    );
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));
    let key_hash = Some(hash_key("00112233445566778899aabbccddeeff"));

    let session = ChunkCacheSession::open(
        data_url.clone(),
        manager,
        "hls-inline-b64".to_string(),
        key_hash,
    )
    .expect("open session");
    let mut reader = CachedHttpReader::new(session);
    let mut output = Vec::new();
    reader
        .read_to_end(&mut output)
        .expect("read cached inline base64 HLS");

    assert!(HlsCacheDownloader.can_download(&data_url));
    assert_eq!(
        output,
        [init_bytes.as_slice(), seg0_bytes.as_slice()].concat()
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_resolve_master_playlist_url_picks_best_decodable_audio_variant() {
    let master_url = "https://cdn.example.com/master.m3u8";
    let body = "\
#EXTM3U
#EXT-X-MEDIA:TYPE=AUDIO,GROUP-ID=\"audio-hi\",NAME=\"Stereo\",DEFAULT=YES,URI=\"audio_hi.m3u8\"
#EXT-X-STREAM-INF:BANDWIDTH=64000,CODECS=\"mp4a.40.5\"
low.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=512000,CODECS=\"ac-4\"
unsupported.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=256000,CODECS=\"mp4a.40.2\",AUDIO=\"audio-hi\"
main.m3u8
";

    let resolved = resolve_master_playlist_url(master_url, body);

    assert_eq!(
        resolved.as_deref(),
        Some("https://cdn.example.com/audio_hi.m3u8")
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_playlist_sample_aes_requires_allow_encrypted() {
    let url = "https://cdn.example.com/stream.m3u8";
    let body = "\
#EXTM3U
#EXT-X-VERSION:7
#EXT-X-KEY:METHOD=SAMPLE-AES,URI=\"data:text/plain;base64,AAAA\",KEYFORMAT=\"urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed\"
#EXT-X-MAP:URI=\"init.mp4\"
#EXTINF:5.0,
seg0.m4s
#EXT-X-ENDLIST
";

    let disallowed = parse_vod_playlist(url, body, false);
    let allowed = parse_vod_playlist(url, body, true);

    assert!(disallowed.is_none());
    assert_eq!(allowed.unwrap().len(), 2);
}
