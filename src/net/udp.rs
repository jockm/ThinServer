use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{SocketAddr, SocketAddrV4, UdpSocket};

use crate::proto::codec::Header;
use crate::proto::constants::*;

pub const THINS_RETRY_INTERVAL_MS: u64 = 150;
pub const THINS_MAX_RETRIES: u16 = 5;

#[derive(Debug, Clone)]
pub struct InboundDatagram {
    pub src: SocketAddrV4,
    pub raw: Vec<u8>,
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
    last_seen_seq: HashMap<(u32, u16), u16>,
    pending_acks: VecDeque<PendingAckPacket>,
    recv_buf: Vec<u8>,
}

impl UdpBridge {
    pub fn bind(bind_addr: &str) -> io::Result<Self> {
        let socket = UdpSocket::bind(bind_addr)?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            next_seq_by_session: HashMap::new(),
            last_seen_seq: HashMap::new(),
            pending_acks: VecDeque::new(),
            recv_buf: vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64],
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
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
    pub fn record_and_check_fresh(&mut self, src: SocketAddrV4, hdr: &Header) -> bool {
        if (hdr.flags & THINS_FLAG_IS_REPLY) != 0 || hdr.msg_type == THINS_MSG_ACK {
            return true;
        }
        let ip_u32 = u32::from(*src.ip());
        let key = (ip_u32, hdr.session_id);
        match self.last_seen_seq.get(&key) {
            Some(&prev_seq) if prev_seq == hdr.seq && hdr.seq != 0 => false,
            _ => {
                self.last_seen_seq.insert(key, hdr.seq);
                true
            }
        }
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
}
