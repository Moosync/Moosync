use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use prost::Message;
use sabr::{
    proto::{
        FormatId, FormatInitializationMetadata, MediaHeader, NextRequestPolicy,
        SabrError as ProtoSabrError, SabrRedirect, StreamProtectionStatus,
    },
    ump::{PartType, write_part},
};
use tracing::Instrument;
use tracing_test::traced_test;
use wiremock::{
    Mock, MockServer, Request, Respond, ResponseTemplate,
    matchers::{method, query_param},
};

use super::{
    SabrError,
    config::SabrConfig,
    fetcher::{SabrCancelToken, SabrSegmentSink, stream_sabr_audio_at},
};

struct CollectingSink {
    bytes: Vec<u8>,
}

impl SabrSegmentSink for CollectingSink {
    #[tracing::instrument(level = "trace", skip_all)]
    fn on_segment<'a>(
        &'a mut self,
        bytes: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<(), SabrError>> + Send + 'a>> {
        Box::pin(
            async move {
                self.bytes.extend_from_slice(&bytes);
                Ok(())
            }
            .in_current_span(),
        )
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn wait_if_paused<'a>(&'a mut self) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move { true }.in_current_span())
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn encode_ump_segment(header_id: u8, segment_num: Option<i32>, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let header = MediaHeader {
        header_id: Some(u32::from(header_id)),
        itag: Some(140),
        lmt: Some(1000),
        is_initialization_segment: Some(segment_num.is_none()),
        segment_num,
        start_ms: Some(0),
        duration_ms: Some(1000),
        ..Default::default()
    };
    write_part(PartType::MEDIA_HEADER, &header.encode_to_vec(), &mut out).unwrap();
    let mut media_payload = vec![header_id];
    media_payload.extend_from_slice(payload);
    write_part(PartType::MEDIA, &media_payload, &mut out).unwrap();
    write_part(PartType::MEDIA_END, &[header_id], &mut out).unwrap();
    out
}

