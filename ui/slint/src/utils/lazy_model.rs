use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    rc::Rc,
};

use slint::{
    ComponentHandle, Image, Model, ModelNotify, ModelRc, ModelTracker, SharedString, Window,
};
use state_manager::StateManager;
use tracing::{Instrument, trace};

use super::resolve_image_buffer;
use crate::{
    AlbumModel, ArtistModel, ExtensionItem, GenreModel, MainWindow, PlaylistModel, SongModel,
    Theme, WINDOW_EVENTS,
};

/// Creates a lazy-loading Slint model for song lists using theme song-item
/// dimensions.
#[tracing::instrument(level = "trace", skip_all)]
pub fn make_lazy_song_model(
    main_window: &MainWindow,
    state_manager: &StateManager,
    songs: Vec<SongModel>,
) -> ModelRc<SongModel> {
    let theme = main_window.global::<Theme>();
    let cache_dir = state_manager.get_cache_dir();
    ModelRc::new(LazySongVecModel::new_with_window(
        songs,
        theme.get_songListItemHeight() as usize,
        theme.get_songListItemWidth() as usize,
        cache_dir,
        false,
        Some(main_window.window()),
    ))
}

/// Creates a lazy-loading Slint model for card grids using high-resolution
/// covers.
#[tracing::instrument(level = "trace", skip_all)]
pub fn make_lazy_card_model<T: LazyModel + 'static>(
    main_window: &MainWindow,
    state_manager: &StateManager,
    items: Vec<T>,
) -> ModelRc<T> {
    let theme = main_window.global::<Theme>();
    let cache_dir = state_manager.get_cache_dir();
    ModelRc::new(LazySongVecModel::new_with_window(
        items,
        theme.get_cardHeight() as usize,
        theme.get_cardWidth() as usize,
        cache_dir,
        true,
        Some(main_window.window()),
    ))
}

/// Computes `(max_items, prefetch_count)` for a viewport and item size.
#[tracing::instrument(level = "trace", skip_all)]
pub fn calculate_window_limits(
    width: usize,
    height: usize,
    item_width: usize,
    item_height: usize,
) -> (usize, usize) {
    WindowLimits::calculate(width, height, item_width, item_height)
}

/// Trait implemented by Slint view models whose cover images are loaded lazily.
pub trait LazyModel: Clone {
    /// Returns the stable unique identifier for this item.
    fn get_id(&self) -> &SharedString;
    /// Sets the decoded cover image on this item.
    fn set_cover(&mut self, image: Image);
    /// Returns the source URL or file path for this item's cover image.
    fn get_cover_url(&self) -> &SharedString;
    /// Returns a reference to the currently attached cover image.
    fn get_image(&self) -> &Image;
    /// Returns `true` when a non-empty cover image is currently attached.
    fn has_image_set(&self) -> bool { !self.get_image().size().is_empty() }
    /// Updates metadata fields from `updated`, clearing the cached image only
    /// if the cover URL changed.
    fn update_from(&mut self, updated: Self);
}

/// Updates the first item in `model` whose `get_id()` matches
/// `updated.get_id()`.
#[tracing::instrument(level = "trace", skip_all)]
pub fn update_lazy_model_item<T: LazyModel + 'static>(model: &ModelRc<T>, updated: T) -> bool {
    let target_id = updated.get_id();
    if target_id.is_empty() {
        return false;
    }
    for row in 0..model.row_count() {
        if let Some(item) = model.row_data(row) {
            if item.get_id() == target_id {
                model.set_row_data(row, updated);
                return true;
            }
        }
    }
    false
}

/// Tracks viewport-derived capacity limits for how many decoded images stay
/// cached.
#[derive(Clone)]
struct WindowLimits {
    /// Estimated maximum number of items visible in the current viewport.
    max_items: Rc<Cell<usize>>,
    /// Number of extra items retained as a prefetch margin around the viewport.
    prefetch_count: Rc<Cell<usize>>,
}

