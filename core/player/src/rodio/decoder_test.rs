use std::{
    ffi::c_void,
    fs as std_fs, ptr,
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
use rsmpeg::ffi::{AV_SAMPLE_FMT_FLT, AV_SAMPLE_FMT_S16, AVSampleFormat};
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

#[cfg(not(target_os = "android"))]
use crate::rodio::widevine::{DecryptedBuffer, SampleDecryptor, ffi::CdmHostBuffer};
use crate::rodio::{
    decoder::{
        DecoderError, FFMPEGDecoder, build_swr_context_for_pcm, is_iso_bmff_format,
        is_remote_stream_url, resample_interleaved_pcm_buffer, resolve_decryption_key,
    },
    widevine::{EncryptedSample, EncryptionScheme, PcmDecoder, WidevineError},
};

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

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_iso_bmff_format_accepts_mp4_and_rejects_webm() {
    let mp4_ok = is_iso_bmff_format("mov,mp4,m4a,3gp,3g2,mj2");
    let webm_ok = is_iso_bmff_format("matroska,webm");
    let mp3_ok = is_iso_bmff_format("mp3");

    assert!(mp4_ok);
    assert!(!webm_ok);
    assert!(!mp3_ok);
}

#[cfg(not(target_os = "android"))]
#[derive(Default)]
struct NoopDecryptor;

#[cfg(not(target_os = "android"))]
impl SampleDecryptor for NoopDecryptor {
    fn decrypt(&mut self, _sample: &EncryptedSample<'_>) -> Result<DecryptedBuffer, WidevineError> {
        Err(WidevineError::DecryptFailed(
            "unexpected encrypted packet".into(),
        ))
    }
}

#[cfg(not(target_os = "android"))]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_open_with_decryptor_rejects_non_bmff_container() {
    let (_server, url) = spawn_audio_mock_server(PATH_48K).await;

    let res = FFMPEGDecoder::open_with_decryptor(&url, 48000, Box::new(NoopDecryptor));

    assert!(matches!(
        res,
        Err(DecoderError::Widevine(WidevineError::UnsupportedScheme(_)))
    ));
}

#[cfg(not(target_os = "android"))]
unsafe extern "C" {
    fn av_aes_ctr_alloc() -> *mut c_void;
    fn av_aes_ctr_init(ctx: *mut c_void, key: *const u8) -> i32;
    fn av_aes_ctr_set_full_iv(ctx: *mut c_void, iv: *const u8);
    fn av_aes_ctr_crypt(ctx: *mut c_void, dst: *mut u8, src: *const u8, size: i32);
    fn av_aes_ctr_free(ctx: *mut c_void);
}

#[cfg(not(target_os = "android"))]
struct FfmpegAesCtrDecryptor {
    ctx: *mut c_void,
    saw_encrypted_sample: Arc<AtomicBool>,
}

#[cfg(not(target_os = "android"))]
unsafe impl Send for FfmpegAesCtrDecryptor {}

#[cfg(not(target_os = "android"))]
impl FfmpegAesCtrDecryptor {
    fn new(key: [u8; 16], saw_encrypted_sample: Arc<AtomicBool>) -> Self {
        let ctx = unsafe { av_aes_ctr_alloc() };
        assert!(!ctx.is_null());
        let rc = unsafe { av_aes_ctr_init(ctx, key.as_ptr()) };
        assert_eq!(rc, 0);
        Self {
            ctx,
            saw_encrypted_sample,
        }
    }
}

#[cfg(not(target_os = "android"))]
impl Drop for FfmpegAesCtrDecryptor {
    fn drop(&mut self) {
        if !self.ctx.is_null() {
            unsafe {
                av_aes_ctr_free(self.ctx);
            }
            self.ctx = ptr::null_mut();
        }
    }
}

