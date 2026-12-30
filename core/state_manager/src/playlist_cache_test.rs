use std::sync::Mutex;

use assertables::{assert_matches, assert_ok};
use async_trait::async_trait;
use extensions_proto::{
    moosync::types::{CustomRequest, CustomRequestResponse},
    struct_proto::google::protobuf::{Struct, Value, value::Kind},
};
use prost::Message;
use rstest::rstest;
use tracing_test::traced_test;

use crate::playlist_cache::{PlaylistCacheError, PlaylistCacheHost, SongResult, run};

/// Answers with a fixed list of songs and records which ones were cached.
struct ScriptedHost {
    songs: Mutex<Vec<usize>>,
    cached: Mutex<Vec<usize>>,
}

impl ScriptedHost {
    #[tracing::instrument(level = "debug", skip_all)]
    fn new(songs: &[usize]) -> Self {
        Self {
            songs: Mutex::new(songs.iter().rev().copied().collect()),
            cached: Mutex::default(),
        }
    }
}

#[async_trait]
impl PlaylistCacheHost for ScriptedHost {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn request(
        &self,
        _request: CustomRequest,
    ) -> Result<CustomRequestResponse, PlaylistCacheError> {
        let next = self.songs.lock().unwrap().pop();
        let (key, kind) = match next {
            Some(song) => ("song", Kind::NumberValue(song as f64)),
            None => ("message", Kind::StringValue("done".to_string())),
        };
        let fields = [
            (key.to_string(), Value { kind: Some(kind) }),
            ("state".to_string(), Value::default()),
        ];
        Ok(CustomRequestResponse {
            data: Some(
                Struct {
                    fields: fields.into_iter().collect(),
                }
                .encode_to_vec(),
            ),
            ..Default::default()
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cache_song(&self, index: usize) -> SongResult {
        self.cached.lock().unwrap().push(index);
        SongResult::Cached
    }
}

/// Answers every request with the same bytes.
struct BrokenHost(Option<Vec<u8>>);

#[async_trait]
impl PlaylistCacheHost for BrokenHost {
    #[tracing::instrument(level = "debug", skip_all)]
    async fn request(
        &self,
        _request: CustomRequest,
    ) -> Result<CustomRequestResponse, PlaylistCacheError> {
        Ok(CustomRequestResponse {
            data: self.0.clone(),
            ..Default::default()
        })
    }

    #[tracing::instrument(level = "debug", skip_all)]
    async fn cache_song(&self, _index: usize) -> SongResult { SongResult::Failed }
}

#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_requested_songs_are_cached_in_order() {
    let host = ScriptedHost::new(&[0, 1, 2]);
    let messages = Mutex::new(Vec::new());

    let result = run(&host, 3, false, |message| {
        messages.lock().unwrap().push(message)
    })
    .await;

    assert_ok!(result);
    assert_eq!(*host.cached.lock().unwrap(), vec![0, 1, 2]);
    assert_eq!(*messages.lock().unwrap(), vec!["done"]);
}

#[rstest]
#[case::repeated_song(&[0, 0], 1)]
#[case::outside_the_playlist(&[7], 0)]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_invalid_song_ends_the_run(#[case] songs: &[usize], #[case] cached: usize) {
    let host = ScriptedHost::new(songs);

    let result = run(&host, 3, false, |_| {}).await;

    assert_matches!(result, Err(PlaylistCacheError::InvalidResponse(_)));
    assert_eq!(host.cached.lock().unwrap().len(), cached);
}

#[rstest]
#[case::missing(None)]
#[case::damaged(Some(vec![255, 255, 255]))]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_unreadable_response_is_an_error(#[case] data: Option<Vec<u8>>) {
    let host = BrokenHost(data);

    let result = run(&host, 3, false, |_| {}).await;

    assert_matches!(result, Err(PlaylistCacheError::InvalidResponse(_)));
}