impl WindowLimits {
    /// Initializes limits from `window` (or last recorded window size) and
    /// subscribes to resize events.
    #[tracing::instrument(level = "trace", skip_all)]
    fn new(item_height: usize, item_width: usize, window: Option<&Window>) -> Self {
        let (initial_width, initial_height) = if let Some(w) = window {
            let scale = w.scale_factor();
            let width = (w.size().width as f32 / scale) as usize;
            let height = (w.size().height as f32 / scale) as usize;
            WINDOW_EVENTS.with(|we| we.set_last_size(width, height));
            (width, height)
        } else {
            WINDOW_EVENTS
                .with(|we| we.get_last_size())
                .unwrap_or((800, 600))
        };

        let (initial_max, initial_prefetch) =
            Self::calculate(initial_width, initial_height, item_width, item_height);

        let max_items = Rc::new(Cell::new(initial_max));
        let prefetch_count = Rc::new(Cell::new(initial_prefetch));
        let max_items_weak = Rc::downgrade(&max_items);
        let prefetch_weak = Rc::downgrade(&prefetch_count);

        WINDOW_EVENTS.with(move |window_events| {
            window_events.on_resize(Box::new(move |window| {
                let Some(max_items) = max_items_weak.upgrade() else {
                    return;
                };
                let Some(prefetch_count) = prefetch_weak.upgrade() else {
                    return;
                };

                let scale = window.scale_factor();
                let height = (window.size().height as f32 / scale) as usize;
                let width = (window.size().width as f32 / scale) as usize;
                let (new_max_items, new_prefetch) =
                    Self::calculate(width, height, item_width, item_height);

                trace!(
                    "Window resized {}x{}, item size {}x{}, new max items: {}, prefetch: {}",
                    width, height, item_width, item_height, new_max_items, new_prefetch
                );
                max_items.set(new_max_items);
                prefetch_count.set(new_prefetch);
            }));
        });

        Self {
            max_items,
            prefetch_count,
        }
    }

    /// Computes `(max_items, prefetch_count)` for a viewport of `width x
    /// height`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn calculate(
        width: usize,
        height: usize,
        item_width: usize,
        item_height: usize,
    ) -> (usize, usize) {
        let columns = if item_width > 0 {
            width.checked_div(item_width).map_or(1, |c| c.max(1))
        } else {
            1
        };
        let rows = if item_height > 0 {
            height.checked_div(item_height).unwrap_or(0) + 2
        } else {
            1
        };
        let max_items = (rows * columns).max(20);
        let prefetch = (2 * columns).max(4);
        (max_items, prefetch)
    }

    /// Returns the total number of decoded images allowed in memory (`max_items
    /// + 2 * prefetch_count`).
    #[tracing::instrument(level = "trace", skip_all)]
    fn max_len(&self) -> usize { self.max_items.get() + self.prefetch_count.get() * 2 }
}

/// Immutable configuration used when resolving and decoding cover images.
#[derive(Clone)]
struct CoverLoadConfig {
    /// Directory where resolved cover images are cached on disk.
    cache_dir: PathBuf,
    /// Whether to decode full card-resolution images instead of list
    /// thumbnails.
    high_res: bool,
}

/// Tracks per-row image allocation (LRU), active async fetches, and permanently
/// failed rows.
#[derive(Clone)]
struct RowImageTracker {
    /// LRU queue of row indices that currently hold a decoded `Image`.
    allocated_rows: Rc<RefCell<VecDeque<usize>>>,
    /// Maps active row indices to the cover URL currently being fetched for
    /// that row.
    in_flight: Rc<RefCell<HashMap<usize, SharedString>>>,
    /// Row indices whose cover URL is empty or failed to decode.
    failed_rows: Rc<RefCell<HashSet<usize>>>,
}

