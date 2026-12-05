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

pub struct UdpBridge {
    socket: UdpSocket,
    next_seq_by_session: HashMap<u16, u16>,
    recent_inbound_seqs: HashMap<(u32, u16), VecDeque<u16>>,
    pending_acks: VecDeque<PendingAckPacket>,
    recv_buf: Vec<u8>,
}

impl UdpBridge {
    pub fn bind(bind_addr: &str) -> io::Result<Self> {
        let socket = UdpSocket::bind(bind_addr)?;
        socket.set_nonblocking(true)?;
        let _ = socket.set_broadcast(true);
        Ok(Self {
            socket,
            next_seq_by_session: HashMap::new(),
            recent_inbound_seqs: HashMap::new(),
            pending_acks: VecDeque::new(),
            recv_buf: vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64],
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

    pub fn poll_incoming(&mut self) -> io::Result<Vec<InboundDatagram>> {
        let mut out = Vec::new();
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

    /// Returns `true` if this packet is fresh, or `false` if it is a duplicate retransmit.
    /// Tracks `session_id == 0` (such as sessionless TIME_GET and SERVER_HELLO) separately
    /// per `(ip, 0)` so sessionless packets are deduplicated cleanly without colliding with
    /// active sessions.
    pub fn record_and_check_fresh(&mut self, src: SocketAddrV4, hdr: &Header) -> bool {
        if (hdr.flags & THINS_FLAG_IS_REPLY) != 0 || hdr.msg_type == THINS_MSG_ACK {
            return true;
        }
        if hdr.seq == 0 {
            return true;
        }
        let ip_u32 = u32::from(*src.ip());
        let key = (ip_u32, hdr.session_id);
        let ring = self
            .recent_inbound_seqs
            .entry(key)
            .or_insert_with(|| VecDeque::with_capacity(THINS_RECENT_SEQ_CAP));
        if ring.contains(&hdr.seq) {
            return false;
        }
        if ring.len() >= THINS_RECENT_SEQ_CAP {
            ring.pop_front();
        }
        ring.push_back(hdr.seq);
        true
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

    pub fn tick_retries(&mut self, now_ms: u64) {
        let mut keep = VecDeque::with_capacity(self.pending_acks.len());
        while let Some(mut pkt) = self.pending_acks.pop_front() {
            if now_ms.saturating_sub(pkt.last_sent_ms) >= THINS_RETRY_INTERVAL_MS {
                if pkt.retries >= THINS_MAX_RETRIES {
                    continue;
                }
                let _ = self.socket.send_to(&pkt.raw, SocketAddr::V4(pkt.dest));
                pkt.last_sent_ms = now_ms;
                pkt.retries += 1;
            }
            keep.push_back(pkt);
        }
        self.pending_acks = keep;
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