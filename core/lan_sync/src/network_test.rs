use std::net::IpAddr;

use crate::network::{is_local_ip, local_ipv4};

#[test]
fn accepts_private_and_link_local_addresses() {
    for addr in [
        "192.168.1.20",
        "10.0.0.5",
        "172.16.4.1",
        "169.254.10.10",
        "127.0.0.1",
        "fd12:3456::1",
        "fe80::1",
        "::1",
        "::ffff:192.168.0.2",
    ] {
        let ip: IpAddr = addr.parse().unwrap();
        assert!(is_local_ip(&ip), "{addr} should be local");
    }
}

#[test]
fn rejects_public_addresses() {
    for addr in ["8.8.8.8", "172.32.0.1", "2001:4860::8888", "::ffff:1.1.1.1"] {
        let ip: IpAddr = addr.parse().unwrap();
        assert!(!is_local_ip(&ip), "{addr} should be rejected");
    }
}

#[test]
fn local_ipv4_is_private_when_found() {
    if let Some(ip) = local_ipv4() {
        assert!(is_local_ip(&IpAddr::V4(ip)));
    }
}