impl RowImageTracker {
    /// Creates an empty tracker with no allocated, in-flight, or failed rows.
    #[tracing::instrument(level = "trace", skip_all)]
    fn new() -> Self {
        Self {
            allocated_rows: Rc::new(RefCell::new(VecDeque::new())),
            in_flight: Rc::new(RefCell::new(HashMap::new())),
            failed_rows: Rc::new(RefCell::new(HashSet::new())),
        }
    }

    /// Returns `true` if `row` currently has an active fetch or previously
    /// failed to load.
    #[tracing::instrument(level = "trace", skip_all)]
    fn is_loading_or_failed(&self, row: usize) -> bool {
        self.in_flight.borrow().contains_key(&row) || self.failed_rows.borrow().contains(&row)
    }

    /// Marks `row` as most-recently-used in the allocated LRU queue.
    #[tracing::instrument(level = "trace", skip_all)]
    fn touch_allocated(&self, row: usize) {
        let mut rows = self.allocated_rows.borrow_mut();
        if rows.back() != Some(&row) {
            rows.retain(|&r| r != row);
            rows.push_back(row);
        }
    }

    /// Records `row` as having an empty or failed cover image.
    #[tracing::instrument(level = "trace", skip_all)]
    fn mark_failed(&self, row: usize) { self.failed_rows.borrow_mut().insert(row); }

    /// Clears any cached failure state for `row` when its data is replaced.
    #[tracing::instrument(level = "trace", skip_all)]
    fn clear_failed(&self, row: usize) { self.failed_rows.borrow_mut().remove(&row); }

    /// Registers an in-flight fetch for `row` with its expected `cover_url`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn start_fetch(&self, row: usize, cover_url: SharedString) {
        self.in_flight.borrow_mut().insert(row, cover_url);
    }

    /// Completes an in-flight fetch for `row`, returning `true` only if
    /// `cover_url` still matches.
    #[tracing::instrument(level = "trace", skip_all)]
    fn finish_fetch(&self, row: usize, cover_url: &str) -> bool {
        let mut in_flight = self.in_flight.borrow_mut();
        match in_flight.get(&row) {
            Some(active_url) if active_url.as_str() == cover_url => {
                in_flight.remove(&row);
                true
            }
            _ => false,
        }
    }

    /// Records `row` as loaded and evicts the least-recently-used rows if count
    /// exceeds `max_len`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn record_loaded_and_evict<T: LazyModel>(&self, row: usize, max_len: usize, items: &mut [T]) {
        let mut rows = self.allocated_rows.borrow_mut();
        rows.retain(|&r| r != row);
        rows.push_back(row);

        while rows.len() > max_len {
            if let Some(oldest) = rows.pop_front() {
                trace!(
                    "LazySongVecModel: Evicting image for row {} (max_len: {}, remaining allocated: {})",
                    oldest,
                    max_len,
                    rows.len()
                );
                if let Some(model) = items.get_mut(oldest) {
                    model.set_cover(Image::default());
                }
            }
        }
    }

    /// Resets in-flight and failed states after a full list sync, installing
    /// `new_allocated`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn reset_for_sync(&self, new_allocated: VecDeque<usize>) {
        self.in_flight.borrow_mut().clear();
        self.failed_rows.borrow_mut().clear();
        *self.allocated_rows.borrow_mut() = new_allocated;
    }
}

/// Slint `Model` that lazily resolves, caches, and evicts cover images within
/// viewport limits.
pub struct LazySongVecModel<T: LazyModel> {
    /// Backing collection of model items.
    array: Rc<RefCell<Vec<T>>>,
    /// Notifier used to inform Slint views of row changes or model resets.
    notify: Rc<ModelNotify>,
    /// Viewport-derived capacity limits for image retention.
    limits: WindowLimits,
    /// Per-row allocation, in-flight fetch, and failure tracker.
    tracker: RowImageTracker,
    /// Configuration for resolving and decoding cover images.
    config: CoverLoadConfig,
}

