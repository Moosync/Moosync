use std::{
    rc::Rc,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use lan_sync::{
    ConflictChoice, ConflictInfo, ConflictPrompt, LanSyncEvent, LanSyncService, PairingLink,
    PeerInfo, QrImage,
};
use slint::{ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel};
use state_manager::StateManager;
use tokio::sync::oneshot;
use tracing::Instrument;

use crate::{
    LanSyncConflictItem, LanSyncPeer, LanSyncState, MainWindow, SettingsPages, SettingsState,
    pages::PageHandler, show_toast,
};

type ConflictReply = oneshot::Sender<Option<Vec<ConflictChoice>>>;
type PendingConflict = Arc<Mutex<Option<ConflictReply>>>;

#[tracing::instrument(level = "trace", skip_all)]
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn format_relative(elapsed_ms: i64) -> String {
    let secs = elapsed_ms.max(0) / 1000;
    match secs {
        0..60 => "just now".to_string(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => {
            let days = secs / 86400;
            if days == 1 {
                "1 day ago".to_string()
            } else {
                format!("{days} days ago")
            }
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn describe_last_sync(last_sync_at: Option<i64>, now: i64) -> String {
    match last_sync_at {
        Some(at) => format!("Synced {}", format_relative(now - at)),
        None => "Never synced".to_string(),
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn describe_change(updated_at: i64, deleted: bool, now: i64) -> String {
    let when = format_relative(now - updated_at);
    if deleted {
        format!("deleted {when}")
    } else {
        format!("changed {when}")
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn conflict_to_item(conflict: &ConflictInfo, now: i64) -> LanSyncConflictItem {
    LanSyncConflictItem {
        label: conflict.label.clone().into(),
        local_text: describe_change(conflict.local_updated_at, conflict.local_deleted, now).into(),
        remote_text: describe_change(conflict.remote_updated_at, conflict.remote_deleted, now)
            .into(),
        // Preselect the newer version, so "Apply" without changes still
        // follows the newest-wins rule.
        keep_remote: conflict.remote_updated_at > conflict.local_updated_at,
    }
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn choices_from_items(items: &[LanSyncConflictItem]) -> Vec<ConflictChoice> {
    items
        .iter()
        .map(|item| {
            if item.keep_remote {
                ConflictChoice::KeepRemote
            } else {
                ConflictChoice::KeepLocal
            }
        })
        .collect()
}

#[tracing::instrument(level = "trace", skip_all)]
pub(crate) fn parse_conflict_window(text: &str) -> Option<u64> { text.trim().parse::<u64>().ok() }

#[tracing::instrument(level = "trace", skip_all)]
fn peer_to_item(peer: PeerInfo, now: i64) -> LanSyncPeer {
    LanSyncPeer {
        peer_id: peer.peer_id.into(),
        name: peer.name.into(),
        online: peer.online,
        address: peer.address.unwrap_or_default().into(),
        last_sync_text: describe_last_sync(peer.last_sync_at, now).into(),
        pending_changes: i32::try_from(peer.pending_changes).unwrap_or(i32::MAX),
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn in_ui<F: FnOnce(MainWindow) + Send + 'static>(weak: &slint::Weak<MainWindow>, update: F) {
    if let Err(err) = weak.upgrade_in_event_loop(update) {
        tracing::error!("Failed to update LAN sync UI: {:?}", err);
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn set_status(weak: &slint::Weak<MainWindow>, text: String) {
    in_ui(weak, move |main_window| {
        main_window
            .global::<LanSyncState>()
            .set_status_text(text.into());
    });
}

/// Reloads settings and the paired device list into the page.
#[tracing::instrument(level = "debug", skip_all)]
async fn refresh_state(weak: slint::Weak<MainWindow>, service: Arc<LanSyncService>) {
    let config = service.config();
    let running = service.is_running();
    let peers = match service.peers().await {
        Ok(peers) => peers,
        Err(err) => {
            tracing::error!("Failed to list paired devices: {:?}", err);
            Vec::new()
        }
    };
    let now = now_ms();
    let items: Vec<LanSyncPeer> = peers
        .into_iter()
        .map(|peer| peer_to_item(peer, now))
        .collect();
    let has_online_peers = items.iter().any(|peer| peer.online);
    in_ui(&weak, move |main_window| {
        let state = main_window.global::<LanSyncState>();
        state.set_enabled(config.enabled);
        state.set_running(running);
        state.set_auto_sync(config.auto_sync);
        state.set_device_name(config.device_name.into());
        state.set_conflict_window_text(config.conflict_window_secs.to_string().into());
        state.set_has_online_peers(has_online_peers);
        state.set_peers(ModelRc::from(Rc::new(VecModel::from(items))));
        if !running {
            state.set_show_pairing(false);
        }
    });
}

#[tracing::instrument(level = "debug", skip_all)]
fn spawn_refresh(weak: &slint::Weak<MainWindow>, service: &Arc<LanSyncService>) {
    let weak = weak.clone();
    let service = Arc::clone(service);
    tokio::spawn(refresh_state(weak, service).in_current_span());
}

#[tracing::instrument(level = "debug", skip_all)]
fn hide_conflicts_if_abandoned(weak: &slint::Weak<MainWindow>, pending: &PendingConflict) {
    let mut guard = pending.lock().unwrap();
    let abandoned = guard.as_ref().is_some_and(oneshot::Sender::is_closed);
    if abandoned {
        *guard = None;
        in_ui(weak, |main_window| {
            main_window
                .global::<LanSyncState>()
                .set_show_conflicts(false);
        });
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn handle_event(
    weak: &slint::Weak<MainWindow>,
    service: &Arc<LanSyncService>,
    pending: &PendingConflict,
    event: LanSyncEvent,
) {
    match event {
        LanSyncEvent::PeersChanged => spawn_refresh(weak, service),
        LanSyncEvent::BlockingStarted {
            peer_name,
            total_items,
        } => in_ui(weak, move |main_window| {
            let state = main_window.global::<LanSyncState>();
            state.set_blocking_peer(peer_name.into());
            state.set_progress_done(0);
            state.set_progress_total(i32::try_from(total_items).unwrap_or(i32::MAX));
            state.set_blocking(true);
        }),
        LanSyncEvent::Progress { done, total } => in_ui(weak, move |main_window| {
            let state = main_window.global::<LanSyncState>();
            state.set_progress_done(i32::try_from(done).unwrap_or(i32::MAX));
            state.set_progress_total(i32::try_from(total).unwrap_or(i32::MAX));
        }),
        LanSyncEvent::BlockingFinished => {
            in_ui(weak, |main_window| {
                main_window.global::<LanSyncState>().set_blocking(false);
            });
            hide_conflicts_if_abandoned(weak, pending);
        }
        LanSyncEvent::Paired { peer_name } => {
            show_toast(weak, format!("Paired with {peer_name}"));
            spawn_refresh(weak, service);
        }
        LanSyncEvent::SyncFinished { .. } => {
            hide_conflicts_if_abandoned(weak, pending);
            set_status(weak, String::new());
        }
        LanSyncEvent::SyncFailed { peer_name, reason } => {
            // Automatic syncs retry by themselves, so this goes to the page
            // instead of a toast that could repeat every few seconds.
            hide_conflicts_if_abandoned(weak, pending);
            set_status(weak, format!("Last sync with {peer_name} failed: {reason}"));
        }
        LanSyncEvent::QueueReceived { peer_name, songs } => {
            show_toast(
                weak,
                format!("Now playing from {peer_name} ({songs} songs)"),
            );
        }
        LanSyncEvent::QueueSent { peer_name } => {
            show_toast(weak, format!("Now playing sent to {peer_name}"));
        }
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn show_conflict_prompt(
    weak: &slint::Weak<MainWindow>,
    pending: &PendingConflict,
    prompt: ConflictPrompt,
) {
    let now = now_ms();
    let items: Vec<LanSyncConflictItem> = prompt
        .conflicts
        .iter()
        .map(|conflict| conflict_to_item(conflict, now))
        .collect();
    // A previous unanswered prompt is dropped, which cancels that sync.
    *pending.lock().unwrap() = Some(prompt.reply);
    let peer_name = prompt.peer_name;
    in_ui(weak, move |main_window| {
        let state = main_window.global::<LanSyncState>();
        state.set_conflict_peer(peer_name.into());
        state.set_conflicts(ModelRc::from(Rc::new(VecModel::from(items))));
        state.set_show_conflicts(true);
    });
}

#[tracing::instrument(level = "debug", skip_all)]
fn answer_conflicts(
    main_window: &MainWindow,
    pending: &PendingConflict,
    answer: Option<Vec<ConflictChoice>>,
) {
    main_window
        .global::<LanSyncState>()
        .set_show_conflicts(false);
    let Some(reply) = pending.lock().unwrap().take() else {
        return;
    };
    if reply.send(answer).is_err() {
        tracing::warn!("Sync ended before the conflict answer arrived");
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn conflict_items(main_window: &MainWindow) -> Vec<LanSyncConflictItem> {
    main_window
        .global::<LanSyncState>()
        .get_conflicts()
        .iter()
        .collect()
}

#[tracing::instrument(level = "debug", skip_all)]
fn qr_to_buffer(image: &QrImage) -> SharedPixelBuffer<Rgba8Pixel> {
    SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&image.rgba, image.width, image.height)
}

/// Pairs with the device behind a scanned or pasted `moosync://lan-sync/`
/// link and shows the LAN Sync page so progress is visible.
#[tracing::instrument(level = "info", skip_all)]
pub fn start_pairing(weak: slint::Weak<MainWindow>, service: Arc<LanSyncService>, link: String) {
    in_ui(&weak, |main_window| {
        let settings = main_window.global::<SettingsState>();
        settings.set_show_settings(true);
        settings.set_active_page(SettingsPages::LanSync);
        let state = main_window.global::<LanSyncState>();
        state.set_pairing_in_progress(true);
        state.set_status_text("Pairing...".into());
    });
    tokio::spawn(
        async move {
            let result = service.pair_with_link(&link).await;
            let message = match &result {
                Ok(peer_name) => format!("Paired with {peer_name}. Syncing..."),
                Err(err) => {
                    tracing::error!("Pairing failed: {:?}", err);
                    format!("Pairing failed: {err}")
                }
            };
            let paired = result.is_ok();
            in_ui(&weak, move |main_window| {
                let state = main_window.global::<LanSyncState>();
                state.set_pairing_in_progress(false);
                state.set_status_text(message.into());
                if paired {
                    state.set_link_input("".into());
                }
            });
            refresh_state(weak, service).await;
        }
        .in_current_span(),
    );
}

/// True if a deep link is a LAN sync pairing link (and must not be logged,
/// because it carries the pairing secret).
#[tracing::instrument(level = "trace", skip_all)]
pub fn is_lan_sync_link(url: &str) -> bool { PairingLink::is_pairing_link(url) }

pub struct LanSyncPageHandler {
    main_window: MainWindow,
    state_manager: StateManager,
    pending: PendingConflict,
}

impl LanSyncPageHandler {
    #[tracing::instrument(level = "debug", skip_all)]
    pub fn new(main_window: &MainWindow, state_manager: &StateManager) -> Self {
        let pending: PendingConflict = Arc::new(Mutex::new(None));
        Self::setup_callbacks(main_window, state_manager, &pending);
        Self {
            main_window: main_window.clone_strong(),
            state_manager: state_manager.clone(),
            pending,
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn setup_callbacks(
        main_window: &MainWindow,
        state_manager: &StateManager,
        pending: &PendingConflict,
    ) {
        let state = main_window.global::<LanSyncState>();
        let service = state_manager.get_lan_sync();
        let weak = main_window.as_weak();

        crate::slint_cb!(state, on_set_enabled, clone [weak, service], move |enabled| {
            let weak = weak.clone();
            let service = Arc::clone(&service);
            tokio::spawn(
                async move {
                    if let Err(err) = service.set_enabled(enabled).await {
                        tracing::error!("Failed to toggle LAN sync: {:?}", err);
                        show_toast(&weak, format!("LAN sync: {err}"));
                    }
                    refresh_state(weak, service).await;
                }
                .in_current_span(),
            );
        });

        crate::slint_cb!(state, on_set_auto_sync, clone[service], move |auto_sync| {
            if let Err(err) = service.set_auto_sync(auto_sync) {
                tracing::error!("Failed to save auto sync setting: {:?}", err);
            }
        });

        crate::slint_cb!(state, on_set_device_name, clone[service], move |name| {
            if let Err(err) = service.set_device_name(name.as_str()) {
                tracing::error!("Failed to save device name: {:?}", err);
            }
        });

        crate::slint_cb!(state, on_set_conflict_window, clone[service], move |text| {
            let Some(secs) = parse_conflict_window(text.as_str()) else {
                return;
            };
            if let Err(err) = service.set_conflict_window_secs(secs) {
                tracing::error!("Failed to save conflict window: {:?}", err);
            }
        });

        crate::slint_cb!(state, on_show_pairing_code, clone [weak, service], move || {
            match service.create_pairing() {
                Ok((uri, image)) => {
                    let buffer = qr_to_buffer(&image);
                    in_ui(&weak, move |main_window| {
                        let state = main_window.global::<LanSyncState>();
                        state.set_pairing_qr(Image::from_rgba8(buffer));
                        state.set_pairing_link(uri.into());
                        state.set_show_pairing(true);
                    });
                }
                Err(err) => {
                    tracing::error!("Failed to create pairing code: {:?}", err);
                    set_status(&weak, format!("Cannot show a pairing code: {err}"));
                }
            }
        });

        crate::slint_cb!(state, on_hide_pairing_code, clone [weak, service], move || {
            service.cancel_pairing();
            in_ui(&weak, |main_window| {
                let state = main_window.global::<LanSyncState>();
                state.set_show_pairing(false);
                state.set_pairing_link("".into());
            });
        });

        crate::slint_cb!(state, on_pair_with_link, clone [weak, service], move |link| {
            start_pairing(weak.clone(), Arc::clone(&service), link.trim().to_string());
        });

        crate::slint_cb!(state, on_sync_now, clone [weak, service], move |peer_id| {
            let weak = weak.clone();
            let service = Arc::clone(&service);
            let peer_id = peer_id.to_string();
            tokio::spawn(
                async move {
                    if let Err(err) = service.sync_now(&peer_id).await {
                        tracing::error!("Manual sync failed: {:?}", err);
                        show_toast(&weak, format!("Sync failed: {err}"));
                    }
                }
                .in_current_span(),
            );
        });

        crate::slint_cb!(state, on_send_queue, clone [weak, service], move |peer_id| {
            let weak = weak.clone();
            let service = Arc::clone(&service);
            let peer_id = peer_id.to_string();
            tokio::spawn(
                async move {
                    // Hand playback over: the other device continues and this
                    // one pauses.
                    if let Err(err) = service.send_queue(&peer_id, true).await {
                        tracing::error!("Sending now playing failed: {:?}", err);
                        show_toast(&weak, format!("Could not send now playing: {err}"));
                    }
                }
                .in_current_span(),
            );
        });

        crate::slint_cb!(state, on_forget_peer, clone [weak, service], move |peer_id| {
            let weak = weak.clone();
            let service = Arc::clone(&service);
            let peer_id = peer_id.to_string();
            tokio::spawn(
                async move {
                    if let Err(err) = service.forget_peer(&peer_id).await {
                        tracing::error!("Failed to forget device: {:?}", err);
                        show_toast(&weak, format!("Could not remove device: {err}"));
                    }
                    refresh_state(weak, service).await;
                }
                .in_current_span(),
            );
        });

        crate::slint_cb!(
            state,
            on_set_conflict_choice,
            clone[weak],
            move |index, keep_remote| {
                let Some(main_window) = weak.upgrade() else {
                    return;
                };
                let model = main_window.global::<LanSyncState>().get_conflicts();
                let Ok(row) = usize::try_from(index) else {
                    return;
                };
                if let Some(mut item) = model.row_data(row) {
                    item.keep_remote = keep_remote;
                    model.set_row_data(row, item);
                }
            }
        );

        crate::slint_cb!(state, on_keep_all, clone [weak, pending], move |keep_remote| {
            let Some(main_window) = weak.upgrade() else {
                return;
            };
            let choice = if keep_remote {
                ConflictChoice::KeepRemote
            } else {
                ConflictChoice::KeepLocal
            };
            let count = conflict_items(&main_window).len();
            answer_conflicts(&main_window, &pending, Some(vec![choice; count]));
        });

        crate::slint_cb!(state, on_resolve_conflicts, clone [weak, pending], move || {
            let Some(main_window) = weak.upgrade() else {
                return;
            };
            let choices = choices_from_items(&conflict_items(&main_window));
            answer_conflicts(&main_window, &pending, Some(choices));
        });

        crate::slint_cb!(state, on_cancel_conflicts, clone [weak, pending], move || {
            let Some(main_window) = weak.upgrade() else {
                return;
            };
            answer_conflicts(&main_window, &pending, None);
        });
    }
}

impl PageHandler for LanSyncPageHandler {
    /// Subscribes to sync events and conflict prompts for the app's lifetime,
    /// so the blocking popup and conflict prompt appear on any page.
    #[tracing::instrument(level = "debug", skip_all)]
    fn initialize(&self) {
        let service = self.state_manager.get_lan_sync();
        let weak = self.main_window.as_weak();

        let event_weak = weak.clone();
        let event_service = Arc::clone(&service);
        let event_pending = Arc::clone(&self.pending);
        // Listening lasts as long as the service; the handle is only needed
        // to stop early, which never happens here.
        service.events().listen(move |event| {
            handle_event(&event_weak, &event_service, &event_pending, event);
        });

        let mut prompts = service.subscribe_conflicts();
        let prompt_weak = weak.clone();
        let prompt_pending = Arc::clone(&self.pending);
        tokio::spawn(
            async move {
                while let Some(prompt) = prompts.recv().await {
                    show_conflict_prompt(&prompt_weak, &prompt_pending, prompt);
                }
            }
            .in_current_span(),
        );

        spawn_refresh(&weak, &service);
    }

    #[tracing::instrument(level = "debug", skip_all)]
    fn on_show(&self) {
        spawn_refresh(
            &self.main_window.as_weak(),
            &self.state_manager.get_lan_sync(),
        );
    }
}
