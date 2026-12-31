//! The server's state and its packet handling, apart from any window.
//!
//! `ServerCore` holds everything a datagram can touch. `spawn_network_thread` runs it on
//! a thread of its own, which waits on the socket and answers each request as soon as it
//! arrives. The window (or a test) shares the core through `Arc<Mutex<_>>` and only locks
//! it to draw sessions and to send UI events, so round trips no longer wait for a frame.

use std::collections::{HashMap, HashSet};

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::core::router::ConsoleSessionState;
use crate::core::router::PacketRouter;
use crate::fs::sandbox::ClientFsManager;
use crate::git::GitJobManager;
use crate::net::proxy::{
    connect_proxy_socket, validate_net_open_params, ConnectedProxySocket, NetProxyManager,
};
use crate::net::udp::{InboundCheck, InboundDatagram, UdpBridge, UdpReceiver};
use crate::policy::guard::PolicyGuard;
use crate::proto::codec::{Cursor, Header, Writer};
use crate::proto::constants::*;
use crate::serial::link::SerialLinkManager;
use crate::state::session::SessionStore;
use crate::ui::framebuffer::FramebufferState;
use crate::ui::types::UiEvent;

struct PendingNetOpenResult {
    src: SocketAddrV4,
    req_hdr: Header,
    result: Result<ConnectedProxySocket, u16>,
}

/// How long the network thread waits on the socket before running its timers
/// (session expiry, retransmissions) when nothing arrives.
pub const THINS_NET_TICK_MS: u64 = 10;

pub struct ServerCore {
    pub policy: PolicyGuard,
    pub sessions: SessionStore,
    pub fs: ClientFsManager,
    pub consoles: HashMap<u16, ConsoleSessionState>,
    pub framebuffers: HashMap<u16, FramebufferState>,
    pub net_proxy: NetProxyManager,
    pub git: GitJobManager,
    pub udp: UdpBridge,
    pub serial_links: SerialLinkManager,
    pub server_name: String,
    pub advertise_port: u16,
    start_instant: Instant,
    net_open_tx: Sender<PendingNetOpenResult>,
    net_open_rx: Receiver<PendingNetOpenResult>,
    net_open_in_flight: HashSet<(SocketAddrV4, u16, u16)>,
}

impl ServerCore {
    pub fn new(
        policy: PolicyGuard,
        sessions: SessionStore,
        fs: ClientFsManager,
        udp: UdpBridge,
        server_name: String,
        advertise_port: u16,
    ) -> Self {
        let (net_open_tx, net_open_rx) = mpsc::channel();
        Self {
            policy,
            sessions,
            fs,
            consoles: HashMap::new(),
            framebuffers: HashMap::new(),
            net_proxy: NetProxyManager::new(),
            git: GitJobManager::new(),
            udp,
            serial_links: SerialLinkManager::new(),
            server_name,
            advertise_port,
            start_instant: Instant::now(),
            net_open_tx,
            net_open_rx,
            net_open_in_flight: HashSet::new(),
        }
    }

    /// Milliseconds since the server started: the clock for leases and retries.
    pub fn now_ms(&self) -> u64 {
        self.start_instant.elapsed().as_millis() as u64
    }