impl<T: LazyModel + 'static> LazySongVecModel<T> {
    /// Creates a new `LazySongVecModel` without an explicit `Window` handle.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn new(
        array: Vec<T>,
        item_height: usize,
        item_width: usize,
        cache_dir: PathBuf,
        high_res: bool,
    ) -> Self {
        Self::new_with_window(array, item_height, item_width, cache_dir, high_res, None)
    }

    /// Creates a new `LazySongVecModel` sized to `window` and subscribed to
    /// window resize events.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn new_with_window(
        array: Vec<T>,
        item_height: usize,
        item_width: usize,
        cache_dir: PathBuf,
        high_res: bool,
        window: Option<&Window>,
    ) -> Self {
        Self {
            array: Rc::new(RefCell::new(array)),
            notify: Rc::new(ModelNotify::default()),
            limits: WindowLimits::new(item_height, item_width, window),
            tracker: RowImageTracker::new(),
            config: CoverLoadConfig {
                cache_dir,
                high_res,
            },
        }
    }

    /// Updates a single item matching `updated.get_id()` in place and returns
    /// `true` if found.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn update_item(&self, updated: T) -> bool {
        let target_id = updated.get_id();
        if target_id.is_empty() {
            return false;
        }
        let found_row = {
            let array = self.array.borrow();
            array.iter().position(|item| item.get_id() == target_id)
        };
        let Some(row) = found_row else {
            return false;
        };
        self.set_row_data(row, updated);
        true
    }

    /// Replaces the backing items while preserving already-loaded images for
    /// matching `(id, cover_url)` pairs.
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn sync_items(&self, mut new_items: Vec<T>) {
        let (old_len, new_len) = {
            let mut array = self.array.borrow_mut();
            let old_len = array.len();
            let preserved_images = Self::collect_preserved_images(&array);
            let new_allocated = Self::restore_preserved_images(&mut new_items, &preserved_images);
            self.tracker.reset_for_sync(new_allocated);
            *array = new_items;
            (old_len, array.len())
        };

        if old_len == new_len {
            for row in 0..new_len {
                self.notify.row_changed(row);
            }
        } else {
            self.notify.reset();
        }
    }

    /// Returns the maximum number of decoded cover images retained in memory.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn max_len(&self) -> usize { self.limits.max_len() }

    /// Returns cloned items matching `predicate`.
    #[tracing::instrument(level = "trace", skip_all)]
    pub fn filter_cloned<F>(&self, mut predicate: F) -> Vec<T>
    where
        F: FnMut(&T) -> bool,
    {
        self.array
            .borrow()
            .iter()
            .filter(|item| predicate(item))
            .cloned()
            .collect()
    }

    /// Collects already-loaded images from `items` keyed by `(id, cover_url)`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn collect_preserved_images(items: &[T]) -> HashMap<(String, String), Image> {
        let mut preserved = HashMap::new();
        for item in items {
            if item.has_image_set() {
                let id = item.get_id().to_string();
                let cover_url = item.get_cover_url().to_string();
                if !id.is_empty() || !cover_url.is_empty() {
                    preserved.insert((id, cover_url), item.get_image().clone());
                }
            }
        }
        preserved
    }

    /// Attaches matching images from `preserved` onto `new_items` and returns
    /// their row indices.
    #[tracing::instrument(level = "trace", skip_all)]
    fn restore_preserved_images(
        new_items: &mut [T],
        preserved: &HashMap<(String, String), Image>,
    ) -> VecDeque<usize> {
        let mut new_allocated = VecDeque::new();
        for (idx, item) in new_items.iter_mut().enumerate() {
            if item.has_image_set() {
                new_allocated.push_back(idx);
            } else {
                let key = (item.get_id().to_string(), item.get_cover_url().to_string());
                if let Some(image) = preserved.get(&key) {
                    item.set_cover(image.clone());
                    new_allocated.push_back(idx);
                }
            }
        }
        new_allocated
    }

    /// Applies a fetched `image` onto `row` if the in-flight request still
    /// matches `cover_url`.
    #[tracing::instrument(level = "trace", skip_all)]
    fn apply_fetched_image(
        array: &Rc<RefCell<Vec<T>>>,
        tracker: &RowImageTracker,
        limits: &WindowLimits,
        notify: &Rc<ModelNotify>,
        row: usize,
        cover_url: &str,
        image: Option<Image>,
    ) {
        if !tracker.finish_fetch(row, cover_url) {
            return;
        }

        let Some(image) = image else {
            tracker.mark_failed(row);
            return;
        };

        let mut items = array.borrow_mut();
        let Some(item) = items.get_mut(row) else {
            return;
        };
        if item.get_cover_url().as_str() != cover_url {
            return;
        }
        item.set_cover(image);
        tracker.record_loaded_and_evict(row, limits.max_len(), &mut items);
        drop(items);

        notify.row_changed(row);
    }

    /// Spawns an asynchronous cover fetch for `row` and notifies the model upon
    /// completion.
    #[tracing::instrument(level = "trace", skip_all)]
    fn spawn_cover_fetch(&self, row: usize, cover_url: SharedString) {
        self.tracker.start_fetch(row, cover_url.clone());

        let array = self.array.clone();
        let tracker = self.tracker.clone();
        let limits = self.limits.clone();
        let notify = self.notify.clone();
        let cache_dir = self.config.cache_dir.clone();
        let high_res = self.config.high_res;

        let _ = slint::spawn_local(
            async move {
                let cover_url_str = cover_url.to_string();
                trace!(
                    "Fetching image for row {}; cover_url: {}",
                    row, cover_url_str
                );
                let fetch_url = cover_url_str.clone();
                let pixel_buffer = tokio::spawn(async move {
                    resolve_image_buffer(&fetch_url, &cache_dir, high_res).await
                })
                .await
                .unwrap_or_default();

                let image = pixel_buffer.map(Image::from_rgba8);
                if let Some(ref img) = image {
                    trace!("Image loaded for row {}: (size: {:?})", row, img.size());
                }

                Self::apply_fetched_image(
                    &array,
                    &tracker,
                    &limits,
                    &notify,
                    row,
                    &cover_url_str,
                    image,
                );
                trace!("exiting");
            }
            .in_current_span(),
        );
    }

    /// Sets a cover image directly on `row` and updates LRU tracking in unit
    /// tests.
    #[cfg(test)]
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn set_row_image_for_test(&self, row: usize, image: Image) {
        let mut items = self.array.borrow_mut();
        if let Some(item) = items.get_mut(row) {
            item.set_cover(image);
            self.tracker
                .record_loaded_and_evict(row, self.limits.max_len(), &mut items);
        }
    }

    /// Simulates completion of an in-flight image fetch for `row` in unit
    /// tests.
    #[cfg(test)]
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn complete_fetch_for_test(
        &self,
        row: usize,
        cover_url: &str,
        image: Option<Image>,
    ) {
        Self::apply_fetched_image(
            &self.array,
            &self.tracker,
            &self.limits,
            &self.notify,
            row,
            cover_url,
            image,
        );
    }

    /// Returns a snapshot of currently in-flight `(row, cover_url)` pairs in
    /// unit tests.
    #[cfg(test)]
    #[tracing::instrument(level = "trace", skip_all)]
    pub(crate) fn in_flight_for_test(&self) -> Vec<(usize, String)> {
        self.tracker
            .in_flight
            .borrow()
            .iter()
            .map(|(&row, url)| (row, url.to_string()))
            .collect()
    }
}

