use crate::protocol::{
    EntityKey, EntityKind, HistoryPayload, Message, Payload, PreferencePayload, SyncItem,
};

#[test]
fn entity_kind_db_round_trip() {
    for kind in [
        EntityKind::Playlist,
        EntityKind::History,
        EntityKind::Preference,
    ] {
        assert_eq!(EntityKind::from_db(kind.as_db()), Some(kind));
    }
    assert_eq!(EntityKind::from_db("unknown"), None);
}

#[test]
fn messages_survive_json_round_trip_with_binary_payloads() {
    let message = Message::Items {
        items: vec![
            SyncItem {
                key: EntityKey {
                    kind: EntityKind::Preference,
                    id: "pkg.token".to_string(),
                },
                updated_at: 5,
                deleted: false,
                payload: Some(Payload::Preference(PreferencePayload {
                    secure: true,
                    value: vec![0, 1, 254, 255],
                })),
            },
            SyncItem {
                key: EntityKey {
                    kind: EntityKind::History,
                    id: "uid".to_string(),
                },
                updated_at: 6,
                deleted: false,
                payload: Some(Payload::History(HistoryPayload {
                    song_id: "s".to_string(),
                    started_at: 6,
                    listened_seconds: 30.5,
                    song_duration: None,
                    completed: true,
                    skipped: false,
                    replayed: false,
                    playback_origin: None,
                    song_data: Some(vec![9, 9]),
                })),
            },
        ],
        last: true,
    };

    let json = serde_json::to_vec(&message).unwrap();
    let decoded: Message = serde_json::from_slice(&json).unwrap();
    assert_eq!(decoded, message);
}

#[test]
fn unknown_message_type_is_rejected() {
    assert!(serde_json::from_str::<Message>(r#"{"type":"format_disk"}"#).is_err());
}
