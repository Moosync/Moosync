//! Minimal RFC 6762 / RFC 6763 mDNS wire-format encoder and decoder used by
//! non-Apple platforms (Windows, Linux, Android) to interoperate directly with
//! Apple's native Bonjour (`dns_sd`) daemon over `_moosync._tcp.local.`.

use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr},
};

use crate::{
    discovery::{SERVICE_TYPE_LOCAL, decode_txt, encode_txt},
    network::is_local_ip,
};

const DNS_TYPE_A: u16 = 1;
const DNS_TYPE_PTR: u16 = 12;
const DNS_TYPE_TXT: u16 = 16;
const DNS_TYPE_SRV: u16 = 33;
const DNS_TYPE_ANY: u16 = 255;

const DNS_CLASS_IN: u16 = 1;
const DNS_CLASS_MASK: u16 = 0x7fff;
const DNS_FLAG_RESPONSE: u16 = 0x8000;
const DNS_FLAG_AUTHORITATIVE: u16 = 0x0400;
const MAX_COMPRESSION_JUMPS: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdnsAnnouncement {
    pub device_id: String,
    pub ip: Ipv4Addr,
    pub port: u16,
    pub seq: i64,
    pub goodbye: bool,
}

#[tracing::instrument(level = "trace", skip_all)]
fn write_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_be_bytes()); }

#[tracing::instrument(level = "trace", skip_all)]
fn write_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_be_bytes()); }

#[tracing::instrument(level = "trace", skip_all)]
fn write_name(out: &mut Vec<u8>, name: &str) {
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() {
            continue;
        }
        let bytes = label.as_bytes();
        let len = bytes.len().min(63);
        out.push(len as u8);
        out.extend_from_slice(&bytes[..len]);
    }
    out.push(0);
}

#[tracing::instrument(level = "trace", skip_all)]
fn write_record(out: &mut Vec<u8>, name: &str, rrtype: u16, ttl: u32, rdata: &[u8]) {
    write_name(out, name);
    write_u16(out, rrtype);
    write_u16(out, DNS_CLASS_IN);
    write_u32(out, ttl);
    write_u16(out, rdata.len() as u16);
    out.extend_from_slice(rdata);
}

#[tracing::instrument(level = "trace", skip_all)]
fn read_u16(packet: &[u8], pos: usize) -> Option<u16> {
    let bytes: [u8; 2] = packet.get(pos..pos + 2)?.try_into().ok()?;
    Some(u16::from_be_bytes(bytes))
}

#[tracing::instrument(level = "trace", skip_all)]
fn read_u32(packet: &[u8], pos: usize) -> Option<u32> {
    let bytes: [u8; 4] = packet.get(pos..pos + 4)?.try_into().ok()?;
    Some(u32::from_be_bytes(bytes))
}

/// Decodes a DNS domain name with safe RFC 1035 compression pointer handling.
/// Returns the lowercase canonical name (with trailing `.`) and the offset
/// immediately after the name in the packet stream.
#[tracing::instrument(level = "trace", skip_all)]
fn read_name(packet: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut pos = start;
    let mut next_pos: Option<usize> = None;
    let mut jumps = 0usize;

    loop {
        let len = *packet.get(pos)? as usize;
        if len == 0 {
            if next_pos.is_none() {
                next_pos = Some(pos + 1);
            }
            break;
        }
        if (len & 0xc0) == 0xc0 {
            let second = *packet.get(pos + 1)? as usize;
            let target = ((len & 0x3f) << 8) | second;
            if next_pos.is_none() {
                next_pos = Some(pos + 2);
            }
            jumps += 1;
            if jumps > MAX_COMPRESSION_JUMPS || target >= packet.len() {
                return None;
            }
            pos = target;
            continue;
        }
        if (len & 0xc0) != 0 {
            return None;
        }
        let end = pos + 1 + len;
        let label = std::str::from_utf8(packet.get(pos + 1..end)?).ok()?;
        labels.push(label.to_ascii_lowercase());
        pos = end;
    }

    let name = if labels.is_empty() {
        ".".to_string()
    } else {
        format!("{}.", labels.join("."))
    };
    Some((name, next_pos?))
}