    fn router(&mut self) -> PacketRouter<'_> {
        PacketRouter::with_server_info(
            &mut self.policy,
            &mut self.sessions,
            &mut self.fs,
            &self.server_name,
            self.advertise_port,
            &mut self.consoles,
        )
        .with_net_proxy(&mut self.net_proxy)
        .with_git(&mut self.git)
        .with_framebuffers(&mut self.framebuffers)
    }

    /// Sends an already-encoded packet to either a serial link (if `dest.ip()` is a
    /// synthetic serial-link IP) or the UDP socket.
    pub fn send_raw(&self, dest: SocketAddrV4, raw: &[u8]) -> Result<(), u16> {
        if self.serial_links.send_raw(*dest.ip(), raw) {
            return Ok(());
        }
        self.udp.resend_raw(dest, raw)
    }

    /// Encodes and sends a packet via serial link or UDP, tracking `THINS_FLAG_ACK_REQ`
    /// retries identically for both transports.
    pub fn send_datagram(
        &mut self,
        dest: SocketAddrV4,
        hdr: &Header,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<(), u16> {
        if self.serial_links.contains_ip(*dest.ip()) {
            let raw = hdr.encode(payload)?;
            self.serial_links.send_raw(*dest.ip(), &raw);
            self.udp.track_pending_ack(dest, hdr, raw, now_ms);
            return Ok(());
        }
        self.udp.send_datagram(dest, hdr, payload, now_ms)
    }

    /// Handles one inbound datagram: an `ACK` clears a pending retransmission; a
    /// retransmitted request is answered with its original replies; anything else is
    /// routed, answered, and its replies remembered for retries.
    pub fn handle_inbound(&mut self, dgram: &InboundDatagram) {
        let now_ms = self.now_ms();
        let req_hdr = Header::decode(&dgram.raw).ok().map(|(hdr, _)| hdr);
        if let Some(hdr) = &req_hdr {
            if hdr.msg_type == THINS_MSG_ACK {
                self.udp.handle_ack(hdr.session_id, hdr.seq);
                return;
            }
            if let InboundCheck::Duplicate(cached) = self.udp.check_inbound(dgram.src, hdr) {
                for (dest, raw) in cached {
                    let _ = self.send_raw(dest, &raw);
                }
                return;
            }
            if hdr.msg_type == THINS_MSG_NET_OPEN {
                self.handle_net_open_async(dgram.src, hdr, &dgram.raw, now_ms);
                return;
            }
        }

        let outbound = self.router().handle_datagram(dgram.src, &dgram.raw, now_ms);
        for pkt in outbound {
            let _ = self.send_datagram(pkt.dest, &pkt.header, &pkt.payload, now_ms);
            if let (Some(hdr), Ok(raw)) = (&req_hdr, pkt.header.encode(&pkt.payload)) {
                self.udp.remember_reply(dgram.src, hdr, pkt.dest, raw);
            }
        }
    }

    /// Drains any decoded packets waiting from configured `[[serial_links]]`.
    /// Returns the number of packets handled.
    pub fn drain_serial_inbound(&mut self) -> usize {
        let incoming = self.serial_links.drain_inbound();
        let count = incoming.len();
        for dgram in incoming {
            self.handle_inbound(&dgram);
        }
        count
    }

    /// Runs the timers: drains completed async `NET_OPEN` connects, expires
    /// idle sessions, retransmits unacknowledged packets, and retries in-flight
    /// code editor edits until acknowledged by `CODE_ACK`.
    pub fn tick(&mut self) {
        let now_ms = self.now_ms();
        self.drain_net_opens(now_ms);
        self.router().prune_expired_sessions(now_ms);
        self.tick_code_edits(now_ms);
        let due = self.udp.take_due_retries(now_ms);
        for (dest, raw) in due {
            let _ = self.send_raw(dest, &raw);
        }
    }

    /// Sends up to `THINS_CODE_MAX_IN_FLIGHT` unacknowledged code edits per buffer
    /// that have never been sent or were last sent `>= 150 ms` ago.
    pub fn tick_code_edits(&mut self, now_ms: u64) {
        let mut to_send: Vec<(Ipv4Addr, u16, u16, u16, Vec<u8>)> = Vec::new();
        for (&sid, sess) in self.sessions.sessions.iter_mut() {
            let ip = sess.owner_ip;
            let port = sess.reply_port;
            for buf in sess.code_buffers.values_mut() {
                for ce in buf.take_due_edits(now_ms, 150) {
                    if let Ok(payload) = crate::ui::code_editor::encode_code_edit(&ce) {
                        let flags = if ce.more { THINS_FLAG_MORE } else { 0 };
                        to_send.push((ip, port, sid, flags, payload));
                    }
                }
            }
        }
        for (ip, port, sid, flags, payload) in to_send {
            let seq = self.udp.alloc_seq(sid);
            let hdr = Header {
                version: THINS_PROTO_VER,
                msg_type: THINS_MSG_CODE_EVT,
                flags,
                session_id: sid,
                seq,
                payload_len: payload.len() as u16,
                status: THINS_OK,
            };
            let dest = SocketAddrV4::new(ip, port);
            let _ = self.send_datagram(dest, &hdr, &payload, now_ms);
        }
    }

    fn send_and_remember(
        &mut self,
        src: SocketAddrV4,
        req_hdr: &Header,
        reply_hdr: &Header,
        payload: &[u8],
        now_ms: u64,
    ) {
        let _ = self.send_datagram(src, reply_hdr, payload, now_ms);
        if let Ok(raw) = reply_hdr.encode(payload) {
            self.udp.remember_reply(src, req_hdr, src, raw);
        }
    }

    fn make_reply_header(req: &Header, msg_type: u8, status: u16, payload_len: u16) -> Header {
        Header {
            version: THINS_PROTO_VER,
            msg_type,
            flags: THINS_FLAG_IS_REPLY,
            session_id: req.session_id,
            seq: req.seq,
            payload_len,
            status,
        }
    }

    fn in_flight_opens_for_session(&self, session_id: u16) -> usize {
        self.net_open_in_flight
            .iter()
            .filter(|(_, sid, _)| *sid == session_id)
            .count()
    }

    /// Validates `NET_OPEN` on the network thread and offloads DNS lookup +
    /// socket connect to a worker thread so a slow peer never stalls other boards.
    fn handle_net_open_async(&mut self, src: SocketAddrV4, req_hdr: &Header, raw: &[u8], now_ms: u64) {
        let key = (src, req_hdr.session_id, req_hdr.seq);
        if self.net_open_in_flight.contains(&key) {
            return;
        }

        let parse_res: Result<(u16, u16, String), u16> = (|| {
            self.policy.check_ip(*src.ip())?;
            let (_, payload) = Header::decode(raw)?;
            let _ = self
                .sessions
                .get_active_mut(&mut self.policy, *src.ip(), src.port(), req_hdr.session_id, now_ms)?;
            let mut c = Cursor::new(payload);
            let proto = c.read_u16()?;
            let remote_port = c.read_u16()?;
            let net_flags = c.read_u16()?;
            let host_len = c.read_u16()? as usize;
            let host = c.read_padded_string(host_len, THINS_MAX_HOST_BYTES)?;
            validate_net_open_params(proto, &host, remote_port, net_flags)?;
            let max_sockets = self.policy.config.max_open_sockets_per_session;
            let used = self.net_proxy.open_count_for_session(req_hdr.session_id)
                + self.in_flight_opens_for_session(req_hdr.session_id);
            if used >= max_sockets {
                return Err(THINS_ERR_QUOTA_EXCEEDED);
            }
            Ok((proto, remote_port, host))
        })();

        let (proto, remote_port, host) = match parse_res {
            Ok(v) => v,
            Err(err_code) => {
                let hdr = Self::make_reply_header(req_hdr, THINS_MSG_ERROR, err_code, 0);
                self.send_and_remember(src, req_hdr, &hdr, &[], now_ms);
                return;
            }
        };

        self.net_open_in_flight.insert(key);
        let tx = self.net_open_tx.clone();
        let req_clone = req_hdr.clone();
        let spawn_res = thread::Builder::new()
            .name("thinsrv-net-open".to_string())
            .spawn(move || {
                let result = connect_proxy_socket(proto, &host, remote_port);
                let _ = tx.send(PendingNetOpenResult {
                    src,
                    req_hdr: req_clone,
                    result,
                });
            });
        if spawn_res.is_err() {
            self.net_open_in_flight.remove(&key);
            let hdr = Self::make_reply_header(req_hdr, THINS_MSG_ERROR, THINS_ERR_IO_ERROR, 0);
            self.send_and_remember(src, req_hdr, &hdr, &[], now_ms);
        }
    }

    fn drain_net_opens(&mut self, now_ms: u64) {
        while let Ok(done) = self.net_open_rx.try_recv() {
            let key = (done.src, done.req_hdr.session_id, done.req_hdr.seq);
            self.net_open_in_flight.remove(&key);

            let max_sockets = self.policy.config.max_open_sockets_per_session;
            let reply: Result<u16, u16> = (|| {
                let _ = self.sessions.get_active_mut(
                    &mut self.policy,
                    *done.src.ip(),
                    done.src.port(),
                    done.req_hdr.session_id,
                    now_ms,
                )?;
                let socket = done.result?;
                self.net_proxy
                    .insert_connected(done.req_hdr.session_id, socket, max_sockets)
            })();

            match reply {
                Ok(handle) => {
                    if (done.req_hdr.flags & THINS_FLAG_ACK_REQ) != 0 {
                        let ack_hdr = Self::make_reply_header(&done.req_hdr, THINS_MSG_ACK, THINS_OK, 0);
                        self.send_and_remember(done.src, &done.req_hdr, &ack_hdr, &[], now_ms);
                    }
                    let mut w = Writer::new(4);
                    w.write_u16(handle);
                    w.write_u16(0);
                    let payload = w.into_bytes();
                    let resp_hdr = Self::make_reply_header(
                        &done.req_hdr,
                        THINS_MSG_NET_OPEN_RESP,
                        THINS_OK,
                        payload.len() as u16,
                    );
                    self.send_and_remember(done.src, &done.req_hdr, &resp_hdr, &payload, now_ms);
                }
                Err(err_code) => {
                    let err_hdr =
                        Self::make_reply_header(&done.req_hdr, THINS_MSG_ERROR, err_code, 0);
                    self.send_and_remember(done.src, &done.req_hdr, &err_hdr, &[], now_ms);
                }
            }
        }
    }

    /// Sends UI events (clicks, changes, window closes) to the sessions that own them.
    pub fn send_ui_events(&mut self, events: Vec<(Ipv4Addr, u16, UiEvent)>) {
        let now_ms = self.now_ms();
        for (owner_ip, reply_port, evt) in events {
            let seq = self.udp.alloc_seq(evt.session_id);
            let adv_dropped = self
                .sessions
                .sessions
                .get(&evt.session_id)
                .filter(|s| s.ui_advanced)
                .map(|s| s.dropped_events);
            let encoded = match adv_dropped {
                Some(dropped) => PacketRouter::encode_ui_event_ext(seq, &evt, dropped),
                None => PacketRouter::encode_ui_event(seq, &evt),
            };
            if let Ok((hdr, payload)) = encoded {
                let dest = SocketAddrV4::new(owner_ip, reply_port);
                let _ = self.send_datagram(dest, &hdr, &payload, now_ms);
            }
        }
    }

    /// Sends an arbitrary server-initiated message (e.g. `ITEM_EVT`, `LAYOUT_EVT`,
    /// `CODE_EVT`, `CODE_STATE`) to a session endpoint.
    pub fn send_session_msg(
        &mut self,
        owner_ip: Ipv4Addr,
        reply_port: u16,
        session_id: u16,
        msg_type: u8,
        flags: u16,
        payload: &[u8],
    ) {
        let now_ms = self.now_ms();
        let seq = self.udp.alloc_seq(session_id);
        let hdr = Header {
            version: THINS_PROTO_VER,
            msg_type,
            flags,
            session_id,
            seq,
            payload_len: payload.len() as u16,
            status: THINS_OK,
        };
        let dest = SocketAddrV4::new(owner_ip, reply_port);
        let _ = self.send_datagram(dest, &hdr, payload, now_ms);
    }
}

