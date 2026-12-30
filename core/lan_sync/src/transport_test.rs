use std::time::Duration;

use tokio::io::{AsyncWriteExt, duplex};

use crate::{
    crypto::{FrameCipher, random_secret},
    protocol::Message,
    transport::{MAX_FRAME_LEN, SecureChannel, read_frame, read_json, write_frame, write_json},
};

#[tokio::test]
async fn plain_frames_round_trip() {
    let (mut left, mut right) = duplex(1024);
    write_frame(&mut left, b"hello").await.unwrap();
    write_json(&mut left, &vec![1, 2, 3]).await.unwrap();

    assert_eq!(read_frame(&mut right).await.unwrap(), b"hello");
    let decoded: Vec<i32> = read_json(&mut right).await.unwrap();
    assert_eq!(decoded, vec![1, 2, 3]);
}

#[tokio::test]
async fn oversized_frame_header_is_rejected() {
    let (mut left, mut right) = duplex(64);
    left.write_all(&((MAX_FRAME_LEN as u32) + 1).to_be_bytes())
        .await
        .unwrap();
    assert!(read_frame(&mut right).await.is_err());
}

#[tokio::test]
async fn secure_channel_exchanges_messages() {
    let a_to_b = random_secret();
    let b_to_a = random_secret();
    let (left, right) = duplex(4096);
    let mut a = SecureChannel::new(
        left,
        FrameCipher::new(&a_to_b).unwrap(),
        FrameCipher::new(&b_to_a).unwrap(),
    );
    let mut b = SecureChannel::new(
        right,
        FrameCipher::new(&b_to_a).unwrap(),
        FrameCipher::new(&a_to_b).unwrap(),
    );

    a.send(&Message::CommitAck { max_seq: 7 }).await.unwrap();
    let received = b.recv(Duration::from_secs(1)).await.unwrap();
    assert_eq!(received, Message::CommitAck { max_seq: 7 });

    b.send(&Message::QueueAck { applied: true }).await.unwrap();
    assert_eq!(
        a.recv(Duration::from_secs(1)).await.unwrap(),
        Message::QueueAck { applied: true }
    );
}

#[tokio::test]
async fn secure_channel_times_out_without_data() {
    let key = random_secret();
    let (left, _right) = duplex(64);
    let mut channel = SecureChannel::new(
        left,
        FrameCipher::new(&key).unwrap(),
        FrameCipher::new(&key).unwrap(),
    );
    assert!(channel.recv(Duration::from_millis(20)).await.is_err());
}
