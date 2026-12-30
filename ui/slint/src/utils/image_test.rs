use assertables::{assert_none, assert_some, assert_some_eq_x};
use rstest::{fixture, rstest};
use tempdir::TempDir;
use tracing_test::traced_test;
use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};

use super::{
    find_cached_low_path, find_cached_or_local_image, find_cached_or_local_path,
    generate_collage_image, load_image, load_or_fetch_image, resolve_image, resolve_image_buffer,
    upgrade_cover_url_for_high_res,
};

#[fixture]
#[tracing::instrument(level = "debug", skip_all)]
fn temp_dir_fixture() -> TempDir {
    TempDir::new("moosync_cache_img_test").expect("failed to create temp dir")
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_image_nonexistent_local(temp_dir_fixture: TempDir) {
    let res = resolve_image("/non/existent/path.png", temp_dir_fixture.path()).await;

    assert_none!(res);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_image_existing_local(temp_dir_fixture: TempDir) {
    let local_file = temp_dir_fixture.path().join("test.txt");
    std::fs::write(&local_file, b"test").unwrap();

    let res = resolve_image(local_file.to_str().unwrap(), temp_dir_fixture.path()).await;

    assert_some_eq_x!(&res, &local_file);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_find_cached_or_local_path_and_image(temp_dir_fixture: TempDir) {
    let empty_path = find_cached_or_local_path("", temp_dir_fixture.path());
    assert_none!(empty_path);
    let empty_res = find_cached_or_local_image("", temp_dir_fixture.path());
    assert_none!(empty_res);

    let nonexistent = find_cached_or_local_image("/non/existent.png", temp_dir_fixture.path());
    assert_none!(nonexistent);

    let img_cache_dir = temp_dir_fixture.path().join("image_cache");
    std::fs::create_dir_all(&img_cache_dir).unwrap();
    let cached_file = img_cache_dir.join("https___example_com_cached.webp");
    let img = image::RgbaImage::new(1, 1);
    image::DynamicImage::ImageRgba8(img)
        .save_with_format(&cached_file, image::ImageFormat::WebP)
        .unwrap();

    let found_path =
        find_cached_or_local_path("https://example.com/cached", temp_dir_fixture.path());
    assert_some_eq_x!(&found_path, &cached_file);

    let cached_res =
        find_cached_or_local_image("https://example.com/cached", temp_dir_fixture.path());
    assert_some!(cached_res.as_ref());
    assert_eq!(cached_res.unwrap().size().width, 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_image_local_and_cached(temp_dir_fixture: TempDir) {
    let empty_res = resolve_image("", temp_dir_fixture.path()).await;
    assert_none!(empty_res);

    let png_bytes = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let local_file = temp_dir_fixture.path().join("local.png");
    std::fs::write(&local_file, png_bytes).unwrap();

    let local_res = resolve_image(local_file.to_str().unwrap(), temp_dir_fixture.path()).await;
    assert_some!(local_res.as_ref());
    assert_eq!(load_image(local_res.unwrap()).size().width, 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_image_network(temp_dir_fixture: TempDir) {
    let server = MockServer::start().await;
    let png_bytes = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(png_bytes.to_vec()))
        .mount(&server)
        .await;

    let image_url = format!("{}/cover.png", server.uri());
    let res = resolve_image(&image_url, temp_dir_fixture.path()).await;
    assert_some!(res.as_ref());
    assert_eq!(load_image(res.unwrap()).size().width, 1);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_load_image(temp_dir_fixture: TempDir) {
    assert_eq!(load_image("").size().width, 0);

    let png_bytes = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let local_file = temp_dir_fixture.path().join("icon.png");
    std::fs::write(&local_file, png_bytes).unwrap();

    assert_eq!(load_image(&local_file).size().width, 1);
}

#[rstest]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_slint_pixel_buffer() {
    fn assert_send<T: Send>() {}
    assert_send::<slint::SharedPixelBuffer<slint::Rgba8Pixel>>();
    let mut buffer = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 2);
    let bytes = [255u8; 16];
    buffer.make_mut_bytes().copy_from_slice(&bytes);
    let img = slint::Image::from_rgba8(buffer);
    assert_eq!(img.size().width, 2);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_image_buffer_nonexistent(temp_dir_fixture: TempDir) {
    let res = resolve_image_buffer("/non/existent/path.png", temp_dir_fixture.path(), false).await;

    assert_none!(res);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_image_buffer_local(temp_dir_fixture: TempDir) {
    let png_bytes = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];
    let local_file = temp_dir_fixture.path().join("local.png");
    std::fs::write(&local_file, png_bytes).unwrap();

    let res =
        resolve_image_buffer(local_file.to_str().unwrap(), temp_dir_fixture.path(), false).await;

    assert_some!(res.as_ref());
    assert_eq!(res.unwrap().width(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_image_buffer_network_and_disk_cache(temp_dir_fixture: TempDir) {
    let server = MockServer::start().await;
    let png_bytes = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f,
        0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0a, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0d, 0x0a, 0x2d, 0xb4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(png_bytes.to_vec()))
        .mount(&server)
        .await;

    let image_url = format!("{}/remote.png", server.uri());
    let res = resolve_image_buffer(&image_url, temp_dir_fixture.path(), false).await;

    assert_some!(res.as_ref());
    assert_eq!(res.unwrap().width(), 1);

    let mut low_cached = None;
    for _ in 0..50 {
        if let Some(path) = find_cached_low_path(&image_url, temp_dir_fixture.path()) {
            low_cached = Some(path);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_some!(low_cached);

    let cached_res = resolve_image_buffer(&image_url, temp_dir_fixture.path(), false).await;
    assert_some!(cached_res.as_ref());
    assert_eq!(cached_res.unwrap().width(), 1);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_resolve_image_buffer_high_res(temp_dir_fixture: TempDir) {
    let server = MockServer::start().await;
    let img = image::RgbaImage::new(1000, 1000);
    let mut cursor = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .unwrap();
    let png_bytes = cursor.into_inner();

    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(png_bytes))
        .mount(&server)
        .await;

    let image_url = format!("{}/large.png", server.uri());
    let high_res_buffer = resolve_image_buffer(&image_url, temp_dir_fixture.path(), true).await;

    assert_some!(high_res_buffer.as_ref());
    assert_eq!(high_res_buffer.unwrap().width(), 800);

    let mut low_cached = None;
    for _ in 0..50 {
        if let Some(path) = find_cached_low_path(&image_url, temp_dir_fixture.path()) {
            low_cached = Some(path);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_some!(low_cached);

    let low_res_buffer = resolve_image_buffer(&image_url, temp_dir_fixture.path(), false).await;
    assert_some!(low_res_buffer.as_ref());
    assert_eq!(low_res_buffer.unwrap().width(), 80);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_load_or_fetch_image_empty_and_local(temp_dir_fixture: TempDir) {
    let empty = load_or_fetch_image("", temp_dir_fixture.path(), |_| {});
    assert_eq!(empty.size().width, 0);

    let local_file = temp_dir_fixture.path().join("local_icon.png");
    let mut img = image::RgbaImage::new(2, 2);
    img.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
    img.save(&local_file).unwrap();

    let loaded = load_or_fetch_image(
        local_file.to_str().unwrap(),
        temp_dir_fixture.path(),
        |_| {},
    );
    assert_eq!(loaded.size().width, 2);
}

#[rstest]
#[case(
    "https://yt3.googleusercontent.com/abc=w120-h120-l90-rj",
    "https://yt3.googleusercontent.com/abc=w600-h600-l90-rj"
)]
#[case(
    "https://lh3.googleusercontent.com/xyz=s96-c",
    "https://lh3.googleusercontent.com/xyz=s600-c"
)]
#[case(
    "https://i.ytimg.com/vi/abc123/mqdefault.jpg",
    "https://i.ytimg.com/vi/abc123/hqdefault.jpg"
)]
#[case(
    "https://resources.tidal.com/images/abc/1280x1280.jpg",
    "https://resources.tidal.com/images/abc/1280x1280.jpg"
)]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
fn test_upgrade_cover_url_for_high_res(#[case] input: &str, #[case] expected: &str) {
    let upgraded = upgrade_cover_url_for_high_res(input);

    assert_eq!(upgraded, expected);
}

#[rstest]
#[tokio::test]
#[traced_test]
#[tracing::instrument(level = "debug", skip_all)]
async fn test_generate_collage_image_two_and_four_tiles(temp_dir_fixture: TempDir) {
    let colors = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
    ];
    let mut paths = Vec::new();
    for (idx, color) in colors.iter().enumerate() {
        let path = temp_dir_fixture.path().join(format!("tile_{idx}.png"));
        let img = image::RgbaImage::from_pixel(40, 40, image::Rgba(*color));
        img.save(&path).unwrap();
        paths.push(path.to_string_lossy().to_string());
    }

    let two_tile = generate_collage_image(&paths[..2], temp_dir_fixture.path()).await;
    let four_tile = generate_collage_image(&paths, temp_dir_fixture.path()).await;

    assert_some!(two_tile.as_ref());
    assert_some!(four_tile.as_ref());
    let two_img = image::open(two_tile.unwrap()).unwrap();
    let four_img = image::open(four_tile.unwrap()).unwrap();
    assert_eq!((two_img.width(), two_img.height()), (600, 600));
    assert_eq!((four_img.width(), four_img.height()), (600, 600));
}
