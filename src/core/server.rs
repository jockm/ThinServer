//! The server's state and its packet handling, apart from any window.
//!
//! `ServerCore` holds everything a datagram can touch. `spawn_network_thread` runs it on
//! a thread of its own, which waits on the socket and answers each request as soon as it
//! arrives. The window (or a test) shares the core through `Arc<Mutex<_>>` and only locks
//! it to draw sessions and to send UI events, so round trips no longer wait for a frame.

use std::collections::HashMap;

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::core::router::ConsoleSessionState;
use crate::core::router::PacketRouter;
use crate::fs::sandbox::ClientFsManager;
use crate::net::proxy::NetProxyManager;
use crate::net::udp::{InboundCheck, InboundDatagram, UdpBridge, UdpReceiver};
use crate::policy::guard::PolicyGuard;
use crate::proto::codec::Header;
use crate::proto::constants::*;
use crate::state::session::SessionStore;
use crate::ui::types::UiEvent;

/// How long the network thread waits on the socket before running its timers
/// (session expiry, retransmissions) when nothing arrives.
pub const THINS_NET_TICK_MS: u64 = 10;

pub struct ServerCore {
    pub policy: PolicyGuard,
    pub sessions: SessionStore,
    pub fs: ClientFsManager,
    pub consoles: HashMap<u16, ConsoleSessionState>,
    pub net_proxy: NetProxyManager,
    pub udp: UdpBridge,
    pub server_name: String,
    pub advertise_port: u16,
    start_instant: Instant,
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
        Self {
            policy,
            sessions,
            fs,
            consoles: HashMap::new(),
            net_proxy: NetProxyManager::new(),
            udp,
            server_name,
            advertise_port,
            start_instant: Instant::now(),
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
                    let _ = self.udp.resend_raw(dest, &raw);
                }
                return;
            }
        }

        let outbound = self.router().handle_datagram(dgram.src, &dgram.raw, now_ms);
        for pkt in outbound {
            let _ = self
                .udp
                .send_datagram(pkt.dest, &pkt.header, &pkt.payload, now_ms);
            if let (Some(hdr), Ok(raw)) = (&req_hdr, pkt.header.encode(&pkt.payload)) {
                self.udp.remember_reply(dgram.src, hdr, pkt.dest, raw);
            }
        }
    }

    /// Runs the timers: expires idle sessions and retransmits unacknowledged packets.
    pub fn tick(&mut self) {
        let now_ms = self.now_ms();
        self.router().prune_expired_sessions(now_ms);
        self.udp.tick_retries(now_ms);
    }

    /// Sends UI events (clicks, changes, window closes) to the sessions that own them.
    pub fn send_ui_events(&mut self, events: Vec<(Ipv4Addr, u16, UiEvent)>) {
        let now_ms = self.now_ms();
        for (owner_ip, reply_port, evt) in events {
            let seq = self.udp.alloc_seq(evt.session_id);
            if let Ok((hdr, payload)) = PacketRouter::encode_ui_event(seq, &evt) {
                let dest = SocketAddrV4::new(owner_ip, reply_port);
                let _ = self.udp.send_datagram(dest, &hdr, &payload, now_ms);
            }
        }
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
                let got_any = first.is_some();
                {
                    let mut guard = lock_core(&core);
                    if let Some(dgram) = first {
                        guard.handle_inbound(&dgram);
                    }
                    guard.tick();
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
