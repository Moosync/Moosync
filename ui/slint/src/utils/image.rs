#[cfg(target_os = "android")]
use std::{fs::File, io::Read, os::fd::FromRawFd};
use std::{
    path::{Path, PathBuf},
    sync::LazyLock,
};

use cache::{CacheCategory, CacheManager};
use futures::future::join_all;
use image::{
    DynamicImage, GenericImage, ImageFormat, RgbaImage, imageops::FilterType, load_from_memory,
    open,
};
pub use image_utils::{
    HIGH_RES_THUMBNAIL_SIZE, LOW_RES_THUMBNAIL_SIZE, find_cached_low_path,
    find_cached_or_local_path, find_cached_path, get_safe_name, is_usable_cover_path, resize_image,
    save_local_image_as_webp,
};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use tokio::{fs, task::spawn_blocking};
use tracing::Instrument;

#[cfg(target_os = "android")]
use super::android::get_android_context;

static HTTP_CLIENT: LazyLock<reqwest::Client> = LazyLock::new(reqwest::Client::new);
const COLLAGE_CANVAS_SIZE: u32 = 600;
const COLLAGE_HALF_SIZE: u32 = 300;
const MIN_HIGH_RES_URL_DIMENSION: u32 = 512;

/// Rewrites low-resolution Google and YouTube thumbnail URLs to higher
/// resolution variants when safe to do so.
#[tracing::instrument(level = "debug", skip_all)]
pub fn upgrade_cover_url_for_high_res(url: &str) -> String {
    if url.is_empty() {
        return String::new();
    }
    let is_google_thumb = url.contains("lh3.googleusercontent.com")
        || url.contains("yt3.googleusercontent.com")
        || url.contains("yt3.ggpht.com");
    if is_google_thumb {
        if let Some(eq_idx) = url.rfind("=w") {
            let suffix = &url[eq_idx + 2..];
            if let Some(h_idx) = suffix.find("-h") {
                let width_str = &suffix[..h_idx];
                let after_h = &suffix[h_idx + 2..];
                let height_len = after_h
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(after_h.len());
                let height_str = &after_h[..height_len];
                if let (Ok(width), Ok(height)) =
                    (width_str.parse::<u32>(), height_str.parse::<u32>())
                {
                    if width < MIN_HIGH_RES_URL_DIMENSION || height < MIN_HIGH_RES_URL_DIMENSION {
                        let rest = &after_h[height_len..];
                        return format!("{}=w600-h600{rest}", &url[..eq_idx]);
                    }
                }
            }
        }
        if let Some(eq_idx) = url.rfind("=s") {
            let suffix = &url[eq_idx + 2..];
            let digits_len = suffix
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(suffix.len());
            let rest = &suffix[digits_len..];
            if rest.is_empty() || rest.starts_with('-') {
                if let Ok(size) = suffix[..digits_len].parse::<u32>() {
                    if size < MIN_HIGH_RES_URL_DIMENSION {
                        return format!("{}=s600{rest}", &url[..eq_idx]);
                    }
                }
            }
        }
        return url.to_string();
    }
    if url.contains("i.ytimg.com/vi/") {
        if let Some(prefix) = url.strip_suffix("/default.jpg") {
            return format!("{prefix}/hqdefault.jpg");
        }
        if let Some(prefix) = url.strip_suffix("/mqdefault.jpg") {
            return format!("{prefix}/hqdefault.jpg");
        }
    }
    url.to_string()
}