#[tracing::instrument(level = "trace", skip_all)]
fn normalize_name(name: &str) -> String {
    let trimmed = name.trim().trim_end_matches('.');
    if trimmed.is_empty() {
        ".".to_string()
    } else {
        format!("{}.", trimmed.to_ascii_lowercase())
    }
}

/// Builds a standard mDNS PTR query for `service_type` (e.g. `_moosync._tcp.local.`).
#[tracing::instrument(level = "trace", skip_all)]
pub fn build_ptr_query(service_type: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(48);
    write_u16(&mut out, 0); // transaction id
    write_u16(&mut out, 0); // flags: standard query
    write_u16(&mut out, 1); // QDCOUNT
    write_u16(&mut out, 0); // ANCOUNT
    write_u16(&mut out, 0); // NSCOUNT
    write_u16(&mut out, 0); // ARCOUNT
    write_name(&mut out, service_type);
    write_u16(&mut out, DNS_TYPE_PTR);
    write_u16(&mut out, DNS_CLASS_IN);
    out
}

/// Builds an authoritative mDNS response announcing PTR, SRV, TXT, and A
/// records for `<device_id>._moosync._tcp.local.`. Use `ttl = 0` for goodbye.
#[tracing::instrument(level = "trace", skip_all)]
pub fn build_announcement(
    device_id: &str,
    ip: Ipv4Addr,
    port: u16,
    seq: i64,
    ttl: u32,
) -> Vec<u8> {
    let instance = format!("{device_id}.{SERVICE_TYPE_LOCAL}");
    let host = format!("{device_id}.local.");

    let mut ptr_rdata = Vec::new();
    write_name(&mut ptr_rdata, &instance);

    let mut srv_rdata = Vec::new();
    write_u16(&mut srv_rdata, 0); // priority
    write_u16(&mut srv_rdata, 0); // weight
    write_u16(&mut srv_rdata, port);
    write_name(&mut srv_rdata, &host);

    let txt_rdata = encode_txt(device_id, seq);
    let a_rdata = ip.octets();

    let mut out = Vec::with_capacity(256);
    write_u16(&mut out, 0); // transaction id
    write_u16(&mut out, DNS_FLAG_RESPONSE | DNS_FLAG_AUTHORITATIVE);
    write_u16(&mut out, 0); // QDCOUNT
    write_u16(&mut out, 4); // ANCOUNT
    write_u16(&mut out, 0); // NSCOUNT
    write_u16(&mut out, 0); // ARCOUNT

    write_record(&mut out, SERVICE_TYPE_LOCAL, DNS_TYPE_PTR, ttl, &ptr_rdata);
    write_record(&mut out, &instance, DNS_TYPE_SRV, ttl, &srv_rdata);
    write_record(&mut out, &instance, DNS_TYPE_TXT, ttl, &txt_rdata);
    write_record(&mut out, &host, DNS_TYPE_A, ttl, &a_rdata);
    out
}

/// Returns `true` if `packet` is an mDNS query asking for PTR (or ANY) records
/// matching `service_type`.
#[tracing::instrument(level = "trace", skip_all)]
pub fn is_ptr_query_for(packet: &[u8], service_type: &str) -> bool {
    if packet.len() < 12 {
        return false;
    }
    let Some(flags) = read_u16(packet, 2) else {
        return false;
    };
    if (flags & DNS_FLAG_RESPONSE) != 0 {
        return false;
    }
    let Some(qdcount) = read_u16(packet, 4) else {
        return false;
    };
    let target = normalize_name(service_type);
    let mut pos = 12usize;
    for _ in 0..qdcount {
        let Some((name, after)) = read_name(packet, pos) else {
            return false;
        };
        let Some(qtype) = read_u16(packet, after) else {
            return false;
        };
        let Some(qclass) = read_u16(packet, after + 2) else {
            return false;
        };
        pos = after + 4;
        if name == target
            && (qtype == DNS_TYPE_PTR || qtype == DNS_TYPE_ANY)
            && (qclass & DNS_CLASS_MASK) == DNS_CLASS_IN
        {
            return true;
        }
    }
    false
}

