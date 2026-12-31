use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::Duration;

use crate::proto::codec::{decode_server_hello_resp, Header, ServerHelloResp};
use crate::proto::constants::*;

pub const THINS_RETRY_INTERVAL_MS: u64 = 150;
pub const THINS_MAX_RETRIES: u16 = 5;
pub const THINS_RECENT_SEQ_CAP: usize = 32;

#[derive(Debug, Clone)]
pub struct InboundDatagram {
    pub src: SocketAddrV4,
    pub raw: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct DiscoveredServer {
    pub addr: SocketAddrV4,
    pub info: ServerHelloResp,
}

#[derive(Debug, Clone)]
struct PendingAckPacket {
    dest: SocketAddrV4,
    session_id: u16,
    seq: u16,
    raw: Vec<u8>,
    last_sent_ms: u64,
    retries: u16,
}

/// The result of checking an inbound request against the recent sequence numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundCheck {
    /// A new request: route it, then remember its replies with `remember_reply`.
    Fresh,
    /// A retransmit of a request already handled: resend these replies (destination,
    /// raw datagram) instead of handling it again. Empty if the request had no reply.
    Duplicate(Vec<(SocketAddrV4, Vec<u8>)>),
}

/// One recently seen inbound request and the replies the server sent for it.
#[derive(Debug, Clone)]
struct RecentInbound {
    seq: u16,
    replies: Vec<(SocketAddrV4, Vec<u8>)>,
}

pub struct UdpBridge {
    socket: UdpSocket,
    next_seq_by_session: HashMap<u16, u16>,
    recent_inbound: HashMap<(u32, u16), VecDeque<RecentInbound>>,
    pending_acks: VecDeque<PendingAckPacket>,
    recv_buf: Vec<u8>,
    receiver_split: bool,
}

/// The receiving half of a `UdpBridge`, for a dedicated network thread
/// (see `UdpBridge::split_receiver`).
pub struct UdpReceiver {
    socket: UdpSocket,
    buf: Vec<u8>,
}

