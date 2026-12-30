use rstest::rstest;
use tracing_test::traced_test;

use crate::is_taste_mix_playlist_id;

#[rstest]
#[case(Some("moosync_taste:taste_afternoon_focus"), true)]
#[case(Some("favorites"), false)]
#[case(None, false)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_is_taste_mix_playlist_id(#[case] id: Option<&str>, #[case] expected: bool) {
    let result = is_taste_mix_playlist_id(id);

    assert_eq!(result, expected);
}
