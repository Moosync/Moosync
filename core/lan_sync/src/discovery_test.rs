use std::net::IpAddr;

use crate::{
    discovery::{OnlinePeers, decode_txt, encode_txt},
    protocol::PROTOCOL_VERSION,
};

#[test]
fn txt_round_trip() {
    let encoded = encode_txt("peer-123", 42);
    let decoded = decode_txt(&encoded).unwrap();

    assert_eq!(decoded.version, PROTOCOL_VERSION);
    assert_eq!(decoded.device_id, "peer-123");
    assert_eq!(decoded.seq, 42);
}

#[test]
fn txt_rejects_bad_version_truncated_and_missing_id() {
    assert!(decode_txt(b"\x03v=9\x04id=a").is_none());
    assert!(decode_txt(b"\x03v=1").is_none());
    assert!(decode_txt(b"\x03v=1\x03id=").is_none());
    assert!(decode_txt(b"\x09v=1").is_none());
    assert!(decode_txt(b"").is_none());
}

#[test]
fn txt_defaults_seq_to_zero_and_ignores_unknown_keys() {
    let raw = b"\x03v=1\x06id=abc\x07foo=bar";
    let decoded = decode_txt(raw).unwrap();
    assert_eq!(decoded.device_id, "abc");
    assert_eq!(decoded.seq, 0);
}

#[test]
fn online_tracking_reports_new_moved_and_removed_peers() {
    let mut peers = OnlinePeers::default();
    let first: IpAddr = "10.0.0.2".parse().unwrap();
    let moved: IpAddr = "10.0.0.3".parse().unwrap();

    assert!(peers.seen("p", first, 47616, 0));
    assert!(!peers.seen("p", first, 47616, 5));
    assert_eq!(peers.get("p").unwrap().seq, 5);
    assert!(peers.seen("p", moved, 47616, 5));
    assert!(peers.seen("p", moved, 47617, 5));
    assert!(peers.get("p").is_some());

    assert!(peers.remove("p"));
    assert!(!peers.remove("p"));
    assert!(peers.get("p").is_none());
}
