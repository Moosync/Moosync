use std::{io::Read, sync::Arc};

use base64::{Engine, engine::general_purpose::STANDARD};
use cache::CacheManager;
use tempdir::TempDir;
use tokio::runtime::Runtime;
use wiremock::{
    Mock, MockServer, ResponseTemplate,
    matchers::{method, path},
};

use super::{
    dash::{
        DashCacheDownloader, DashSegment, audio_codec_preference_rank, extract_default_kid,
        is_dash_url, is_supported_audio_codec, parse_vod_dash_manifest,
    },
    downloader::{CacheDownloader, ChunkCacheSession},
    reader::CachedHttpReader,
    sparse_file::hash_key,
};

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_dash_url_matches_mpd_and_base64_data_uri() {
    let remote_mpd = "https://cdn.example.com/audio/stream.mpd?sig=abc";
    let inline_mpd = format!(
        "data:application/dash+xml;base64,{}",
        STANDARD.encode("<MPD></MPD>")
    );
    let uppercase_inline = format!(
        "DATA:APPLICATION/DASH+XML;BASE64,{}",
        STANDARD.encode("<MPD></MPD>")
    );
    let not_dash = "https://cdn.example.com/audio/track.mp3";
    let bad_data = "data:application/dash+xml;base64,!!!";

    let remote_ok = is_dash_url(remote_mpd);
    let inline_ok = is_dash_url(&inline_mpd);
    let upper_ok = is_dash_url(&uppercase_inline);
    let mp3_ok = is_dash_url(not_dash);
    let bad_ok = is_dash_url(bad_data);

    assert!(remote_ok);
    assert!(inline_ok);
    assert!(upper_ok);
    assert!(!mp3_ok);
    assert!(!bad_ok);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_dash_segment_template_number() {
    let mpd_url = "https://cdn.example.com/dash/audio.mpd";
    let xml = r#"
    <MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT4S">
      <Period>
        <AdaptationSet mimeType="audio/mp4">
          <Representation id="flac" bandwidth="1411000" codecs="flac">
            <SegmentTemplate initialization="init.mp4" media="seg-$Number$.m4s" duration="2" timescale="1" startNumber="1" />
          </Representation>
        </AdaptationSet>
      </Period>
    </MPD>
    "#;

    let segments = parse_vod_dash_manifest(mpd_url, xml, false);

    assert_eq!(
        segments,
        Some(vec![
            DashSegment {
                url: "https://cdn.example.com/dash/init.mp4".to_string(),
                byte_range: None,
            },
            DashSegment {
                url: "https://cdn.example.com/dash/seg-1.m4s".to_string(),
                byte_range: None,
            },
            DashSegment {
                url: "https://cdn.example.com/dash/seg-2.m4s".to_string(),
                byte_range: None,
            },
        ])
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_dash_segment_template_timeline_with_repeats() {
    let mpd_url = "https://cdn.example.com/hires/manifest.mpd";
    let xml = r#"
    <MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT6S">
      <Period>
        <AdaptationSet mimeType="audio/mp4">
          <Representation id="audio" bandwidth="2000000" codecs="flac">
            <SegmentTemplate initialization="https://seg.example.com/0.mp4" media="https://seg.example.com/$Number$.mp4" startNumber="1" timescale="1000">
              <SegmentTimeline>
                <S d="2000" r="2" />
              </SegmentTimeline>
            </SegmentTemplate>
          </Representation>
        </AdaptationSet>
      </Period>
    </MPD>
    "#;

    let segments = parse_vod_dash_manifest(mpd_url, xml, false);

    assert_eq!(
        segments,
        Some(vec![
            DashSegment {
                url: "https://seg.example.com/0.mp4".to_string(),
                byte_range: None,
            },
            DashSegment {
                url: "https://seg.example.com/1.mp4".to_string(),
                byte_range: None,
            },
            DashSegment {
                url: "https://seg.example.com/2.mp4".to_string(),
                byte_range: None,
            },
            DashSegment {
                url: "https://seg.example.com/3.mp4".to_string(),
                byte_range: None,
            },
        ])
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_dash_segment_list() {
    let mpd_url = "https://cdn.example.com/list/manifest.mpd";
    let xml = r#"
    <MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT4S">
      <Period>
        <AdaptationSet mimeType="audio/mp4">
          <Representation id="audio" bandwidth="320000">
            <SegmentList duration="2" timescale="1">
              <Initialization sourceURL="init.mp4" />
              <SegmentURL media="part1.m4s" />
              <SegmentURL media="part2.m4s" />
            </SegmentList>
          </Representation>
        </AdaptationSet>
      </Period>
    </MPD>
    "#;

    let segments = parse_vod_dash_manifest(mpd_url, xml, false);

    assert_eq!(
        segments,
        Some(vec![
            DashSegment {
                url: "https://cdn.example.com/list/init.mp4".to_string(),
                byte_range: None,
            },
            DashSegment {
                url: "https://cdn.example.com/list/part1.m4s".to_string(),
                byte_range: None,
            },
            DashSegment {
                url: "https://cdn.example.com/list/part2.m4s".to_string(),
                byte_range: None,
            },
        ])
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_dash_encrypted_cenc_rejected_without_key() {
    let mpd_url = "https://cdn.example.com/drm/stream.mpd";
    let xml = r#"
    <MPD xmlns="urn:mpeg:dash:schema:mpd:2011" xmlns:cenc="urn:mpeg:cenc:2013" type="static" mediaPresentationDuration="PT2S">
      <Period>
        <AdaptationSet mimeType="audio/mp4">
          <ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cenc" cenc:default_KID="00112233-4455-6677-8899-aabbccddeeff" />
          <Representation id="audio" bandwidth="320000">
            <SegmentTemplate initialization="init.mp4" media="seg-$Number$.m4s" duration="2" timescale="1" startNumber="1" />
          </Representation>
        </AdaptationSet>
      </Period>
    </MPD>
    "#;

    let without_key = parse_vod_dash_manifest(mpd_url, xml, false);
    let with_key = parse_vod_dash_manifest(mpd_url, xml, true);
    let kid = extract_default_kid(xml);

    assert!(without_key.is_none());
    assert!(with_key.is_some());
    assert_eq!(kid.as_deref(), Some("00112233445566778899aabbccddeeff"));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_vod_dash_encrypted_cbcs_allowed_with_key() {
    let mpd_url = "https://cdn.example.com/cbcs/stream.mpd";
    let xml = r#"
    <MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT2S">
      <Period>
        <AdaptationSet mimeType="audio/mp4">
          <ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cbcs" />
          <Representation id="audio" bandwidth="320000">
            <SegmentTemplate initialization="init.mp4" media="seg-$Number$.m4s" duration="2" timescale="1" startNumber="1" />
          </Representation>
        </AdaptationSet>
      </Period>
    </MPD>
    "#;

    let without_key = parse_vod_dash_manifest(mpd_url, xml, false);
    let with_key = parse_vod_dash_manifest(mpd_url, xml, true);

    assert!(without_key.is_none());
    assert_eq!(with_key.unwrap().len(), 2);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_dash_cache_downloader_caches_inline_base64_manifest() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let cache_dir = TempDir::new("dash_cache_inline").unwrap();
    let init_bytes = b"FTYP-INIT!";
    let seg1_bytes = b"MOOF-SEG-1";
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/init.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(init_bytes.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/1.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(seg1_bytes.to_vec()))
            .mount(&server)
            .await;
        server
    });
    let xml = format!(
        r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT2S"><Period><AdaptationSet mimeType="audio/mp4"><Representation id="hires" bandwidth="1500000" codecs="flac"><SegmentTemplate initialization="{}/init.mp4" media="{}/$Number$.mp4" duration="2" timescale="1" startNumber="1" /></Representation></AdaptationSet></Period></MPD>"#,
        server.uri(),
        server.uri()
    );
    let data_url = format!("data:application/dash+xml;base64,{}", STANDARD.encode(xml));
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));

    let session = ChunkCacheSession::open(
        data_url.clone(),
        manager,
        "dash-inline-test".to_string(),
        None,
    )
    .expect("open session");
    let mut reader = CachedHttpReader::new(session);
    let mut output = Vec::new();
    reader.read_to_end(&mut output).expect("read cached DASH");

    assert!(DashCacheDownloader.can_download(&data_url));
    assert_eq!(
        output,
        [init_bytes.as_slice(), seg1_bytes.as_slice()].concat()
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_dash_cache_downloader_caches_remote_encrypted_mpd() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let cache_dir = TempDir::new("dash_cache_encrypted").unwrap();
    let init_bytes = b"ENC-INIT!";
    let seg1_bytes = b"ENC-SEG-1";
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        let xml = r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT2S"><Period><AdaptationSet mimeType="audio/mp4"><ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cenc" /><Representation id="audio" bandwidth="320000"><SegmentTemplate initialization="init.mp4" media="seg-$Number$.m4s" duration="2" timescale="1" startNumber="1" /></Representation></AdaptationSet></Period></MPD>"#;
        Mock::given(method("GET"))
            .and(path("/stream.mpd"))
            .respond_with(ResponseTemplate::new(200).set_body_string(xml))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/init.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(init_bytes.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/seg-1.m4s"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(seg1_bytes.to_vec()))
            .mount(&server)
            .await;
        server
    });
    let mpd_url = format!("{}/stream.mpd", server.uri());
    let manager = Arc::new(CacheManager::new(cache_dir.path().to_path_buf()));
    let key_hash = Some(hash_key("00112233445566778899aabbccddeeff"));

    let session = ChunkCacheSession::open(
        mpd_url,
        manager,
        "dash-encrypted-test".to_string(),
        key_hash,
    )
    .expect("open session");
    let mut reader = CachedHttpReader::new(session);
    let mut output = Vec::new();
    reader
        .read_to_end(&mut output)
        .expect("read cached encrypted DASH");

    assert_eq!(
        output,
        [init_bytes.as_slice(), seg1_bytes.as_slice()].concat()
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_dash_cache_downloader_in_memory_encrypted_stream() {
    let rt = Runtime::new().unwrap();
    let _guard = rt.enter();
    let init_bytes = b"MEM-INIT!";
    let seg1_bytes = b"MEM-SEG-1";
    let server = rt.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/init.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(init_bytes.to_vec()))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/1.mp4"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(seg1_bytes.to_vec()))
            .mount(&server)
            .await;
        server
    });
    let xml = format!(
        r#"<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT2S"><Period><AdaptationSet mimeType="audio/mp4"><ContentProtection schemeIdUri="urn:mpeg:dash:mp4protection:2011" value="cenc" /><Representation id="audio" bandwidth="320000"><SegmentTemplate initialization="{}/init.mp4" media="{}/$Number$.mp4" duration="2" timescale="1" startNumber="1" /></Representation></AdaptationSet></Period></MPD>"#,
        server.uri(),
        server.uri()
    );
    let data_url = format!("data:application/dash+xml;base64,{}", STANDARD.encode(xml));
    let key_hash = Some(hash_key("00112233445566778899aabbccddeeff"));

    let session =
        ChunkCacheSession::open_in_memory(data_url, 0, key_hash, false).expect("open memory");
    let mut reader = CachedHttpReader::new(session);
    let mut output = Vec::new();
    reader
        .read_to_end(&mut output)
        .expect("read in-memory encrypted DASH");

    assert_eq!(
        output,
        [init_bytes.as_slice(), seg1_bytes.as_slice()].concat()
    );
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_supported_audio_codec_and_preference_rank() {
    let aac_ok = is_supported_audio_codec(Some("mp4a.40.2"));
    let alac_ok = is_supported_audio_codec(Some("alac"));
    let eac3_ok = is_supported_audio_codec(Some("ec-3"));
    let opus_ok = is_supported_audio_codec(Some("opus"));
    let flac_ok = is_supported_audio_codec(Some("flac"));
    let none_ok = is_supported_audio_codec(None);
    let ac4_ok = is_supported_audio_codec(Some("ac-4"));
    let dtsc_ok = is_supported_audio_codec(Some("dtsc"));
    let aac_rank = audio_codec_preference_rank(Some("mp4a.40.2"));
    let alac_rank = audio_codec_preference_rank(Some("alac"));

    assert!(aac_ok);
    assert!(alac_ok);
    assert!(eac3_ok);
    assert!(opus_ok);
    assert!(flac_ok);
    assert!(none_ok);
    assert!(!ac4_ok);
    assert!(!dtsc_ok);
    assert!(aac_rank >= alac_rank);
}
