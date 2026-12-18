use assertables::assert_some;
use rstest::{fixture, rstest};
use slint::{Image, Model};
use songs_proto::moosync::types::Album;
use tempdir::TempDir;
use tracing_test::traced_test;

use super::lazy_model::{
    LazyModel, LazySongVecModel, make_lazy_card_model, make_lazy_song_model, update_lazy_model_item,
};
use crate::{
    AlbumModel, ArtistModel, ExtensionItem, GenreModel, MainWindow, PlaylistModel, SongModel,
    test_utils::{TestSlintSmContext, main_window, state_manager_fixture},
};

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn temp_dir_fixture() -> TempDir {
    TempDir::new("moosync_lazy_model_test").expect("failed to create temp dir")
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lazy_song_vec_model_row_count_and_data(temp_dir_fixture: TempDir) {
    let album: AlbumModel = Album {
        album_id: Some("a1".to_string()),
        album_name: Some("Album 1".to_string()),
        ..Default::default()
    }
    .into();
    let lazy_model = LazySongVecModel::new(
        vec![album],
        100,
        100,
        temp_dir_fixture.path().to_path_buf(),
        false,
    );

    let item = lazy_model.row_data(0);

    assert_eq!(lazy_model.row_count(), 1);
    assert_some!(item.as_ref());
    assert_eq!(item.unwrap().title, "Album 1");
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lazy_model_set_row_data_and_tracker(temp_dir_fixture: TempDir) {
    let album1: AlbumModel = Album {
        album_id: Some("a1".to_string()),
        album_name: Some("Album 1".to_string()),
        ..Default::default()
    }
    .into();
    let album2: AlbumModel = Album {
        album_id: Some("a2".to_string()),
        album_name: Some("Album 2".to_string()),
        ..Default::default()
    }
    .into();
    let lazy_model = LazySongVecModel::new(
        vec![album1],
        100,
        100,
        temp_dir_fixture.path().to_path_buf(),
        true,
    );

    lazy_model.set_row_data(0, album2);
    lazy_model.set_row_data(99, AlbumModel::default());

    assert_eq!(lazy_model.row_data(0).unwrap().title, "Album 2");
    assert!(lazy_model.as_any().is::<LazySongVecModel<AlbumModel>>());
    let _tracker = lazy_model.model_tracker();
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_lazy_song_and_card_helpers(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song = SongModel {
        id: "s1".into(),
        title: "Song 1".into(),
        ..Default::default()
    };
    let album = AlbumModel {
        id: "a1".into(),
        title: "Album 1".into(),
        ..Default::default()
    };

    let song_model = make_lazy_song_model(&main_window, &sm, vec![song]);
    let card_model = make_lazy_card_model(&main_window, &sm, vec![album]);

    assert_eq!(song_model.row_count(), 1);
    assert_eq!(card_model.row_count(), 1);
    assert_eq!(song_model.row_data(0).unwrap().title, "Song 1");
    assert_eq!(card_model.row_data(0).unwrap().title, "Album 1");
}

#[test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lazy_model_trait_implementations() {
    let mut song = SongModel {
        coverPathUrlLow: "http://cover.jpg".into(),
        ..Default::default()
    };
    assert!(!song.has_image_set());
    assert_eq!(song.get_cover_url().as_str(), "http://cover.jpg");
    song.set_cover(Image::default());
    let _ = song.get_image();

    let mut album = AlbumModel {
        coverPathUrl: "http://album.jpg".into(),
        ..Default::default()
    };
    assert_eq!(album.get_cover_url().as_str(), "http://album.jpg");
    album.set_cover(Image::default());
    let _ = album.get_image();

    let mut artist = ArtistModel {
        coverPathUrl: "http://artist.jpg".into(),
        ..Default::default()
    };
    assert_eq!(artist.get_cover_url().as_str(), "http://artist.jpg");
    artist.set_cover(Image::default());
    let _ = artist.get_image();

    let mut genre = GenreModel {
        coverPathUrl: "http://genre.jpg".into(),
        ..Default::default()
    };
    assert_eq!(genre.get_cover_url().as_str(), "http://genre.jpg");
    genre.set_cover(Image::default());
    let _ = genre.get_image();

    let mut playlist = PlaylistModel {
        coverPathUrl: "http://playlist.jpg".into(),
        ..Default::default()
    };
    assert_eq!(playlist.get_cover_url().as_str(), "http://playlist.jpg");
    playlist.set_cover(Image::default());
    let _ = playlist.get_image();

    let mut ext = ExtensionItem {
        icon_url: "http://ext.png".into(),
        ..Default::default()
    };
    assert_eq!(ext.get_cover_url().as_str(), "http://ext.png");
    ext.set_cover(Image::default());
    let _ = ext.get_image();
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_update_lazy_model_item_single_row(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let song1 = SongModel {
        id: "s1".into(),
        title: "Old Title 1".into(),
        ..Default::default()
    };
    let song2 = SongModel {
        id: "s2".into(),
        title: "Old Title 2".into(),
        ..Default::default()
    };
    let model = make_lazy_song_model(&main_window, &sm, vec![song1, song2]);

    let updated = update_lazy_model_item(
        &model,
        SongModel {
            id: "s2".into(),
            title: "New Title 2".into(),
            ..Default::default()
        },
    );
    let missing = update_lazy_model_item(
        &model,
        SongModel {
            id: "s99".into(),
            title: "Missing".into(),
            ..Default::default()
        },
    );

    assert!(updated);
    assert!(!missing);
    assert_eq!(model.row_data(0).unwrap().title.as_str(), "Old Title 1");
    assert_eq!(model.row_data(1).unwrap().title.as_str(), "New Title 2");
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_lazy_card_model_initializes_max_len_on_creation(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let album = AlbumModel {
        id: "a1".into(),
        title: "Album 1".into(),
        ..Default::default()
    };
    let card_model = make_lazy_card_model(&main_window, &sm, vec![album]);
    let lazy_model = card_model
        .as_any()
        .downcast_ref::<LazySongVecModel<AlbumModel>>()
        .expect("downcast to LazySongVecModel");

    assert!(
        lazy_model.max_len() > 1,
        "max_len was {} on creation; expected > 1",
        lazy_model.max_len()
    );
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_lazy_card_model_max_len_exceeds_visible_items(
    main_window: MainWindow,
    state_manager_fixture: TestSlintSmContext,
) {
    let TestSlintSmContext { sm, .. } = state_manager_fixture;
    let card_model = make_lazy_card_model(&main_window, &sm, Vec::<AlbumModel>::new());
    let lazy_model = card_model
        .as_any()
        .downcast_ref::<LazySongVecModel<AlbumModel>>()
        .expect("downcast to LazySongVecModel");

    assert!(
        lazy_model.max_len() >= 20,
        "max_len was {}; expected >= 20 to prevent thrashing",
        lazy_model.max_len()
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lazy_song_vec_model_sync_items_preserves_images_on_reorder(temp_dir_fixture: TempDir) {
    let s1 = SongModel {
        id: "s1".into(),
        title: "Song 1".into(),
        coverPathUrlLow: "http://cover1.jpg".into(),
        ..Default::default()
    };
    let s2 = SongModel {
        id: "s2".into(),
        title: "Song 2".into(),
        coverPathUrlLow: "http://cover2.jpg".into(),
        ..Default::default()
    };
    let s3 = SongModel {
        id: "s3".into(),
        title: "Song 3".into(),
        coverPathUrlLow: "http://cover3.jpg".into(),
        ..Default::default()
    };
    let lazy_model = LazySongVecModel::new(
        vec![s1.clone(), s2.clone(), s3.clone()],
        100,
        100,
        temp_dir_fixture.path().to_path_buf(),
        false,
    );
    let img1 = Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 2));
    let img2 = Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(3, 3));
    lazy_model.set_row_image_for_test(0, img1);
    lazy_model.set_row_image_for_test(1, img2);

    lazy_model.sync_items(vec![s2, s3, s1]);

    assert_eq!(lazy_model.row_count(), 3);
    let r0 = lazy_model.row_data(0).unwrap();
    let r1 = lazy_model.row_data(1).unwrap();
    let r2 = lazy_model.row_data(2).unwrap();
    assert_eq!(r0.id, "s2");
    assert_eq!(
        (r0.coverPathLow.size().width, r0.coverPathLow.size().height),
        (3, 3)
    );
    assert_eq!(r1.id, "s3");
    assert!(!r1.has_image_set());
    assert_eq!(r2.id, "s1");
    assert_eq!(
        (r2.coverPathLow.size().width, r2.coverPathLow.size().height),
        (2, 2)
    );
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lazy_song_vec_model_sync_items_length_change_and_cover_url_change(
    temp_dir_fixture: TempDir,
) {
    let s1 = SongModel {
        id: "s1".into(),
        title: "Song 1".into(),
        coverPathUrlLow: "http://cover1.jpg".into(),
        ..Default::default()
    };
    let s2 = SongModel {
        id: "s2".into(),
        title: "Song 2".into(),
        coverPathUrlLow: "http://cover2.jpg".into(),
        ..Default::default()
    };
    let lazy_model = LazySongVecModel::new(
        vec![s1, s2],
        100,
        100,
        temp_dir_fixture.path().to_path_buf(),
        false,
    );
    let img1 = Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 2));
    let img2 = Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(3, 3));
    lazy_model.set_row_image_for_test(0, img1);
    lazy_model.set_row_image_for_test(1, img2);

    let s1_changed_cover = SongModel {
        id: "s1".into(),
        title: "Song 1".into(),
        coverPathUrlLow: "http://cover1_new.jpg".into(),
        ..Default::default()
    };
    let s3 = SongModel {
        id: "s3".into(),
        title: "Song 3".into(),
        coverPathUrlLow: "http://cover3.jpg".into(),
        ..Default::default()
    };
    let s2_same = SongModel {
        id: "s2".into(),
        title: "Song 2".into(),
        coverPathUrlLow: "http://cover2.jpg".into(),
        ..Default::default()
    };

    lazy_model.sync_items(vec![s2_same, s1_changed_cover, s3]);

    assert_eq!(lazy_model.row_count(), 3);
    assert_eq!(
        (
            lazy_model.row_data(0).unwrap().coverPathLow.size().width,
            lazy_model.row_data(0).unwrap().coverPathLow.size().height
        ),
        (3, 3)
    );
    assert!(!lazy_model.row_data(1).unwrap().has_image_set());
    assert!(!lazy_model.row_data(2).unwrap().has_image_set());
}

struct FuzzRng(u64);

impl FuzzRng {
    #[tracing::instrument(level = "trace", skip_all)]
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn gen_range(&mut self, upper: usize) -> usize {
        if upper == 0 {
            0
        } else {
            (self.next_u64() as usize) % upper
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn make_fuzz_songs(count: usize, rng: &mut FuzzRng) -> Vec<SongModel> {
    (0..count)
        .map(|i| {
            let id_num = rng.gen_range(count.max(1));
            SongModel {
                id: format!("song_{id_num}").into(),
                title: format!("Title {i}").into(),
                coverPathUrlLow: format!("http://cover/{id_num}.jpg").into(),
                ..Default::default()
            }
        })
        .collect()
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lazy_model_stale_in_flight_ignored_after_sync(temp_dir_fixture: TempDir) {
    let s1 = SongModel {
        id: "s1".into(),
        title: "Song 1".into(),
        coverPathUrlLow: "http://cover1.jpg".into(),
        ..Default::default()
    };
    let s2 = SongModel {
        id: "s2".into(),
        title: "Song 2".into(),
        coverPathUrlLow: "http://cover2.jpg".into(),
        ..Default::default()
    };
    let lazy_model = LazySongVecModel::new(
        vec![s1.clone(), s2.clone()],
        100,
        100,
        temp_dir_fixture.path().to_path_buf(),
        false,
    );

    let _ = lazy_model.row_data(0);
    assert_eq!(lazy_model.in_flight_for_test().len(), 1);
    lazy_model.sync_items(vec![s2, s1]);

    let stale_img = Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(4, 4));
    lazy_model.complete_fetch_for_test(0, "http://cover1.jpg", Some(stale_img));

    assert_eq!(lazy_model.row_data(0).unwrap().id, "s2");
    assert!(!lazy_model.row_data(0).unwrap().has_image_set());
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn fuzz_lazy_model_virtualized_converges(temp_dir_fixture: TempDir) {
    let dummy_img = Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 2));

    for seed in 1..=12_u64 {
        let mut rng = FuzzRng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15).max(1));
        let initial_len = 35 + rng.gen_range(50);
        let lazy_model = LazySongVecModel::new(
            make_fuzz_songs(initial_len, &mut rng),
            64,
            0,
            temp_dir_fixture.path().to_path_buf(),
            false,
        );
        let max_len = lazy_model.max_len();
        let mut window_start = 0_usize;
        let visible_count = (max_len / 2).max(1);

        for _ in 0..150 {
            let count = lazy_model.row_count();
            if count > 0 {
                let end = (window_start + visible_count).min(count);
                for row in window_start..end {
                    let _ = lazy_model.row_data(row);
                }
            }

            let pending = lazy_model.in_flight_for_test();
            if !pending.is_empty() {
                let pick = rng.gen_range(pending.len());
                let (row, url) = &pending[pick];
                let payload = if rng.gen_range(8) == 0 {
                    None
                } else {
                    Some(dummy_img.clone())
                };
                lazy_model.complete_fetch_for_test(*row, url, payload);
            }

            match rng.gen_range(10) {
                0..=3 if count > visible_count => {
                    window_start = rng.gen_range(count - visible_count + 1);
                }
                4 => {
                    let new_len = 20 + rng.gen_range(60);
                    lazy_model.sync_items(make_fuzz_songs(new_len, &mut rng));
                    window_start = 0;
                }
                5 if count > 0 => {
                    let row = rng.gen_range(count);
                    lazy_model.set_row_data(
                        row,
                        SongModel {
                            id: format!("updated_{row}").into(),
                            title: "Updated".into(),
                            coverPathUrlLow: format!("http://cover/updated_{row}.jpg").into(),
                            ..Default::default()
                        },
                    );
                }
                _ => {}
            }
        }

        let count = lazy_model.row_count();
        let end = (window_start + visible_count).min(count);
        for _ in 0..(max_len * 2) {
            for row in window_start..end {
                let _ = lazy_model.row_data(row);
            }
            let pending = lazy_model.in_flight_for_test();
            if pending.is_empty() {
                break;
            }
            for (row, url) in pending {
                lazy_model.complete_fetch_for_test(row, &url, Some(dummy_img.clone()));
            }
        }

        assert!(
            lazy_model.in_flight_for_test().is_empty(),
            "seed {seed}: model failed to drain in-flight fetches"
        );
        for _ in 0..5 {
            for row in window_start..end {
                let _ = lazy_model.row_data(row);
            }
            assert!(
                lazy_model.in_flight_for_test().is_empty(),
                "seed {seed}: steady-state render triggered unexpected re-fetch"
            );
        }
    }
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_lazy_model_extension_item_updates_progress_and_installed(temp_dir_fixture: TempDir) {
    let initial = ExtensionItem {
        package_name: "app.moosync.lyrics".into(),
        name: "Lyrics".into(),
        is_installed: false,
        loading: false,
        download_progress: -1.0,
        ..Default::default()
    };
    let lazy_model = LazySongVecModel::new(
        vec![initial],
        100,
        100,
        temp_dir_fixture.path().to_path_buf(),
        false,
    );
    let updated = ExtensionItem {
        package_name: "app.moosync.lyrics".into(),
        name: "Lyrics".into(),
        is_installed: true,
        loading: true,
        download_progress: 0.42,
        ..Default::default()
    };

    lazy_model.set_row_data(0, updated);

    let row = lazy_model.row_data(0).unwrap();
    assert!(row.loading);
    assert!(row.is_installed);
    assert!((row.download_progress - 0.42).abs() < 1e-5);
}
