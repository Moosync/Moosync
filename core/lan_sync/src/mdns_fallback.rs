//! Pure-Rust multicast mDNS discovery backend for Windows, Linux, and Android.
//! Interoperates directly with Apple Bonjour (`dns_sd`) via
//! `_moosync._tcp.local.`.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use tokio::{
    net::UdpSocket,
    sync::{Notify, mpsc::UnboundedSender},
    task::JoinHandle,
    time::sleep,
};
use tracing::Instrument;

use crate::{
    discovery::{DiscoveryEvent, SERVICE_TYPE_LOCAL},
    error::LanSyncError,
    mdns_wire::{build_announcement, build_ptr_query, is_ptr_query_for, parse_announcements},
    network::local_ipv4,
};

const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
const RECORD_TTL: u32 = 120;
const REQUERY_INTERVAL: Duration = Duration::from_secs(15);

pub struct DiscoveryHandle {
    seq: Arc<AtomicI64>,
    announce_notify: Arc<Notify>,
    stop_notify: Arc<Notify>,
    task: Option<JoinHandle<()>>,
}

impl DiscoveryHandle {
    #[tracing::instrument(level = "info", skip_all)]
    pub fn start(
        device_id: String,
        port: u16,
        initial_seq: i64,
        events_tx: UnboundedSender<DiscoveryEvent>,
    ) -> Result<Self, LanSyncError> {
        let seq = Arc::new(AtomicI64::new(initial_seq));
        let announce_notify = Arc::new(Notify::new());
        let stop_notify = Arc::new(Notify::new());

        let task = tokio::spawn(
            run_loop(
                device_id,
                port,
                Arc::clone(&seq),
                Arc::clone(&announce_notify),
                Arc::clone(&stop_notify),
                events_tx,
            )
            .in_current_span(),
        );

        Ok(Self {
            seq,
            announce_notify,
            stop_notify,
            task: Some(task),
        })
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn update_seq(&self, seq: i64) {
        self.seq.store(seq, Ordering::Relaxed);
        self.announce_notify.notify_one();
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn stop(&mut self) {
        if self.task.take().is_some() {
            self.stop_notify.notify_one();
        }
    }
}

impl Drop for DiscoveryHandle {
    #[tracing::instrument(level = "trace", skip_all)]
    fn drop(&mut self) { self.stop(); }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn bind_mdns_socket() -> Result<UdpSocket, LanSyncError> {
    let socket = match UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT)).await {
        Ok(socket) => socket,
        Err(err) => {
            tracing::warn!(
                "Could not bind mDNS port {} ({:?}), using ephemeral port",
                MDNS_PORT,
                err
            );
            UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0)).await?
        }
    };
    socket.set_multicast_ttl_v4(255)?;
    socket.set_multicast_loop_v4(false)?;
    if let Err(err) = socket.join_multicast_v4(MDNS_ADDR, Ipv4Addr::UNSPECIFIED) {
        tracing::warn!("Failed to join mDNS multicast group: {:?}", err);
    }
    Ok(socket)
}

#[tracing::instrument(level = "trace", skip_all)]
async fn send_announcement(socket: &UdpSocket, device_id: &str, port: u16, seq: i64, ttl: u32) {
    let Some(ip) = local_ipv4() else {
        return;
    };
    let packet = build_announcement(device_id, ip, port, seq, ttl);
    let target = SocketAddr::V4(SocketAddrV4::new(MDNS_ADDR, MDNS_PORT));
    if let Err(err) = socket.send_to(&packet, target).await {
        tracing::trace!("mDNS announce send failed: {:?}", err);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
async fn run_loop(
    device_id: String,
    port: u16,
    seq: Arc<AtomicI64>,
    announce_notify: Arc<Notify>,
    stop_notify: Arc<Notify>,
    events_tx: UnboundedSender<DiscoveryEvent>,
) {
    let socket = match bind_mdns_socket().await {
        Ok(socket) => socket,
        Err(err) => {
            tracing::error!("Failed to start mDNS discovery: {:?}", err);
            return;
        }
    };
    let query = build_ptr_query(SERVICE_TYPE_LOCAL);
    let target = SocketAddr::V4(SocketAddrV4::new(MDNS_ADDR, MDNS_PORT));
    let mut buffer = [0u8; 4096];

    send_announcement(
        &socket,
        &device_id,
        port,
        seq.load(Ordering::Relaxed),
        RECORD_TTL,
    )
    .await;
    let _ = socket.send_to(&query, target).await;

    loop {
        tokio::select! {
            _ = stop_notify.notified() => {
                send_announcement(&socket, &device_id, port, seq.load(Ordering::Relaxed), 0).await;
                break;
            }
            _ = announce_notify.notified() => {
                send_announcement(&socket, &device_id, port, seq.load(Ordering::Relaxed), RECORD_TTL).await;
            }
            _ = sleep(REQUERY_INTERVAL) => {
                let _ = socket.send_to(&query, target).await;
            }
            received = socket.recv_from(&mut buffer) => {
                let Ok((len, _)) = received else {
                    sleep(Duration::from_secs(1)).await;
                    continue;
                };
                let packet = &buffer[..len];
                if is_ptr_query_for(packet, SERVICE_TYPE_LOCAL) {
                    send_announcement(&socket, &device_id, port, seq.load(Ordering::Relaxed), RECORD_TTL).await;
                }
                for ann in parse_announcements(packet, &device_id) {
                    let event = if ann.goodbye {
                        DiscoveryEvent::Removed { peer_id: ann.device_id }
                    } else {
                        DiscoveryEvent::Seen {
                            peer_id: ann.device_id,
                            ip: IpAddr::V4(ann.ip),
                            port: ann.port,
                            seq: ann.seq,
                        }
                    };
                    let _ = events_tx.send(event);
                }
            }
        }
    }
}