/// Locks the shared core. A panic while it was held leaves the data usable (each
/// request is handled whole), so a poisoned lock is taken over rather than spreading
/// the panic to the other thread.
pub fn lock_core(core: &Mutex<ServerCore>) -> MutexGuard<'_, ServerCore> {
    core.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A running network thread; stopped and joined when dropped.
pub struct NetworkThread {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl NetworkThread {
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for NetworkThread {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Starts the thread that serves the network: it waits on the socket (outside the lock),
/// handles every datagram that has arrived, runs the timers, then calls `on_change` so a
/// window can redraw. It stops within `THINS_NET_TICK_MS` of `NetworkThread::stop`.
pub fn spawn_network_thread(
    core: Arc<Mutex<ServerCore>>,
    on_change: Box<dyn Fn() + Send>,
) -> io::Result<NetworkThread> {
    let mut rx: UdpReceiver = lock_core(&core)
        .udp
        .split_receiver(Duration::from_millis(THINS_NET_TICK_MS))?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::clone(&stop);

    let handle = thread::Builder::new()
        .name("thinsrv-net".to_string())
        .spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                let first = match rx.recv() {
                    Ok(d) => d,
                    Err(_) => {
                        // A transient socket error (such as an ICMP port-unreachable
                        // reported on some hosts): don't spin on it.
                        thread::sleep(Duration::from_millis(1));
                        None
                    }
                };
                let mut got_any = first.is_some();
                let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let mut guard = lock_core(&core);
                    if let Some(dgram) = first {
                        guard.handle_inbound(&dgram);
                    }
                    if guard.drain_serial_inbound() > 0 {
                        got_any = true;
                    }
                    guard.tick();
                }));
                if res.is_err() {
                    eprintln!("thinsrv-net: caught panic while handling datagram; continuing");
                }
                if got_any {
                    on_change();
                }
            }
        })?;

    Ok(NetworkThread {
        stop,
        handle: Some(handle),
    })
}
