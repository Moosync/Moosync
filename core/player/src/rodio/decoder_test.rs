use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use assertables::{assert_len_eq_x, assert_not_empty, assert_ok};
use prost::Message;
use rodio::Source;
use rstest::rstest;
use sabr::{
    proto::{
        FormatId, FormatInitializationMetadata, MediaHeader, NextRequestPolicy,
        VideoPlaybackAbrRequest,
    },
    ump::{PartType, write_part},
};
use tokio::fs;
use tracing_test::traced_test;
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate, matchers::method};

use crate::rodio::decoder::{FFMPEGDecoder, is_remote_stream_url, resolve_decryption_key};

const CAPTURE_DURATION_SECS: u64 = 5;
const PATH_48K: &str = "core/player/src/rodio/test_data/LRMonoPhase4.mp3";
const PATH_44K: &str = "core/player/src/rodio/test_data/ff-16b-2c-44100hz.mp3";

#[tracing::instrument(level = "debug", skip_all)]
fn capture_raw_decoder_output(decoder: FFMPEGDecoder, sample_rate: u32, channels: u16) -> Vec<f32> {
    let samples_to_capture =
        (sample_rate as u64 * channels as u64 * CAPTURE_DURATION_SECS) as usize;
    decoder.take(samples_to_capture).collect()
}

#[tracing::instrument(level = "debug", skip_all)]
async fn spawn_audio_mock_server(path: &str) -> (MockServer, String) {
    let mock_server = MockServer::start().await;
    let audio_bytes = fs::read(path)
        .await
        .expect("Failed to read test audio file");

    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(audio_bytes.clone())
                .insert_header("content-type", "audio/mpeg")
                .insert_header("content-length", audio_bytes.len().to_string().as_str())
                .insert_header("accept-ranges", "bytes"),
        )
        .mount(&mock_server)
        .await;

    let url = format!("{}/audio.mp3", mock_server.uri());
    (mock_server, url)
}

#[tracing::instrument(level = "debug", skip_all)]
fn assert_exact_bytes(expected: &[f32], actual: &[f32], track_name: &str) {
    assert_eq!(
        expected.len(),
        actual.len(),
        "Length mismatch for {}: Expected {} samples, got {}",
        track_name,
        expected.len(),
        actual.len()
    );

    for (i, (&e, &a)) in expected.iter().zip(actual.iter()).enumerate() {
        assert_eq!(
            e.to_bits(),
            a.to_bits(),
            "Exact bytestream mismatch in {} at sample {}!\nExpected: {}\nActual:   {}",
            track_name,
            i,
            e,
            a
        );
    }
}