impl UdpReceiver {
    /// Waits up to the receiver's timeout for one datagram. `Ok(None)` means the
    /// timeout passed with nothing received (or the datagram was IPv6, which is ignored).
    pub fn recv(&mut self) -> io::Result<Option<InboundDatagram>> {
        match self.socket.recv_from(&mut self.buf) {
            Ok((len, SocketAddr::V4(src))) => Ok(Some(InboundDatagram {
                src,
                raw: self.buf[..len].to_vec(),
            })),
            Ok((_, SocketAddr::V6(_))) => Ok(None),
            Err(ref e)
                if e.kind() == io::ErrorKind::WouldBlock
                    || e.kind() == io::ErrorKind::TimedOut =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

impl UdpBridge {
    pub fn bind(bind_addr: &str) -> io::Result<Self> {
        let socket = UdpSocket::bind(bind_addr)?;
        socket.set_nonblocking(true)?;
        let _ = socket.set_broadcast(true);
        Ok(Self {
            socket,
            next_seq_by_session: HashMap::new(),
            recent_inbound: HashMap::new(),
            pending_acks: VecDeque::new(),
            recv_buf: vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64],
            receiver_split: false,
        })
    }

    pub fn alloc_seq(&mut self, session_id: u16) -> u16 {
        let entry = self.next_seq_by_session.entry(session_id).or_insert(1);
        let seq = *entry;
        *entry = entry.wrapping_add(1);
        if *entry == 0 {
            *entry = 1;
        }
        seq
    }

    /// The address the socket is bound to (useful when bound to port 0).
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Hands receiving to a dedicated thread: returns a receiver on a clone of this
    /// socket that blocks for up to `timeout` per call. The socket's blocking mode is
    /// shared by both handles, so after this the bridge only sends: `poll_incoming`
    /// returns nothing, and `discover_servers` must not be used on it.
    pub fn split_receiver(&mut self, timeout: Duration) -> io::Result<UdpReceiver> {
        let socket = self.socket.try_clone()?;
        socket.set_nonblocking(false)?;
        socket.set_read_timeout(Some(timeout))?;
        self.receiver_split = true;
        Ok(UdpReceiver {
            socket,
            buf: vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64],
        })
    }

    pub fn poll_incoming(&mut self) -> io::Result<Vec<InboundDatagram>> {
        let mut out = Vec::new();
        if self.receiver_split {
            return Ok(out);
        }
        loop {
            match self.socket.recv_from(&mut self.recv_buf) {
                Ok((len, SocketAddr::V4(src))) => {
                    out.push(InboundDatagram {
                        src,
                        raw: self.recv_buf[..len].to_vec(),
                    });
                }
                Ok((_, SocketAddr::V6(_))) => {}
                Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    /// Checks an inbound request against the last `THINS_RECENT_SEQ_CAP` sequence numbers
    /// seen for its `(ip, session_id)`, and records it if it is new.
    ///
    /// * Replies, `ACK`s and `seq == 0` are never deduplicated.
    /// * Sessionless requests (`session_id == 0`: `SERVER_HELLO`, `TIME_GET`) are never
    ///   deduplicated: they change nothing, and a client that resets starts its sequence
    ///   numbers again from 1.
    /// * `SESSION_OPEN` starts a new sequence space for its `(ip, session_id)`: a client
    ///   that resets and reopens its session must not have its new requests taken for
    ///   retransmits of the old ones. Reopening is idempotent, so a retried open is safe.
    /// * A duplicate returns the replies sent for the original, so a client whose reply
    ///   was lost gets it again on retry instead of waiting forever.
    pub fn check_inbound(&mut self, src: SocketAddrV4, hdr: &Header) -> InboundCheck {
        if (hdr.flags & THINS_FLAG_IS_REPLY) != 0 || hdr.msg_type == THINS_MSG_ACK {
            return InboundCheck::Fresh;
        }
        if hdr.seq == 0 || hdr.session_id == 0 {
            return InboundCheck::Fresh;
        }
        let key = (u32::from(*src.ip()), hdr.session_id);
        let ring = self
            .recent_inbound
            .entry(key)
            .or_insert_with(|| VecDeque::with_capacity(THINS_RECENT_SEQ_CAP));
        if hdr.msg_type == THINS_MSG_SESSION_OPEN {
            ring.clear();
        } else if let Some(seen) = ring.iter().find(|r| r.seq == hdr.seq) {
            return InboundCheck::Duplicate(seen.replies.clone());
        }
        if ring.len() >= THINS_RECENT_SEQ_CAP {
            ring.pop_front();
        }
        ring.push_back(RecentInbound {
            seq: hdr.seq,
            replies: Vec::new(),
        });
        InboundCheck::Fresh
    }

    /// Returns `true` if this packet is fresh, or `false` if it is a duplicate retransmit.
    /// Kept for existing callers; `check_inbound` also gives the replies to resend.
    pub fn record_and_check_fresh(&mut self, src: SocketAddrV4, hdr: &Header) -> bool {
        self.check_inbound(src, hdr) == InboundCheck::Fresh
    }

    /// Remembers a reply sent for the request `req` from `src`, so a retransmit of that
    /// request is answered with the same reply (see `check_inbound`).
    pub fn remember_reply(
        &mut self,
        src: SocketAddrV4,
        req: &Header,
        dest: SocketAddrV4,
        raw: Vec<u8>,
    ) {
        if req.seq == 0 || req.session_id == 0 {
            return;
        }
        let key = (u32::from(*src.ip()), req.session_id);
        if let Some(ring) = self.recent_inbound.get_mut(&key) {
            if let Some(seen) = ring.iter_mut().find(|r| r.seq == req.seq) {
                seen.replies.push((dest, raw));
            }
        }
    }

    /// Sends an already-encoded datagram again, without tracking it for `ACK`.
    pub fn resend_raw(&self, dest: SocketAddrV4, raw: &[u8]) -> Result<(), u16> {
        self.socket
            .send_to(raw, SocketAddr::V4(dest))
            .map(|_| ())
            .map_err(|_| THINS_ERR_IO_ERROR)
    }

    pub fn handle_ack(&mut self, session_id: u16, ack_seq: u16) {
        self.pending_acks
            .retain(|p| !(p.session_id == session_id && p.seq == ack_seq));
    }

    pub fn send_datagram(
        &mut self,
        dest: SocketAddrV4,
        hdr: &Header,
        payload: &[u8],
        now_ms: u64,
    ) -> Result<(), u16> {
        let raw = hdr.encode(payload)?;
        self.socket
            .send_to(&raw, SocketAddr::V4(dest))
            .map_err(|_| THINS_ERR_IO_ERROR)?;

        if (hdr.flags & THINS_FLAG_ACK_REQ) != 0 {
            self.pending_acks.push_back(PendingAckPacket {
                dest,
                session_id: hdr.session_id,
                seq: hdr.seq,
                raw,
                last_sent_ms: now_ms,
                retries: 0,
            });
        }
        Ok(())
    }

    pub fn track_pending_ack(
        &mut self,
        dest: SocketAddrV4,
        hdr: &Header,
        raw: Vec<u8>,
        now_ms: u64,
    ) {
        if (hdr.flags & THINS_FLAG_ACK_REQ) != 0 {
            self.pending_acks.push_back(PendingAckPacket {
                dest,
                session_id: hdr.session_id,
                seq: hdr.seq,
                raw,
                last_sent_ms: now_ms,
                retries: 0,
            });
        }
    }

    pub fn take_due_retries(&mut self, now_ms: u64) -> Vec<(SocketAddrV4, Vec<u8>)> {
        let mut due = Vec::new();
        let mut keep = VecDeque::with_capacity(self.pending_acks.len());
        while let Some(mut pkt) = self.pending_acks.pop_front() {
            if now_ms.saturating_sub(pkt.last_sent_ms) >= THINS_RETRY_INTERVAL_MS {
                if pkt.retries >= THINS_MAX_RETRIES {
                    continue;
                }
                due.push((pkt.dest, pkt.raw.clone()));
                pkt.last_sent_ms = now_ms;
                pkt.retries += 1;
            }
            keep.push_back(pkt);
        }
        self.pending_acks = keep;
        due
    }

    pub fn tick_retries(&mut self, now_ms: u64) {
        for (dest, raw) in self.take_due_retries(now_ms) {
            let _ = self.socket.send_to(&raw, SocketAddr::V4(dest));
        }
    }

    pub fn discover_servers(
        &mut self,
        broadcast_ip: Ipv4Addr,
        port: u16,
        wait_timeout: Duration,
    ) -> io::Result<Vec<DiscoveredServer>> {
        let _ = self.socket.set_broadcast(true);
        let seq = self.alloc_seq(0);
        let req_hdr = Header {
            version: THINS_PROTO_VER,
            msg_type: THINS_MSG_SERVER_HELLO,
            flags: 0,
            session_id: 0,
            seq,
            payload_len: 0,
            status: THINS_OK,
        };
        let wire = req_hdr.encode(&[]).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("failed to encode SERVER_HELLO: {e}"),
            )
        })?;

        let target = SocketAddrV4::new(broadcast_ip, port);
        self.socket.send_to(&wire, SocketAddr::V4(target))?;

        let prev_nonblocking = {
            // Temporarily switch to blocking with read timeout to collect responses cleanly.
            self.socket.set_nonblocking(false)?;
            self.socket.set_read_timeout(Some(wait_timeout))?;
            false
        };

        let mut found = Vec::new();
        let mut buf = vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64];

        loop {
            match self.socket.recv_from(&mut buf) {
                Ok((len, SocketAddr::V4(src))) => {
                    if let Ok((hdr, payload)) = Header::decode(&buf[..len]) {
                        if hdr.msg_type == THINS_MSG_SERVER_HELLO_RESP && hdr.status == THINS_OK {
                            if let Ok(info) = decode_server_hello_resp(payload) {
                                let session_addr = SocketAddrV4::new(
                                    *src.ip(),
                                    if info.port != 0 {
                                        info.port
                                    } else {
                                        src.port()
                                    },
                                );
                                found.push(DiscoveredServer {
                                    addr: session_addr,
                                    info,
                                });
                            }
                        }
                    }
                }
                Ok((_, SocketAddr::V6(_))) => {}
                Err(ref e)
                    if e.kind() == io::ErrorKind::WouldBlock
                        || e.kind() == io::ErrorKind::TimedOut =>
                {
                    break;
                }
                Err(e) => {
                    let _ = self.socket.set_read_timeout(None);
                    let _ = self.socket.set_nonblocking(true);
                    return Err(e);
                }
            }
        }

        let _ = self.socket.set_read_timeout(None);
        let _ = self.socket.set_nonblocking(true);
        let _ = prev_nonblocking;
        Ok(found)
    }
}   