//! Native Apple Bonjour (`dns_sd`) discovery backend for macOS and iOS.
//! Uses `libSystem`'s built-in DNS-SD client API so no extra crates or Apple
//! multicast entitlements are required.

use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_int, c_void},
    net::{IpAddr, Ipv4Addr},
    ptr,
    sync::mpsc::{self, Receiver, Sender},
    thread::{self, JoinHandle},
};

use tokio::sync::mpsc::UnboundedSender;

use crate::{
    discovery::{DiscoveryEvent, SERVICE_TYPE, decode_txt, encode_txt},
    error::LanSyncError,
    network::is_local_ip,
};

type DNSServiceRef = *mut c_void;
type DNSRecordRef = *mut c_void;
type DNSServiceFlags = u32;
type DNSServiceProtocol = u32;
type DNSServiceErrorType = i32;

const FLAGS_ADD: DNSServiceFlags = 0x2;
const FLAGS_SHARE_CONNECTION: DNSServiceFlags = 0x4000;
const PROTOCOL_IPV4: DNSServiceProtocol = 0x01;
const RR_CLASS_IN: u16 = 1;
const RR_TYPE_TXT: u16 = 16;
const ERR_NO_ERROR: DNSServiceErrorType = 0;

const POLLIN: i16 = 0x0001;
const AF_INET: u8 = 2;

#[repr(C)]
struct PollFd {
    fd: c_int,
    events: i16,
    revents: i16,
}

#[repr(C)]
struct SockAddrIn {
    sin_len: u8,
    sin_family: u8,
    sin_port: u16,
    sin_addr: [u8; 4],
    sin_zero: [u8; 8],
}

type RegisterReply = Option<
    extern "C" fn(
        DNSServiceRef,
        DNSServiceFlags,
        DNSServiceErrorType,
        *const c_char,
        *const c_char,
        *const c_char,
        *mut c_void,
    ),
>;

type BrowseReply = Option<
    extern "C" fn(
        DNSServiceRef,
        DNSServiceFlags,
        u32,
        DNSServiceErrorType,
        *const c_char,
        *const c_char,
        *const c_char,
        *mut c_void,
    ),
>;

type ResolveReply = Option<
    extern "C" fn(
        DNSServiceRef,
        DNSServiceFlags,
        u32,
        DNSServiceErrorType,
        *const c_char,
        *const c_char,
        u16,
        u16,
        *const u8,
        *mut c_void,
    ),
>;

type GetAddrInfoReply = Option<
    extern "C" fn(
        DNSServiceRef,
        DNSServiceFlags,
        u32,
        DNSServiceErrorType,
        *const c_char,
        *const c_void,
        u32,
        *mut c_void,
    ),
>;

type QueryRecordReply = Option<
    extern "C" fn(
        DNSServiceRef,
        DNSServiceFlags,
        u32,
        DNSServiceErrorType,
        *const c_char,
        u16,
        u16,
        u16,
        *const c_void,
        u32,
        *mut c_void,
    ),
>;

