use crate::{
    merge::{ConflictChoice, plan},
    protocol::{EntityKey, EntityKind, ManifestEntry},
};

const WINDOW: i64 = 120_000;

fn entry(kind: EntityKind, id: &str, updated_at: i64, hash: &str) -> ManifestEntry {
    ManifestEntry {
        key: EntityKey {
            kind,
            id: id.to_string(),
        },
        updated_at,
        deleted: false,
        hash: hash.to_string(),
        size: 10,
        label: id.to_string(),
    }
}

fn key(kind: EntityKind, id: &str) -> EntityKey {
    EntityKey {
        kind,
        id: id.to_string(),
    }
}

#[test]
fn one_sided_changes_move_in_their_direction() {
    let local = vec![entry(EntityKind::Playlist, "mine", 10, "a")];
    let remote = vec![entry(EntityKind::History, "theirs", 20, "b")];

    let result = plan(&local, &remote, WINDOW);

    assert!(result.push.contains(&key(EntityKind::Playlist, "mine")));
    assert!(result.pull.contains(&key(EntityKind::History, "theirs")));
    assert!(result.conflicts.is_empty());
    assert_eq!(result.total_items(), 2);
}

#[test]
fn identical_changes_need_nothing() {
    let local = vec![entry(EntityKind::Preference, "k", 1_000_000, "same")];
    let remote = vec![entry(EntityKind::Preference, "k", 9_000_000, "same")];
    assert!(plan(&local, &remote, WINDOW).is_empty());
}

#[test]
fn newer_change_wins_outside_window() {
    let local = vec![
        entry(EntityKind::Playlist, "a", 1_000_000, "l"),
        entry(EntityKind::Playlist, "b", 9_000_000, "l"),
    ];
    let remote = vec![
        entry(EntityKind::Playlist, "a", 9_000_000, "r"),
        entry(EntityKind::Playlist, "b", 1_000_000, "r"),
    ];

    let result = plan(&local, &remote, WINDOW);

    assert!(result.pull.contains(&key(EntityKind::Playlist, "a")));
    assert!(result.push.contains(&key(EntityKind::Playlist, "b")));
}

#[test]
fn simultaneous_changes_become_conflicts_and_resolve_by_choice() {
    let local = vec![
        entry(EntityKind::Playlist, "a", 1_000_000, "l"),
        entry(EntityKind::Preference, "b", 1_000_000, "l"),
    ];
    let remote = vec![
        entry(EntityKind::Playlist, "a", 1_060_000, "r"),
        entry(EntityKind::Preference, "b", 1_000_500, "r"),
    ];

    let mut result = plan(&local, &remote, WINDOW);
    assert_eq!(result.conflicts.len(), 2);

    result.resolve(&[ConflictChoice::KeepLocal, ConflictChoice::KeepRemote]);
    assert!(result.conflicts.is_empty());
    assert!(result.push.contains(&key(EntityKind::Playlist, "a")));
    assert!(result.pull.contains(&key(EntityKind::Preference, "b")));
}

#[test]
fn delete_versus_edit_is_a_real_difference() {
    let mut deleted = entry(EntityKind::Playlist, "a", 5_000_000, "deleted");
    deleted.deleted = true;
    let edited = entry(EntityKind::Playlist, "a", 1_000_000, "x");

    let result = plan(&[deleted], &[edited], WINDOW);
    assert!(result.push.contains(&key(EntityKind::Playlist, "a")));
}

#[test]
fn both_deleted_is_nothing() {
    let mut local = entry(EntityKind::Playlist, "a", 1, "deleted");
    local.deleted = true;
    let mut remote = entry(EntityKind::Playlist, "a", 999_999_999, "other");
    remote.deleted = true;
    assert!(plan(&[local], &[remote], WINDOW).is_empty());
}

#[test]
fn unknown_age_playlists_are_merged() {
    let local = vec![entry(EntityKind::Playlist, "fav", 0, "l")];
    let remote = vec![entry(EntityKind::Playlist, "fav", 0, "r")];

    let result = plan(&local, &remote, WINDOW);
    assert!(result.union.contains(&key(EntityKind::Playlist, "fav")));
    assert!(result.conflicts.is_empty());
}

#[test]
fn resolve_newest_prefers_later_change_and_local_on_tie() {
    let local = vec![
        entry(EntityKind::Preference, "later_remote", 1_000, "l"),
        entry(EntityKind::Preference, "tie", 1_000, "l"),
    ];
    let remote = vec![
        entry(EntityKind::Preference, "later_remote", 2_000, "r"),
        entry(EntityKind::Preference, "tie", 1_000, "r"),
    ];

    let mut result = plan(&local, &remote, WINDOW);
    result.resolve_newest();

    assert!(
        result
            .pull
            .contains(&key(EntityKind::Preference, "later_remote"))
    );
    assert!(result.push.contains(&key(EntityKind::Preference, "tie")));
}