impl<T: LazyModel + 'static> Model for LazySongVecModel<T> {
    type Data = T;

    /// Returns the number of items in the model.
    #[tracing::instrument(level = "trace", skip_all)]
    fn row_count(&self) -> usize { self.array.borrow().len() }

    /// Returns the item at `row`, triggering an async cover fetch if unloaded.
    #[tracing::instrument(level = "trace", skip_all)]
    fn row_data(&self, row: usize) -> Option<Self::Data> {
        let song_model = {
            let array = self.array.borrow();
            array.get(row)?.clone()
        };

        if song_model.has_image_set() {
            self.tracker.touch_allocated(row);
            return Some(song_model);
        }

        if self.tracker.is_loading_or_failed(row) {
            return Some(song_model);
        }

        let cover_url = song_model.get_cover_url().clone();
        if cover_url.is_empty() {
            self.tracker.mark_failed(row);
            return Some(song_model);
        }

        self.spawn_cover_fetch(row, cover_url);
        Some(song_model)
    }

    /// Updates the item at `row` in place and notifies connected Slint views.
    #[tracing::instrument(level = "trace", skip_all)]
    fn set_row_data(&self, row: usize, data: Self::Data) {
        if row >= self.row_count() {
            return;
        }

        self.tracker.clear_failed(row);
        let mut array = self.array.borrow_mut();
        if let Some(item) = array.get_mut(row) {
            item.update_from(data);
            drop(array);
            self.notify.row_changed(row);
        }
    }

    /// Returns the Slint `ModelTracker` for change notifications.
    #[tracing::instrument(level = "trace", skip_all)]
    fn model_tracker(&self) -> &dyn ModelTracker { &*self.notify }

    /// Returns `self` as `&dyn Any` for downcasting.
    #[tracing::instrument(level = "trace", skip_all)]
    fn as_any(&self) -> &dyn core::any::Any { self }
}