unsafe extern "C" {
    fn DNSServiceCreateConnection(sd_ref: *mut DNSServiceRef) -> DNSServiceErrorType;
    fn DNSServiceRefSockFD(sd_ref: DNSServiceRef) -> c_int;
    fn DNSServiceProcessResult(sd_ref: DNSServiceRef) -> DNSServiceErrorType;
    fn DNSServiceRefDeallocate(sd_ref: DNSServiceRef);
    fn DNSServiceRegister(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        host: *const c_char,
        port: u16,
        txt_len: u16,
        txt_record: *const c_void,
        callback: RegisterReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;
    fn DNSServiceUpdateRecord(
        sd_ref: DNSServiceRef,
        record_ref: DNSRecordRef,
        flags: DNSServiceFlags,
        rdlen: u16,
        rdata: *const c_void,
        ttl: u32,
    ) -> DNSServiceErrorType;
    fn DNSServiceBrowse(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        regtype: *const c_char,
        domain: *const c_char,
        callback: BrowseReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;
    fn DNSServiceResolve(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        name: *const c_char,
        regtype: *const c_char,
        domain: *const c_char,
        callback: ResolveReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;
    fn DNSServiceGetAddrInfo(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        protocol: DNSServiceProtocol,
        hostname: *const c_char,
        callback: GetAddrInfoReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;
    fn DNSServiceQueryRecord(
        sd_ref: *mut DNSServiceRef,
        flags: DNSServiceFlags,
        interface_index: u32,
        fullname: *const c_char,
        rrtype: u16,
        rrclass: u16,
        callback: QueryRecordReply,
        context: *mut c_void,
    ) -> DNSServiceErrorType;

    fn pipe(fds: *mut c_int) -> c_int;
    fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    fn close(fd: c_int) -> c_int;
    fn poll(fds: *mut PollFd, nfds: u32, timeout: c_int) -> c_int;
}

enum Cmd {
    UpdateSeq(i64),
    Stop,
}

struct PeerEntry {
    peer_id: String,
    ip: Option<IpAddr>,
    port: u16,
    seq: i64,
    resolve_ref: Option<DNSServiceRef>,
    addr_ref: Option<DNSServiceRef>,
    txt_ref: Option<DNSServiceRef>,
}

impl PeerEntry {
    #[tracing::instrument(level = "trace", skip_all)]
    fn queue_dealloc(&mut self, pending: &mut Vec<DNSServiceRef>) {
        if let Some(r) = self.resolve_ref.take() {
            pending.push(r);
        }
        if let Some(r) = self.addr_ref.take() {
            pending.push(r);
        }
        if let Some(r) = self.txt_ref.take() {
            pending.push(r);
        }
    }
}

struct AppleState {
    shared: DNSServiceRef,
    own_id: String,
    events_tx: UnboundedSender<DiscoveryEvent>,
    entries: HashMap<(u32, String), PeerEntry>,
    pending_dealloc: Vec<DNSServiceRef>,
}

impl AppleState {
    #[tracing::instrument(level = "trace", skip_all)]
    fn drain_dealloc(&mut self) {
        for sd_ref in self.pending_dealloc.drain(..) {
            unsafe { DNSServiceRefDeallocate(sd_ref) };
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn has_peer(&self, peer_id: &str) -> bool {
        self.entries.values().any(|entry| entry.peer_id == peer_id)
    }

    #[tracing::instrument(level = "trace", skip_all)]
    fn emit_seen(events_tx: &UnboundedSender<DiscoveryEvent>, entry: &PeerEntry) {
        if let Some(ip) = entry.ip
            && entry.port != 0
            && !entry.peer_id.is_empty()
        {
            let _ = events_tx.send(DiscoveryEvent::Seen {
                peer_id: entry.peer_id.clone(),
                ip,
                port: entry.port,
                seq: entry.seq,
            });
        }
    }
}

#[tracing::instrument(level = "trace", skip_all)]
unsafe fn cstr_to_string(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

#[tracing::instrument(level = "trace", skip_all)]
extern "C" fn register_cb(
    _sd_ref: DNSServiceRef,
    _flags: DNSServiceFlags,
    error_code: DNSServiceErrorType,
    _name: *const c_char,
    _regtype: *const c_char,
    _domain: *const c_char,
    _context: *mut c_void,
) {
    if error_code != ERR_NO_ERROR {
        tracing::warn!("Bonjour service registration error: {}", error_code);
    }
}

#[tracing::instrument(level = "trace", skip_all)]
extern "C" fn browse_cb(
    _sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    service_name: *const c_char,
    regtype: *const c_char,
    reply_domain: *const c_char,
    context: *mut c_void,
) {
    if error_code != ERR_NO_ERROR || context.is_null() {
        if error_code != ERR_NO_ERROR {
            tracing::warn!("Bonjour browse error: {}", error_code);
        }
        return;
    }
    let state = unsafe { &mut *(context as *mut AppleState) };
    let name = unsafe { cstr_to_string(service_name) };
    if name.is_empty() || name == state.own_id {
        return;
    }
    let key = (interface_index, name.clone());

    if (flags & FLAGS_ADD) == 0 {
        if let Some(mut removed) = state.entries.remove(&key) {
            removed.queue_dealloc(&mut state.pending_dealloc);
            if !state.has_peer(&removed.peer_id) {
                let _ = state.events_tx.send(DiscoveryEvent::Removed {
                    peer_id: removed.peer_id,
                });
            }
        }
        return;
    }

    if let Some(mut previous) = state.entries.remove(&key) {
        previous.queue_dealloc(&mut state.pending_dealloc);
    }

    let (Ok(c_name), Ok(c_regtype), Ok(c_domain)) = (
        CString::new(name.as_str()),
        CString::new(unsafe { cstr_to_string(regtype) }),
        CString::new(unsafe { cstr_to_string(reply_domain) }),
    ) else {
        return;
    };

    let mut resolve_ref = state.shared;
    let err = unsafe {
        DNSServiceResolve(
            &mut resolve_ref,
            FLAGS_SHARE_CONNECTION,
            interface_index,
            c_name.as_ptr(),
            c_regtype.as_ptr(),
            c_domain.as_ptr(),
            Some(resolve_cb),
            context,
        )
    };
    if err != ERR_NO_ERROR {
        tracing::warn!("Bonjour resolve start failed: {}", err);
        return;
    }
    state.entries.insert(
        key,
        PeerEntry {
            peer_id: name,
            ip: None,
            port: 0,
            seq: 0,
            resolve_ref: Some(resolve_ref),
            addr_ref: None,
            txt_ref: None,
        },
    );
}

#[tracing::instrument(level = "trace", skip_all)]
extern "C" fn resolve_cb(
    sd_ref: DNSServiceRef,
    _flags: DNSServiceFlags,
    interface_index: u32,
    error_code: DNSServiceErrorType,
    fullname: *const c_char,
    hosttarget: *const c_char,
    port_be: u16,
    txt_len: u16,
    txt_record: *const u8,
    context: *mut c_void,
) {
    if context.is_null() {
        return;
    }
    let state = unsafe { &mut *(context as *mut AppleState) };
    let Some(key) = state
        .entries
        .iter()
        .find(|(_, entry)| entry.resolve_ref == Some(sd_ref))
        .map(|(key, _)| key.clone())
    else {
        return;
    };
    let events_tx = state.events_tx.clone();
    let shared = state.shared;
    let own_id = state.own_id.clone();

    let Some(entry) = state.entries.get_mut(&key) else {
        return;
    };
    // Always defer deallocation of the resolve ref until after
    // DNSServiceProcessResult.
    if let Some(r) = entry.resolve_ref.take() {
        state.pending_dealloc.push(r);
    }
    if error_code != ERR_NO_ERROR {
        tracing::warn!("Bonjour resolve failed: {}", error_code);
        return;
    }

    let txt_bytes = if txt_record.is_null() || txt_len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(txt_record, txt_len as usize) }
    };
    if let Some(info) = decode_txt(txt_bytes) {
        if info.device_id == own_id {
            if let Some(mut removed) = state.entries.remove(&key) {
                removed.queue_dealloc(&mut state.pending_dealloc);
            }
            return;
        }
        entry.peer_id = info.device_id;
        entry.seq = info.seq;
    }
    entry.port = u16::from_be(port_be);

    if let Some(r) = entry.addr_ref.take() {
        state.pending_dealloc.push(r);
    }
    if let Some(r) = entry.txt_ref.take() {
        state.pending_dealloc.push(r);
    }

    if let Ok(c_host) = CString::new(unsafe { cstr_to_string(hosttarget) }) {
        let mut addr_ref = shared;
        let err = unsafe {
            DNSServiceGetAddrInfo(
                &mut addr_ref,
                FLAGS_SHARE_CONNECTION,
                interface_index,
                PROTOCOL_IPV4,
                c_host.as_ptr(),
                Some(addr_cb),
                context,
            )
        };
        if err == ERR_NO_ERROR {
            entry.addr_ref = Some(addr_ref);
        } else {
            tracing::warn!("Bonjour GetAddrInfo failed: {}", err);
        }
    }

    if let Ok(c_full) = CString::new(unsafe { cstr_to_string(fullname) }) {
        let mut txt_ref = shared;
        let err = unsafe {
            DNSServiceQueryRecord(
                &mut txt_ref,
                FLAGS_SHARE_CONNECTION,
                interface_index,
                c_full.as_ptr(),
                RR_TYPE_TXT,
                RR_CLASS_IN,
                Some(txt_cb),
                context,
            )
        };
        if err == ERR_NO_ERROR {
            entry.txt_ref = Some(txt_ref);
        } else {
            tracing::warn!("Bonjour TXT query failed: {}", err);
        }
    }

    AppleState::emit_seen(&events_tx, entry);
}

#[tracing::instrument(level = "trace", skip_all)]
extern "C" fn addr_cb(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    _interface_index: u32,
    error_code: DNSServiceErrorType,
    _hostname: *const c_char,
    address: *const c_void,
    _ttl: u32,
    context: *mut c_void,
) {
    if error_code != ERR_NO_ERROR || address.is_null() || context.is_null() {
        return;
    }
    if (flags & FLAGS_ADD) == 0 {
        return;
    }
    let sockaddr = unsafe { &*(address as *const SockAddrIn) };
    if sockaddr.sin_family != AF_INET {
        return;
    }
    let ip = IpAddr::V4(Ipv4Addr::from(sockaddr.sin_addr));
    if !is_local_ip(&ip) {
        return;
    }
    let state = unsafe { &mut *(context as *mut AppleState) };
    let events_tx = state.events_tx.clone();
    if let Some(entry) = state
        .entries
        .values_mut()
        .find(|entry| entry.addr_ref == Some(sd_ref))
    {
        entry.ip = Some(ip);
        AppleState::emit_seen(&events_tx, entry);
    }
}

#[tracing::instrument(level = "trace", skip_all)]
extern "C" fn txt_cb(
    sd_ref: DNSServiceRef,
    flags: DNSServiceFlags,
    _interface_index: u32,
    error_code: DNSServiceErrorType,
    _fullname: *const c_char,
    rrtype: u16,
    _rrclass: u16,
    rdlen: u16,
    rdata: *const c_void,
    _ttl: u32,
    context: *mut c_void,
) {
    if error_code != ERR_NO_ERROR || rdata.is_null() || rrtype != RR_TYPE_TXT || context.is_null() {
        return;
    }
    if (flags & FLAGS_ADD) == 0 {
        return;
    }
    let bytes = unsafe { std::slice::from_raw_parts(rdata as *const u8, rdlen as usize) };
    let Some(info) = decode_txt(bytes) else {
        return;
    };
    let state = unsafe { &mut *(context as *mut AppleState) };
    let events_tx = state.events_tx.clone();
    if let Some(entry) = state
        .entries
        .values_mut()
        .find(|entry| entry.txt_ref == Some(sd_ref))
    {
        entry.peer_id = info.device_id;
        entry.seq = info.seq;
        AppleState::emit_seen(&events_tx, entry);
    }
}

#[tracing::instrument(level = "debug", skip_all)]
fn wake_pipe(fd: c_int) {
    let byte = 1u8;
    let _ = unsafe { write(fd, &byte as *const u8 as *const c_void, 1) };
}

#[tracing::instrument(level = "trace", skip_all)]
fn drain_pipe(fd: c_int) {
    let mut buf = [0u8; 64];
    let _ = unsafe { read(fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
}

pub struct DiscoveryHandle {
    cmd_tx: Sender<Cmd>,
    wake_fd: c_int,
    thread: Option<JoinHandle<()>>,
}

impl DiscoveryHandle {
    #[tracing::instrument(level = "info", skip_all)]
    pub fn start(
        device_id: String,
        port: u16,
        initial_seq: i64,
        events_tx: UnboundedSender<DiscoveryEvent>,
    ) -> Result<Self, LanSyncError> {
        let mut fds = [0 as c_int; 2];
        if unsafe { pipe(fds.as_mut_ptr()) } != 0 {
            return Err(LanSyncError::Io(std::io::Error::last_os_error()));
        }
        let wake_read = fds[0];
        let wake_write = fds[1];

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), LanSyncError>>(1);

        let thread = thread::Builder::new()
            .name("lan-sync-bonjour".to_string())
            .spawn(move || {
                run_loop(
                    device_id,
                    port,
                    initial_seq,
                    events_tx,
                    cmd_rx,
                    wake_read,
                    ready_tx,
                );
                unsafe { close(wake_read) };
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                cmd_tx,
                wake_fd: wake_write,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                unsafe { close(wake_write) };
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                unsafe { close(wake_write) };
                Err(LanSyncError::Protocol(
                    "Bonjour discovery thread exited unexpectedly".to_string(),
                ))
            }
        }
    }

    #[tracing::instrument(level = "trace", skip_all)]
    pub fn update_seq(&self, seq: i64) {
        if self.cmd_tx.send(Cmd::UpdateSeq(seq)).is_ok() {
            wake_pipe(self.wake_fd);
        }
    }

    #[tracing::instrument(level = "debug", skip_all)]
    pub fn stop(&mut self) {
        if let Some(thread) = self.thread.take() {
            let _ = self.cmd_tx.send(Cmd::Stop);
            wake_pipe(self.wake_fd);
            let _ = thread.join();
            unsafe { close(self.wake_fd) };
            self.wake_fd = -1;
        }
    }
}

impl Drop for DiscoveryHandle {
    #[tracing::instrument(level = "trace", skip_all)]
    fn drop(&mut self) { self.stop(); }
}

#[tracing::instrument(level = "debug", skip_all)]
fn run_loop(
    device_id: String,
    port: u16,
    initial_seq: i64,
    events_tx: UnboundedSender<DiscoveryEvent>,
    cmd_rx: Receiver<Cmd>,
    wake_read: c_int,
    ready_tx: mpsc::SyncSender<Result<(), LanSyncError>>,
) {
    let mut shared: DNSServiceRef = ptr::null_mut();
    let err = unsafe { DNSServiceCreateConnection(&mut shared) };
    if err != ERR_NO_ERROR || shared.is_null() {
        let _ = ready_tx.send(Err(LanSyncError::Protocol(format!(
            "DNSServiceCreateConnection failed: {err}"
        ))));
        return;
    }

    let c_name = match CString::new(device_id.as_str()) {
        Ok(value) => value,
        Err(err) => {
            unsafe { DNSServiceRefDeallocate(shared) };
            let _ = ready_tx.send(Err(LanSyncError::Protocol(err.to_string())));
            return;
        }
    };
    let c_service = CString::new(SERVICE_TYPE).unwrap();
    let txt = encode_txt(&device_id, initial_seq);

    let mut reg_ref = shared;
    let err = unsafe {
        DNSServiceRegister(
            &mut reg_ref,
            FLAGS_SHARE_CONNECTION,
            0,
            c_name.as_ptr(),
            c_service.as_ptr(),
            ptr::null(),
            ptr::null(),
            port.to_be(),
            txt.len() as u16,
            txt.as_ptr() as *const c_void,
            Some(register_cb),
            ptr::null_mut(),
        )
    };
    if err != ERR_NO_ERROR {
        unsafe { DNSServiceRefDeallocate(shared) };
        let _ = ready_tx.send(Err(LanSyncError::Protocol(format!(
            "DNSServiceRegister failed: {err}"
        ))));
        return;
    }

    let mut state = Box::new(AppleState {
        shared,
        own_id: device_id.clone(),
        events_tx,
        entries: HashMap::new(),
        pending_dealloc: Vec::new(),
    });
    let state_ptr = (&mut *state) as *mut AppleState as *mut c_void;

    let mut browse_ref = shared;
    let err = unsafe {
        DNSServiceBrowse(
            &mut browse_ref,
            FLAGS_SHARE_CONNECTION,
            0,
            c_service.as_ptr(),
            ptr::null(),
            Some(browse_cb),
            state_ptr,
        )
    };
    if err != ERR_NO_ERROR {
        unsafe { DNSServiceRefDeallocate(shared) };
        let _ = ready_tx.send(Err(LanSyncError::Protocol(format!(
            "DNSServiceBrowse failed: {err}"
        ))));
        return;
    }

    let sd_fd = unsafe { DNSServiceRefSockFD(shared) };
    if sd_fd < 0 {
        unsafe { DNSServiceRefDeallocate(shared) };
        let _ = ready_tx.send(Err(LanSyncError::Protocol(
            "DNSServiceRefSockFD returned an invalid descriptor".to_string(),
        )));
        return;
    }

    let _ = ready_tx.send(Ok(()));

    loop {
        let mut stop = false;
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                Cmd::Stop => stop = true,
                Cmd::UpdateSeq(seq) => {
                    let updated = encode_txt(&device_id, seq);
                    let err = unsafe {
                        DNSServiceUpdateRecord(
                            reg_ref,
                            ptr::null_mut(),
                            0,
                            updated.len() as u16,
                            updated.as_ptr() as *const c_void,
                            0,
                        )
                    };
                    if err != ERR_NO_ERROR {
                        tracing::warn!("Bonjour TXT update failed: {}", err);
                    }
                }
            }
        }
        state.drain_dealloc();
        if stop {
            break;
        }

        let mut poll_fds = [
            PollFd {
                fd: sd_fd,
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: wake_read,
                events: POLLIN,
                revents: 0,
            },
        ];
        let ready = unsafe { poll(poll_fds.as_mut_ptr(), 2, -1) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            tracing::warn!("Bonjour poll error: {:?}", err);
            break;
        }
        if (poll_fds[1].revents & POLLIN) != 0 {
            drain_pipe(wake_read);
        }
        if (poll_fds[0].revents & POLLIN) != 0 {
            let err = unsafe { DNSServiceProcessResult(shared) };
            state.drain_dealloc();
            if err != ERR_NO_ERROR {
                tracing::warn!("DNSServiceProcessResult returned {}", err);
                break;
            }
        }
    }

    // Deallocating the shared parent frees every subordinate ref automatically
    // and broadcasts mDNS goodbye. Do NOT deallocate child refs afterward.
    state.entries.clear();
    state.pending_dealloc.clear();
    unsafe { DNSServiceRefDeallocate(shared) };
}
