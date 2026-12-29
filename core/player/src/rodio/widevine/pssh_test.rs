use rstest::rstest;

use super::pssh::{WIDEVINE_SYSTEM_ID, build_pssh_box, is_valid_pssh_box};

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_build_pssh_box_v0_layout() {
    let payload = [0x08, 0x01, 0x12, 0x02, 0xAA, 0xBB];

    let boxed = build_pssh_box(&WIDEVINE_SYSTEM_ID, &[], &payload);

    assert_eq!(boxed.len(), 32 + payload.len());
    assert_eq!(&boxed[4..8], b"pssh");
    assert_eq!(boxed[8], 0);
    assert_eq!(&boxed[12..28], &WIDEVINE_SYSTEM_ID);
    assert_eq!(
        u32::from_be_bytes([boxed[28], boxed[29], boxed[30], boxed[31]]),
        6
    );
    assert_eq!(&boxed[32..], &payload);
    assert!(is_valid_pssh_box(&boxed));
}

#[test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_build_pssh_box_v1_with_key_ids() {
    let kid = [0x11u8; 16];
    let payload = [0x08, 0x01];

    let boxed = build_pssh_box(&WIDEVINE_SYSTEM_ID, &[kid], &payload);

    assert_eq!(boxed.len(), 32 + 4 + 16 + payload.len());
    assert_eq!(boxed[8], 1);
    assert_eq!(
        u32::from_be_bytes([boxed[28], boxed[29], boxed[30], boxed[31]]),
        1
    );
    assert_eq!(&boxed[32..48], &kid);
    assert_eq!(&boxed[52..], &payload);
    assert!(is_valid_pssh_box(&boxed));
}

#[rstest]
#[case(b"" as &[u8], false)]
#[case(b"short", false)]
#[case(b"\x00\x00\x00\x0cmoov\x00\x00\x00\x00", false)]
#[case(b"\x00\x00\x00\x20pssh\x00\x00\x00\x00", false)]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_valid_pssh_box_rejects_invalid(#[case] bytes: &[u8], #[case] expected: bool) {
    let valid = is_valid_pssh_box(bytes);

    assert_eq!(valid, expected);
}
