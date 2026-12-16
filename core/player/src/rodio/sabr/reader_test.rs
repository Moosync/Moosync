use std::io::{ErrorKind, Read, Seek, SeekFrom};

use prost::Message;
use sabr::{
    proto::{FormatId, FormatInitializationMetadata, MediaHeader},
    ump::{PartType, write_part},
};
use tracing_test::traced_test;
use types::player::CachedStream;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

use super::{config::SabrConfig, reader::SabrStreamReader};

#[tracing::instrument(level = "debug", skip_all)]
fn build_ump_payload(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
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
        &mut out,
    )
    .unwrap();

    let init_header = MediaHeader {
        header_id: Some(1),
        itag: Some(140),
        lmt: Some(1000),
        is_initialization_segment: Some(true),
        ..Default::default()
    };
    write_part(
        PartType::MEDIA_HEADER,
        &init_header.encode_to_vec(),
        &mut out,
    )
    .unwrap();
    let mut init_data = vec![1u8];
    init_data.extend_from_slice(&payload[..payload.len() / 2]);
    write_part(PartType::MEDIA, &init_data, &mut out).unwrap();
    write_part(PartType::MEDIA_END, &[1u8], &mut out).unwrap();

    let seg_header = MediaHeader {
        header_id: Some(2),
        itag: Some(140),
        lmt: Some(1000),
        is_initialization_segment: Some(false),
        segment_num: Some(1),
        start_ms: Some(0),
        duration_ms: Some(1000),
        ..Default::default()
    };
    write_part(
        PartType::MEDIA_HEADER,
        &seg_header.encode_to_vec(),
        &mut out,
    )
    .unwrap();
    let mut seg_data = vec![2u8];
    seg_data.extend_from_slice(&payload[payload.len() / 2..]);
    write_part(PartType::MEDIA, &seg_data, &mut out).unwrap();
    write_part(PartType::MEDIA_END, &[2u8], &mut out).unwrap();
    write_part(PartType::END_OF_TRACK, &[], &mut out).unwrap();
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_sabr_reader_read_seek_and_total_size() {
    let server = MockServer::start().await;
    let expected = b"0123456789abcdefghijklmnopqrstuvwxyz".to_vec();
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(build_ump_payload(&expected)))
        .mount(&server)
        .await;
    let raw = format!(
        "sabr://stream?url={}%2Fsabr&ustreamer_config=AQID&itag=140&lmt=1000",
        server.uri().replace(':', "%3A").replace('/', "%2F")
    );
    let config = SabrConfig::parse(&raw).unwrap();
    let mut reader = SabrStreamReader::open(config);

    let mut full = Vec::new();
    reader.read_to_end(&mut full).unwrap();
    let total = reader.total_size();
    let seek_start = reader.seek(SeekFrom::Start(10)).unwrap();
    let mut after_seek = [0u8; 4];
    reader.read_exact(&mut after_seek).unwrap();
    let seek_end = reader.seek(SeekFrom::End(-4)).unwrap();
    let mut tail = [0u8; 4];
    reader.read_exact(&mut tail).unwrap();

    assert_eq!(full, expected);
    assert_eq!(total, Some(expected.len() as u64));
    assert_eq!(seek_start, 10);
    assert_eq!(&after_seek, b"abcd");
    assert_eq!(seek_end, (expected.len() - 4) as u64);
    assert_eq!(&tail, b"wxyz");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_sabr_reader_drop_cancels_cleanly_on_error_or_pending() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .mount(&server)
        .await;
    let raw = format!(
        "sabr://stream?url={}%2Fsabr&ustreamer_config=AQID&itag=140&lmt=1000",
        server.uri().replace(':', "%3A").replace('/', "%2F")
    );
    let config = SabrConfig::parse(&raw).unwrap();
    let mut reader = SabrStreamReader::open(config);

    let seek_end_before_eof = reader.seek(SeekFrom::End(0));
    let mut buf = [0u8; 16];
    let read_err = reader.read(&mut buf);

    assert_eq!(
        seek_end_before_eof.unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    assert!(read_err.is_err());
}