#[tracing::instrument(level = "debug", skip_all)]
fn test_config(url: &str) -> SabrConfig {
    let raw = format!(
        "sabr://stream?url={}&ustreamer_config=AQID&itag=140&lmt=1000",
        url.replace(':', "%3A").replace('/', "%2F")
    );
    SabrConfig::parse(&raw).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetcher_streams_across_multiple_requests_and_redirects() {
    let server_one = MockServer::start().await;
    let server_two = MockServer::start().await;

    let mut body_one = Vec::new();
    write_part(
        PartType::FORMAT_INITIALIZATION_METADATA,
        &FormatInitializationMetadata {
            format_id: Some(FormatId {
                itag: Some(140),
                last_modified: Some(1000),
                xtags: None,
            }),
            end_segment_num: Some(2),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut body_one,
    )
    .unwrap();
    body_one.extend_from_slice(&encode_ump_segment(1, None, b"init-"));
    body_one.extend_from_slice(&encode_ump_segment(2, Some(1), b"seg1-"));
    write_part(
        PartType::NEXT_REQUEST_POLICY,
        &NextRequestPolicy {
            backoff_time_ms: Some(5),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut body_one,
    )
    .unwrap();
    write_part(
        PartType::SABR_REDIRECT,
        &SabrRedirect {
            url: Some(format!("{}/sabr2", server_two.uri())),
        }
        .encode_to_vec(),
        &mut body_one,
    )
    .unwrap();

    let mut body_two = encode_ump_segment(3, Some(2), b"seg2");
    write_part(PartType::END_OF_TRACK, &[], &mut body_two).unwrap();

    Mock::given(method("POST"))
        .and(query_param("rn", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/vnd.yt-ump")
                .set_body_bytes(body_one),
        )
        .mount(&server_one)
        .await;

    Mock::given(method("POST"))
        .and(query_param("rn", "2"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "application/vnd.yt-ump")
                .set_body_bytes(body_two),
        )
        .mount(&server_two)
        .await;

    let config = test_config(&format!("{}/sabr", server_one.uri()));
    let mut sink = CollectingSink { bytes: Vec::new() };
    let cancel = Arc::new(SabrCancelToken::new());

    let result = stream_sabr_audio_at(&config, 0, &mut sink, cancel).await;

    assert!(result.is_ok());
    assert_eq!(sink.bytes, b"init-seg1-seg2");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetcher_reports_http_and_sabr_errors() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&server)
        .await;
    let config = test_config(&format!("{}/sabr", server.uri()));
    let mut sink = CollectingSink { bytes: Vec::new() };

    let http_err =
        stream_sabr_audio_at(&config, 0, &mut sink, Arc::new(SabrCancelToken::new())).await;

    assert!(matches!(http_err, Err(SabrError::Http(_))));

    let server_err = MockServer::start().await;
    let mut err_body = Vec::new();
    write_part(
        PartType::SABR_ERROR,
        &ProtoSabrError {
            kind: Some("EXPIRED".to_string()),
            code: Some(410),
        }
        .encode_to_vec(),
        &mut err_body,
    )
    .unwrap();
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(err_body))
        .mount(&server_err)
        .await;
    let err_config = test_config(&format!("{}/sabr", server_err.uri()));

    let sabr_err =
        stream_sabr_audio_at(&err_config, 0, &mut sink, Arc::new(SabrCancelToken::new())).await;

    assert!(matches!(sabr_err, Err(SabrError::ServerError { .. })));

    let server_rejected = MockServer::start().await;
    let mut rejected_body = Vec::new();
    write_part(
        PartType::STREAM_PROTECTION_STATUS,
        &StreamProtectionStatus {
            status: Some(3),
            max_retries: None,
        }
        .encode_to_vec(),
        &mut rejected_body,
    )
    .unwrap();
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(rejected_body))
        .mount(&server_rejected)
        .await;
    let rejected_config = test_config(&format!("{}/sabr", server_rejected.uri()));

    let rejected_err = stream_sabr_audio_at(
        &rejected_config,
        0,
        &mut sink,
        Arc::new(SabrCancelToken::new()),
    )
    .await;

    assert_eq!(rejected_err, Err(SabrError::StreamRejected));
}

struct EmptyResponder {
    hits: Arc<AtomicUsize>,
}

impl Respond for EmptyResponder {
    #[tracing::instrument(level = "trace", skip_all)]
    fn respond(&self, _req: &Request) -> ResponseTemplate {
        self.hits.fetch_add(1, Ordering::SeqCst);
        ResponseTemplate::new(200).set_body_bytes(Vec::new())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetcher_aborts_after_stall_limit() {
    let server = MockServer::start().await;
    let hits = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST"))
        .respond_with(EmptyResponder {
            hits: Arc::clone(&hits),
        })
        .mount(&server)
        .await;
    let config = test_config(&format!("{}/sabr", server.uri()));
    let mut sink = CollectingSink { bytes: Vec::new() };

    let result =
        stream_sabr_audio_at(&config, 0, &mut sink, Arc::new(SabrCancelToken::new())).await;

    assert_eq!(result, Err(SabrError::Stalled));
    assert_eq!(hits.load(Ordering::SeqCst), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_fetcher_retries_backoff_after_init_only_response() {
    let server = MockServer::start().await;
    let mut body_one = Vec::new();
    write_part(
        PartType::FORMAT_INITIALIZATION_METADATA,
        &FormatInitializationMetadata {
            format_id: Some(FormatId {
                itag: Some(140),
                last_modified: Some(1000),
                xtags: None,
            }),
            end_segment_num: Some(2),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut body_one,
    )
    .unwrap();
    body_one.extend_from_slice(&encode_ump_segment(1, None, b"init-"));

    let mut body_two = Vec::new();
    write_part(
        PartType::NEXT_REQUEST_POLICY,
        &NextRequestPolicy {
            backoff_time_ms: Some(10),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut body_two,
    )
    .unwrap();

    let mut body_three = encode_ump_segment(2, Some(1), b"seg1");
    write_part(PartType::END_OF_TRACK, &[], &mut body_three).unwrap();

    Mock::given(method("POST"))
        .and(query_param("rn", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body_one))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(query_param("rn", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body_two))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(query_param("rn", "3"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body_three))
        .mount(&server)
        .await;

    let config = test_config(&format!("{}/sabr", server.uri()));
    let mut sink = CollectingSink { bytes: Vec::new() };

    let result =
        stream_sabr_audio_at(&config, 90_000, &mut sink, Arc::new(SabrCancelToken::new())).await;

    assert_eq!(result, Ok(()));
    assert_eq!(sink.bytes, b"init-seg1");
}