#[rstest]
#[case(PATH_48K, 48000, 480_000)]
#[case(PATH_44K, 44100, 441_000)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_raw_tracks(
    #[case] path: &str,
    #[case] sample_rate: u32,
    #[case] expected_samples: usize,
) {
    let decoder = FFMPEGDecoder::open(path, None, sample_rate, None).expect("Failed to open track");
    let output = capture_raw_decoder_output(decoder, sample_rate, 2);

    assert_len_eq_x!(&output, expected_samples);
    assert!(
        output.iter().any(|&s| s != 0.0),
        "Decoded stream is pure silence!"
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_raw_decoder_succession() {
    let expected_48k = capture_raw_decoder_output(
        FFMPEGDecoder::open(PATH_48K, None, 48000, None).unwrap(),
        48000,
        2,
    );
    let expected_44k = capture_raw_decoder_output(
        FFMPEGDecoder::open(PATH_44K, None, 44100, None).unwrap(),
        44100,
        2,
    );

    let decoder_48k = FFMPEGDecoder::open(PATH_48K, None, 48000, None)
        .unwrap()
        .take(480_000);
    let decoder_44k = FFMPEGDecoder::open(PATH_44K, None, 44100, None)
        .unwrap()
        .take(441_000);
    let mut succession_output: Vec<f32> = decoder_48k.chain(decoder_44k).collect();
    let succession_44k = succession_output.split_off(expected_48k.len());
    let succession_48k = succession_output;

    assert_exact_bytes(&expected_48k, &succession_48k, "Track 1 (48k)");
    assert_exact_bytes(&expected_44k, &succession_44k, "Track 2 (44.1k)");
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_decoder_http_stream_with_cache() {
    let (_mock_server, url) = spawn_audio_mock_server(PATH_48K).await;

    let decoder = FFMPEGDecoder::open(&url, None, 48000, None)
        .expect("Failed to open http stream with cache");
    let output = capture_raw_decoder_output(decoder, 48000, 2);

    assert_len_eq_x!(&output, 480_000);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_decoder_http_stream_cache_seeking() {
    let (_mock_server, url) = spawn_audio_mock_server(PATH_48K).await;
    let mut decoder = FFMPEGDecoder::open(&url, None, 48000, None)
        .expect("Failed to open http stream with cache");

    let first_chunk: Vec<f32> = decoder.by_ref().take(48_000).collect();
    let seek_res = Source::try_seek(&mut decoder, Duration::from_secs(0));
    let reseeked_chunk: Vec<f32> = decoder.take(48_000).collect();

    assert_len_eq_x!(&first_chunk, 48_000);
    assert!(first_chunk.iter().any(|&s| s != 0.0));
    assert_ok!(seek_res);
    assert_len_eq_x!(&reseeked_chunk, 48_000);
    assert!(reseeked_chunk.iter().any(|&s| s != 0.0));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_resampling_44100_to_48000() {
    let decoder = FFMPEGDecoder::open(PATH_44K, None, 48000, None)
        .expect("Failed to open with 48k output rate");

    let samples: Vec<f32> = decoder.collect();

    assert_not_empty!(&samples);
    assert!(
        samples.iter().any(|&s| s != 0.0),
        "Resampled samples should contain audio data"
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_local_file_seek() {
    let mut decoder = FFMPEGDecoder::open(PATH_48K, None, 44100, None)
        .expect("Failed to open local test audio file");

    let initial_chunk: Vec<f32> = decoder.by_ref().take(44_100).collect();
    let seek_2s_res = Source::try_seek(&mut decoder, Duration::from_secs(2));
    let seek_chunk: Vec<f32> = decoder.by_ref().take(44_100).collect();
    let seek_0s_res = Source::try_seek(&mut decoder, Duration::from_secs(0));
    let start_chunk: Vec<f32> = decoder.take(44_100).collect();

    assert_len_eq_x!(&initial_chunk, 44_100);
    assert_ok!(seek_2s_res);
    assert_len_eq_x!(&seek_chunk, 44_100);
    assert!(seek_chunk.iter().any(|&s| s != 0.0));
    assert_ok!(seek_0s_res);
    assert_len_eq_x!(&start_chunk, 44_100);
    assert!(start_chunk.iter().any(|&s| s != 0.0));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_decoder_http_403_and_subsequent_stream() {
    let mock_403 = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(403))
        .mount(&mock_403)
        .await;

    let bad_url = format!("{}/audio.mp3", mock_403.uri());
    let res_bad = FFMPEGDecoder::open(&bad_url, None, 48000, None);
    assert!(res_bad.is_err());

    let (_mock_200, good_url) = spawn_audio_mock_server(PATH_48K).await;
    let res_good = FFMPEGDecoder::open(&good_url, None, 48000, None);
    assert!(res_good.is_ok());
    let output = capture_raw_decoder_output(res_good.unwrap(), 48000, 2);
    assert_len_eq_x!(&output, 480_000);
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_with_decryption_key() {
    let key = "1234567890abcdef1234567890abcdef:abcdef1234567890abcdef1234567890";
    let decoder = FFMPEGDecoder::open(PATH_48K, Some(key), 48000, None);
    assert!(decoder.is_ok());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_source_properties_and_sample_assertions() {
    let decoder =
        FFMPEGDecoder::open(PATH_48K, None, 48000, None).expect("Failed to open test audio file");

    let channels = decoder.channels();
    let sample_rate = decoder.sample_rate();
    let duration = decoder.total_duration();
    let span_len = decoder.current_span_len();

    assert_eq!(channels.get(), 2);
    assert_eq!(sample_rate.get(), 48000);
    assert!(duration.is_some());
    assert!(span_len.is_none());

    let samples: Vec<f32> = decoder.take(1000).collect();
    assert_len_eq_x!(&samples, 1000);
    assert!(samples.iter().all(|&s| (-1.0..=1.0).contains(&s)));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_error_to_seek_error_conversion() {
    let err = crate::rodio::decoder::DecoderError::AV(-1);
    let seek_err: rodio::source::SeekError = err.into();

    assert!(matches!(seek_err, rodio::source::SeekError::Other(_)));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_fallback_sample_rate() {
    let decoder = FFMPEGDecoder::open(PATH_48K, None, 0, None);
    assert!(decoder.is_ok());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_build_format_options() {
    let opts =
        FFMPEGDecoder::build_format_options("https://stream.example.com", Some("prefix:key123"));
    assert!(opts.is_some());

    let opts_local = FFMPEGDecoder::build_format_options("/local/path/song.mp3", None);
    assert!(opts_local.is_none());
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_calculate_seek_timestamp_edge_cases() {
    let zero_den = rsmpeg::ffi::AVRational { num: 1, den: 0 };
    assert_eq!(
        crate::rodio::decoder::calculate_seek_timestamp(Duration::from_secs(5), zero_den),
        0
    );

    let zero_num = rsmpeg::ffi::AVRational { num: 0, den: 1000 };
    assert_eq!(
        crate::rodio::decoder::calculate_seek_timestamp(Duration::from_secs(5), zero_num),
        0
    );

    let valid = rsmpeg::ffi::AVRational { num: 1, den: 1000 };
    assert_eq!(
        crate::rodio::decoder::calculate_seek_timestamp(Duration::from_secs(5), valid),
        5000
    );
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_parse_replay_gain_metadata() {
    let gain = crate::rodio::decoder::parse_replay_gain_db(" -6.25 dB ");
    let r128 = crate::rodio::decoder::parse_r128_gain_db("-512");
    let peak = crate::rodio::decoder::parse_replay_gain_peak("0.985");
    let invalid_peak = crate::rodio::decoder::parse_replay_gain_peak("0.0");

    assert!((gain.unwrap() - (-6.25)).abs() < 1e-4);
    assert!((r128.unwrap() - 3.0).abs() < 1e-4);
    assert!((peak.unwrap() - 0.985).abs() < 1e-4);
    assert!(invalid_peak.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_decoder_sabr_stream_and_seek() {
    use prost::Message;
    use sabr::{
        proto::{FormatId, FormatInitializationMetadata, MediaHeader},
        ump::{PartType, write_part},
    };

    let audio_bytes = fs::read(PATH_44K).await.unwrap();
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
        "sabr://stream?url={}%2Fsabr&ustreamer_config=AQID&itag=140&lmt=1000",
        server.uri().replace(':', "%3A").replace('/', "%2F")
    );

    let mut decoder = FFMPEGDecoder::open(&sabr_url, None, 48000, None).unwrap();
    let first_chunk: Vec<f32> = decoder.by_ref().take(48_000).collect();
    let seek_res = Source::try_seek(&mut decoder, Duration::from_secs(0));
    let reseeked_chunk: Vec<f32> = decoder.take(48_000).collect();

    assert_len_eq_x!(&first_chunk, 48_000);
    assert!(first_chunk.iter().any(|&s| s != 0.0));
    assert_ok!(seek_res);
    assert_len_eq_x!(&reseeked_chunk, 48_000);
    assert!(reseeked_chunk.iter().any(|&s| s != 0.0));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_decoder_sabr_invalid_url_error() {
    let result = FFMPEGDecoder::open("sabr://stream?itag=140", None, 48000, None);

    assert!(matches!(
        result,
        Err(crate::rodio::decoder::DecoderError::Stream(_))
    ));
}

struct LiveSeekSabrResponder {
    audio_bytes: Vec<u8>,
    saw_seek_90s: Arc<AtomicBool>,
}

impl Respond for LiveSeekSabrResponder {
    #[tracing::instrument(level = "trace", skip_all)]
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let req = VideoPlaybackAbrRequest::decode(request.body.as_slice()).unwrap();
        let player_time = req
            .client_abr_state
            .as_ref()
            .and_then(|state| state.player_time_ms)
            .unwrap_or(0);
        let split = self.audio_bytes.len() / 2;
        let mut ump_body = Vec::new();

        if player_time >= 90_000 && req.buffered_ranges.is_empty() {
            self.saw_seek_90s.store(true, Ordering::SeqCst);
        }

        if req.buffered_ranges.is_empty() {
            write_part(
                PartType::FORMAT_INITIALIZATION_METADATA,
                &FormatInitializationMetadata {
                    format_id: Some(FormatId {
                        itag: Some(140),
                        last_modified: Some(1000),
                        xtags: None,
                    }),
                    end_segment_num: Some(20),
                    end_time_ms: Some(200_000),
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
            init_data.extend_from_slice(&self.audio_bytes[..split]);
            write_part(PartType::MEDIA, &init_data, &mut ump_body).unwrap();
            write_part(PartType::MEDIA_END, &[1u8], &mut ump_body).unwrap();

            let seg_num = if player_time >= 90_000 { 10 } else { 1 };
            write_part(
                PartType::MEDIA_HEADER,
                &MediaHeader {
                    header_id: Some(2),
                    itag: Some(140),
                    lmt: Some(1000),
                    is_initialization_segment: Some(false),
                    segment_num: Some(seg_num),
                    start_ms: Some(player_time),
                    duration_ms: Some(10_000),
                    ..Default::default()
                }
                .encode_to_vec(),
                &mut ump_body,
            )
            .unwrap();
            let mut seg_data = vec![2u8];
            seg_data.extend_from_slice(&self.audio_bytes[split..]);
            write_part(PartType::MEDIA, &seg_data, &mut ump_body).unwrap();
            write_part(PartType::MEDIA_END, &[2u8], &mut ump_body).unwrap();
            if player_time >= 90_000 {
                write_part(PartType::END_OF_TRACK, &[], &mut ump_body).unwrap();
            }
        } else {
            write_part(
                PartType::NEXT_REQUEST_POLICY,
                &NextRequestPolicy {
                    backoff_time_ms: Some(5000),
                    ..Default::default()
                }
                .encode_to_vec(),
                &mut ump_body,
            )
            .unwrap();
        }

        ResponseTemplate::new(200).set_body_bytes(ump_body)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_decoder_sabr_live_subsecond_open_and_time_seek() {
    let audio_bytes = fs::read(PATH_48K).await.unwrap();
    let saw_seek_90s = Arc::new(AtomicBool::new(false));
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(LiveSeekSabrResponder {
            audio_bytes,
            saw_seek_90s: Arc::clone(&saw_seek_90s),
        })
        .mount(&server)
        .await;
    let sabr_url = format!(
        "sabr://stream?url={}%2Fsabr&ustreamer_config=AQID&itag=140&lmt=1000",
        server.uri().replace(':', "%3A").replace('/', "%2F")
    );

    let open_started = Instant::now();
    let mut decoder = FFMPEGDecoder::open(&sabr_url, None, 48000, None).unwrap();
    let open_elapsed = open_started.elapsed();
    let first_chunk: Vec<f32> = decoder.by_ref().take(48_000).collect();
    let (decoder, seek_res) = thread::spawn(move || {
        let res = Source::try_seek(&mut decoder, Duration::from_secs(90));
        (decoder, res)
    })
    .join()
    .unwrap();
    let seek_chunk: Vec<f32> = decoder.take(48_000).collect();

    assert!(open_elapsed < Duration::from_secs(1));
    assert_len_eq_x!(&first_chunk, 48_000);
    assert!(first_chunk.iter().any(|&s| s != 0.0));
    assert_ok!(seek_res);
    assert!(saw_seek_90s.load(Ordering::SeqCst));
    assert_len_eq_x!(&seek_chunk, 48_000);
    assert!(seek_chunk.iter().any(|&s| s != 0.0));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_remote_stream_url_recognizes_base64_dash_and_hls_data_uris() {
    let dash_uri = "data:application/dash+xml;base64,PE1QRD48L01QRD4=";
    let hls_uri = "data:application/vnd.apple.mpegurl;base64,I0VYVE0zVQo=";
    let file_uri = "file:///tmp/song.flac";
    let local_path = "/tmp/song.flac";

    let dash_ok = is_remote_stream_url(dash_uri);
    let hls_ok = is_remote_stream_url(hls_uri);
    let file_ok = is_remote_stream_url(file_uri);
    let local_ok = is_remote_stream_url(local_path);

    assert!(dash_ok);
    assert!(hls_ok);
    assert!(!file_ok);
    assert!(!local_ok);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_resolve_decryption_key_supports_raw_single_and_multikey_kid_map() {
    let raw_key = "0123456789abcdef0123456789abcdef";
    let single_pair = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:11111111111111111111111111111111";
    let multi_map = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa:11111111111111111111111111111111,bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb:22222222222222222222222222222222";

    let raw_res = resolve_decryption_key(raw_key, None);
    let single_res = resolve_decryption_key(single_pair, None);
    let matched_res = resolve_decryption_key(multi_map, Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
    let fallback_res = resolve_decryption_key(multi_map, Some("cccccccccccccccccccccccccccccccc"));

    assert_eq!(raw_res, raw_key);
    assert_eq!(single_res, "11111111111111111111111111111111");
    assert_eq!(matched_res, "22222222222222222222222222222222");
    assert_eq!(fallback_res, "11111111111111111111111111111111");
}