impl LazyModel for ExtensionItem {
    #[tracing::instrument(level = "trace", skip_all)]
    fn get_id(&self) -> &SharedString { &self.package_name }

    #[tracing::instrument(level = "trace", skip_all)]
    fn set_cover(&mut self, image: Image) { self.icon = image; }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_cover_url(&self) -> &SharedString { &self.icon_url }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_image(&self) -> &Image { &self.icon }

    #[tracing::instrument(level = "trace", skip_all)]
    fn update_from(&mut self, updated: Self) {
        self.loading = updated.loading;
        self.is_installed = updated.is_installed;
        self.download_progress = updated.download_progress;
        if !updated.name.is_empty() {
            self.name = updated.name;
        }
        if !updated.icon_url.is_empty() && self.icon_url != updated.icon_url {
            self.icon_url = updated.icon_url;
            self.icon = Image::default();
        }
    }
}

impl LazyModel for SongModel {
    #[tracing::instrument(level = "trace", skip_all)]
    fn get_id(&self) -> &SharedString { &self.id }

    #[tracing::instrument(level = "trace", skip_all)]
    fn set_cover(&mut self, image: Image) { self.coverPathLow = image }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_cover_url(&self) -> &SharedString { &self.coverPathUrlLow }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_image(&self) -> &Image { &self.coverPathLow }

    #[tracing::instrument(level = "trace", skip_all)]
    fn update_from(&mut self, updated: Self) {
        if !updated.title.is_empty() {
            self.title = updated.title;
        }
        if updated.duration_ms > 0 {
            self.duration_ms = updated.duration_ms;
        }
        if !updated.album_name.is_empty() {
            self.album_name = updated.album_name;
        }
        if !updated.album_id.is_empty() {
            self.album_id = updated.album_id;
        }
        if !updated.album_artist.is_empty() {
            self.album_artist = updated.album_artist;
        }
        if !updated.playback_url.is_empty() {
            self.playback_url = updated.playback_url;
        }
        self.is_prefetched = updated.is_prefetched;
        self.is_prefetching = updated.is_prefetching;
        if !updated.coverPathUrlLow.is_empty() && self.coverPathUrlLow != updated.coverPathUrlLow {
            self.coverPathUrlLow = updated.coverPathUrlLow;
            self.coverPathLow = Image::default();
        }
        if !updated.coverPathUrlHigh.is_empty() && self.coverPathUrlHigh != updated.coverPathUrlHigh
        {
            self.coverPathUrlHigh = updated.coverPathUrlHigh;
            self.coverPathHigh = Image::default();
        }
        if updated.artists.row_count() > 0 {
            self.artists = updated.artists;
        }
        if updated.genre.row_count() > 0 {
            self.genre = updated.genre;
        }
    }
}

