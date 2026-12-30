pub const TASTE_MIX_PREFIX: &str = "moosync_taste:";

#[tracing::instrument(level = "debug", skip_all)]
pub fn is_taste_mix_playlist_id(playlist_id: Option<&str>) -> bool {
    playlist_id.is_some_and(|id| id.starts_with(TASTE_MIX_PREFIX))
}