/// Computes a deterministic 64-bit FNV-1a hex digest for cache filenames.
#[tracing::instrument(level = "debug", skip_all)]
fn stable_collage_hash(urls: &[String]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for url in urls {
        for byte in url.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= u64::from(b'|');
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn dynamic_image_to_pixel_buffer(
    dynamic_image: &DynamicImage,
) -> SharedPixelBuffer<Rgba8Pixel> {
    let rgba_image = dynamic_image.to_rgba8();
    let width = rgba_image.width();
    let height = rgba_image.height();
    let mut pixel_buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
    pixel_buffer
        .make_mut_bytes()
        .copy_from_slice(rgba_image.as_raw());
    pixel_buffer
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn load_image(path: impl AsRef<Path>) -> Image {
    let p = path.as_ref();
    if p.as_os_str().is_empty() {
        return Image::default();
    }
    Image::load_from_path(p).unwrap_or_default()
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn find_cached_or_local_image(cover_url: &str, cache_dir: &Path) -> Option<Image> {
    let lookup_url = upgrade_cover_url_for_high_res(cover_url);
    find_cached_or_local_path(&lookup_url, cache_dir).and_then(|p| Image::load_from_path(&p).ok())
}

#[tracing::instrument(level = "debug", skip_all)]
pub fn load_or_fetch_image<F>(url: &str, cache_dir: &Path, on_loaded: F) -> Image
where
    F: FnOnce(Image) + Send + 'static,
{
    if url.is_empty() {
        return Image::default();
    }
    let lookup_url = upgrade_cover_url_for_high_res(url);
    if let Some(image) = find_cached_or_local_image(&lookup_url, cache_dir) {
        return image;
    }
    let url = url.to_string();
    let cache_dir = cache_dir.to_path_buf();
    tokio::spawn(
        async move {
            let Some(path) = resolve_image(&url, &cache_dir).await else {
                return;
            };
            if let Err(error) = slint::invoke_from_event_loop(move || {
                let image = load_image(&path);
                if image.size().width > 0 {
                    on_loaded(image);
                }
            }) {
                tracing::error!("Failed to deliver fetched image to UI: {:?}", error);
            }
        }
        .in_current_span(),
    );
    Image::default()
}

#[tracing::instrument(level = "debug", skip_all)]
async fn download_image_bytes(cover_url: &str) -> Option<Vec<u8>> {
    let upgraded = upgrade_cover_url_for_high_res(cover_url);
    if upgraded != cover_url {
        if let Some(bytes) = download_single_url_bytes(&upgraded).await {
            return Some(bytes);
        }
    }
    download_single_url_bytes(cover_url).await
}

#[tracing::instrument(level = "debug", skip_all)]
async fn download_single_url_bytes(url: &str) -> Option<Vec<u8>> {
    let response = match HTTP_CLIENT.get(url).send().await {
        Ok(resp) if resp.status() == reqwest::StatusCode::OK => resp,
        Ok(resp) => {
            tracing::error!("Image request failed with status: {}", resp.status());
            return None;
        }
        Err(error) => {
            tracing::error!("Failed to fetch image {url}: {error:?}");
            return None;
        }
    };
    match response.bytes().await {
        Ok(bytes) => Some(bytes.to_vec()),
        Err(error) => {
            tracing::error!("Failed to read response bytes from {url}: {error:?}");
            None
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn download_image_as_pixel_buffer(url: &str) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let bytes = download_image_bytes(url).await?;
    match load_from_memory(&bytes) {
        Ok(img) => Some(dynamic_image_to_pixel_buffer(&img)),
        Err(error) => {
            tracing::error!("Failed to decode image from memory for {url}: {error:?}");
            None
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn fetch_and_decode(cover_url: &str) -> Option<(DynamicImage, DynamicImage)> {
    let bytes = download_image_bytes(cover_url).await?;
    let dynamic_image = match load_from_memory(&bytes) {
        Ok(img) => img,
        Err(error) => {
            tracing::error!("Failed to decode image from memory for {cover_url}: {error:?}");
            return None;
        }
    };

    let low_image = resize_image(dynamic_image.clone(), LOW_RES_THUMBNAIL_SIZE);
    let high_image = resize_image(dynamic_image, HIGH_RES_THUMBNAIL_SIZE);
    Some((low_image, high_image))
}

#[tracing::instrument(level = "debug", skip_all)]
async fn save_images_to_disk(
    img_cache_dir: PathBuf,
    safe_name: String,
    low_image: DynamicImage,
    high_image: DynamicImage,
) -> (PathBuf, PathBuf) {
    if !img_cache_dir.exists() {
        let _ = fs::create_dir_all(&img_cache_dir).await;
    }

    let low_path = img_cache_dir.join(format!("{safe_name}-low.webp"));
    let high_path = img_cache_dir.join(format!("{safe_name}.webp"));
    let low_save = low_path.clone();
    let high_save = high_path.clone();

    let save_result = spawn_blocking(move || {
        let cache_manager = CacheManager::new(img_cache_dir);
        let low_res =
            cache_manager.write_with(CacheCategory::ImageCache, "app", &low_save, |target| {
                low_image.save_with_format(target, ImageFormat::WebP)
            });
        let high_res =
            cache_manager.write_with(CacheCategory::ImageCache, "app", &high_save, |target| {
                high_image.save_with_format(target, ImageFormat::WebP)
            });
        (low_res, high_res)
    })
    .await;

    if let Ok((Err(ref low_error), _)) = save_result {
        tracing::error!("Failed to save low resolution image: {low_error:?}");
    }
    if let Ok((_, Err(ref high_error))) = save_result {
        tracing::error!("Failed to save high resolution image: {high_error:?}");
    }

    (high_path, low_path)
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_from_file_unresized(path: PathBuf) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    let result = spawn_blocking(move || {
        let dynamic_image = match open(&path) {
            Ok(img) => img,
            Err(error) => {
                tracing::error!("Failed to open image from path {path:?}: {error:?}");
                return None;
            }
        };

        Some(dynamic_image_to_pixel_buffer(&dynamic_image))
    })
    .await;

    match result {
        Ok(buffer_option) => buffer_option,
        Err(error) => {
            tracing::error!("Failed to run blocking task to load image: {error:?}");
            None
        }
    }
}

#[cfg(target_os = "android")]
#[tracing::instrument(level = "debug", skip_all)]
async fn load_android_content_image(cover_url: &str) -> Option<(DynamicImage, DynamicImage)> {
    let uri = cover_url.to_string();
    spawn_blocking(move || {
        let context = get_android_context();
        let activity = context.activity.clone();
        let fd: i32 = match context.call_static(
            "app.moosync.android.scanner.MediaScanner",
            "openContentFd",
            (&activity, uri.as_str()),
        ) {
            Ok(fd) => fd,
            Err(err) => {
                tracing::error!("Failed to open content image URI {uri}: {err:?}");
                return None;
            }
        };
        if fd < 0 {
            return None;
        }
        // SAFETY: `MediaScanner.openContentFd` transfers an owned detached file
        // descriptor.
        let mut file = unsafe { File::from_raw_fd(fd) };
        let mut bytes = Vec::new();
        if let Err(err) = file.read_to_end(&mut bytes) {
            tracing::error!("Failed to read content image URI {uri}: {err:?}");
            return None;
        }
        let dynamic_image = match load_from_memory(&bytes) {
            Ok(img) => img,
            Err(err) => {
                tracing::error!("Failed to decode content image URI {uri}: {err:?}");
                return None;
            }
        };
        let low = resize_image(dynamic_image.clone(), LOW_RES_THUMBNAIL_SIZE);
        let high = resize_image(dynamic_image, HIGH_RES_THUMBNAIL_SIZE);
        Some((low, high))
    })
    .await
    .ok()
    .flatten()
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn resolve_image_buffer(
    cover_url: &str,
    cache_dir: &Path,
    high_res: bool,
) -> Option<SharedPixelBuffer<Rgba8Pixel>> {
    if cover_url.is_empty() {
        return None;
    }

    let lookup_url = if high_res {
        upgrade_cover_url_for_high_res(cover_url)
    } else {
        cover_url.to_string()
    };

    if let Some(path) = find_cached_path(&lookup_url, cache_dir, !high_res) {
        return load_from_file_unresized(path).await;
    }

    let safe_name = get_safe_name(&lookup_url);
    let img_cache_dir = cache_dir.join("image_cache");

    #[cfg(target_os = "android")]
    if cover_url.starts_with("content://") {
        let (low_image, high_image) = load_android_content_image(cover_url).await?;
        let low_cache = low_image.clone();
        let high_cache = high_image.clone();
        tokio::spawn(
            async move {
                save_images_to_disk(img_cache_dir, safe_name, low_cache, high_cache).await;
            }
            .in_current_span(),
        );
        let target = if high_res { high_image } else { low_image };
        return Some(dynamic_image_to_pixel_buffer(&target));
    }

    let path = Path::new(cover_url);
    if path.exists() {
        let path_buf = path.to_path_buf();
        let (low_image, high_image) = spawn_blocking(move || {
            let dynamic = match open(&path_buf) {
                Ok(img) => img,
                Err(error) => {
                    tracing::error!("Failed to open image from path {path_buf:?}: {error:?}");
                    return None;
                }
            };
            let low = resize_image(dynamic.clone(), LOW_RES_THUMBNAIL_SIZE);
            let high = resize_image(dynamic, HIGH_RES_THUMBNAIL_SIZE);
            Some((low, high))
        })
        .await
        .ok()??;

        let low_cache = low_image.clone();
        let high_cache = high_image.clone();
        let cache_dir_clone = img_cache_dir.clone();
        let safe_name_clone = safe_name.clone();

        tokio::spawn(
            async move {
                save_images_to_disk(cache_dir_clone, safe_name_clone, low_cache, high_cache).await;
            }
            .in_current_span(),
        );

        let target = if high_res { high_image } else { low_image };
        return Some(dynamic_image_to_pixel_buffer(&target));
    }

    if !cover_url.starts_with("http://") && !cover_url.starts_with("https://") {
        return None;
    }

    let (low_image, high_image) = fetch_and_decode(cover_url).await?;
    let low_cache = low_image.clone();
    let high_cache = high_image.clone();
    let cache_dir_clone = img_cache_dir.clone();
    let safe_name_clone = safe_name.clone();

    tokio::spawn(
        async move {
            save_images_to_disk(cache_dir_clone, safe_name_clone, low_cache, high_cache).await;
        }
        .in_current_span(),
    );

    let target = if high_res { high_image } else { low_image };
    Some(dynamic_image_to_pixel_buffer(&target))
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn resolve_image(cover_url: &str, cache_dir: &Path) -> Option<PathBuf> {
    if cover_url.is_empty() {
        return None;
    }

    let lookup_url = upgrade_cover_url_for_high_res(cover_url);
    if let Some(path) = find_cached_path(&lookup_url, cache_dir, false) {
        return Some(path);
    }

    let safe_name = get_safe_name(&lookup_url);
    let img_cache_dir = cache_dir.join("image_cache");

    #[cfg(target_os = "android")]
    if cover_url.starts_with("content://") {
        let (low_image, high_image) = load_android_content_image(cover_url).await?;
        let (high_path, _) =
            save_images_to_disk(img_cache_dir, safe_name, low_image, high_image).await;
        return Some(high_path);
    }

    let path = Path::new(cover_url);
    if path.exists() {
        let path_buf = path.to_path_buf();
        let (low_image, high_image) = spawn_blocking(move || {
            let dynamic = match open(&path_buf) {
                Ok(img) => img,
                Err(error) => {
                    tracing::error!("Failed to open image from path {path_buf:?}: {error:?}");
                    return None;
                }
            };
            let low = resize_image(dynamic.clone(), LOW_RES_THUMBNAIL_SIZE);
            let high = resize_image(dynamic, HIGH_RES_THUMBNAIL_SIZE);
            Some((low, high))
        })
        .await
        .ok()??;

        let (high_path, _) =
            save_images_to_disk(img_cache_dir, safe_name, low_image, high_image).await;
        return Some(high_path);
    }

    if !cover_url.starts_with("http://") && !cover_url.starts_with("https://") {
        return None;
    }

    let (low_image, high_image) = fetch_and_decode(cover_url).await?;
    let (high_path, _) = save_images_to_disk(img_cache_dir, safe_name, low_image, high_image).await;
    Some(high_path)
}

#[tracing::instrument(level = "debug", skip_all)]
async fn load_dynamic_image_for_blur(cover_url: &str, cache_dir: &Path) -> Option<DynamicImage> {
    if let Some(local_path) = find_cached_or_local_path(cover_url, cache_dir) {
        return spawn_blocking(move || open(&local_path).ok())
            .await
            .ok()
            .flatten();
    }

    if !cover_url.starts_with("http://") && !cover_url.starts_with("https://") {
        return None;
    }

    let bytes = download_image_bytes(cover_url).await?;
    let url = cover_url.to_string();
    spawn_blocking(move || match load_from_memory(&bytes) {
        Ok(img) => Some(img),
        Err(error) => {
            tracing::error!("Failed to decode blurred cover from memory for {url}: {error:?}");
            None
        }
    })
    .await
    .ok()
    .flatten()
}

#[tracing::instrument(level = "debug", skip_all)]
pub async fn generate_blurred_cover_disk_cache(
    song_id: &str,
    cover_path_high: &str,
    cache_dir: &Path,
) -> Option<PathBuf> {
    if song_id.is_empty() || cover_path_high.is_empty() {
        return None;
    }

    let img_cache_dir = cache_dir.join("image_cache");
    if !img_cache_dir.exists() {
        let _ = fs::create_dir_all(&img_cache_dir).await;
    }
    let blurred_path = img_cache_dir.join(format!("blurred_{song_id}.webp"));

    if blurred_path.exists() {
        return Some(blurred_path);
    }

    let img = load_dynamic_image_for_blur(cover_path_high, cache_dir).await?;
    let cache_dir_buf = cache_dir.to_path_buf();
    let blurred_path_save = blurred_path.clone();
    let saved = spawn_blocking(move || {
        let cache_manager = CacheManager::new(cache_dir_buf);
        cache_manager
            .write_with(
                CacheCategory::BlurredCover,
                "app",
                &blurred_path_save,
                |target| {
                    img.fast_blur(5.0)
                        .save_with_format(target, ImageFormat::WebP)
                },
            )
            .is_ok()
    })
    .await
    .unwrap_or(false);

    if saved { Some(blurred_path) } else { None }
}

/// Generates and caches a crisp 600x600 WebP collage from up to 4 distinct
/// cover image URLs or paths (2-split for 2-3 covers, 2x2 grid for 4 covers).
#[tracing::instrument(level = "debug", skip_all)]
pub async fn generate_collage_image(cover_urls: &[String], cache_dir: &Path) -> Option<PathBuf> {
    let mut unique_urls = Vec::with_capacity(4);
    for raw_url in cover_urls {
        let trimmed = raw_url.trim();
        if trimmed.is_empty() {
            continue;
        }
        let upgraded = upgrade_cover_url_for_high_res(trimmed);
        if !unique_urls.contains(&upgraded) {
            unique_urls.push(upgraded);
            if unique_urls.len() == 4 {
                break;
            }
        }
    }

    if unique_urls.is_empty() {
        return None;
    }
    if unique_urls.len() == 1 {
        return resolve_image(&unique_urls[0], cache_dir).await;
    }

    let img_cache_dir = cache_dir.join("image_cache");
    let collage_path = img_cache_dir.join(format!(
        "collage_{}.webp",
        stable_collage_hash(&unique_urls)
    ));
    if collage_path.exists() {
        return Some(collage_path);
    }

    let resolved_paths: Vec<PathBuf> =
        join_all(unique_urls.iter().map(|url| resolve_image(url, cache_dir)))
            .await
            .into_iter()
            .flatten()
            .collect();

    if resolved_paths.is_empty() {
        return None;
    }
    if resolved_paths.len() == 1 {
        return resolved_paths.into_iter().next();
    }

    if !img_cache_dir.exists() {
        let _ = fs::create_dir_all(&img_cache_dir).await;
    }
    let save_path = collage_path.clone();
    let cache_root = img_cache_dir;
    let saved = spawn_blocking(move || {
        let decoded: Vec<DynamicImage> = resolved_paths
            .into_iter()
            .filter_map(|path| open(&path).ok())
            .collect();
        if decoded.len() < 2 {
            return false;
        }

        let mut canvas = RgbaImage::new(COLLAGE_CANVAS_SIZE, COLLAGE_CANVAS_SIZE);
        if decoded.len() >= 4 {
            let positions = [
                (0, 0),
                (COLLAGE_HALF_SIZE, 0),
                (0, COLLAGE_HALF_SIZE),
                (COLLAGE_HALF_SIZE, COLLAGE_HALF_SIZE),
            ];
            for (img, (x, y)) in decoded.iter().take(4).zip(positions) {
                let tile = img
                    .resize_to_fill(COLLAGE_HALF_SIZE, COLLAGE_HALF_SIZE, FilterType::Lanczos3)
                    .to_rgba8();
                let _ = canvas.copy_from(&tile, x, y);
            }
        } else {
            let positions = [(0, 0), (COLLAGE_HALF_SIZE, 0)];
            for (img, (x, y)) in decoded.iter().take(2).zip(positions) {
                let tile = img
                    .resize_to_fill(COLLAGE_HALF_SIZE, COLLAGE_CANVAS_SIZE, FilterType::Lanczos3)
                    .to_rgba8();
                let _ = canvas.copy_from(&tile, x, y);
            }
        }

        let cache_manager = CacheManager::new(cache_root);
        cache_manager
            .write_with(CacheCategory::ImageCache, "app", &save_path, |target| {
                DynamicImage::ImageRgba8(canvas).save_with_format(target, ImageFormat::WebP)
            })
            .is_ok()
    })
    .await
    .unwrap_or(false);

    if saved { Some(collage_path) } else { None }
}
