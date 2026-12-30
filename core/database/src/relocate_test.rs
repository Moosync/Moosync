use std::fs;

use rstest::rstest;
use sqlx::SqlitePool;
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::{
    migrations::run_migrations,
    pool::create_pools,
    relocate::{relocate_container, relocate_database_paths, replace_same_length},
};

const INSERT_SONGS: &str = "INSERT INTO allsongs (_id, title, path, type) VALUES
    ('a', 'A', '/old/Documents/a.mp3', 'LOCAL'),
    ('b', 'B', '/older/b.mp3', 'LOCAL'),
    ('c', 'C', NULL, 'URL')";

#[tracing::instrument(level = "debug", skip_all)]
async fn song_paths(pool: &SqlitePool) -> Vec<Option<String>> {
    sqlx::query_scalar("SELECT path FROM allsongs ORDER BY _id")
        .fetch_all(pool)
        .await
        .unwrap()
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_relocate_database_paths_only_touches_the_old_container() {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    run_migrations(&pool).await.unwrap();
    sqlx::query(INSERT_SONGS).execute(&pool).await.unwrap();

    relocate_database_paths(&pool, "/old", "/new/place")
        .await
        .unwrap();

    assert_eq!(
        song_paths(&pool).await,
        vec![
            Some("/new/place/Documents/a.mp3".to_string()),
            Some("/older/b.mp3".to_string()),
            None,
        ]
    );
}

#[rstest]
#[case(b"x/old/a/old/b", b"/old", b"/new", b"x/new/a/new/b", true)]
#[case(b"/old/a", b"/old", b"/longer", b"/old/a", false)]
#[case(b"/o", b"/old", b"/new", b"/o", false)]
#[case(b"/old", b"", b"", b"/old", false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_replace_same_length(
    #[case] data: &[u8],
    #[case] old: &[u8],
    #[case] new: &[u8],
    #[case] expected: &[u8],
    #[case] replaced: bool,
) {
    let mut data = data.to_vec();
    assert_eq!(replace_same_length(&mut data, old, new), replaced);
    assert_eq!(data, expected);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_relocate_container_updates_database_and_queue_once_moved() {
    let dir = TempDir::new("relocate").unwrap();
    let database = dir.path().join("songs.db");
    let state = dir.path().join("player_state.pb");
    relocate_container(dir.path(), "/old").await.unwrap();
    let pools = create_pools(&database).await.unwrap();
    sqlx::query(INSERT_SONGS)
        .execute(&pools.write)
        .await
        .unwrap();
    pools.read.close().await;
    pools.write.close().await;
    fs::write(&state, b"\x06/old/a").unwrap();

    relocate_container(dir.path(), "/new").await.unwrap();

    let pools = create_pools(&database).await.unwrap();
    assert_eq!(
        song_paths(&pools.read).await[0].as_deref(),
        Some("/new/Documents/a.mp3")
    );
    assert_eq!(fs::read(&state).unwrap(), b"\x06/new/a");
    assert_eq!(
        fs::read_to_string(dir.path().join("container_path")).unwrap(),
        "/new"
    );
}
