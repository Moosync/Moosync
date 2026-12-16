use prost::Message;
use sabr::{
    proto::{
        FormatId, FormatInitializationMetadata, MediaHeader, NextRequestPolicy,
        SabrContextSendingPolicy, SabrContextUpdate, SabrError as ProtoSabrError, SabrRedirect,
        StreamProtectionStatus, TimeRange, VideoPlaybackAbrRequest,
    },
    ump::{PartType, UmpReader, write_part},
};
use tracing_test::traced_test;
use url::Url;

use super::{
    SabrError,
    config::SabrConfig,
    session::{AudioSabrSession, SabrEvent},
};

#[tracing::instrument(level = "debug", skip_all)]
fn sample_config() -> SabrConfig {
    SabrConfig {
        streaming_url: Url::parse("https://example.com/sabr").unwrap(),
        ustreamer_config: vec![1, 2, 3],
        format_id: FormatId {
            itag: Some(140),
            last_modified: Some(1000),
            xtags: None,
        },
        mime_type: Some("audio/mp4".to_string()),
        po_token: Some(b"po-secret".to_vec()),
        client_name: Some(3),
        client_version: Some("20.10.38".to_string()),
        duration_ms: None,
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn parse_parts(bytes: &[u8]) -> Vec<sabr::ump::Part> {
    let mut reader = UmpReader::new();
    reader.push(bytes);
    let mut parts = Vec::new();
    while let Some(part) = reader.next_part().unwrap() {
        parts.push(part);
    }
    parts
}

#[tracing::instrument(level = "debug", skip_all)]
fn write_media_header(
    out: &mut Vec<u8>,
    header_id: u32,
    itag: i32,
    segment_num: Option<i32>,
    duration_ms: i64,
) {
    let header = MediaHeader {
        header_id: Some(header_id),
        itag: Some(itag),
        lmt: Some(1000),
        is_initialization_segment: Some(segment_num.is_none()),
        segment_num,
        start_ms: Some(0),
        duration_ms: Some(duration_ms),
        ..Default::default()
    };
    write_part(PartType::MEDIA_HEADER, &header.encode_to_vec(), out).unwrap();
}

#[tracing::instrument(level = "debug", skip_all)]
fn write_media_segment(
    out: &mut Vec<u8>,
    header_id: u8,
    itag: i32,
    segment_num: Option<i32>,
    duration_ms: i64,
    payload: &[u8],
) {
    write_media_header(out, u32::from(header_id), itag, segment_num, duration_ms);
    let mut data_part = vec![header_id];
    data_part.extend_from_slice(payload);
    write_part(PartType::MEDIA, &data_part, out).unwrap();
    write_part(PartType::MEDIA_END, &[header_id], out).unwrap();
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_session_initial_request_body_audio_only() {
    let session = AudioSabrSession::new_at(&sample_config(), 0);

    let encoded = session.request_body();
    let decoded = VideoPlaybackAbrRequest::decode(encoded.as_slice()).unwrap();

    assert_eq!(decoded.selected_audio_format_ids.len(), 1);
    assert_eq!(decoded.selected_audio_format_ids[0].itag, Some(140));
    assert!(decoded.selected_video_format_ids.is_empty());
    assert_eq!(
        decoded
            .client_abr_state
            .as_ref()
            .and_then(|s| s.enabled_track_types_bitfield),
        Some(1)
    );
    assert_eq!(decoded.video_playback_ustreamer_config, Some(vec![1, 2, 3]));
    assert_eq!(
        decoded
            .streamer_context
            .as_ref()
            .and_then(|c| c.po_token.clone()),
        Some(b"po-secret".to_vec())
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_session_receives_init_and_segments_to_completion() {
    let mut session = AudioSabrSession::new_at(&sample_config(), 0);
    let mut stream = Vec::new();
    let init_meta = FormatInitializationMetadata {
        format_id: Some(FormatId {
            itag: Some(140),
            last_modified: Some(1000),
            xtags: None,
        }),
        end_segment_num: Some(2),
        end_time_ms: Some(10_000),
        ..Default::default()
    };
    write_part(
        PartType::FORMAT_INITIALIZATION_METADATA,
        &init_meta.encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_media_segment(&mut stream, 1, 140, None, 0, b"init");
    write_media_segment(&mut stream, 2, 137, Some(1), 5000, b"ignored-video");
    write_media_segment(&mut stream, 3, 140, Some(1), 5000, b"seg1");
    write_media_segment(&mut stream, 4, 140, Some(3), 5000, b"gap");
    write_media_segment(&mut stream, 5, 140, Some(2), 5000, b"seg2");

    let mut assembled = Vec::new();
    for part in parse_parts(&stream) {
        if let Some(SabrEvent::Data(bytes)) = session.handle(&part).unwrap() {
            assembled.extend_from_slice(bytes);
        }
    }
    let next_req = VideoPlaybackAbrRequest::decode(session.request_body().as_slice()).unwrap();

    assert_eq!(assembled, b"initseg1seg2");
    assert!(session.is_finished());
    assert_eq!(session.stored_segment(), 2);
    assert_eq!(next_req.initialization_format_ids.len(), 1);
    assert_eq!(next_req.buffered_ranges.len(), 1);
    assert_eq!(next_req.buffered_ranges[0].end_segment_index, 2);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_session_policy_contexts_and_sending_policy() {
    let mut session = AudioSabrSession::new_at(&sample_config(), 0);
    let mut stream = Vec::new();
    write_part(
        PartType::NEXT_REQUEST_POLICY,
        &NextRequestPolicy {
            backoff_time_ms: Some(250),
            playback_cookie: Some(b"cookie-1".to_vec()),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(
        PartType::SABR_CONTEXT_UPDATE,
        &SabrContextUpdate {
            kind: Some(5),
            value: Some(b"ctx5".to_vec()),
            send_by_default: Some(true),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(
        PartType::SABR_CONTEXT_UPDATE,
        &SabrContextUpdate {
            kind: Some(9),
            value: Some(b"ctx9".to_vec()),
            send_by_default: Some(false),
            ..Default::default()
        }
        .encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(
        PartType::SABR_CONTEXT_SENDING_POLICY,
        &SabrContextSendingPolicy {
            start_policy: vec![9],
            stop_policy: vec![5],
            discard_policy: vec![],
        }
        .encode_to_vec(),
        &mut stream,
    )
    .unwrap();

    for part in parse_parts(&stream) {
        session.handle(&part).unwrap();
    }
    let req = VideoPlaybackAbrRequest::decode(session.request_body().as_slice()).unwrap();
    let ctx = req.streamer_context.unwrap();

    assert_eq!(session.backoff_ms(), 250);
    assert_eq!(ctx.playback_cookie, Some(b"cookie-1".to_vec()));
    assert_eq!(ctx.sabr_contexts.len(), 1);
    assert_eq!(ctx.sabr_contexts[0].kind, Some(9));
    assert_eq!(ctx.unsent_sabr_contexts, vec![5]);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_session_control_events_and_abandon_arriving() {
    let mut session = AudioSabrSession::new_at(&sample_config(), 0);
    let mut stream = Vec::new();
    write_part(
        PartType::SABR_REDIRECT,
        &SabrRedirect {
            url: Some("https://rr2.googlevideo.com/sabr".to_string()),
        }
        .encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(
        PartType::STREAM_PROTECTION_STATUS,
        &StreamProtectionStatus {
            status: Some(3),
            max_retries: None,
        }
        .encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(PartType::RELOAD_PLAYER_RESPONSE, &[], &mut stream).unwrap();
    write_part(
        PartType::SABR_ERROR,
        &ProtoSabrError {
            kind: Some("FATAL".to_string()),
            code: Some(403),
        }
        .encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(PartType::END_OF_TRACK, &[], &mut stream).unwrap();

    let events: Vec<_> = parse_parts(&stream)
        .iter()
        .filter_map(|part| session.handle(part).unwrap())
        .map(|ev| format!("{ev:?}"))
        .collect();
    session.abandon_arriving();

    assert_eq!(events.len(), 5);
    assert!(events[0].contains("Redirect"));
    assert!(events[1].contains("Rejected"));
    assert!(events[2].contains("Reload"));
    assert!(events[3].contains("Failed"));
    assert!(events[4].contains("EndOfTrack"));
    assert!(session.is_finished());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_session_empty_media_part_returns_protocol_error() {
    let mut session = AudioSabrSession::new_at(&sample_config(), 0);
    let mut stream = Vec::new();
    write_part(PartType::MEDIA, &[], &mut stream).unwrap();
    let parts = parse_parts(&stream);

    let result = session.handle(&parts[0]);

    assert!(matches!(result, Err(SabrError::Protocol(_))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_session_uses_time_range_when_ms_fields_missing() {
    let mut session = AudioSabrSession::new_at(&sample_config(), 0);
    let mut stream = Vec::new();
    let init_header = MediaHeader {
        header_id: Some(0),
        itag: Some(140),
        lmt: Some(1_700_000_000_000_000),
        is_initialization_segment: Some(true),
        ..Default::default()
    };
    let seg_header = MediaHeader {
        header_id: Some(1),
        itag: Some(140),
        lmt: Some(1_700_000_000_000_000),
        is_initialization_segment: Some(false),
        segment_num: Some(1),
        time_range: Some(TimeRange {
            start_ticks: Some(0),
            duration_ticks: Some(441_000),
            timescale: Some(44_100),
        }),
        ..Default::default()
    };
    write_part(
        PartType::MEDIA_HEADER,
        &init_header.encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(PartType::MEDIA, &[0, 1], &mut stream).unwrap();
    write_part(PartType::MEDIA_END, &[0], &mut stream).unwrap();
    write_part(
        PartType::MEDIA_HEADER,
        &seg_header.encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(PartType::MEDIA, &[1, 2], &mut stream).unwrap();
    write_part(PartType::MEDIA_END, &[1], &mut stream).unwrap();

    for part in parse_parts(&stream) {
        session.handle(&part).unwrap();
    }
    let req = VideoPlaybackAbrRequest::decode(session.request_body().as_slice()).unwrap();

    assert_eq!(req.buffered_ranges.len(), 1);
    assert_eq!(req.buffered_ranges[0].duration_ms, 10_000);
    assert_eq!(
        req.buffered_ranges[0].time_range,
        Some(TimeRange {
            start_ticks: Some(0),
            duration_ticks: Some(441_000),
            timescale: Some(44_100),
        })
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_session_new_at_tracks_seek_start_ms_and_buffered_range() {
    let mut session = AudioSabrSession::new_at(&sample_config(), 90_000);
    let initial = VideoPlaybackAbrRequest::decode(session.request_body().as_slice()).unwrap();

    assert_eq!(
        initial.client_abr_state.unwrap().player_time_ms,
        Some(90_000)
    );
    assert!(initial.buffered_ranges.is_empty());

    let mut stream = Vec::new();
    let init_header = MediaHeader {
        header_id: Some(0),
        itag: Some(140),
        lmt: Some(1_700_000_000_000_000),
        is_initialization_segment: Some(true),
        ..Default::default()
    };
    let seg_header = MediaHeader {
        header_id: Some(1),
        itag: Some(140),
        lmt: Some(1_700_000_000_000_000),
        is_initialization_segment: Some(false),
        segment_num: Some(10),
        start_ms: Some(90_000),
        duration_ms: Some(10_000),
        ..Default::default()
    };
    write_part(
        PartType::MEDIA_HEADER,
        &init_header.encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(PartType::MEDIA, &[0, 1], &mut stream).unwrap();
    write_part(PartType::MEDIA_END, &[0], &mut stream).unwrap();
    write_part(
        PartType::MEDIA_HEADER,
        &seg_header.encode_to_vec(),
        &mut stream,
    )
    .unwrap();
    write_part(PartType::MEDIA, &[1, 2], &mut stream).unwrap();
    write_part(PartType::MEDIA_END, &[1], &mut stream).unwrap();

    for part in parse_parts(&stream) {
        session.handle(&part).unwrap();
    }
    let next_req = VideoPlaybackAbrRequest::decode(session.request_body().as_slice()).unwrap();

    assert_eq!(next_req.buffered_ranges.len(), 1);
    assert_eq!(next_req.buffered_ranges[0].start_time_ms, 90_000);
    assert_eq!(next_req.buffered_ranges[0].duration_ms, 10_000);
    assert_eq!(next_req.buffered_ranges[0].start_segment_index, 10);
    assert_eq!(next_req.buffered_ranges[0].end_segment_index, 10);
}