/// Parses mDNS announcements from the Answer and Additional sections of
/// `packet`, correlating PTR, SRV, TXT, and A records for `_moosync._tcp.local.`.
#[tracing::instrument(level = "trace", skip_all)]
pub fn parse_announcements(packet: &[u8], own_device_id: &str) -> Vec<MdnsAnnouncement> {
    if packet.len() < 12 {
        return Vec::new();
    }
    let Some(flags) = read_u16(packet, 2) else {
        return Vec::new();
    };
    if (flags & DNS_FLAG_RESPONSE) == 0 {
        return Vec::new();
    }
    let (Some(qdcount), Some(ancount), Some(nscount), Some(arcount)) = (
        read_u16(packet, 4),
        read_u16(packet, 6),
        read_u16(packet, 8),
        read_u16(packet, 10),
    ) else {
        return Vec::new();
    };

    let mut pos = 12usize;
    for _ in 0..qdcount {
        let Some((_, after)) = read_name(packet, pos) else {
            return Vec::new();
        };
        pos = after + 4;
        if pos > packet.len() {
            return Vec::new();
        }
    }

    let service_name = normalize_name(SERVICE_TYPE_LOCAL);
    let mut instances: HashMap<String, bool> = HashMap::new(); // instance -> goodbye
    let mut srvs: HashMap<String, (u16, String, bool)> = HashMap::new(); // instance -> (port, host, goodbye)
    let mut txts: HashMap<String, (String, i64, bool)> = HashMap::new(); // instance -> (device_id, seq, goodbye)
    let mut addrs: HashMap<String, (Ipv4Addr, bool)> = HashMap::new(); // host -> (ip, goodbye)

    let total_records = ancount as usize + nscount as usize + arcount as usize;
    for idx in 0..total_records {
        let Some((name, after_name)) = read_name(packet, pos) else {
            break;
        };
        let (Some(rrtype), Some(rrclass), Some(ttl), Some(rdlen)) = (
            read_u16(packet, after_name),
            read_u16(packet, after_name + 2),
            read_u32(packet, after_name + 4),
            read_u16(packet, after_name + 8),
        ) else {
            break;
        };
        let rdata_start = after_name + 10;
        let rdata_end = rdata_start + rdlen as usize;
        if rdata_end > packet.len() {
            break;
        }
        pos = rdata_end;

        // Ignore Authority (NS) records.
        let in_ns = idx >= ancount as usize && idx < (ancount as usize + nscount as usize);
        if in_ns || (rrclass & DNS_CLASS_MASK) != DNS_CLASS_IN {
            continue;
        }
        let goodbye = ttl == 0;

        match rrtype {
            DNS_TYPE_PTR if name == service_name => {
                if let Some((target, _)) = read_name(packet, rdata_start) {
                    instances.insert(target, goodbye);
                }
            }
            DNS_TYPE_SRV => {
                if rdlen >= 6
                    && let (Some(port), Some((target, _))) = (
                        read_u16(packet, rdata_start + 4),
                        read_name(packet, rdata_start + 6),
                    )
                {
                    srvs.insert(name, (port, target, goodbye));
                }
            }
            DNS_TYPE_TXT => {
                if let Some(info) = decode_txt(&packet[rdata_start..rdata_end]) {
                    txts.insert(name, (info.device_id, info.seq, goodbye));
                }
            }
            DNS_TYPE_A if rdlen == 4 => {
                let ip = Ipv4Addr::new(
                    packet[rdata_start],
                    packet[rdata_start + 1],
                    packet[rdata_start + 2],
                    packet[rdata_start + 3],
                );
                addrs.insert(name, (ip, goodbye));
            }
            _ => {}
        }
    }

    let mut out = Vec::new();
    for (instance, ptr_goodbye) in instances {
        let Some((port, host, srv_goodbye)) = srvs.get(&instance) else {
            continue;
        };
        let Some((device_id, seq, txt_goodbye)) = txts.get(&instance) else {
            continue;
        };
        let Some((ip, a_goodbye)) = addrs.get(host) else {
            continue;
        };
        if device_id == own_device_id || !is_local_ip(&IpAddr::V4(*ip)) {
            continue;
        }
        let goodbye = ptr_goodbye || *srv_goodbye || *txt_goodbye || *a_goodbye;
        if !goodbye && *port == 0 {
            continue;
        }
        out.push(MdnsAnnouncement {
            device_id: device_id.clone(),
            ip: *ip,
            port: *port,
            seq: *seq,
            goodbye,
        });
    }
    out
}
