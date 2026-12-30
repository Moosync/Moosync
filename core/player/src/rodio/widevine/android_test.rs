use rsmpeg::ffi::{
    AV_CODEC_ID_AAC, AV_CODEC_ID_ALAC, AV_CODEC_ID_EAC3, AV_CODEC_ID_FLAC, AV_CODEC_ID_OPUS,
    AV_SAMPLE_FMT_FLT, AV_SAMPLE_FMT_S16, AVCodecID,
};
use rstest::rstest;

use super::android::{codec_id_to_mime, opus_csd_buffers, pcm_encoding_to_av_format};

#[rstest]
#[case(AV_CODEC_ID_AAC, Some("audio/mp4a-latm"))]
#[case(AV_CODEC_ID_FLAC, Some("audio/flac"))]
#[case(AV_CODEC_ID_OPUS, Some("audio/opus"))]
#[case(AV_CODEC_ID_EAC3, Some("audio/eac3"))]
#[case(AV_CODEC_ID_ALAC, None)]
#[tracing::instrument(level = "debug", skip_all)]
fn test_codec_id_to_mime_mapping(#[case] codec_id: AVCodecID, #[case] expected: Option<&str>) {
    let mime = codec_id_to_mime(codec_id);

    assert_eq!(mime, expected);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_pcm_encoding_to_av_format_mapping() {
    let s16 = pcm_encoding_to_av_format(2);
    let flt = pcm_encoding_to_av_format(4);

    assert_eq!(s16, AV_SAMPLE_FMT_S16);
    assert_eq!(flt, AV_SAMPLE_FMT_FLT);
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_opus_csd_buffers_encodes_preskip_and_preroll() {
    let mut extradata = vec![0u8; 19];
    extradata[10..12].copy_from_slice(&312u16.to_le_bytes());

    let (csd1, csd2) = opus_csd_buffers(&extradata);

    assert_eq!(
        u64::from_le_bytes(csd1.unwrap().try_into().unwrap()),
        6_500_000
    );
    assert_eq!(
        u64::from_le_bytes(csd2.unwrap().try_into().unwrap()),
        80_000_000
    );
}
