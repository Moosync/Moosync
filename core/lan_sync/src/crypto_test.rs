use crate::{
    crypto::{
        FrameCipher, HandshakeParams, derive_ciphers, fingerprint, random_secret, secret_from_hex,
    },
    protocol::HandshakeMode,
};

#[test]
fn client_and_server_ciphers_interoperate_in_both_directions() {
    let secret = random_secret();
    let client_nonce = random_secret();
    let server_nonce = random_secret();
    let params = HandshakeParams {
        mode: HandshakeMode::Session,
        secret: &secret,
        client_nonce: &client_nonce,
        server_nonce: &server_nonce,
        client_id: "client",
        server_id: "server",
    };
    let (mut client_send, mut client_recv) = derive_ciphers(&params, true).unwrap();
    let (mut server_send, mut server_recv) = derive_ciphers(&params, false).unwrap();

    for message in [b"one".as_slice(), b"two", b"three"] {
        let sealed = client_send.seal(message).unwrap();
        assert_eq!(server_recv.open(&sealed).unwrap(), message);
    }
    let reply = server_send.seal(b"ok").unwrap();
    assert_eq!(client_recv.open(&reply).unwrap(), b"ok");
}

#[test]
fn wrong_secret_or_mode_cannot_open_frames() {
    let secret = random_secret();
    let other = random_secret();
    let nonce = random_secret();
    let params = |secret, mode| HandshakeParams {
        mode,
        secret,
        client_nonce: &nonce,
        server_nonce: &nonce,
        client_id: "a",
        server_id: "b",
    };
    let (mut send, _) = derive_ciphers(&params(&secret, HandshakeMode::Session), true).unwrap();
    let (_, mut wrong_key) =
        derive_ciphers(&params(&other, HandshakeMode::Session), false).unwrap();
    let (_, mut wrong_mode) = derive_ciphers(&params(&secret, HandshakeMode::Pair), false).unwrap();

    let sealed = send.seal(b"secret").unwrap();
    assert!(wrong_key.open(&sealed).is_err());
    assert!(wrong_mode.open(&sealed).is_err());
}

#[test]
fn replayed_frame_is_rejected() {
    let key = random_secret();
    let mut sender = FrameCipher::new(&key).unwrap();
    let mut receiver = FrameCipher::new(&key).unwrap();
    let first = sender.seal(b"first").unwrap();

    assert!(receiver.open(&first).is_ok());
    assert!(receiver.open(&first).is_err());
}

#[test]
fn secret_hex_round_trip_and_validation() {
    let secret = random_secret();
    assert_eq!(secret_from_hex(&hex::encode(secret)).unwrap(), secret);
    assert!(secret_from_hex("abcd").is_err());
    assert!(secret_from_hex("zz").is_err());
}

#[test]
fn fingerprint_is_stable_and_boundary_safe() {
    assert_eq!(fingerprint(&[b"ab", b"c"]), fingerprint(&[b"ab", b"c"]));
    assert_ne!(fingerprint(&[b"ab", b"c"]), fingerprint(&[b"a", b"bc"]));
}