impl LazyModel for AlbumModel {
    #[tracing::instrument(level = "trace", skip_all)]
    fn get_id(&self) -> &SharedString { &self.id }

    #[tracing::instrument(level = "trace", skip_all)]
    fn set_cover(&mut self, image: Image) { self.coverPath = image; }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_cover_url(&self) -> &SharedString { &self.coverPathUrl }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_image(&self) -> &Image { &self.coverPath }

    #[tracing::instrument(level = "trace", skip_all)]
    fn update_from(&mut self, updated: Self) {
        if !updated.title.is_empty() {
            self.title = updated.title;
        }
        if updated.songs_count > 0 {
            self.songs_count = updated.songs_count;
        }
        if !updated.coverPathUrl.is_empty() && self.coverPathUrl != updated.coverPathUrl {
            self.coverPathUrl = updated.coverPathUrl;
            self.coverPath = Image::default();
        }
    }
}

impl LazyModel for PlaylistModel {
    #[tracing::instrument(level = "trace", skip_all)]
    fn get_id(&self) -> &SharedString { &self.id }

    #[tracing::instrument(level = "trace", skip_all)]
    fn set_cover(&mut self, image: Image) { self.coverPath = image; }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_cover_url(&self) -> &SharedString { &self.coverPathUrl }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_image(&self) -> &Image { &self.coverPath }

    #[tracing::instrument(level = "trace", skip_all)]
    fn update_from(&mut self, updated: Self) {
        if !updated.title.is_empty() {
            self.title = updated.title;
        }
        if updated.songs_count > 0 {
            self.songs_count = updated.songs_count;
        }
        if !updated.coverPathUrl.is_empty() && self.coverPathUrl != updated.coverPathUrl {
            self.coverPathUrl = updated.coverPathUrl;
            self.coverPath = Image::default();
        }
    }
}

impl LazyModel for ArtistModel {
    #[tracing::instrument(level = "trace", skip_all)]
    fn get_id(&self) -> &SharedString { &self.id }

    #[tracing::instrument(level = "trace", skip_all)]
    fn set_cover(&mut self, image: Image) { self.coverPath = image; }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_cover_url(&self) -> &SharedString { &self.coverPathUrl }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_image(&self) -> &Image { &self.coverPath }

    #[tracing::instrument(level = "trace", skip_all)]
    fn update_from(&mut self, updated: Self) {
        if !updated.title.is_empty() {
            self.title = updated.title;
        }
        if updated.songs_count > 0 {
            self.songs_count = updated.songs_count;
        }
        if !updated.coverPathUrl.is_empty() && self.coverPathUrl != updated.coverPathUrl {
            self.coverPathUrl = updated.coverPathUrl;
            self.coverPath = Image::default();
        }
    }
}

impl LazyModel for GenreModel {
    #[tracing::instrument(level = "trace", skip_all)]
    fn get_id(&self) -> &SharedString { &self.id }

    #[tracing::instrument(level = "trace", skip_all)]
    fn set_cover(&mut self, image: Image) { self.coverPath = image; }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_cover_url(&self) -> &SharedString { &self.coverPathUrl }

    #[tracing::instrument(level = "trace", skip_all)]
    fn get_image(&self) -> &Image { &self.coverPath }

    #[tracing::instrument(level = "trace", skip_all)]
    fn update_from(&mut self, updated: Self) {
        if !updated.title.is_empty() {
            self.title = updated.title;
        }
        if updated.songs_count > 0 {
            self.songs_count = updated.songs_count;
        }
        if !updated.coverPathUrl.is_empty() && self.coverPathUrl != updated.coverPathUrl {
            self.coverPathUrl = updated.coverPathUrl;
            self.coverPath = Image::default();
        }
    }
}
