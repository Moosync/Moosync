use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use assertables::{assert_err, assert_ok};
use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use database::Database;
use extensions_proto::{
    moosync::types::{CustomRequest, CustomRequestResponse},
    struct_proto::google::protobuf::value::Kind,
};
use preferences::preferences::PreferenceConfig;
use prost::Message;
use rstest::{fixture, rstest};
use songs_proto::moosync::types::{
    GetSongOptions, InnerSong, Lyrics, Playlist, SearchResult, Song, SongType,
};
use tempdir::TempDir;
use tracing_test::traced_test;

use crate::{
    RecommendationBackend, RecommendationError, RecommendationService, SmartPlaylistInput,
};

type Reply = Result<CustomRequestResponse, RecommendationError>;

#[derive(Default)]
struct FakeBackend {
    replies: Mutex<VecDeque<Reply>>,
    requests: Mutex<Vec<CustomRequest>>,
}

#[async_trait]
impl RecommendationBackend for FakeBackend {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn request(&self, request: CustomRequest) -> Reply {
        self.requests.lock().unwrap().push(request);
        self.replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(RecommendationError::NotInstalled))
    }
}

impl FakeBackend {
    #[tracing::instrument(level = "debug", skip_all)]
    fn field(&self, request: usize, key: &str) -> Option<Kind> {
        let requests = self.requests.lock().unwrap();
        let payload = requests[request].payload.as_ref()?;
        payload.fields.get(key)?.kind.clone()
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn songs(&self, request: usize, key: &str) -> Vec<Song> {
        let Some(Kind::StringValue(encoded)) = self.field(request, key) else {
            panic!("request {request} has no '{key}'");
        };
        let bytes = BASE64_STANDARD.decode(encoded).unwrap();
        SearchResult::decode(bytes.as_slice()).unwrap().songs
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn request_ids(&self) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .map(|request| request.request_id.clone())
            .collect()
    }
}

struct TestContext {
    _tmp: TempDir,
    db: Database,
    prefs: PreferenceConfig,
    backend: Arc<FakeBackend>,
    service: RecommendationService,
}

impl TestContext {
    #[tracing::instrument(level = "debug", skip_all)]
    fn reply_with(&self, replies: Vec<Reply>) {
        self.backend.replies.lock().unwrap().extend(replies);
    }
}

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
async fn context() -> TestContext {
    let tmp = TempDir::new("recs_service_test").unwrap();
    let db = Database::new(tmp.path().to_path_buf()).await;
    let prefs = PreferenceConfig::new(tmp.path().to_path_buf()).unwrap();
    let backend = Arc::new(FakeBackend::default());
    let service = RecommendationService::new(backend.clone());
    TestContext {
        _tmp: tmp,
        db,
        prefs,
        backend,
        service,
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn song(id: &str) -> Song {
    Song {
        song: Some(InnerSong {
            id: Some(id.to_string()),
            title: Some(format!("Title {id}")),
            path: Some(format!("/music/{id}.mp3")),
            r#type: SongType::Local as i32,
            ..Default::default()
        }),
        ..Default::default()
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn reply(mime_type: &str, data: &[u8]) -> Reply {
    Ok(CustomRequestResponse {
        mime_type: Some(mime_type.to_string()),
        data: Some(data.to_vec()),
        redirect_url: None,
    })
}

#[tracing::instrument(level = "debug", skip_all)]
fn result(songs: Vec<Song>, playlists: Vec<Playlist>) -> Reply {
    let result = SearchResult {
        songs,
        playlists,
        ..Default::default()
    };
    reply("application/x-protobuf", &result.encode_to_vec())
}

#[tracing::instrument(level = "debug", skip_all)]
fn pending(task: &str) -> Reply { reply("application/x-moosync-pending", task.as_bytes()) }

#[tracing::instrument(level = "debug", skip_all)]
fn need_library() -> Reply { reply("application/x-moosync-need-library", &[]) }

#[tracing::instrument(level = "debug", skip_all)]
fn unknown_task() -> Reply { reply("application/x-moosync-unknown-task", &[]) }

#[tracing::instrument(level = "debug", skip_all)]
fn smart_playlist_input() -> SmartPlaylistInput {
    SmartPlaylistInput {
        name: "Mine".to_string(),
        mood: "auto".to_string(),
        languages: String::new(),
        genres: String::new(),
        seed_songs: String::new(),
        seed_song_ids: vec!["a".to_string()],
    }
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_cached_answer_does_not_read_the_library(#[future] context: TestContext) {
    context.reply_with(vec![result(vec![song("a")], vec![])]);

    let songs = context
        .service
        .get_explore_recommendations(&context.db, &context.prefs)
        .await;

    assert_eq!(songs, vec![song("a")]);
    assert_eq!(context.backend.request_ids(), vec!["taste_explorer/run"]);
    assert_eq!(context.backend.field(0, "library"), None);
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_library_is_sent_on_demand_and_task_is_polled(#[future] context: TestContext) {
    assert_ok!(context.db.insert_songs(vec![song("a")]).await);
    context.reply_with(vec![
        need_library(),
        pending("18446744073709551615"),
        pending("18446744073709551615"),
        result(vec![song("a")], vec![]),
    ]);

    let songs = context
        .service
        .get_taste_mix_songs(&context.db, &context.prefs, "moosync_taste:x")
        .await;

    assert_eq!(songs, vec![song("a")]);
    assert_eq!(
        context.backend.request_ids(),
        vec![
            "taste_explorer/run",
            "taste_explorer/run",
            "taste_explorer/poll",
            "taste_explorer/poll"
        ]
    );
    assert_eq!(context.backend.songs(1, "library").len(), 1);
    assert_eq!(
        context.backend.field(3, "task"),
        Some(Kind::StringValue("18446744073709551615".to_string()))
    );
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_library_counts_are_sent_with_the_first_request(#[future] context: TestContext) {
    assert_ok!(context.db.insert_songs(vec![song("a"), song("b")]).await);

    context
        .service
        .generate_queue_autoplay(&context.db, &context.prefs, &[song("a")])
        .await;

    let field = |key| context.backend.field(0, key);
    assert_eq!(field("song_count"), Some(Kind::NumberValue(2.0)));
    assert_eq!(field("play_count"), Some(Kind::NumberValue(0.0)));
    assert_eq!(field("playlist_song_count"), Some(Kind::NumberValue(0.0)));
    assert_eq!(field("library"), None);
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_saved_mix_leaves_out_removed_local_songs(#[future] context: TestContext) {
    assert_ok!(context.db.insert_songs(vec![song("a")]).await);
    let mut online = song("online");
    online.song.as_mut().unwrap().r#type = SongType::Url as i32;
    let saved = vec![song("a"), song("removed"), online.clone()];
    context.reply_with(vec![result(saved, vec![])]);

    let songs = context
        .service
        .get_taste_mix_songs(&context.db, &context.prefs, "moosync_taste:x")
        .await;

    assert_eq!(songs, vec![song("a"), online]);
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_restarted_extension_gets_the_whole_request_again(#[future] context: TestContext) {
    context.reply_with(vec![
        need_library(),
        pending("1"),
        unknown_task(),
        result(vec![song("a")], vec![]),
    ]);

    let songs = context
        .service
        .get_explore_recommendations(&context.db, &context.prefs)
        .await;

    assert_eq!(songs, vec![song("a")]);
    assert!(context.backend.field(3, "library").is_some());
}

#[rstest]
#[case::always_restarting(vec![unknown_task(), unknown_task(), unknown_task()], 3)]
#[case::outdated_extension(vec![Ok(CustomRequestResponse::default())], 1)]
#[case::asks_for_library_again(vec![need_library(), need_library()], 2)]
#[case::malformed_result(vec![reply("application/x-protobuf", b"\xff\xff")], 1)]
#[case::not_installed(vec![], 1)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_failures_give_no_songs(
    #[future] context: TestContext,
    #[case] replies: Vec<Reply>,
    #[case] requests: usize,
) {
    let context = context.await;
    context.reply_with(replies);

    let songs = context
        .service
        .get_explore_recommendations(&context.db, &context.prefs)
        .await;

    assert!(songs.is_empty());
    assert_eq!(context.backend.request_ids().len(), requests);
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_invalidation_raises_the_epoch(#[future] context: TestContext) {
    let list = || context.service.get_taste_mix_playlists(&context.prefs);
    list().await;

    context.service.invalidate_cache();
    list().await;

    assert_eq!(
        context.backend.field(0, "epoch"),
        Some(Kind::NumberValue(0.0))
    );
    assert_eq!(
        context.backend.field(1, "epoch"),
        Some(Kind::NumberValue(1.0))
    );
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_default_settings_are_sent(#[future] context: TestContext) {
    context
        .service
        .get_taste_mix_playlists(&context.prefs)
        .await;

    let field = |key| context.backend.field(0, key);
    let text = |value: &str| Some(Kind::StringValue(value.to_string()));
    assert_eq!(field("operation"), text("list_mixes"));
    assert_eq!(field("engine_mode"), text("audio_ml"));
    assert_eq!(field("vibe"), text("auto"));
    assert_eq!(field("language_mode"), text("auto"));
    assert_eq!(field("exploration_percent"), Some(Kind::NumberValue(45.0)));
    assert_eq!(field("online_discovery"), Some(Kind::BoolValue(true)));
    assert!(field("timezone_offset_minutes").is_some());
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_only_the_last_twenty_session_songs_are_sent(#[future] context: TestContext) {
    for index in 0..25 {
        context
            .service
            .record_session_song(&song(&index.to_string()));
    }
    context
        .service
        .get_explore_recommendations(&context.db, &context.prefs)
        .await;

    let session = context.backend.songs(0, "session");
    assert_eq!(session.len(), 20);
    assert_eq!(session[0], song("5"));
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_autoplay_sends_the_queue_without_lyrics(#[future] context: TestContext) {
    let mut queued = song("a");
    queued.song.as_mut().unwrap().lyrics = Some(Lyrics::default());

    context
        .service
        .generate_queue_autoplay(&context.db, &context.prefs, &[queued])
        .await;

    assert_eq!(context.backend.songs(0, "songs"), vec![song("a")]);
}

#[rstest]
#[case::fewer_songs(vec![result(vec![song("a")], vec![])], "/music/a.mp3")]
#[case::not_installed(vec![], "/music/a.mp3")]
#[case::enriched(vec![result(vec![song("x"), song("b")], vec![])], "/music/x.mp3")]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_enrich_only_applies_complete_results(
    #[future] context: TestContext,
    #[case] replies: Vec<Reply>,
    #[case] expected_first_path: &str,
) {
    let context = context.await;
    context.reply_with(replies);
    let mut songs = vec![song("a"), song("b")];

    context.service.enrich_songs_metadata(&mut songs).await;

    assert_eq!(songs.len(), 2);
    assert_eq!(
        songs[0].song.as_ref().unwrap().path.as_deref(),
        Some(expected_first_path)
    );
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_smart_playlist_is_saved_as_a_local_playlist(#[future] context: TestContext) {
    assert_ok!(context.db.insert_songs(vec![song("a")]).await);
    let generated = Playlist {
        playlist_name: "Mine".to_string(),
        ..Default::default()
    };
    context.reply_with(vec![result(vec![song("a")], vec![generated])]);

    let created = context
        .service
        .create_smart_playlist(&context.db, &context.prefs, smart_playlist_input())
        .await
        .unwrap();

    let saved = context
        .db
        .get_playlist_songs(&created.playlist_id)
        .await
        .unwrap();
    let library = context
        .db
        .get_songs_by_options(GetSongOptions::default())
        .await
        .unwrap();
    assert_eq!(
        (created.playlist_name.as_str(), created.track_count),
        ("Mine", 1)
    );
    assert_eq!(saved.len(), 1);
    assert_eq!(library.len(), 1);
}

#[rstest]
#[awt]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_smart_playlist_without_extension_creates_nothing(#[future] context: TestContext) {
    let count = || context.db.get_playlists(Playlist::default(), false);
    let before = count().await.unwrap().len();

    let created = context
        .service
        .create_smart_playlist(&context.db, &context.prefs, smart_playlist_input())
        .await;

    assert_err!(&created);
    assert!(created.unwrap_err().contains("not installed"));
    assert_eq!(count().await.unwrap().len(), before);
}
