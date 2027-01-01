use std::{
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use assertables::{assert_is_empty, assert_len_eq_x, assert_none, assert_some_eq_x};
use async_trait::async_trait;
use extensions_proto::moosync::types::{
    PlaybackDetailsRequestedResponse, PlayerEvent, PlayerState, player_event::Event,
};
use player_proto::moosync::types::PlayerData;
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{InnerSong, PlaybackUrl, Song};
use tempdir::TempDir;
use tokio::{
    sync::mpsc::{UnboundedSender, unbounded_channel},
    time::sleep,
};
use tracing_test::traced_test;
use types::{
    plugin::{Plugin, PluginContext},
    prelude::{SongsExt, core_to_proto_duration},
};

use crate::{
    FilePersist, PlayerHandler, RepeatMode,
    context::{AudioPlayerContext, DummyAudioPlayerContext, DummyPersistContext, PersistContext},
    error::PlayerError,
    source::{FallbackResolution, SourceResolver, ValidSrc},
};

#[tracing::instrument(level = "debug", skip_all)]
fn create_mock_song(id: &str, title: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(title.to_string()),
            playback_url: Some(songs_proto::moosync::types::PlaybackUrl {
                url: format!("https://example.com/{}", id),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn create_unplayable_mock_song(id: &str, title: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(title.to_string()),
            path: Some("/nonexistent/file.mp3".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn player_handler() -> Arc<PlayerHandler> {
    PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(DummyPersistContext {}),
    )
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_current_song_when_empty(player_handler: Arc<PlayerHandler>) {
    let current = player_handler.player_data.current_song();

    assert_none!(current);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_add_to_queue_sets_initial_current_song(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");

    player_handler.add_to_queue(vec![song1]).await;
    let current = player_handler.player_data.current_song();

    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "1"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_add_to_queue_preserves_current_song(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1]).await;

    player_handler.add_to_queue(vec![song2]).await;
    let current = player_handler.player_data.current_song();

    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "1"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_now_overwrites_current_song(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1]).await;

    player_handler.play_now(vec![song2]).await;
    let current = player_handler.player_data.current_song();

    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "2"
    );
    assert_len_eq_x!(&player_handler.player_data.get_queue(), 2);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_now_multiple_songs(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    let song3 = create_mock_song("3", "Song Three");

    player_handler.play_now(vec![song1, song2, song3]).await;
    let current = player_handler.player_data.current_song();

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 3);
    assert_eq!(player_handler.player_data.get_current_idx(), 0);
    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "1"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_now_empty(player_handler: Arc<PlayerHandler>) {
    player_handler.play_now(vec![]).await;
    let current = player_handler.player_data.current_song();

    assert_none!(current);
    assert_is_empty!(&player_handler.player_data.get_queue());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_now_empty_with_existing_queue(player_handler: Arc<PlayerHandler>) {
    let song = create_mock_song("1", "Song One");
    player_handler.add_to_queue(vec![song]).await;

    player_handler.play_now(vec![]).await;
    let current = player_handler.player_data.current_song();

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 1);
    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "1"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_add_to_queue_multiple_songs(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    let song3 = create_mock_song("3", "Song Three");
    player_handler.add_to_queue(vec![song1]).await;

    player_handler.add_to_queue(vec![song2, song3]).await;

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 3);
    assert_eq!(player_handler.player_data.get_current_idx(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_add_to_queue_empty(player_handler: Arc<PlayerHandler>) {
    player_handler.add_to_queue(vec![]).await;
    let current = player_handler.player_data.current_song();

    assert_none!(current);
    assert_is_empty!(&player_handler.player_data.get_queue());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_add_to_queue_empty_with_existing_queue(player_handler: Arc<PlayerHandler>) {
    let song = create_mock_song("1", "Song One");
    player_handler.add_to_queue(vec![song]).await;

    player_handler.add_to_queue(vec![]).await;
    let current = player_handler.player_data.current_song();

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 1);
    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "1"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_next_advances_index(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    let song3 = create_mock_song("3", "Song Three");
    player_handler.add_to_queue(vec![song1, song2, song3]).await;

    player_handler.next().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_next_wraps_around(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;
    player_handler.player_data.set_index(1);

    player_handler.next().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_prev_decrements_index(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;
    player_handler.player_data.set_index(1);

    player_handler.prev().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_prev_at_start_stays_zero(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    player_handler.add_to_queue(vec![song1]).await;

    player_handler.prev().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_repeat_once_resets_on_ended(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;
    player_handler
        .player_data
        .set_repeat_mode(RepeatMode::RepeatOnce);

    player_handler.on_song_ended().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 0);
    assert_eq!(
        player_handler.player_data.get_repeat_mode(),
        RepeatMode::RepeatNone
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_repeat_infinite_stays_on_ended(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;
    player_handler
        .player_data
        .set_repeat_mode(RepeatMode::RepeatInfinite);

    player_handler.on_song_ended().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 0);
    assert_eq!(
        player_handler.player_data.get_repeat_mode(),
        RepeatMode::RepeatInfinite
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_repeat_event_fires(player_handler: Arc<PlayerHandler>) {
    let repeat_changed_fired = Arc::new(Mutex::new(Option::<RepeatMode>::None));
    let rc_clone = repeat_changed_fired.clone();
    player_handler
        .player_data
        .on_repeat_changed
        .listen(move |mode| {
            let mut fired = rc_clone.lock().unwrap();
            *fired = Some(mode);
        });

    player_handler
        .player_data
        .set_repeat_mode(RepeatMode::RepeatOnce);

    assert_some_eq_x!(
        &*repeat_changed_fired.lock().unwrap(),
        &RepeatMode::RepeatOnce
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_shuffle_preserves_current_song(player_handler: Arc<PlayerHandler>) {
    for i in 1..=8 {
        player_handler
            .add_to_queue(vec![create_mock_song(
                &i.to_string(),
                &format!("Song {}", i),
            )])
            .await;
    }
    player_handler.player_data.set_index(3);
    let current_id = player_handler
        .player_data
        .current_song()
        .unwrap()
        .song
        .as_ref()
        .unwrap()
        .id
        .clone();

    player_handler.player_data.shuffle();

    assert_eq!(player_handler.player_data.get_current_idx(), 3);
    assert_eq!(
        player_handler
            .player_data
            .current_song()
            .unwrap()
            .song
            .as_ref()
            .unwrap()
            .id,
        current_id
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_move_queue_item(player_handler: Arc<PlayerHandler>) {
    for i in 1..=4 {
        player_handler
            .add_to_queue(vec![create_mock_song(
                &i.to_string(),
                &format!("Song {}", i),
            )])
            .await;
    }

    player_handler.player_data.reorder(0, 3);

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 4);
    assert_some_eq_x!(
        player_handler.player_data.get_queue()[3]
            .song
            .as_ref()
            .and_then(|s| s.id.as_deref()),
        "1"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_remove_from_queue(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;

    player_handler.remove_from_queue(0).await;

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 1);
    assert_some_eq_x!(
        player_handler.player_data.get_queue()[0]
            .song
            .as_ref()
            .and_then(|s| s.id.as_deref()),
        "2"
    );
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "2"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_remove_currently_playing_song_updates_playback(
    player_handler: Arc<PlayerHandler>,
) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    let song3 = create_mock_song("3", "Song Three");
    player_handler.add_to_queue(vec![song1, song2, song3]).await;
    player_handler.play_index(1).await;

    player_handler.remove_from_queue(1).await;

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 2);
    assert_eq!(player_handler.player_data.get_current_idx(), 1);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "3"
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_remove_currently_playing_last_song(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;
    player_handler.play_index(1).await;

    player_handler.remove_from_queue(1).await;

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 1);
    assert_eq!(player_handler.player_data.get_current_idx(), 0);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "1"
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_remove_only_song(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    player_handler.add_to_queue(vec![song1]).await;
    player_handler.play_index(0).await;

    player_handler.remove_from_queue(0).await;

    assert_is_empty!(&player_handler.player_data.get_queue());
    assert_none!(player_handler.player_data.current_song());
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Stopped as i32
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_remove_non_current_song(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    let song3 = create_mock_song("3", "Song Three");
    player_handler.add_to_queue(vec![song1, song2, song3]).await;
    player_handler.play_index(1).await;

    player_handler.remove_from_queue(0).await;

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 2);
    assert_eq!(player_handler.player_data.get_current_idx(), 0);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "2"
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_song_failure_updates_current_song(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_unplayable_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;
    player_handler.play_index(0).await;

    let received_song = Arc::new(Mutex::new(None));
    let received_song_clone = received_song.clone();
    player_handler
        .player_data
        .on_song_changed
        .listen(move |song| {
            *received_song_clone.lock().unwrap() = song.clone();
        });

    player_handler.play_index(1).await;

    assert_eq!(player_handler.player_data.get_current_idx(), 1);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "2"
    );
    assert_eq!(
        received_song
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        Some("2")
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Stopped as i32
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_clear_queue(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;

    player_handler.clear_queue().await;

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_empty_queue_navigation(player_handler: Arc<PlayerHandler>) {
    player_handler.next().await;
    player_handler.prev().await;
    player_handler.player_data.shuffle();

    assert_none!(player_handler.player_data.current_song());
    assert_is_empty!(&player_handler.player_data.get_queue());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_single_song_queue_navigation(player_handler: Arc<PlayerHandler>) {
    let single = create_mock_song("single", "Single Song");
    player_handler.add_to_queue(vec![single]).await;

    player_handler.next().await;
    player_handler.prev().await;
    player_handler.player_data.shuffle();

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 1);
    assert_eq!(player_handler.player_data.get_current_idx(), 0);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_next_empty_queue(player_handler: Arc<PlayerHandler>) {
    let song = create_mock_song("1", "Song One");

    player_handler.play_next(vec![song]).await;
    let current = player_handler.player_data.current_song();

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 1);
    assert_eq!(player_handler.player_data.get_current_idx(), 0);
    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "1"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_next_with_existing_queue(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    let song_next = create_mock_song("next", "Next Song");
    player_handler.add_to_queue(vec![song1, song2]).await;

    player_handler.play_next(vec![song_next]).await;

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 3);
    assert_some_eq_x!(
        player_handler.player_data.get_queue()[1]
            .song
            .as_ref()
            .and_then(|s| s.id.as_deref()),
        "next"
    );
    assert_some_eq_x!(
        player_handler.player_data.get_queue()[2]
            .song
            .as_ref()
            .and_then(|s| s.id.as_deref()),
        "2"
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_clear_and_play(player_handler: Arc<PlayerHandler>) {
    let old1 = create_mock_song("old1", "Old 1");
    let old2 = create_mock_song("old2", "Old 2");
    player_handler.add_to_queue(vec![old1, old2]).await;
    player_handler.next().await;
    let new_song = create_mock_song("new1", "New 1");

    player_handler.clear_and_play(vec![new_song]).await;
    let current = player_handler.player_data.current_song();

    assert_len_eq_x!(&player_handler.player_data.get_queue(), 1);
    assert_eq!(player_handler.player_data.get_current_idx(), 0);
    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "new1"
    );
}

struct MockPersistContext {
    data: PlayerData,
}

impl PersistContext for MockPersistContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn persist(&self, _: &PlayerData) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    fn load(&self) -> Result<PlayerData, PlayerError> { Ok(self.data.clone()) }
}

struct TrackingPersistContext {
    persisted: Arc<Mutex<Option<PlayerData>>>,
}

impl PersistContext for TrackingPersistContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn persist(&self, data: &PlayerData) -> Result<(), PlayerError> {
        *self.persisted.lock().unwrap() = Some(data.clone());
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn load(&self) -> Result<PlayerData, PlayerError> { Ok(PlayerData::default()) }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_restore_player_data_sets_current_song() {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    let player_data = PlayerData {
        song_queue: vec![song1, song2],
        current_idx: 1,
        repeat_mode: RepeatMode::RepeatInfinite.into(),
        ..Default::default()
    };
    let player_handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(MockPersistContext { data: player_data }),
    );

    let current = player_handler.player_data.current_song();

    assert_eq!(player_handler.player_data.get_current_idx(), 1);
    assert_len_eq_x!(&player_handler.player_data.get_queue(), 2);
    assert_eq!(
        player_handler.player_data.get_repeat_mode(),
        RepeatMode::RepeatInfinite
    );
    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "2"
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_restore_player_data_play_loads_and_plays() {
    let song1 = create_mock_song("1", "Song One");
    let player_data = PlayerData {
        song_queue: vec![song1],
        current_idx: 0,
        repeat_mode: RepeatMode::RepeatNone.into(),
        ..Default::default()
    };
    let player_handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(MockPersistContext { data: player_data }),
    );

    let play_result = player_handler.play().await;

    assert!(play_result.is_ok());
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_restore_player_data_out_of_bounds_idx_resets_to_zero() {
    let song1 = create_mock_song("1", "Song One");
    let player_data = PlayerData {
        song_queue: vec![song1],
        current_idx: 5,
        repeat_mode: RepeatMode::RepeatNone.into(),
        ..Default::default()
    };
    let player_handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(MockPersistContext { data: player_data }),
    );

    let current = player_handler.player_data.current_song();

    assert_eq!(player_handler.player_data.get_current_idx(), 0);
    assert_some_eq_x!(
        current
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "1"
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_repeat_persists_player_data() {
    let persisted = Arc::new(Mutex::new(None));
    let player_handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(TrackingPersistContext {
            persisted: persisted.clone(),
        }),
    );

    player_handler
        .player_data
        .set_repeat_mode(RepeatMode::RepeatOnce);

    let guard = persisted.lock().unwrap();
    assert!(guard.is_some());
    assert_eq!(
        guard.as_ref().unwrap().repeat_mode,
        RepeatMode::RepeatOnce as i32
    );
}

struct FailingPersistContext;

impl PersistContext for FailingPersistContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn persist(&self, _data: &PlayerData) -> Result<(), PlayerError> {
        Err(PlayerError::IoError(std::io::Error::other(
            "persist failed",
        )))
    }
    #[tracing::instrument(level = "debug", skip_all)]
    fn load(&self) -> Result<PlayerData, PlayerError> {
        Err(PlayerError::IoError(std::io::Error::other("load failed")))
    }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_handler_new_dummy_and_methods() {
    let handler = player_handler();

    let vol = handler.get_volume().await;
    assert_eq!(vol, 100);

    let pos = handler.get_current_pos();
    assert!(pos.is_ok());

    let curr = handler.player_data.current_song();
    assert_none!(curr);

    let pause_res = handler.pause().await;
    assert!(pause_res.is_ok());

    handler.set_volume(75).await;
    handler.seek(std::time::Duration::from_secs(10)).await;

    struct MockDummyResolver;

    #[async_trait]
    impl SourceResolver for MockDummyResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Ok(
                extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                    url: "https://example.com/audio.mp3".to_string(),
                    duration: None,
                    decryption_key: None,
                    ..Default::default()
                },
            )
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Ok(
                extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                    url: "https://example.com/audio.mp3".to_string(),
                    duration: None,
                    decryption_key: None,
                    ..Default::default()
                },
            )
        }
    }

    handler.set_resolver(Arc::new(MockDummyResolver));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_handler_failing_persist() {
    let handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(FailingPersistContext),
    );

    assert_eq!(handler.player_data.get_current_idx(), 0);
    assert_is_empty!(&handler.player_data.get_queue());

    handler
        .player_data
        .set_repeat_mode(RepeatMode::RepeatInfinite);
    let songs = vec![create_mock_song("s1", "Song 1")];
    handler.add_to_queue(songs).await;
    assert_len_eq_x!(&handler.player_data.get_queue(), 1);
}

struct FailingSeekAndVolumePlayer;

#[async_trait]
impl AudioPlayerContext for FailingSeekAndVolumePlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { "failing" }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, _src: &ValidSrc<'_>) -> bool { true }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        _events_tx: tokio::sync::mpsc::UnboundedSender<
            extensions_proto::moosync::types::player_event::Event,
        >,
    ) -> Result<(), PlayerError> {
        Ok(())
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), PlayerError> { Ok(()) }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, _vol: u8) -> Result<(), PlayerError> {
        Err(PlayerError::PlaybackUrlResolutionFailed(
            "set volume error".to_string(),
        ))
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, _pos: Duration) -> Result<(), PlayerError> {
        Err(PlayerError::PlaybackUrlResolutionFailed(
            "seek error".to_string(),
        ))
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(50) }
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> {
        Err(PlayerError::PlaybackUrlResolutionFailed(
            "get current pos error".to_string(),
        ))
    }
    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        Ok(PlayerState::Stopped)
    }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_handler_seek_volume_errors() {
    let handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(FailingSeekAndVolumePlayer)],
        Box::new(DummyPersistContext {}),
    );

    handler.set_volume(40).await;
    handler.seek(Duration::from_secs(15)).await;
    assert_eq!(handler.get_volume().await, 50);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_handler_plugin_init() {
    let tmp = tempdir::TempDir::new("test_player_plugin_init").unwrap();
    let ctx = PluginContext {
        data_dir: tmp.path().to_path_buf(),
        cache_dir: tmp.path().join("cache"),
        tmp_dir: tmp.path().join("tmp"),
    };
    let ph = <PlayerHandler as Plugin>::init(&ctx);
    assert_eq!(ph.get_volume().await, 100);
    assert_eq!(ph.player_data.get_current_idx(), 0);
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_player_handler_timer_lifecycle() {
    let tmp = tempdir::TempDir::new("test_player_timer_lifecycle").unwrap();
    let ctx = PluginContext {
        data_dir: tmp.path().to_path_buf(),
        cache_dir: tmp.path().join("cache"),
        tmp_dir: tmp.path().join("tmp"),
    };
    let ph = <PlayerHandler as Plugin>::init(&ctx);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    ph.player_data.on_player_event.listen(move |event| {
        let _ = tx.send(event);
    });

    let song = create_mock_song("test_song", "Test Song");
    ph.play_now(vec![song]).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _ = ph.pause().await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let mut received_play = false;
    let mut received_pause = false;
    while let Ok(ev) = rx.try_recv() {
        if let Some(event) = ev.event {
            match event {
                extensions_proto::moosync::types::player_event::Event::Play(_) => {
                    received_play = true
                }
                extensions_proto::moosync::types::player_event::Event::Pause(_) => {
                    received_pause = true
                }
                _ => {}
            }
        }
    }
    assert!(received_play);
    assert!(received_pause);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_song_in_queue(player_handler: Arc<PlayerHandler>) {
    let song1 = create_mock_song("1", "Song One");
    let song2 = create_mock_song("2", "Song Two");
    player_handler.add_to_queue(vec![song1, song2]).await;
    let mut updated_song1 = create_mock_song("1", "Song One Updated");
    if let Some(inner) = updated_song1.song.as_mut() {
        inner.song_cover_path_high = Some("/cover/high.webp".to_string());
    }

    player_handler
        .player_data
        .update_song_in_queue(&updated_song1);

    let current = player_handler.player_data.current_song().unwrap();
    assert_eq!(
        current.song.as_ref().and_then(|s| s.title.as_deref()),
        Some("Song One Updated")
    );
    assert_eq!(
        current
            .song
            .as_ref()
            .and_then(|s| s.song_cover_path_high.as_deref()),
        Some("/cover/high.webp")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_volume_changed_and_on_seeked_emitted(player_handler: Arc<PlayerHandler>) {
    let volumes = Arc::new(Mutex::new(Vec::new()));
    let volumes_clone = volumes.clone();
    player_handler
        .player_data
        .on_volume_changed
        .listen(move |vol| {
            volumes_clone.lock().unwrap().push(vol);
        });
    let seeks = Arc::new(Mutex::new(Vec::new()));
    let seeks_clone = seeks.clone();
    player_handler.player_data.on_seeked.listen(move |pos| {
        seeks_clone.lock().unwrap().push(pos);
    });
    let song = create_mock_song("1", "Song One");
    player_handler.play_now(vec![song]).await;

    player_handler.set_volume(65).await;
    player_handler.seek(Duration::from_secs(42)).await;

    assert_eq!(*volumes.lock().unwrap(), vec![65]);
    assert_eq!(*seeks.lock().unwrap(), vec![Duration::from_secs(42)]);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_song_in_queue_preserves_metadata(player_handler: Arc<PlayerHandler>) {
    let mut song = create_mock_song("preserve_1", "Original Title");
    if let Some(inner) = song.song.as_mut() {
        inner.url = Some("https://example.com/song".to_string());
        inner.song_cover_path_high = Some("/cover/original.webp".to_string());
        inner.playback_url = Some(PlaybackUrl {
            url: "https://cdn.example.com/audio.mp3".to_string(),
            expires_at: None,
            decryption_key: None,
            cache_key: None,
        });
    }
    player_handler.add_to_queue(vec![song]).await;

    let partial_update = Song {
        song: Some(InnerSong {
            id: Some("preserve_1".to_string()),
            title: None,
            url: None,
            song_cover_path_high: None,
            playback_url: None,
            ..Default::default()
        }),
        ..Default::default()
    };

    player_handler
        .player_data
        .update_song_in_queue(&partial_update);

    let current = player_handler.player_data.current_song().unwrap();
    let inner = current.song.as_ref().unwrap();
    assert_eq!(inner.title.as_deref(), Some("Original Title"));
    assert_eq!(inner.url.as_deref(), Some("https://example.com/song"));
    assert_eq!(
        inner.song_cover_path_high.as_deref(),
        Some("/cover/original.webp")
    );
    assert_eq!(
        inner.playback_url.as_ref().map(|p| p.url.as_str()),
        Some("https://cdn.example.com/audio.mp3")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_persist_is_playing(player_handler: Arc<PlayerHandler>) {
    let song = create_mock_song("play_state_1", "Play State Song");
    player_handler.play_now(vec![song]).await;
    assert!(player_handler.player_data.is_playing());

    let _ = player_handler.pause().await;
    assert!(!player_handler.player_data.is_playing());
}

#[rstest]
#[case(false, false)]
#[case(true, false)]
#[case(false, true)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_initial_song_remains_paused_when_not_resuming(
    #[case] was_playing: bool,
    #[case] persist_playback_state: bool,
) {
    let song1 = create_mock_song("1", "Song One");
    let player_data = PlayerData {
        song_queue: vec![song1],
        current_idx: 0,
        is_playing: was_playing,
        repeat_mode: RepeatMode::RepeatNone.into(),
        ..Default::default()
    };
    let player_handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(MockPersistContext { data: player_data }),
    );

    player_handler
        .load_initial_song(persist_playback_state)
        .await;

    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Paused as i32
    );
}

struct MockAutoplayResolver {
    songs: Vec<Song>,
}

#[async_trait::async_trait]
impl crate::AutoplayResolver for MockAutoplayResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn fetch_recommendations(&self, _related_songs: Vec<Song>) -> Vec<Song> {
        self.songs.clone()
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_fetch_on_play(player_handler: Arc<PlayerHandler>) {
    let rec1 = create_mock_song("rec1", "Recommended 1");
    let rec2 = create_mock_song("rec2", "Recommended 2");
    player_handler
        .autoplay
        .set_resolver(Arc::new(MockAutoplayResolver {
            songs: vec![rec1, rec2],
        }));

    let song1 = create_mock_song("s1", "Song 1");
    player_handler.play_now(vec![song1]).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    assert_eq!(player_handler.autoplay.get_queue().len(), 2);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_next_weight_100_promotes_to_queue(player_handler: Arc<PlayerHandler>) {
    let rec1 = create_mock_song("rec1", "Recommended 1");
    player_handler
        .autoplay
        .set_resolver(Arc::new(MockAutoplayResolver { songs: vec![rec1] }));
    player_handler.autoplay.set_weight(100);

    let s1 = create_mock_song("s1", "Song 1");
    let s2 = create_mock_song("s2", "Song 2");
    player_handler.play_now(vec![s1, s2]).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    player_handler.next().await;

    assert_eq!(
        player_handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("rec1")
    );
    assert_eq!(player_handler.player_data.get_queue().len(), 3);
    assert!(player_handler.autoplay.get_queue().is_empty());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_play_index_remove_disable_and_clear_preserves(
    player_handler: Arc<PlayerHandler>,
) {
    let rec1 = create_mock_song("rec1", "Rec 1");
    let rec2 = create_mock_song("rec2", "Rec 2");
    let rec3 = create_mock_song("rec3", "Rec 3");
    player_handler
        .autoplay
        .set_resolver(Arc::new(MockAutoplayResolver {
            songs: vec![rec1, rec2, rec3],
        }));

    let s1 = create_mock_song("s1", "Song 1");
    let s2 = create_mock_song("s2", "Song 2");
    player_handler.play_now(vec![s1, s2]).await;
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    player_handler.autoplay.take_at(1, HashSet::new());
    assert_eq!(player_handler.autoplay.get_queue().len(), 2);

    player_handler.clear_queue().await;
    assert_eq!(player_handler.player_data.get_queue().len(), 1);
    assert_eq!(player_handler.autoplay.get_queue().len(), 2);

    let expected_id = player_handler.autoplay.get_queue()[1]
        .get_id()
        .unwrap()
        .into_owned();
    player_handler.play_autoplay_index(1).await;
    assert_eq!(
        player_handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some(expected_id.as_str())
    );
    assert_eq!(player_handler.autoplay.get_queue().len(), 1);

    player_handler.move_autoplay_to_queue(0, 0);
    assert_eq!(player_handler.player_data.get_queue().len(), 3);
    assert_eq!(player_handler.player_data.get_current_idx(), 1);
    assert!(player_handler.autoplay.get_queue().is_empty());

    player_handler.autoplay.set_enabled(false);
    assert!(player_handler.autoplay.get_queue().is_empty());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_recalculates_completely_when_main_queue_changes(
    player_handler: Arc<PlayerHandler>,
) {
    struct EchoAutoplayResolver {
        calls: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
    }

    #[async_trait::async_trait]
    impl crate::autoplay::AutoplayResolver for EchoAutoplayResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn fetch_recommendations(&self, related_songs: Vec<Song>) -> Vec<Song> {
            let ids: Vec<String> = related_songs
                .iter()
                .filter_map(|song| song.get_id().map(|id| id.into_owned()))
                .collect();
            self.calls.lock().unwrap().push(ids.clone());
            vec![create_mock_song(
                &format!("auto_for_{}", ids.join("_")),
                "Generated",
            )]
        }
    }

    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    player_handler
        .autoplay
        .set_resolver(Arc::new(EchoAutoplayResolver {
            calls: Arc::clone(&calls),
        }));

    let s1 = create_mock_song("s1", "Song 1");
    let s2 = create_mock_song("s2", "Song 2");
    player_handler.play_now(vec![s1]).await;
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    assert_eq!(
        player_handler.autoplay.get_queue()[0].get_id().as_deref(),
        Some("auto_for_s1")
    );

    player_handler.add_to_queue(vec![s2]).await;
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    assert_eq!(
        player_handler.autoplay.get_queue()[0].get_id().as_deref(),
        Some("auto_for_s1_s2")
    );

    player_handler.remove_from_queue(1).await;
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;
    assert_eq!(
        player_handler.autoplay.get_queue()[0].get_id().as_deref(),
        Some("auto_for_s1")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_prequeued_transition_advances_without_resetting_src() {
    let player_handler = player_handler();
    let song1 = create_mock_song("1", "Song 1");
    let song2 = create_mock_song("2", "Song 2");
    player_handler.player_data.clear_and_set(vec![song1, song2]);
    player_handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: true,
        crossfade_duration: std::time::Duration::from_secs(2),
        volume_normalization: true,
        target_lufs: -14.0,
    });

    player_handler.on_prequeued_transition().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 1);
    assert_eq!(
        player_handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("2")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_playback_details_updates_missing_song_duration() {
    struct DurationResolver;

    #[async_trait::async_trait]
    impl crate::SourceResolver for DurationResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Ok(
                extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                    url: "https://dummy/stream.mp3".to_string(),
                    duration: Some(types::prelude::core_to_proto_duration(Duration::from_secs(
                        213,
                    ))),
                    ..Default::default()
                },
            )
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Err("unused".into())
        }
    }

    let player_handler = player_handler();
    player_handler.set_resolver(Arc::new(DurationResolver));

    let mut song = create_mock_song("yt_dur_1", "YouTube Track");
    if let Some(inner) = song.song.as_mut() {
        inner.duration = None;
        inner.playback_url = None;
        inner.extension = Some("app.moosync.youtube.js".to_string());
    }

    player_handler.play_now(vec![song]).await;

    let current = player_handler.player_data.current_song().unwrap();
    let duration = current.song.and_then(|s| s.duration);
    assert_eq!(
        duration,
        Some(types::prelude::core_to_proto_duration(Duration::from_secs(
            213
        )))
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_queue_persisted_and_restored_across_restart() {
    let tmp = TempDir::new("test_autoplay_persist").unwrap();
    let data_dir = tmp.path().to_path_buf();
    let rec1 = create_mock_song("rec1", "Recommended 1");
    let rec2 = create_mock_song("rec2", "Recommended 2");
    let rec3 = create_mock_song("rec3", "Recommended 3");

    {
        let player_handler = PlayerHandler::new_with_contexts(
            vec![Arc::new(DummyAudioPlayerContext::new())],
            Box::new(FilePersist::new(data_dir.clone())),
        );
        player_handler
            .autoplay
            .set_resolver(Arc::new(MockAutoplayResolver {
                songs: vec![rec1, rec2, rec3],
            }));
        player_handler
            .play_now(vec![create_mock_song("s1", "Song 1")])
            .await;
        sleep(Duration::from_millis(50)).await;
        assert!(player_handler.autoplay.move_item(0, 2));
    }

    let restored_handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(FilePersist::new(data_dir)),
    );

    let restored_ids: Vec<String> = restored_handler
        .autoplay
        .get_queue()
        .into_iter()
        .filter_map(|s| s.get_id().map(|id| id.into_owned()))
        .collect();
    assert_eq!(restored_ids, vec!["rec2", "rec3", "rec1"]);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_next_triggers_prequeued_crossfade() {
    struct PrequeueCrossfadePlayer {
        triggered: std::sync::atomic::AtomicBool,
        cancelled: std::sync::atomic::AtomicBool,
        state: std::sync::RwLock<extensions_proto::moosync::types::PlayerState>,
    }

    #[async_trait::async_trait]
    impl AudioPlayerContext for PrequeueCrossfadePlayer {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_id(&self) -> &str { "prequeue_test" }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn play(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = extensions_proto::moosync::types::PlayerState::Playing;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn pause(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = extensions_proto::moosync::types::PlayerState::Paused;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn stop(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = extensions_proto::moosync::types::PlayerState::Stopped;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_volume(&self, _volume: u8) -> Result<(), crate::PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_volume(&self) -> Result<u8, crate::PlayerError> { Ok(100) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn seek(&self, _pos: Duration) -> Result<(), crate::PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        fn get_current_pos(&self) -> Result<Duration, crate::PlayerError> { Ok(Duration::ZERO) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_player_state(
            &self,
        ) -> Result<extensions_proto::moosync::types::PlayerState, crate::PlayerError> {
            Ok(*self.state.read().unwrap())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn can_play(&self, _src: &crate::source::ValidSrc<'_>) -> bool { true }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_src<'a>(
            &self,
            _src: crate::source::ValidSrc<'a>,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<(), crate::PlayerError> {
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn prefetch_next<'a>(
            &self,
            _src: crate::source::ValidSrc<'a>,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<bool, crate::PlayerError> {
            Ok(true)
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn crossfade_to<'a>(
            &self,
            _src: crate::source::ValidSrc<'a>,
            _duration: Duration,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<bool, crate::PlayerError> {
            self.triggered
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(true)
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn cancel_prefetch(&self) -> Result<(), crate::PlayerError> {
            self.cancelled
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    let player = Arc::new(PrequeueCrossfadePlayer {
        triggered: std::sync::atomic::AtomicBool::new(false),
        cancelled: std::sync::atomic::AtomicBool::new(false),
        state: std::sync::RwLock::new(extensions_proto::moosync::types::PlayerState::Stopped),
    });
    let player_handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    player_handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: false,
        crossfade_duration: Duration::from_secs(2),
        volume_normalization: false,
        target_lufs: -14.0,
    });
    let song1 = create_mock_song("1", "Song 1");
    let song2 = create_mock_song("2", "Song 2");
    player_handler.play_now(vec![song1, song2]).await;
    player_handler.resolve_and_prequeue_next().await;

    player_handler.next().await;

    assert!(player.triggered.load(std::sync::atomic::Ordering::SeqCst));
    assert!(!player.cancelled.load(std::sync::atomic::Ordering::SeqCst));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_ended_event_validates_track_id() {
    let player_handler = player_handler();
    let (ended_tx, mut ended_rx) = unbounded_channel();
    player_handler
        .player_data
        .on_player_event
        .listen(move |event| {
            if matches!(
                event.event,
                Some(extensions_proto::moosync::types::player_event::Event::Ended(_))
            ) {
                let _ = ended_tx.send(());
            }
        });
    let song = create_mock_song("spotify:track:current", "Current Song");
    player_handler.play_now(vec![song]).await;

    player_handler
        .player
        .on_player_event
        .emit(extensions_proto::moosync::types::PlayerEvent {
            event: Some(
                extensions_proto::moosync::types::player_event::Event::Ended(
                    "spotify:track:stale".to_string(),
                ),
            ),
        });
    assert!(ended_rx.try_recv().is_err());

    player_handler
        .player
        .on_player_event
        .emit(extensions_proto::moosync::types::PlayerEvent {
            event: Some(
                extensions_proto::moosync::types::player_event::Event::Ended(
                    "spotify:track:current".to_string(),
                ),
            ),
        });
    assert!(ended_rx.try_recv().is_ok());
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_player_error_falls_back_and_seeks() {
    struct FallbackPlayer {
        id: &'static str,
        pos: Arc<std::sync::Mutex<Duration>>,
        played: Arc<std::sync::atomic::AtomicBool>,
        loaded_src: Arc<std::sync::Mutex<Option<String>>>,
    }

    #[async_trait::async_trait]
    impl AudioPlayerContext for FallbackPlayer {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_id(&self) -> &str { self.id }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn can_play(&self, src: &crate::source::ValidSrc<'_>) -> bool {
            matches!(src, crate::source::ValidSrc::Url { url, .. } if url.starts_with("https://"))
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_src<'a>(
            &self,
            src: crate::source::ValidSrc<'a>,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<(), PlayerError> {
            if let crate::source::ValidSrc::Url { url, .. } = src {
                *self.loaded_src.lock().unwrap() = Some(url.to_string());
            }
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn play(&self) -> Result<(), PlayerError> {
            self.played.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn pause(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn stop(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn seek(&self, pos: Duration) -> Result<(), PlayerError> {
            *self.pos.lock().unwrap() = pos;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(*self.pos.lock().unwrap()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_volume(&self, _volume: u8) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(100) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
            Ok(PlayerState::Playing)
        }
    }

    struct FallbackResolver;

    #[async_trait]
    impl SourceResolver for FallbackResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Err("primary failed".into())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Ok(
                extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                    url: "https://fallback.example/audio.mp3".to_string(),
                    ..Default::default()
                },
            )
        }
    }

    let pos = Arc::new(std::sync::Mutex::new(Duration::from_secs(42)));
    let played = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let loaded_src = Arc::new(std::sync::Mutex::new(None));
    let fallback_player = Arc::new(FallbackPlayer {
        id: "rodio",
        pos: Arc::clone(&pos),
        played: Arc::clone(&played),
        loaded_src: Arc::clone(&loaded_src),
    });
    let handler = PlayerHandler::new_with_contexts(
        vec![fallback_player],
        Box::new(MockPersistContext {
            data: PlayerData::default(),
        }),
    );
    handler.set_resolver(Arc::new(FallbackResolver));
    let mut song = create_mock_song("spotify:track:err", "Err Song");
    song.song.as_mut().unwrap().extension = Some("spotify".to_string());
    handler.play_now(vec![song]).await;

    handler.on_player_error("soloist exited".to_string()).await;

    assert_eq!(
        loaded_src.lock().unwrap().as_deref(),
        Some("https://fallback.example/audio.mp3")
    );
    assert_eq!(*pos.lock().unwrap(), Duration::from_secs(42));
    assert!(played.load(std::sync::atomic::Ordering::SeqCst));
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_player_error_blacklists_failed_and_skips_when_exhausted() {
    struct MultiFallbackPlayer {
        loaded_urls: Arc<std::sync::Mutex<Vec<String>>>,
    }

    #[async_trait::async_trait]
    impl AudioPlayerContext for MultiFallbackPlayer {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_id(&self) -> &str { "rodio" }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn can_play(&self, src: &crate::source::ValidSrc<'_>) -> bool {
            matches!(src, crate::source::ValidSrc::Url { url, .. } if url.starts_with("https://"))
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_src<'a>(
            &self,
            src: crate::source::ValidSrc<'a>,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<(), PlayerError> {
            if let crate::source::ValidSrc::Url { url, .. } = src {
                self.loaded_urls.lock().unwrap().push(url.to_string());
                if url.contains("bad") {
                    return Err(PlayerError::IoError(std::io::Error::other("bad stream")));
                }
            }
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn play(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn pause(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn stop(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn seek(&self, _pos: Duration) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(Duration::ZERO) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_volume(&self, _volume: u8) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(100) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
            Ok(PlayerState::Playing)
        }
    }

    struct MultiFallbackResolver;

    #[async_trait]
    impl SourceResolver for MultiFallbackResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            if song.get_id().as_deref() == Some("spotify:track:next2") {
                return Ok(
                    extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                        url: "https://next2.example/audio.mp3".to_string(),
                        ..Default::default()
                    },
                );
            }
            Err("primary failed".into())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Err("unused".into())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback_excluding(
            &self,
            _song: &Song,
            _is_prefetch: bool,
            excluded_extensions: &[String],
        ) -> Result<crate::FallbackResolution, Box<dyn std::error::Error + Send + Sync>> {
            if !excluded_extensions.iter().any(|e| e == "ext_bad") {
                return Ok(crate::FallbackResolution {
                    extension: Some("ext_bad".to_string()),
                    response: extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                        url: "https://bad.example/audio.mp3".to_string(),
                        ..Default::default()
                    },
                });
            }
            if !excluded_extensions.iter().any(|e| e == "ext_good") {
                return Ok(crate::FallbackResolution {
                    extension: Some("ext_good".to_string()),
                    response: extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                        url: "https://good.example/audio.mp3".to_string(),
                        ..Default::default()
                    },
                });
            }
            Err("no fallbacks left".into())
        }
    }

    let loaded_urls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let player = Arc::new(MultiFallbackPlayer {
        loaded_urls: Arc::clone(&loaded_urls),
    });
    let handler = PlayerHandler::new_with_contexts(
        vec![player],
        Box::new(MockPersistContext {
            data: PlayerData::default(),
        }),
    );
    handler.set_resolver(Arc::new(MultiFallbackResolver));
    let mut song1 = create_mock_song("spotify:track:err1", "Err Song");
    song1.song.as_mut().unwrap().extension = Some("spotify".to_string());
    let song2 = create_mock_song("spotify:track:next2", "Next Song");
    handler.play_now(vec![song1, song2]).await;

    handler.on_player_error("spotify failed".to_string()).await;
    assert_eq!(
        *loaded_urls.lock().unwrap(),
        vec![
            "https://example.com/spotify:track:err1".to_string(),
            "https://bad.example/audio.mp3".to_string(),
            "https://good.example/audio.mp3".to_string(),
        ]
    );
    assert_eq!(handler.player_data.get_current_idx(), 0);

    handler.on_player_error("ext_good failed".to_string()).await;
    assert_eq!(handler.player_data.get_current_idx(), 1);
    assert_eq!(
        loaded_urls.lock().unwrap().last().map(String::as_str),
        Some("https://example.com/spotify:track:next2")
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_ended_event_does_not_loop_infinitely() {
    let tmp = TempDir::new("test_ended_no_loop").unwrap();
    let ctx = PluginContext {
        data_dir: tmp.path().to_path_buf(),
        cache_dir: tmp.path().join("cache"),
        tmp_dir: tmp.path().join("tmp"),
    };
    let ph = <PlayerHandler as Plugin>::init(&ctx);
    let ended_count = Arc::new(AtomicUsize::new(0));
    let ended_count_clone = Arc::clone(&ended_count);
    ph.player_data.on_player_event.listen(move |event| {
        if matches!(event.event, Some(Event::Ended(_))) {
            ended_count_clone.fetch_add(1, Ordering::SeqCst);
        }
    });
    let song1 = create_mock_song("song1", "Song 1");
    let song2 = create_mock_song("song2", "Song 2");
    ph.play_now(vec![song1, song2]).await;

    ph.player.on_player_event.emit(PlayerEvent {
        event: Some(Event::Ended("song1".to_string())),
    });
    sleep(Duration::from_millis(100)).await;

    assert_eq!(ended_count.load(Ordering::SeqCst), 1);
    assert_eq!(ph.player_data.get_current_idx(), 1);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_error_event_handled_from_backend_subscriber() {
    let tmp = TempDir::new("test_error_backend_subscriber").unwrap();
    let ctx = PluginContext {
        data_dir: tmp.path().to_path_buf(),
        cache_dir: tmp.path().join("cache"),
        tmp_dir: tmp.path().join("tmp"),
    };
    let ph = <PlayerHandler as Plugin>::init(&ctx);
    let song1 = create_mock_song("song1", "Song 1");
    let song2 = create_mock_song("song2", "Song 2");
    ph.play_now(vec![song1, song2]).await;

    ph.player.on_player_event.emit(PlayerEvent {
        event: Some(Event::Error("backend stream failed".to_string())),
    });
    sleep(Duration::from_millis(100)).await;

    assert_eq!(ph.player_data.get_current_idx(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_set_song_src_persists_playback_url_with_ttl_and_duration() {
    struct DetailsResolver;

    #[async_trait]
    impl SourceResolver for DetailsResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            let mut resp = extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                url: "https://resolved.example/stream.mp3".to_string(),
                duration: Some(types::prelude::core_to_proto_duration(Duration::from_secs(
                    185,
                ))),
                expires_at: Some(Default::default()),
                decryption_key: Some("key-123".to_string()),
                cache_key: Some("cache-abc".to_string()),
                widevine: None,
            };
            if let Some(ts) = resp.expires_at.as_mut() {
                ts.seconds = 4_102_444_800;
            }
            Ok(resp)
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Err("unused".into())
        }
    }

    let ext_song = Song {
        song: Some(InnerSong {
            id: Some("ext-song-1".to_string()),
            title: Some("Extension Song".to_string()),
            extension: Some("test.ext".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(MockPersistContext {
            data: PlayerData {
                song_queue: vec![ext_song],
                current_idx: 0,
                ..Default::default()
            },
        }),
    );
    handler.set_resolver(Arc::new(DetailsResolver));

    handler.load_initial_song(false).await;

    let current = handler.player_data.current_song().unwrap();
    let inner = current.song.unwrap();
    let pb = inner.playback_url.expect("playback_url should be saved");
    assert_eq!(pb.url, "https://resolved.example/stream.mp3");
    assert_eq!(pb.expires_at.map(|ts| ts.seconds), Some(4_102_444_800));
    assert_eq!(pb.decryption_key.as_deref(), Some("key-123"));
    assert_eq!(pb.cache_key.as_deref(), Some("cache-abc"));
    assert_eq!(inner.duration.map(|d| d.seconds), Some(185));
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_initial_song_skips_when_already_playing() {
    struct CountingResolver {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl SourceResolver for CountingResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(
                extensions_proto::moosync::types::PlaybackDetailsRequestedResponse {
                    url: "https://resolved.example/track.mp3".to_string(),
                    ..Default::default()
                },
            )
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<
            extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
            Box<dyn std::error::Error + Send + Sync>,
        > {
            Err("unused".into())
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let ext_song = Song {
        song: Some(InnerSong {
            id: Some("ext-song-skip".to_string()),
            title: Some("Skip Song".to_string()),
            extension: Some("test.ext".to_string()),
            ..Default::default()
        }),
        ..Default::default()
    };
    let handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(MockPersistContext {
            data: PlayerData {
                song_queue: vec![ext_song],
                current_idx: 0,
                ..Default::default()
            },
        }),
    );
    handler.set_resolver(Arc::new(CountingResolver {
        calls: Arc::clone(&calls),
    }));

    assert!(handler.play().await.is_ok());
    handler.load_initial_song(false).await;

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        handler.get_player_state().await,
        PlayerState::Playing as i32
    );
    assert!(handler.player_data.is_playing());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_check_prequeue_and_crossfade_skips_while_transitioning() {
    struct BlockingTransitionPlayer {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        block_next_set_src: std::sync::atomic::AtomicBool,
        crossfade_triggered: std::sync::atomic::AtomicBool,
        state: std::sync::RwLock<PlayerState>,
        pos: std::sync::RwLock<Duration>,
    }

    #[async_trait::async_trait]
    impl AudioPlayerContext for BlockingTransitionPlayer {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_id(&self) -> &str { "blocking_transition" }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn play(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = PlayerState::Playing;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn pause(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = PlayerState::Paused;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn stop(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = PlayerState::Stopped;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_volume(&self, _volume: u8) -> Result<(), crate::PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_volume(&self) -> Result<u8, crate::PlayerError> { Ok(100) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn seek(&self, pos: Duration) -> Result<(), crate::PlayerError> {
            *self.pos.write().unwrap() = pos;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        fn get_current_pos(&self) -> Result<Duration, crate::PlayerError> {
            Ok(*self.pos.read().unwrap())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_player_state(&self) -> Result<PlayerState, crate::PlayerError> {
            Ok(*self.state.read().unwrap())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn can_play(&self, _src: &crate::source::ValidSrc<'_>) -> bool { true }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_src<'a>(
            &self,
            _src: crate::source::ValidSrc<'a>,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<(), crate::PlayerError> {
            if self
                .block_next_set_src
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.entered.notify_one();
                self.release.notified().await;
            }
            *self.pos.write().unwrap() = Duration::ZERO;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn crossfade_to<'a>(
            &self,
            src: crate::source::ValidSrc<'a>,
            _duration: Duration,
            events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<bool, crate::PlayerError> {
            if self
                .block_next_set_src
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                self.set_src(src, events_tx).await?;
                return Ok(true);
            }
            self.crossfade_triggered
                .store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(true)
        }
    }

    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let player = Arc::new(BlockingTransitionPlayer {
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
        block_next_set_src: std::sync::atomic::AtomicBool::new(false),
        crossfade_triggered: std::sync::atomic::AtomicBool::new(false),
        state: std::sync::RwLock::new(PlayerState::Stopped),
        pos: std::sync::RwLock::new(Duration::ZERO),
    });
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: true,
        crossfade_duration: Duration::from_secs(3),
        volume_normalization: false,
        target_lufs: -14.0,
    });
    let mut song_a = create_mock_song("a", "Song A");
    song_a.song.as_mut().unwrap().duration = Some(types::prelude::core_to_proto_duration(
        Duration::from_secs(240),
    ));
    let mut song_b = create_mock_song("b", "Song B");
    song_b.song.as_mut().unwrap().duration = Some(types::prelude::core_to_proto_duration(
        Duration::from_secs(200),
    ));
    let mut song_c = create_mock_song("c", "Song C");
    song_c.song.as_mut().unwrap().duration = Some(types::prelude::core_to_proto_duration(
        Duration::from_secs(180),
    ));
    handler.play_now(vec![song_a, song_b]).await;
    *player.pos.write().unwrap() = Duration::from_secs(210);
    player
        .block_next_set_src
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let handler_clone = Arc::clone(&handler);
    let skip_task = tokio::spawn(async move {
        handler_clone.play_now(vec![song_c]).await;
    });
    entered.notified().await;
    handler.check_prequeue_and_crossfade().await;
    release.notify_one();
    skip_task.await.unwrap();

    assert!(
        !player
            .crossfade_triggered
            .load(std::sync::atomic::Ordering::SeqCst)
    );
    assert_eq!(
        handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("c")
    );
}

struct RecordingPrequeuePlayer {
    queued_srcs: std::sync::Mutex<Vec<String>>,
    triggered_count: std::sync::atomic::AtomicUsize,
    cancelled_count: std::sync::atomic::AtomicUsize,
    state: std::sync::RwLock<PlayerState>,
}

impl RecordingPrequeuePlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new() -> Self {
        Self {
            queued_srcs: std::sync::Mutex::new(Vec::new()),
            triggered_count: std::sync::atomic::AtomicUsize::new(0),
            cancelled_count: std::sync::atomic::AtomicUsize::new(0),
            state: std::sync::RwLock::new(PlayerState::Stopped),
        }
    }
}

#[async_trait::async_trait]
impl AudioPlayerContext for RecordingPrequeuePlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { "recording_prequeue" }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), crate::PlayerError> {
        *self.state.write().unwrap() = PlayerState::Playing;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), crate::PlayerError> {
        *self.state.write().unwrap() = PlayerState::Paused;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), crate::PlayerError> {
        *self.state.write().unwrap() = PlayerState::Stopped;
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, _volume: u8) -> Result<(), crate::PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, crate::PlayerError> { Ok(100) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, _pos: Duration) -> Result<(), crate::PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, crate::PlayerError> { Ok(Duration::ZERO) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, crate::PlayerError> {
        Ok(*self.state.read().unwrap())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, _src: &crate::source::ValidSrc<'_>) -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: crate::source::ValidSrc<'a>,
        _events_tx: tokio::sync::mpsc::UnboundedSender<
            extensions_proto::moosync::types::player_event::Event,
        >,
    ) -> Result<(), crate::PlayerError> {
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn prefetch_next<'a>(
        &self,
        src: crate::source::ValidSrc<'a>,
        _events_tx: tokio::sync::mpsc::UnboundedSender<
            extensions_proto::moosync::types::player_event::Event,
        >,
    ) -> Result<bool, crate::PlayerError> {
        self.queued_srcs
            .lock()
            .unwrap()
            .push(src.inner().into_owned());
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn crossfade_to<'a>(
        &self,
        src: crate::source::ValidSrc<'a>,
        _duration: Duration,
        _events_tx: tokio::sync::mpsc::UnboundedSender<
            extensions_proto::moosync::types::player_event::Event,
        >,
    ) -> Result<bool, crate::PlayerError> {
        let mut queued = self.queued_srcs.lock().unwrap();
        if queued.last().map(String::as_str) == Some(src.inner().as_ref()) {
            queued.clear();
            self.triggered_count
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(true)
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cancel_prefetch(&self) -> Result<(), crate::PlayerError> {
        self.queued_srcs.lock().unwrap().clear();
        self.cancelled_count
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_next_under_repeat_with_crossfade_advances_instead_of_repeating() {
    let player = Arc::new(RecordingPrequeuePlayer::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: false,
        crossfade_duration: Duration::from_secs(2),
        volume_normalization: false,
        target_lufs: -14.0,
    });
    handler
        .play_now(vec![
            create_mock_song("1", "Song 1"),
            create_mock_song("2", "Song 2"),
        ])
        .await;
    handler
        .player_data
        .set_repeat_mode(player_proto::moosync::types::RepeatMode::RepeatOnce);
    handler.resolve_and_prequeue_next().await;

    handler.next().await;

    assert_eq!(
        player
            .triggered_count
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert_eq!(
        handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("2")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_on_prequeued_transition_matches_prequeued_song_with_autoplay() {
    let player = Arc::new(RecordingPrequeuePlayer::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: false,
        crossfade_duration: Duration::from_secs(2),
        volume_normalization: false,
        target_lufs: -14.0,
    });
    handler
        .autoplay
        .set_resolver(Arc::new(MockAutoplayResolver {
            songs: vec![create_mock_song("rec1", "Rec 1")],
        }));
    handler.autoplay.set_weight(0);
    handler
        .play_now(vec![
            create_mock_song("1", "Song 1"),
            create_mock_song("2", "Song 2"),
        ])
        .await;
    sleep(Duration::from_millis(50)).await;
    handler.resolve_and_prequeue_next().await;
    handler.autoplay.set_weight(100);

    handler.on_prequeued_transition().await;

    assert_eq!(
        handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("2")
    );
    assert_eq!(handler.autoplay.get_queue().len(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_next_after_reorder_does_not_trigger_stale_prequeue() {
    let player = Arc::new(RecordingPrequeuePlayer::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: false,
        crossfade_duration: Duration::from_secs(2),
        volume_normalization: false,
        target_lufs: -14.0,
    });
    handler
        .play_now(vec![
            create_mock_song("1", "Song 1"),
            create_mock_song("2", "Song 2"),
            create_mock_song("3", "Song 3"),
        ])
        .await;
    handler.resolve_and_prequeue_next().await;
    handler.player_data.reorder(2, 1);

    handler.next().await;

    assert_eq!(
        player
            .triggered_count
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
    assert_eq!(
        handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("3")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_rapid_double_next_with_prequeued_crossfade_advances_by_two() {
    let player = Arc::new(RecordingPrequeuePlayer::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: false,
        crossfade_duration: Duration::from_secs(2),
        volume_normalization: false,
        target_lufs: -14.0,
    });
    handler
        .play_now(vec![
            create_mock_song("1", "Song 1"),
            create_mock_song("2", "Song 2"),
            create_mock_song("3", "Song 3"),
        ])
        .await;
    handler.resolve_and_prequeue_next().await;

    handler.next().await;
    handler.next().await;

    assert_eq!(
        player
            .triggered_count
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    assert_eq!(
        handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("3")
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_skip_during_fallback_crossfade_does_not_double_advance() {
    struct BlockingFallbackCrossfadePlayer {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        block_next_fade_in: std::sync::atomic::AtomicBool,
        state: std::sync::RwLock<PlayerState>,
        pos: std::sync::RwLock<Duration>,
    }

    #[async_trait::async_trait]
    impl AudioPlayerContext for BlockingFallbackCrossfadePlayer {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_id(&self) -> &str { "blocking_fallback_cf" }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn play(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = PlayerState::Playing;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn pause(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = PlayerState::Paused;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn stop(&self) -> Result<(), crate::PlayerError> {
            *self.state.write().unwrap() = PlayerState::Stopped;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_volume(&self, _volume: u8) -> Result<(), crate::PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_volume(&self) -> Result<u8, crate::PlayerError> { Ok(100) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn seek(&self, pos: Duration) -> Result<(), crate::PlayerError> {
            *self.pos.write().unwrap() = pos;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        fn get_current_pos(&self) -> Result<Duration, crate::PlayerError> {
            Ok(*self.pos.read().unwrap())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_player_state(&self) -> Result<PlayerState, crate::PlayerError> {
            Ok(*self.state.read().unwrap())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn can_play(&self, _src: &crate::source::ValidSrc<'_>) -> bool { true }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_src<'a>(
            &self,
            _src: crate::source::ValidSrc<'a>,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<(), crate::PlayerError> {
            *self.pos.write().unwrap() = Duration::ZERO;
            Ok(())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn crossfade_to<'a>(
            &self,
            _src: crate::source::ValidSrc<'a>,
            _duration: Duration,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<bool, crate::PlayerError> {
            if self
                .block_next_fade_in
                .swap(false, std::sync::atomic::Ordering::SeqCst)
            {
                self.entered.notify_one();
                self.release.notified().await;
            }
            *self.pos.write().unwrap() = Duration::ZERO;
            Ok(true)
        }
    }

    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let player = Arc::new(BlockingFallbackCrossfadePlayer {
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
        block_next_fade_in: std::sync::atomic::AtomicBool::new(false),
        state: std::sync::RwLock::new(PlayerState::Stopped),
        pos: std::sync::RwLock::new(Duration::ZERO),
    });
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: false,
        crossfade_duration: Duration::from_secs(3),
        volume_normalization: false,
        target_lufs: -14.0,
    });
    let make_timed = |id: &str| {
        let mut s = create_mock_song(id, id);
        s.song.as_mut().unwrap().duration = Some(types::prelude::core_to_proto_duration(
            Duration::from_secs(100),
        ));
        s
    };
    handler
        .play_now(vec![make_timed("1"), make_timed("2"), make_timed("3")])
        .await;
    *player.pos.write().unwrap() = Duration::from_secs(99);
    player
        .block_next_fade_in
        .store(true, std::sync::atomic::Ordering::SeqCst);

    let cf_handler = Arc::clone(&handler);
    let cf_task = tokio::spawn(async move {
        cf_handler.check_prequeue_and_crossfade().await;
    });
    entered.notified().await;
    let skip_handler = Arc::clone(&handler);
    let skip_task = tokio::spawn(async move {
        skip_handler.next().await;
    });
    sleep(Duration::from_millis(20)).await;
    release.notify_one();
    cf_task.await.unwrap();
    skip_task.await.unwrap();

    assert_eq!(
        handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("2")
    );
}

#[tracing::instrument(level = "debug", skip_all)]
fn create_unresolved_provider_song(id: &str, provider: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(id.to_string()),
            extension: Some(provider.to_string()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

struct ConfigurablePrefetchResolver {
    prefetch_calls: AtomicUsize,
    fail_prefetch_for: Mutex<HashSet<String>>,
    fail_manual_for: Mutex<HashSet<String>>,
}

impl ConfigurablePrefetchResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(fail_prefetch_for: &[&str], fail_manual_for: &[&str]) -> Self {
        Self {
            prefetch_calls: AtomicUsize::new(0),
            fail_prefetch_for: Mutex::new(
                fail_prefetch_for.iter().map(|s| (*s).to_string()).collect(),
            ),
            fail_manual_for: Mutex::new(fail_manual_for.iter().map(|s| (*s).to_string()).collect()),
        }
    }
}

#[async_trait::async_trait]
impl SourceResolver for ConfigurablePrefetchResolver {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve(
        &self,
        song: &Song,
        is_prefetch: bool,
    ) -> Result<
        extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
        Box<dyn std::error::Error + Send + Sync>,
    > {
        use extensions_proto::moosync::types::PlaybackDetailsRequestedResponse;
        let provider = song
            .song
            .as_ref()
            .and_then(|s| s.extension.as_deref())
            .unwrap_or_default();
        if is_prefetch {
            self.prefetch_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_prefetch_for.lock().unwrap().contains(provider) {
                return Err("prefetch failed".into());
            }
        } else if self.fail_manual_for.lock().unwrap().contains(provider) {
            return Err("manual load failed".into());
        }
        Ok(PlaybackDetailsRequestedResponse {
            url: format!(
                "https://example.com/{}.mp3",
                song.get_id().unwrap_or_default()
            ),
            ..Default::default()
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn resolve_fallback(
        &self,
        _song: &Song,
        _is_prefetch: bool,
    ) -> Result<
        extensions_proto::moosync::types::PlaybackDetailsRequestedResponse,
        Box<dyn std::error::Error + Send + Sync>,
    > {
        Err("no fallback".into())
    }
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_stops_after_two_failures_for_provider() {
    let dummy_context = Arc::new(DummyAudioPlayerContext::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![dummy_context], Box::new(DummyPersistContext {}));
    let resolver = Arc::new(ConfigurablePrefetchResolver::new(&["youtube"], &[]));
    handler.set_resolver(resolver.clone());
    let yt_song = create_unresolved_provider_song("yt_1", "youtube");
    let spotify_song = create_unresolved_provider_song("sp_1", "spotify");

    let first = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song)
        .await;
    let second = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song)
        .await;
    let third = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song)
        .await;
    let other_provider = handler
        .prefetch
        .prefetch_song(&handler.player, &spotify_song)
        .await;

    assert!(first.is_none());
    assert!(second.is_none());
    assert!(third.is_none());
    assert!(other_provider.is_some());
    assert_eq!(resolver.prefetch_calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_resets_when_manual_load_succeeds() {
    let dummy_context = Arc::new(DummyAudioPlayerContext::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![dummy_context], Box::new(DummyPersistContext {}));
    let resolver = Arc::new(ConfigurablePrefetchResolver::new(&["youtube"], &[]));
    handler.set_resolver(resolver.clone());
    let yt_song_1 = create_unresolved_provider_song("yt_1", "youtube");
    let yt_song_2 = create_unresolved_provider_song("yt_2", "youtube");

    let _ = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song_1)
        .await;
    let _ = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song_1)
        .await;
    let blocked = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song_1)
        .await;
    resolver.fail_prefetch_for.lock().unwrap().clear();
    handler.play_now(vec![yt_song_1]).await;
    let after_manual_load = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song_2)
        .await;

    assert!(blocked.is_none());
    assert!(after_manual_load.is_some());
    assert_eq!(resolver.prefetch_calls.load(Ordering::SeqCst), 3);
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_prefetch_remains_blocked_when_manual_load_fails() {
    let dummy_context = Arc::new(DummyAudioPlayerContext::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![dummy_context], Box::new(DummyPersistContext {}));
    let resolver = Arc::new(ConfigurablePrefetchResolver::new(
        &["youtube"],
        &["youtube"],
    ));
    handler.set_resolver(resolver.clone());
    let yt_song_1 = create_unresolved_provider_song("yt_1", "youtube");
    let yt_song_2 = create_unresolved_provider_song("yt_2", "youtube");

    let _ = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song_1)
        .await;
    let _ = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song_1)
        .await;
    handler.play_now(vec![yt_song_1]).await;
    resolver.fail_prefetch_for.lock().unwrap().clear();
    let after_failed_manual_load = handler
        .prefetch
        .prefetch_song(&handler.player, &yt_song_2)
        .await;

    assert!(after_failed_manual_load.is_none());
    assert_eq!(resolver.prefetch_calls.load(Ordering::SeqCst), 2);
}

struct RecoveryTrackingPlayer {
    state: Mutex<PlayerState>,
    pos: Mutex<Duration>,
    events_tx: Mutex<Option<UnboundedSender<Event>>>,
    calls: Mutex<Vec<String>>,
}

impl RecoveryTrackingPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(initial_pos: Duration) -> Self {
        Self {
            state: Mutex::new(PlayerState::Stopped),
            pos: Mutex::new(initial_pos),
            events_tx: Mutex::new(None),
            calls: Mutex::new(Vec::new()),
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn recorded_calls(&self) -> Vec<String> { self.calls.lock().unwrap().clone() }
}

#[async_trait::async_trait]
impl AudioPlayerContext for RecoveryTrackingPlayer {
    #[tracing::instrument(level = "debug", skip_all)]
    fn get_id(&self) -> &str { "recovery_tracking" }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn play(&self) -> Result<(), PlayerError> {
        *self.state.lock().unwrap() = PlayerState::Playing;
        self.calls.lock().unwrap().push("play".to_string());
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn pause(&self) -> Result<(), PlayerError> {
        *self.state.lock().unwrap() = PlayerState::Paused;
        self.calls.lock().unwrap().push("pause".to_string());
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn stop(&self) -> Result<(), PlayerError> {
        *self.state.lock().unwrap() = PlayerState::Stopped;
        self.calls.lock().unwrap().push("stop".to_string());
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_volume(&self, _volume: u8) -> Result<(), PlayerError> { Ok(()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(100) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn seek(&self, pos: Duration) -> Result<(), PlayerError> {
        *self.pos.lock().unwrap() = pos;
        self.calls
            .lock()
            .unwrap()
            .push(format!("seek:{}", pos.as_secs()));
        Ok(())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(*self.pos.lock().unwrap()) }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
        Ok(*self.state.lock().unwrap())
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn can_play(&self, _src: &ValidSrc<'_>) -> bool { true }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn set_src<'a>(
        &self,
        _src: ValidSrc<'a>,
        events_tx: UnboundedSender<Event>,
    ) -> Result<(), PlayerError> {
        *self.events_tx.lock().unwrap() = Some(events_tx);
        *self.state.lock().unwrap() = PlayerState::Paused;
        *self.pos.lock().unwrap() = Duration::ZERO;
        self.calls.lock().unwrap().push("set_src".to_string());
        Ok(())
    }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_restores_position_after_sink_invalidation() {
    let player = Arc::new(RecoveryTrackingPlayer::new(Duration::from_secs(42)));
    let mut song = create_mock_song("rec1", "Recovery Song");
    if let Some(inner) = song.song.as_mut() {
        inner.duration = Some(core_to_proto_duration(Duration::from_secs(180)));
    }
    let handler = PlayerHandler::new_with_contexts(
        vec![player.clone()],
        Box::new(MockPersistContext {
            data: PlayerData {
                song_queue: vec![song],
                current_idx: 0,
                ..Default::default()
            },
        }),
    );

    let play_res = handler.play().await;

    assert!(play_res.is_ok());
    assert_eq!(player.recorded_calls(), vec!["set_src", "seek:42", "play"]);
    assert_eq!(player.get_current_pos().unwrap(), Duration::from_secs(42));
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_does_not_restore_position_at_track_end() {
    let player = Arc::new(RecoveryTrackingPlayer::new(Duration::from_secs(180)));
    let mut song = create_mock_song("rec2", "Ended Song");
    if let Some(inner) = song.song.as_mut() {
        inner.duration = Some(core_to_proto_duration(Duration::from_secs(180)));
    }
    let handler = PlayerHandler::new_with_contexts(
        vec![player.clone()],
        Box::new(MockPersistContext {
            data: PlayerData {
                song_queue: vec![song],
                current_idx: 0,
                ..Default::default()
            },
        }),
    );

    let play_res = handler.play().await;

    assert!(play_res.is_ok());
    assert_eq!(player.recorded_calls(), vec!["set_src", "play"]);
    assert_eq!(player.get_current_pos().unwrap(), Duration::ZERO);
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_seek_reloads_when_stopped_and_stays_paused() {
    let player = Arc::new(RecoveryTrackingPlayer::new(Duration::ZERO));
    let song = create_mock_song("rec3", "Seek Reload Song");
    let handler = PlayerHandler::new_with_contexts(
        vec![player.clone()],
        Box::new(MockPersistContext {
            data: PlayerData {
                song_queue: vec![song],
                current_idx: 0,
                ..Default::default()
            },
        }),
    );
    let events = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    handler.player_data.on_player_event.listen(move |ev| {
        if let Some(event) = ev.event {
            events_clone.lock().unwrap().push(event);
        }
    });

    handler.seek(Duration::from_secs(30)).await;

    assert_eq!(player.recorded_calls(), vec!["set_src", "seek:30"]);
    assert_eq!(handler.get_player_state().await, PlayerState::Paused as i32);
    assert!(!handler.player_data.is_playing());
    let recorded_events = events.lock().unwrap();
    assert!(matches!(recorded_events.first(), Some(Event::Loading(_))));
    assert!(matches!(recorded_events.last(), Some(Event::Pause(true))));
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_should_enable_dummy_player() {
    let enabled = crate::should_enable_dummy_player();

    assert!(enabled);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_failure_skips_to_next_playable_song(player_handler: Arc<PlayerHandler>) {
    let song1 = create_unplayable_mock_song("1", "Bad One");
    let song2 = create_mock_song("2", "Good Two");

    player_handler.play_now(vec![song1, song2]).await;

    assert_eq!(player_handler.player_data.get_current_idx(), 1);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "2"
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Playing as i32
    );
    assert!(player_handler.player_data.is_playing());
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_three_consecutive_resolve_failures_plays_fourth_song(
    player_handler: Arc<PlayerHandler>,
) {
    let songs = vec![
        create_unplayable_mock_song("1", "Bad One"),
        create_unplayable_mock_song("2", "Bad Two"),
        create_unplayable_mock_song("3", "Bad Three"),
        create_mock_song("4", "Good Four"),
    ];

    player_handler.play_now(songs).await;

    assert_eq!(player_handler.player_data.get_current_idx(), 3);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "4"
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_four_consecutive_resolve_failures_pauses_fourth_failed_song(
    player_handler: Arc<PlayerHandler>,
) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let events_clone = Arc::clone(&events);
    player_handler
        .player_data
        .on_player_event
        .listen(move |ev| {
            if let Some(event) = ev.event {
                events_clone.lock().unwrap().push(event);
            }
        });
    let songs = vec![
        create_unplayable_mock_song("1", "Bad One"),
        create_unplayable_mock_song("2", "Bad Two"),
        create_unplayable_mock_song("3", "Bad Three"),
        create_unplayable_mock_song("4", "Bad Four"),
        create_mock_song("5", "Good Five"),
    ];

    player_handler.play_now(songs).await;

    assert_eq!(player_handler.player_data.get_current_idx(), 3);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "4"
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Stopped as i32
    );
    assert!(!player_handler.player_data.is_playing());
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, Event::Pause(true)))
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_failure_counter_resets_after_successful_song(
    player_handler: Arc<PlayerHandler>,
) {
    let songs = vec![
        create_unplayable_mock_song("1", "Bad One"),
        create_unplayable_mock_song("2", "Bad Two"),
        create_unplayable_mock_song("3", "Bad Three"),
        create_mock_song("4", "Good Four"),
        create_unplayable_mock_song("5", "Bad Five"),
        create_unplayable_mock_song("6", "Bad Six"),
        create_unplayable_mock_song("7", "Bad Seven"),
        create_unplayable_mock_song("8", "Bad Eight"),
        create_mock_song("9", "Good Nine"),
    ];
    player_handler.play_now(songs).await;

    player_handler.on_song_ended().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 7);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "8"
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Stopped as i32
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_failure_skips_into_autoplay_at_queue_end() {
    let handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(MockPersistContext {
            data: PlayerData {
                autoplay_queue: vec![create_mock_song("auto_1", "Autoplay One")],
                ..Default::default()
            },
        }),
    );

    handler
        .play_now(vec![create_unplayable_mock_song("1", "Bad One")])
        .await;

    assert_eq!(handler.player_data.get_current_idx(), 1);
    assert_some_eq_x!(
        handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "auto_1"
    );
    assert_eq!(
        handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_play_on_stopped_failed_song_skips_to_next() {
    let handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(DummyAudioPlayerContext::new())],
        Box::new(MockPersistContext {
            data: PlayerData {
                song_queue: vec![
                    create_unplayable_mock_song("1", "Bad One"),
                    create_mock_song("2", "Good Two"),
                ],
                current_idx: 0,
                ..Default::default()
            },
        }),
    );

    let result = handler.play().await;

    assert!(result.is_ok());
    assert_eq!(handler.player_data.get_current_idx(), 1);
    assert_some_eq_x!(
        handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "2"
    );
    assert_eq!(
        handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_manual_next_after_four_failures_resets_counter(player_handler: Arc<PlayerHandler>) {
    let songs = vec![
        create_unplayable_mock_song("1", "Bad One"),
        create_unplayable_mock_song("2", "Bad Two"),
        create_unplayable_mock_song("3", "Bad Three"),
        create_unplayable_mock_song("4", "Bad Four"),
        create_unplayable_mock_song("5", "Bad Five"),
        create_mock_song("6", "Good Six"),
    ];
    player_handler.play_now(songs).await;

    player_handler.next().await;

    assert_eq!(player_handler.player_data.get_current_idx(), 5);
    assert_some_eq_x!(
        player_handler
            .player_data
            .current_song()
            .as_ref()
            .and_then(|s| s.song.as_ref())
            .and_then(|s| s.id.as_deref()),
        "6"
    );
    assert_eq!(
        player_handler.get_player_state().await,
        PlayerState::Playing as i32
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_next_without_crossfade_reuses_prequeued_queue_track() {
    let player = Arc::new(RecordingPrequeuePlayer::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: true,
        crossfade_duration: Duration::ZERO,
        volume_normalization: false,
        target_lufs: -14.0,
    });
    handler
        .play_now(vec![
            create_mock_song("1", "Song 1"),
            create_mock_song("2", "Song 2"),
        ])
        .await;
    handler.resolve_and_prequeue_next().await;
    let cancelled_before = player.cancelled_count.load(Ordering::SeqCst);

    handler.next().await;
    sleep(Duration::from_millis(20)).await;

    assert_eq!(
        handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("2")
    );
    assert_eq!(
        player.cancelled_count.load(Ordering::SeqCst),
        cancelled_before
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_next_without_crossfade_reuses_prequeued_autoplay_song() {
    let player = Arc::new(RecordingPrequeuePlayer::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_config(types::player::PlaybackAudioConfig {
        gapless_enabled: true,
        crossfade_duration: Duration::ZERO,
        volume_normalization: false,
        target_lufs: -14.0,
    });
    handler.autoplay.set_weight(100);
    handler
        .autoplay
        .set_resolver(Arc::new(MockAutoplayResolver {
            songs: vec![
                create_mock_song("a1", "Auto 1"),
                create_mock_song("a2", "Auto 2"),
                create_mock_song("a3", "Auto 3"),
            ],
        }));
    handler
        .play_now(vec![
            create_mock_song("1", "Song 1"),
            create_mock_song("2", "Song 2"),
        ])
        .await;
    sleep(Duration::from_millis(50)).await;
    handler.resolve_and_prequeue_next().await;
    let cancelled_before = player.cancelled_count.load(Ordering::SeqCst);

    handler.next().await;
    sleep(Duration::from_millis(20)).await;

    assert_eq!(
        handler
            .player_data
            .current_song()
            .unwrap()
            .get_id()
            .as_deref(),
        Some("a1")
    );
    assert_eq!(
        player.cancelled_count.load(Ordering::SeqCst),
        cancelled_before
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_and_prequeue_next_uses_fallback_and_persists_url() {
    struct FallbackOnlyResolver;

    #[async_trait]
    impl SourceResolver for FallbackOnlyResolver {
        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn std::error::Error + Send + Sync>>
        {
            Err("origin failed".into())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback(
            &self,
            _song: &Song,
            _is_prefetch: bool,
        ) -> Result<PlaybackDetailsRequestedResponse, Box<dyn std::error::Error + Send + Sync>>
        {
            Err("unused".into())
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn resolve_fallback_excluding(
            &self,
            _song: &Song,
            _is_prefetch: bool,
            _excluded_extensions: &[String],
        ) -> Result<FallbackResolution, Box<dyn std::error::Error + Send + Sync>> {
            Ok(FallbackResolution {
                extension: Some("app.moosync.apple.music".to_string()),
                response: PlaybackDetailsRequestedResponse {
                    url: "https://example.com/fallback_prequeue.m3u8".to_string(),
                    cache_key: Some("apple_music:99".to_string()),
                    ..Default::default()
                },
            })
        }
    }

    let player = Arc::new(RecordingPrequeuePlayer::new());
    let handler =
        PlayerHandler::new_with_contexts(vec![player.clone()], Box::new(DummyPersistContext {}));
    handler.set_resolver(Arc::new(FallbackOnlyResolver));
    let current = create_mock_song("curr", "Current");
    let unresolved = create_unresolved_provider_song("yt_next", "app.moosync.youtube.js");
    handler.play_now(vec![current, unresolved]).await;

    handler.resolve_and_prequeue_next().await;

    assert_eq!(
        player.queued_srcs.lock().unwrap().as_slice(),
        &["https://example.com/fallback_prequeue.m3u8".to_string()]
    );
    assert_eq!(
        handler
            .player_data
            .song_at(1)
            .and_then(|s| s.song)
            .and_then(|s| s.playback_url)
            .map(|pb| pb.url),
        Some("https://example.com/fallback_prequeue.m3u8".to_string())
    );
}

#[tokio::test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_widevine_consent_required_pauses_without_skipping() {
    struct ConsentRequiredPlayer;

    #[async_trait]
    impl AudioPlayerContext for ConsentRequiredPlayer {
        #[tracing::instrument(level = "debug", skip_all)]
        fn get_id(&self) -> &str { "consent-mock" }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn can_play(&self, _src: &crate::source::ValidSrc<'_>) -> bool { true }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_src<'a>(
            &self,
            _src: crate::source::ValidSrc<'a>,
            _events_tx: tokio::sync::mpsc::UnboundedSender<
                extensions_proto::moosync::types::player_event::Event,
            >,
        ) -> Result<(), PlayerError> {
            Err(PlayerError::WidevineConsentRequired)
        }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn play(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn pause(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn stop(&self) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn seek(&self, _pos: Duration) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        fn get_current_pos(&self) -> Result<Duration, PlayerError> { Ok(Duration::ZERO) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn set_volume(&self, _volume: u8) -> Result<(), PlayerError> { Ok(()) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_volume(&self) -> Result<u8, PlayerError> { Ok(100) }

        #[tracing::instrument(level = "debug", skip_all)]
        async fn get_player_state(&self) -> Result<PlayerState, PlayerError> {
            Ok(PlayerState::Stopped)
        }
    }

    let handler = PlayerHandler::new_with_contexts(
        vec![Arc::new(ConsentRequiredPlayer)],
        Box::new(DummyPersistContext {}),
    );
    let mut first = create_mock_song("wv_1", "Track 1");
    first.song.as_mut().unwrap().playback_url = Some(PlaybackUrl {
        url: "https://example.com/track1.m4a".to_string(),
        ..Default::default()
    });
    let mut second = create_mock_song("wv_2", "Track 2");
    second.song.as_mut().unwrap().playback_url = Some(PlaybackUrl {
        url: "https://example.com/track2.m4a".to_string(),
        ..Default::default()
    });

    handler.play_now(vec![first, second]).await;
    tokio::time::sleep(Duration::from_millis(50)).await;

    assert_eq!(handler.player_data.get_current_idx(), 0);
    assert!(!handler.player_data.is_playing());
}
