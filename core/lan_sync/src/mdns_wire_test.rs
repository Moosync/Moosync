use std::net::Ipv4Addr;

use crate::{
    discovery::{SERVICE_TYPE_LOCAL, encode_txt},
    mdns_wire::{build_announcement, build_ptr_query, is_ptr_query_for, parse_announcements},
};

#[test]
fn announcement_round_trip() {
    let ip: Ipv4Addr = "192.168.1.42".parse().unwrap();
    let packet = build_announcement("peer-1", ip, 47616, 17, 120);
    let results = parse_announcements(&packet, "me");

    assert_eq!(results.len(), 1);
    let ann = &results[0];
    assert_eq!(ann.device_id, "peer-1");
    assert_eq!(ann.ip, ip);
    assert_eq!(ann.port, 47616);
    assert_eq!(ann.seq, 17);
    assert!(!ann.goodbye);
}

#[test]
fn goodbye_announcement_has_goodbye_flag() {
    let ip: Ipv4Addr = "10.0.0.5".parse().unwrap();
    let packet = build_announcement("peer-1", ip, 47616, 9, 0);
    let results = parse_announcements(&packet, "me");

    assert_eq!(results.len(), 1);
    assert!(results[0].goodbye);
}

#[test]
fn ignores_own_and_public_ip_announcements() {
    let own = build_announcement("me", "192.168.1.10".parse().unwrap(), 47616, 1, 120);
    assert!(parse_announcements(&own, "me").is_empty());

    let public = build_announcement("peer", "8.8.8.8".parse().unwrap(), 47616, 1, 120);
    assert!(parse_announcements(&public, "me").is_empty());
}

#[test]
fn detects_ptr_query_for_service() {
    let query = build_ptr_query(SERVICE_TYPE_LOCAL);
    assert!(is_ptr_query_for(&query, SERVICE_TYPE_LOCAL));
    assert!(is_ptr_query_for(&query, "_MOOSYNC._TCP.local"));
    assert!(!is_ptr_query_for(&query, "_other._tcp.local."));

    let response = build_announcement("peer", "192.168.1.2".parse().unwrap(), 47616, 1, 120);
    assert!(!is_ptr_query_for(&response, SERVICE_TYPE_LOCAL));
}

#[test]
fn parses_compressed_dns_names() {
    // Hand-built mDNS response using 0xc0xx compression pointers:
    // Offset 12: _moosync._tcp.local. (PTR target: p1.<ptr to 12>)
    // A record uses host p1.<ptr to .local.>.
    let mut pkt = Vec::new();
    pkt.extend_from_slice(&0u16.to_be_bytes()); // id
    pkt.extend_from_slice(&0x8400u16.to_be_bytes()); // QR=1, AA=1
    pkt.extend_from_slice(&0u16.to_be_bytes()); // qdcount
    pkt.extend_from_slice(&4u16.to_be_bytes()); // ancount
    pkt.extend_from_slice(&0u16.to_be_bytes()); // nscount
    pkt.extend_from_slice(&0u16.to_be_bytes()); // arcount

    // Offset 12: "_moosync._tcp.local." (lengths: 8, 4, 5)
    let svc_offset = pkt.len() as u16; // 12
    pkt.extend_from_slice(b"\x08_moosync\x04_tcp");
    let local_offset = pkt.len() as u16; // 26
    pkt.extend_from_slice(b"\x05local\x00");
    pkt.extend_from_slice(&12u16.to_be_bytes()); // PTR
    pkt.extend_from_slice(&1u16.to_be_bytes()); // IN
    pkt.extend_from_slice(&120u32.to_be_bytes()); // TTL
    pkt.extend_from_slice(&5u16.to_be_bytes()); // rdlen: \x02p1 + ptr(2)
    let inst_offset = pkt.len() as u16;
    pkt.extend_from_slice(b"\x02p1");
    pkt.extend_from_slice(&(0xc000 | svc_offset).to_be_bytes());

    // SRV for inst_offset
    pkt.extend_from_slice(&(0xc000 | inst_offset).to_be_bytes());
    pkt.extend_from_slice(&33u16.to_be_bytes()); // SRV
    pkt.extend_from_slice(&1u16.to_be_bytes()); // IN
    pkt.extend_from_slice(&120u32.to_be_bytes()); // TTL
    pkt.extend_from_slice(&11u16.to_be_bytes()); // rdlen: prio(2)+wt(2)+port(2)+\x02p1(3)+ptr(2)
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    pkt.extend_from_slice(&47616u16.to_be_bytes());
    let host_offset = pkt.len() as u16;
    pkt.extend_from_slice(b"\x02p1");
    pkt.extend_from_slice(&(0xc000 | local_offset).to_be_bytes());

    // TXT for inst_offset
    let txt = encode_txt("p1", 5);
    pkt.extend_from_slice(&(0xc000 | inst_offset).to_be_bytes());
    pkt.extend_from_slice(&16u16.to_be_bytes()); // TXT
    pkt.extend_from_slice(&1u16.to_be_bytes()); // IN
    pkt.extend_from_slice(&120u32.to_be_bytes()); // TTL
    pkt.extend_from_slice(&(txt.len() as u16).to_be_bytes());
    pkt.extend_from_slice(&txt);

    // A for host_offset
    pkt.extend_from_slice(&(0xc000 | host_offset).to_be_bytes());
    pkt.extend_from_slice(&1u16.to_be_bytes()); // A
    pkt.extend_from_slice(&1u16.to_be_bytes()); // IN
    pkt.extend_from_slice(&120u32.to_be_bytes()); // TTL
    pkt.extend_from_slice(&4u16.to_be_bytes());
    pkt.extend_from_slice(&[192, 168, 0, 55]);

    let results = parse_announcements(&pkt, "me");
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].device_id, "p1");
    assert_eq!(results[0].ip, Ipv4Addr::new(192, 168, 0, 55));
    assert_eq!(results[0].port, 47616);
    assert_eq!(results[0].seq, 5);
}