#[cfg(not(target_os = "android"))]
impl SampleDecryptor for FfmpegAesCtrDecryptor {
    fn decrypt(&mut self, sample: &EncryptedSample<'_>) -> Result<DecryptedBuffer, WidevineError> {
        if sample.scheme != EncryptionScheme::Cenc {
            return Err(WidevineError::UnsupportedScheme("expected cenc".into()));
        }
        self.saw_encrypted_sample.store(true, Ordering::SeqCst);
        let mut full_iv = [0u8; 16];
        let copy_len = sample.iv.len().min(16);
        full_iv[..copy_len].copy_from_slice(&sample.iv[..copy_len]);
        unsafe {
            av_aes_ctr_set_full_iv(self.ctx, full_iv.as_ptr());
        }
        let mut out_buf = CdmHostBuffer::new(sample.data.len() as u32);
        unsafe {
            av_aes_ctr_crypt(
                self.ctx,
                out_buf.data_mut_ptr(),
                sample.data.as_ptr(),
                sample.data.len() as i32,
            );
        }
        out_buf.set_size(sample.data.len() as u32);
        Ok(DecryptedBuffer::CdmBuffer(out_buf))
    }
}

#[cfg(not(target_os = "android"))]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_open_with_decryptor_cenc_fmp4_zero_copy_and_seek() {
    let fixture_bytes = std_fs::read("core/player/src/rodio/test_data/cenc_sample.mp4").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(fixture_bytes.clone())
                .insert_header("content-type", "video/mp4")
                .insert_header("content-length", fixture_bytes.len().to_string().as_str())
                .insert_header("accept-ranges", "bytes"),
        )
        .mount(&server)
        .await;
    let url = format!("{}/cenc_sample.mp4", server.uri());
    let key = [
        0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee,
        0xff,
    ];
    let saw_encrypted = Arc::new(AtomicBool::new(false));
    let decryptor = Box::new(FfmpegAesCtrDecryptor::new(key, Arc::clone(&saw_encrypted)));

    let mut decoder = FFMPEGDecoder::open_with_decryptor(&url, 44100, decryptor)
        .expect("Failed to open CENC fMP4 with decryptor");
    let is_widevine = decoder.is_widevine();
    let first_chunk: Vec<f32> = decoder.by_ref().take(4096).collect();
    let seek_res = Source::try_seek(&mut decoder, Duration::from_millis(300));
    let after_seek: Vec<f32> = decoder.take(4096).collect();

    assert!(saw_encrypted.load(Ordering::SeqCst));
    assert!(is_widevine);
    assert_eq!(first_chunk.len(), 4096);
    assert!(first_chunk.iter().any(|&s| s.abs() > 0.01));
    assert_ok!(seek_res);
    assert_eq!(after_seek.len(), 4096);
    assert!(after_seek.iter().any(|&s| s.abs() > 0.01));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_resample_interleaved_pcm_buffer_handles_format_change_and_converts_s16() {
    let mut swr_ctx = build_swr_context_for_pcm(1, 24_000, AV_SAMPLE_FMT_FLT, 48_000).unwrap();
    let mut sample_rate = 24_000;
    let mut channels = 1;
    let mut sample_fmt = AV_SAMPLE_FMT_FLT;
    let mut current_frame = Vec::new();
    let pcm_samples: Vec<i16> = (0..1024)
        .map(|index| if index % 2 == 0 { 12_000 } else { -12_000 })
        .collect();
    let pcm_bytes: Vec<u8> = pcm_samples
        .iter()
        .flat_map(|sample| sample.to_ne_bytes())
        .collect();

    let result = resample_interleaved_pcm_buffer(
        &pcm_bytes,
        44_100,
        2,
        AV_SAMPLE_FMT_S16,
        &mut sample_rate,
        &mut channels,
        &mut sample_fmt,
        &mut swr_ctx,
        48_000,
        &mut current_frame,
    );

    assert_eq!(result, Ok(true));
    assert_eq!(sample_rate, 44_100);
    assert_eq!(channels, 2);
    assert_eq!(sample_fmt, AV_SAMPLE_FMT_S16);
    assert!(!current_frame.is_empty());
    assert!(current_frame.iter().all(|sample| sample.is_finite()));
    assert!(current_frame.iter().any(|sample| sample.abs() > 0.05));
}

