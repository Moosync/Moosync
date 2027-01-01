use std::fmt::Debug;

use prost::Message;
use songs_proto::moosync::types::{GetSongOptions, Playlist, Song};
use tracing::{info, trace, warn};
use types::prelude::SongsExt;
use uuid::Uuid;

use crate::{
    entities::EntityRepository, error::DatabaseError, pool::DbPools, songs::SongRepository,
};

#[derive(Clone)]
pub struct PlaylistRepository {
    pools: DbPools,
    entities: EntityRepository,
    songs: SongRepository,
}

impl PlaylistRepository {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(pools: DbPools) -> Self {
        let entities = EntityRepository::new(pools.clone());
        let songs = SongRepository::new(pools.clone());
        Self {
            pools,
            entities,
            songs,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn insert_playlist(&self, playlist: &Playlist) -> Result<String, DatabaseError> {
        let id = playlist.playlist_id.as_ref().unwrap().clone();
        let song_count = playlist.playlist_song_count as i64;
        let smart_config = playlist
            .smart_playlist_config
            .as_ref()
            .map(Message::encode_to_vec);
        trace!("Inserting playlist");
        sqlx::query(
            "INSERT INTO playlists (
                playlist_id, playlist_name, playlist_coverpath, playlist_song_count,
                playlist_desc, playlist_path, extension, icon, library_item,
                smart_playlist_config
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, COALESCE(?9, 1), ?10)",
        )
        .bind(&playlist.playlist_id)
        .bind(&playlist.playlist_name)
        .bind(&playlist.playlist_coverpath)
        .bind(song_count)
        .bind(&playlist.playlist_desc)
        .bind(&playlist.playlist_path)
        .bind(&playlist.extension)
        .bind(&playlist.icon)
        .bind(playlist.library_item)
        .bind(smart_config)
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;
        info!("Inserted playlist");
        Ok(id)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn create_playlist(&self, mut playlist: Playlist) -> Result<String, DatabaseError> {
        trace!("Sanitizing playlist");

        if playlist.playlist_id.is_none() {
            playlist.playlist_id = Some(Uuid::new_v4().to_string());
        }

        if playlist.playlist_name.is_empty() {
            playlist.playlist_name = "New playlist".to_string();
        }

        if playlist.playlist_path.is_some() {
            let fetched = self
                .entities
                .get_playlists(
                    Playlist {
                        playlist_path: playlist.playlist_path.clone(),
                        ..Default::default()
                    },
                    false,
                )
                .await?;
            if let Some(first) = fetched.first()
                && let Some(id) = &first.playlist_id
            {
                return Ok(id.clone());
            }
        }

        self.insert_playlist(&playlist).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn create_playlist_with_songs(
        &self,
        playlist: Playlist,
        songs: &[Song],
    ) -> Result<Vec<Song>, DatabaseError> {
        let playlist_id = match self.create_playlist(playlist.clone()).await {
            Ok(id) => id,
            Err(e) => {
                if let Some(ref id) = playlist.playlist_id {
                    id.clone()
                } else {
                    return Err(e);
                }
            }
        };
        if songs.is_empty() {
            return Ok(Vec::new());
        }
        self.add_to_playlist(&playlist_id, songs).await
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn add_to_playlist_bridge(
        &self,
        playlist_id: &str,
        song_id: &str,
    ) -> Result<(), DatabaseError> {
        trace!("Inserting song in playlist bridge");
        sqlx::query!(
            "INSERT INTO playlist_bridge (playlist, song) VALUES (?1, ?2)",
            playlist_id,
            song_id,
        )
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;
        trace!("Inserted song in playlist bridge");
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn is_song_in_playlist(
        &self,
        playlist_id: &str,
        song_id: &str,
    ) -> Result<bool, DatabaseError> {
        let count = sqlx::query_scalar!(
            "SELECT COUNT(*) FROM playlist_bridge WHERE playlist = ?1 AND song = ?2",
            playlist_id,
            song_id,
        )
        .fetch_one(&self.pools.read)
        .await
        .map_err(DatabaseError::Query)?;
        Ok(count > 0)
    }

    /// Ensures target songs exist in `allsongs` (hidden if newly added) and
    /// returns only songs newly linked into `playlist_bridge`.
    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn add_to_playlist(
        &self,
        id: &str,
        songs: &[Song],
    ) -> Result<Vec<Song>, DatabaseError> {
        trace!("Adding to playlist");
        let mut valid_songs: Vec<Song> =
            songs.iter().filter(|s| s.song.is_some()).cloned().collect();
        if valid_songs.is_empty() {
            return Ok(Vec::new());
        }

        self.songs
            .ensure_songs_exist_hidden(&mut valid_songs)
            .await?;

        let mut newly_added = Vec::new();
        for song in valid_songs {
            let sid = song.get_id().unwrap_or_default();
            match sqlx::query(
                "INSERT INTO playlist_bridge (playlist, song) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
            )
            .bind(id)
            .bind(sid.as_ref())
            .execute(&self.pools.write)
            .await
            {
                Ok(result) => {
                    if result.rows_affected() > 0 {
                        newly_added.push(song);
                    }
                }
                Err(e) => {
                    warn!("Failed to add {:?} to playlist: {:?}", song, e);
                }
            }
        }
        info!("Added {} songs to playlist", newly_added.len());
        Ok(newly_added)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn remove_from_playlist<T: AsRef<str> + Debug>(
        &self,
        id: &str,
        songs: &[T],
    ) -> Result<(), DatabaseError> {
        trace!("Removing from playlist");
        for sid in songs {
            let song_id = sid.as_ref();
            sqlx::query!(
                "DELETE FROM playlist_bridge WHERE playlist = ?1 AND song = ?2",
                id,
                song_id,
            )
            .execute(&self.pools.write)
            .await
            .map_err(DatabaseError::Query)?;
        }
        info!("Removed from playlist");
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn remove_playlist(&self, id: &str) -> Result<(), DatabaseError> {
        trace!("Removing playlist");
        sqlx::query!("DELETE FROM playlists WHERE playlist_id = ?1", id)
            .execute(&self.pools.write)
            .await
            .map_err(DatabaseError::Query)?;
        info!("Removed playlist");
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn update_playlist(&self, playlist: &Playlist) -> Result<(), DatabaseError> {
        trace!("Updating playlist");
        let song_count = playlist.playlist_song_count as i64;
        let smart_config = playlist
            .smart_playlist_config
            .as_ref()
            .map(Message::encode_to_vec);
        sqlx::query(
            "UPDATE playlists SET
                playlist_name = ?1, playlist_coverpath = ?2, playlist_song_count = ?3,
                playlist_desc = ?4, playlist_path = ?5, extension = ?6, icon = ?7,
                library_item = COALESCE(?8, library_item),
                smart_playlist_config = COALESCE(?9, smart_playlist_config)
             WHERE playlist_id = ?10",
        )
        .bind(&playlist.playlist_name)
        .bind(&playlist.playlist_coverpath)
        .bind(song_count)
        .bind(&playlist.playlist_desc)
        .bind(&playlist.playlist_path)
        .bind(&playlist.extension)
        .bind(&playlist.icon)
        .bind(playlist.library_item)
        .bind(smart_config)
        .bind(&playlist.playlist_id)
        .execute(&self.pools.write)
        .await
        .map_err(DatabaseError::Query)?;
        info!("Updated playlist");
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub async fn export_playlist(&self, playlist_id: &str) -> Result<String, DatabaseError> {
        let binding = self
            .entities
            .get_playlists(
                Playlist {
                    playlist_id: Some(playlist_id.to_string()),
                    ..Default::default()
                },
                true,
            )
            .await?;
        let playlist = binding.first().ok_or(DatabaseError::PlaylistNotFound)?;

        let playlist_songs = self
            .entities
            .get_songs_by_options(GetSongOptions {
                playlist: Some(Playlist {
                    playlist_id: Some(playlist_id.to_string()),
                    ..Default::default()
                }),
                ..Default::default()
            })
            .await?;

        let mut ret = format!("#EXTM3U\n#PLAYLIST:{}\n", playlist.playlist_name);

        for song in playlist_songs {
            if let Some(entry) = format_song_playlist_entry(&song) {
                ret.push_str(&entry);
            }
        }

        Ok(ret.replace("\n\n", "\n"))
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn format_song_playlist_entry(song: &Song) -> Option<String> {
    let inner_song = song.song.as_ref()?;
    let location = if let Some(path) = &inner_song.path {
        format!("file://{}", path)
    } else if let Some(url) = &inner_song.url {
        url.clone()
    } else {
        return None;
    };

    let duration = inner_song
        .duration
        .as_ref()
        .map(|d| d.seconds)
        .unwrap_or_default();
    let title = inner_song.title.as_deref().unwrap_or_default();
    let album_info = song
        .album
        .as_ref()
        .and_then(|a| a.album_name.as_deref())
        .map_or(String::new(), |name| format!("#EXTALB:{}", name));
    let genre_info = if !song.genre.is_empty() {
        format!(
            "#EXTGENRE:{}",
            song.genre
                .iter()
                .filter_map(|g| g.genre_name.clone())
                .collect::<Vec<String>>()
                .join(",")
        )
    } else {
        String::new()
    };
    let cover_path = inner_song
        .song_cover_path_high
        .as_ref()
        .map_or(String::new(), |cover| format!("#EXTIMG:{}", cover));
    let song_info = format!("#MOOSINF:{}", inner_song.r#type);

    Some(format!(
        "#EXTINF:{},{}\n{}\n{}\n{}\n{}\n{}\n",
        duration, title, album_info, genre_info, cover_path, song_info, location
    ))
}
