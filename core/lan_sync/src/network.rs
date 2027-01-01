use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};

/// Sync only ever talks to devices on the local network: RFC1918 private
/// IPv4 ranges, link-local, loopback, and IPv6 unique-local/link-local.
#[tracing::instrument(level = "trace", skip_all)]
pub fn is_local_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_local_ipv4(v4),
        IpAddr::V6(v6) => is_local_ipv6(v6),
    }
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_local_ipv4(ip: &Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local() || ip.is_loopback()
}

#[tracing::instrument(level = "trace", skip_all)]
fn is_local_ipv6(ip: &Ipv6Addr) -> bool {
    if let Some(mapped) = ip.to_ipv4_mapped() {
        return is_local_ipv4(&mapped);
    }
    let first = ip.segments()[0];
    let unique_local = (first & 0xfe00) == 0xfc00;
    let link_local = (first & 0xffc0) == 0xfe80;
    ip.is_loopback() || unique_local || link_local
}

/// Finds the IPv4 address of the interface used for the local network.
/// On macOS and iOS this inspects active interfaces directly so Wi-Fi /
/// Ethernet (`en*`) is preferred over VPN, VM, bridge, and cellular interfaces.
#[tracing::instrument(level = "debug", skip_all)]
pub fn local_ipv4() -> Option<Ipv4Addr> {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if let Some(ip) = apple_local_ipv4() {
        return Some(ip);
    }

    const PROBES: [&str; 4] = [
        "192.168.255.255:9",
        "10.255.255.255:9",
        "172.31.255.255:9",
        "8.8.8.8:53",
    ];
    PROBES.iter().find_map(|probe| probe_interface(probe))
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[tracing::instrument(level = "trace", skip_all)]
fn is_skipped_interface(name: &str) -> bool {
    const SKIPPED_PREFIXES: [&str; 10] = [
        "pdp_ip", "utun", "ipsec", "ppp", "awdl", "llw", "bridge", "vmenet", "anpi", "ap",
    ];
    SKIPPED_PREFIXES
        .iter()
        .any(|prefix| name.starts_with(prefix))
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[tracing::instrument(level = "debug", skip_all)]
fn apple_local_ipv4() -> Option<Ipv4Addr> {
    use std::ffi::{CStr, c_char, c_int, c_void};

    const IFF_UP: u32 = 0x1;
    const IFF_LOOPBACK: u32 = 0x8;
    const IFF_RUNNING: u32 = 0x40;
    const AF_INET: u8 = 2;

    #[repr(C)]
    struct SockAddrIn {
        sin_len: u8,
        sin_family: u8,
        sin_port: u16,
        sin_addr: [u8; 4],
        sin_zero: [u8; 8],
    }

    #[repr(C)]
    struct IfAddrs {
        ifa_next: *mut IfAddrs,
        ifa_name: *mut c_char,
        ifa_flags: u32,
        ifa_addr: *mut c_void,
        ifa_netmask: *mut c_void,
        ifa_dstaddr: *mut c_void,
        ifa_data: *mut c_void,
    }

    unsafe extern "C" {
        fn getifaddrs(ifap: *mut *mut IfAddrs) -> c_int;
        fn freeifaddrs(ifa: *mut IfAddrs);
    }

    let mut head: *mut IfAddrs = std::ptr::null_mut();
    if unsafe { getifaddrs(&mut head) } != 0 || head.is_null() {
        return None;
    }

    let mut preferred: Option<Ipv4Addr> = None;
    let mut fallback: Option<Ipv4Addr> = None;
    let mut cursor = head;
    while !cursor.is_null() {
        let ifa = unsafe { &*cursor };
        cursor = ifa.ifa_next;
        let flags = ifa.ifa_flags;
        if (flags & (IFF_UP | IFF_RUNNING)) != (IFF_UP | IFF_RUNNING)
            || (flags & IFF_LOOPBACK) != 0
            || ifa.ifa_addr.is_null()
            || ifa.ifa_name.is_null()
        {
            continue;
        }
        let name = unsafe { CStr::from_ptr(ifa.ifa_name) }.to_string_lossy();
        if is_skipped_interface(&name) {
            continue;
        }
        let sockaddr = unsafe { &*(ifa.ifa_addr as *const SockAddrIn) };
        if sockaddr.sin_family != AF_INET {
            continue;
        }
        let ip = Ipv4Addr::from(sockaddr.sin_addr);
        if !is_local_ipv4(&ip) || ip.is_loopback() {
            continue;
        }
        if name.starts_with("en") {
            preferred = Some(ip);
            break;
        }
        if fallback.is_none() {
            fallback = Some(ip);
        }
    }

    unsafe { freeifaddrs(head) };
    preferred.or(fallback)
}

#[tracing::instrument(level = "trace", skip_all)]
fn probe_interface(target: &str) -> Option<Ipv4Addr> {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(socket) => socket,
        Err(err) => {
            tracing::debug!("Could not bind probe socket: {:?}", err);
            return None;
        }
    };
    if let Err(err) = socket.connect(target) {
        tracing::trace!("No route via {}: {:?}", target, err);
        return None;
    }
    match socket.local_addr() {
        Ok(SocketAddr::V4(addr)) if is_local_ipv4(addr.ip()) && !addr.ip().is_loopback() => {
            Some(*addr.ip())
        }
        Ok(_) => None,
        Err(err) => {
            tracing::debug!("Could not read probe address: {:?}", err);
            None
        }
    }
}
