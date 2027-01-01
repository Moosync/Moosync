use std::{fs, path::Path};

use sqlx::SqlitePool;

use crate::{error::DatabaseError, pool::create_pools};

const CONTAINER_MARKER: &str = "container_path";
const PLAYER_STATE: &str = "player_state.pb";
const PATH_COLUMNS: [(&str, &str); 9] = [
    ("allsongs", "path"),
    ("allsongs", "song_coverpath_high"),
    ("allsongs", "song_coverpath_low"),
    ("albums", "album_coverpath_high"),
    ("albums", "album_coverpath_low"),
    ("artists", "artist_coverpath"),
    ("playlists", "playlist_coverpath"),
    ("playlists", "playlist_path"),
    ("disk_cache", "path"),
];

/// Rewrites every stored path below `old` to the same path below `new`.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) async fn relocate_database_paths(
    pool: &SqlitePool,
    old: &str,
    new: &str,
) -> Result<(), DatabaseError> {
    let mut transaction = pool.begin().await.map_err(DatabaseError::Query)?;
    for (table, column) in PATH_COLUMNS {
        // The names come from the constant above, so nothing can be injected.
        let statement = format!(
            "UPDATE OR IGNORE {table} SET {column} = ?2 || substr({column}, length(?1) + 1) \
             WHERE substr({column}, 1, length(?1) + 1) = ?1 || '/'"
        );
        sqlx::query(&statement)
            .bind(old)
            .bind(new)
            .execute(&mut *transaction)
            .await
            .map_err(DatabaseError::Query)?;
    }
    transaction.commit().await.map_err(DatabaseError::Query)
}

/// Swaps `old` for `new` in encoded data. The lengths must match, because the
/// encoding stores the length of each string in front of it.
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn replace_same_length(data: &mut [u8], old: &[u8], new: &[u8]) -> bool {
    if old.is_empty() || old.len() != new.len() {
        return false;
    }
    let mut replaced = false;
    for start in 0..(data.len() + 1).saturating_sub(old.len()) {
        let window = &mut data[start..start + old.len()];
        if window == old {
            window.copy_from_slice(new);
            replaced = true;
        }
    }
    replaced
}

#[tracing::instrument(level = "debug", skip_all)]
fn relocate_player_state(data_dir: &Path, old: &str, new: &str) {
    let state_path = data_dir.join(PLAYER_STATE);
    let Ok(mut state) = fs::read(&state_path) else {
        return;
    };
    if replace_same_length(&mut state, old.as_bytes(), new.as_bytes())
        && let Err(err) = fs::write(&state_path, &state)
    {
        tracing::error!("Failed to relocate the saved queue: {:?}", err);
    }
}

/// Keeps stored paths valid when the system moves the app's container, which
/// iOS does when it installs an update. Call this before opening the database.
#[tracing::instrument(level = "debug", skip_all)]
pub async fn relocate_container(data_dir: &Path, container: &str) -> Result<(), DatabaseError> {
    let marker = data_dir.join(CONTAINER_MARKER);
    let previous = fs::read_to_string(&marker).unwrap_or_default();
    if previous == container {
        return Ok(());
    }

    let database = data_dir.join("songs.db");
    if !previous.is_empty() && database.exists() {
        tracing::info!("The app container moved, updating stored paths");
        let pools = create_pools(&database).await?;
        let result = relocate_database_paths(&pools.write, &previous, container).await;
        pools.read.close().await;
        pools.write.close().await;
        result?;
        relocate_player_state(data_dir, &previous, container);
    }

    if let Err(err) =
        fs::create_dir_all(data_dir).and_then(|()| fs::write(&marker, container.as_bytes()))
    {
        tracing::error!("Failed to store the container path: {:?}", err);
    }
    Ok(())
}
