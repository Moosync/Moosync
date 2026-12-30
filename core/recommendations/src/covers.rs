use songs_proto::moosync::types::Song;

/// Uses the cover of a song for its album and artists where they have none.
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn backfill_song_entity_covers(song: &mut Song) {
    let cover = song.song.as_ref().and_then(|inner| {
        inner
            .song_cover_path_high
            .clone()
            .filter(|path| !path.trim().is_empty())
            .or_else(|| {
                inner
                    .song_cover_path_low
                    .clone()
                    .filter(|path| !path.trim().is_empty())
            })
    });
    let Some(cover_url) = cover else {
        return;
    };
    if let Some(inner) = song.song.as_mut() {
        if inner
            .song_cover_path_high
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            inner.song_cover_path_high = Some(cover_url.clone());
        }
        if inner
            .song_cover_path_low
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            inner.song_cover_path_low = Some(cover_url.clone());
        }
    }
    if let Some(album) = song.album.as_mut() {
        if album
            .album_coverpath_high
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            album.album_coverpath_high = Some(cover_url.clone());
        }
        if album
            .album_coverpath_low
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            album.album_coverpath_low = Some(cover_url.clone());
        }
    }
    for artist in &mut song.artists {
        if artist
            .artist_coverpath
            .as_deref()
            .is_none_or(|path| path.trim().is_empty())
        {
            artist.artist_coverpath = Some(cover_url.clone());
        }
    }
}