struct MockPcmDecoder {
    queued_packets: usize,
    eos_queued: bool,
    saw_cenc_packet: Arc<AtomicBool>,
    flushed: Arc<AtomicBool>,
}

impl MockPcmDecoder {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(saw_cenc_packet: Arc<AtomicBool>, flushed: Arc<AtomicBool>) -> Self {
        Self {
            queued_packets: 0,
            eos_queued: false,
            saw_cenc_packet,
            flushed,
        }
    }
}

impl PcmDecoder for MockPcmDecoder {
    #[tracing::instrument(level = "trace", skip_all)]
    fn queue_packet(&mut self, sample: &EncryptedSample<'_>) -> Result<bool, WidevineError> {
        if sample.scheme == EncryptionScheme::Cenc
            && !sample.key_id.is_empty()
            && !sample.iv.is_empty()
        {
            self.saw_cenc_packet.store(true, Ordering::SeqCst);
        }
        self.queued_packets += 1;
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn queue_eos(&mut self) { self.eos_queued = true; }

    #[tracing::instrument(level = "trace", skip_all)]
    fn with_next_pcm_buffer(
        &mut self,
        consumer: &mut dyn FnMut(&[u8], i32, i32, AVSampleFormat),
    ) -> Result<Option<bool>, WidevineError> {
        if self.queued_packets == 0 {
            if self.eos_queued {
                consumer(&[], 44_100, 2, AV_SAMPLE_FMT_S16);
                return Ok(Some(true));
            }
            return Ok(None);
        }
        self.queued_packets -= 1;
        let samples: Vec<i16> = (0..1024)
            .map(|index| if index % 2 == 0 { 10_000 } else { -10_000 })
            .collect();
        let mut buffer: Vec<u8> = samples
            .iter()
            .flat_map(|sample| sample.to_ne_bytes())
            .collect();
        let eos = self.eos_queued && self.queued_packets == 0;
        consumer(&buffer, 44_100, 2, AV_SAMPLE_FMT_S16);
        buffer.fill(0xAA);
        drop(buffer);
        Ok(Some(eos))
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn flush(&mut self) {
        self.queued_packets = 0;
        self.eos_queued = false;
        self.flushed.store(true, Ordering::SeqCst);
    }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_open_with_pcm_decoder_cenc_fmp4_format_change_eos_and_seek() {
    let fixture_bytes = std_fs::read("core/player/src/rodio/test_data/cenc_sample.mp4").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_bytes(fixture_bytes.clone())
                .insert_header("content-type", "video/mp4")
                .insert_header("content-length", fixture_bytes.len().to_string().as_str())
                .insert_header("accept-ranges", "bytes"),
        )
        .mount(&server)
        .await;
    let url = format!("{}/cenc_sample.mp4", server.uri());
    let saw_cenc_packet = Arc::new(AtomicBool::new(false));
    let flushed = Arc::new(AtomicBool::new(false));
    let mock = MockPcmDecoder::new(Arc::clone(&saw_cenc_packet), Arc::clone(&flushed));

    let mut decoder = FFMPEGDecoder::open_with_pcm_decoder(
        &url,
        48_000,
        Box::new(mock),
        24_000,
        1,
        AV_SAMPLE_FMT_FLT,
    )
    .expect("Failed to open CENC fMP4 with mock PCM decoder");
    let is_widevine = decoder.is_widevine();
    let first_chunk: Vec<f32> = decoder.by_ref().take(1024).collect();
    let seek_res = Source::try_seek(&mut decoder, Duration::from_millis(300));
    let remaining: Vec<f32> = decoder.collect();

    assert!(is_widevine);
    assert!(saw_cenc_packet.load(Ordering::SeqCst));
    assert!(!first_chunk.is_empty());
    assert!(first_chunk.iter().all(|sample| sample.is_finite()));
    assert!(first_chunk.iter().any(|sample| sample.abs() > 0.05));
    assert_ok!(seek_res);
    assert!(flushed.load(Ordering::SeqCst));
    assert!(remaining.iter().all(|sample| sample.is_finite()));
}
