#[cfg(not(target_os = "android"))]
use std::{io::Error as IoError, io::ErrorKind, net::UdpSocket};

use tracing::error;
#[cfg(target_os = "android")]
use types::android::AndroidJNIContext;

const IPV4_BIND_ADDR: &str = "0.0.0.0:0";
const IPV4_PROBE_TARGET: &str = "1.1.1.1:80";
const IPV6_BIND_ADDR: &str = "[::]:0";
const IPV6_PROBE_TARGET: &str = "[2606:4700:4700::1111]:80";

pub(crate) trait NetworkStatusProvider: Send + Sync {
    fn is_online(&self) -> bool;
}

#[cfg(not(target_os = "android"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RouteProbeResult {
    Routable,
    Unreachable,
    Unavailable,
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
pub(crate) fn resolve_route_probes(ipv4: RouteProbeResult, ipv6: RouteProbeResult) -> bool {
    if ipv4 == RouteProbeResult::Routable || ipv6 == RouteProbeResult::Routable {
        return true;
    }
    ipv4 == RouteProbeResult::Unavailable || ipv6 == RouteProbeResult::Unavailable
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
fn is_address_family_unavailable(err: &IoError) -> bool {
    if err.kind() == ErrorKind::AddrNotAvailable {
        return true;
    }
    #[cfg(unix)]
    if matches!(err.raw_os_error(), Some(97 | 47)) {
        return true;
    }
    false
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
fn is_unreachable_error(err: &IoError) -> bool {
    if matches!(
        err.kind(),
        ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable | ErrorKind::AddrNotAvailable
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(err.raw_os_error(), Some(101 | 113 | 51 | 65)) {
        return true;
    }
    false
}

#[cfg(not(target_os = "android"))]
#[tracing::instrument(level = "debug", skip_all)]
fn probe_udp_route(bind_addr: &str, remote_addr: &str) -> RouteProbeResult {
    let socket = match UdpSocket::bind(bind_addr) {
        Ok(socket) => socket,
        Err(err) if is_address_family_unavailable(&err) => return RouteProbeResult::Unreachable,
        Err(err) => {
            error!(
                "Failed to bind UDP socket on {} for route probe: {:?}",
                bind_addr, err
            );
            return RouteProbeResult::Unavailable;
        }
    };

    match socket.connect(remote_addr) {
        Ok(()) => RouteProbeResult::Routable,
        Err(err) if is_unreachable_error(&err) => RouteProbeResult::Unreachable,
        Err(err) => {
            error!("Failed to probe UDP route to {}: {:?}", remote_addr, err);
            RouteProbeResult::Unavailable
        }
    }
}

pub(crate) struct SystemNetworkStatusProvider {
    #[cfg(target_os = "android")]
    android_context: AndroidJNIContext,
}

impl SystemNetworkStatusProvider {
    #[tracing::instrument(level = "debug", skip_all)]
    pub(crate) fn new(#[cfg(target_os = "android")] android_context: AndroidJNIContext) -> Self {
        Self {
            #[cfg(target_os = "android")]
            android_context,
        }
    }
}

impl NetworkStatusProvider for SystemNetworkStatusProvider {
    #[cfg(not(target_os = "android"))]
    #[tracing::instrument(level = "debug", skip_all)]
    fn is_online(&self) -> bool {
        let ipv4 = probe_udp_route(IPV4_BIND_ADDR, IPV4_PROBE_TARGET);
        let ipv6 = probe_udp_route(IPV6_BIND_ADDR, IPV6_PROBE_TARGET);
        resolve_route_probes(ipv4, ipv6)
    }

    #[cfg(target_os = "android")]
    #[tracing::instrument(level = "debug", skip_all)]
    fn is_online(&self) -> bool {
        let activity = match self.android_context.activity.read() {
            Ok(guard) => guard,
            Err(err) => {
                error!("Failed to acquire Android activity lock: {:?}", err);
                return true;
            }
        };
        let result: Result<bool, _> = self.android_context.call_static(
            "app.moosync.android.NetworkStatusHelper",
            "isOnline",
            (&*activity,),
        );
        match result {
            Ok(online) => online,
            Err(err) => {
                error!("Failed to query Android network status: {:?}", err);
                true
            }
        }
    }
}
