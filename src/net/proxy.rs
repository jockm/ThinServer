use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::time::Duration;

use crate::proto::constants::*;

/// Timeout for establishing an outbound TCP connection in `NET_OPEN` so an
/// unreachable peer cannot stall the server's network thread indefinitely.
const NET_OPEN_CONNECT_TIMEOUT: Duration = Duration::from_millis(2000);

/// Maximum payload bytes carried in a single `NET_READ_RESP` or `NET_WRITE`.
pub const THINS_NET_MAX_IO_BYTES: usize = THINS_MAX_PAYLOAD_BYTES - THINS_NET_IO_HDR_BYTES;

enum ProxySocket {
    Tcp(TcpStream),
    Udp(UdpSocket),
}

/// An established non-blocking proxy socket ready to be registered with
/// [`NetProxyManager::insert_connected`]. Produced off the network thread via
/// [`connect_proxy_socket`].
pub struct ConnectedProxySocket(ProxySocket);

/// Validates `NET_OPEN` arguments without performing DNS or network I/O.
pub fn validate_net_open_params(
    proto: u16,
    host: &str,
    remote_port: u16,
    flags: u16,
) -> Result<(), u16> {
    if flags != 0
        || remote_port == 0
        || host.is_empty()
        || host.len() > THINS_MAX_HOST_BYTES
        || host.contains('\0')
        || (proto != THINS_NET_PROTO_TCP && proto != THINS_NET_PROTO_UDP)
    {
        return Err(THINS_ERR_BAD_PACKET);
    }
    Ok(())
}

/// Resolves `(host, remote_port)`, tries every resolved address, and returns
/// a non-blocking [`ConnectedProxySocket`]. Safe to run on a worker thread.
pub fn connect_proxy_socket(
    proto: u16,
    host: &str,
    remote_port: u16,
) -> Result<ConnectedProxySocket, u16> {
    let addrs: Vec<SocketAddr> = (host, remote_port)
        .to_socket_addrs()
        .map_err(|_| THINS_ERR_NOT_FOUND)?
        .collect();
    if addrs.is_empty() {
        return Err(THINS_ERR_NOT_FOUND);
    }

    let socket = match proto {
        THINS_NET_PROTO_TCP => {
            let mut connected = None;
            for addr in addrs {
                if let Ok(stream) = TcpStream::connect_timeout(&addr, NET_OPEN_CONNECT_TIMEOUT) {
                    stream
                        .set_nonblocking(true)
                        .map_err(|_| THINS_ERR_IO_ERROR)?;
                    connected = Some(ProxySocket::Tcp(stream));
                    break;
                }
            }
            connected.ok_or(THINS_ERR_IO_ERROR)?
        }
        THINS_NET_PROTO_UDP => {
            let mut connected = None;
            for addr in addrs {
                let bind_addr = if addr.is_ipv4() {
                    "0.0.0.0:0"
                } else {
                    "[::]:0"
                };
                if let Ok(udp) = UdpSocket::bind(bind_addr) {
                    if udp.connect(addr).is_ok() {
                        udp.set_nonblocking(true).map_err(|_| THINS_ERR_IO_ERROR)?;
                        connected = Some(ProxySocket::Udp(udp));
                        break;
                    }
                }
            }
            connected.ok_or(THINS_ERR_IO_ERROR)?
        }
        _ => return Err(THINS_ERR_BAD_PACKET),
    };

    Ok(ConnectedProxySocket(socket))
}

struct ProxySocketEntry {
    session_id: u16,
    socket: ProxySocket,
}

/// Manages session-scoped outbound TCP and UDP sockets opened via the network
/// proxy opcodes (`0x70..0x76`).
#[derive(Default)]
pub struct NetProxyManager {
    next_handle: u16,
    handles: HashMap<u16, ProxySocketEntry>,
}

impl NetProxyManager {
    pub fn new() -> Self {
        Self {
            next_handle: 1,
            handles: HashMap::new(),
        }
    }

    pub fn open_count_for_session(&self, session_id: u16) -> usize {
        self.handles
            .values()
            .filter(|entry| entry.session_id == session_id)
            .count()
    }

    /// Closes and drops all proxy sockets owned by `session_id`.
    pub fn close_all_for_session(&mut self, session_id: u16) {
        self.handles
            .retain(|_, entry| entry.session_id != session_id);
    }

    fn alloc_handle(&mut self) -> Result<u16, u16> {
        for _ in 0..u16::MAX {
            let h = if self.next_handle == 0 {
                1
            } else {
                self.next_handle
            };
            self.next_handle = h.wrapping_add(1);
            if !self.handles.contains_key(&h) {
                return Ok(h);
            }
        }
        Err(THINS_ERR_QUOTA_EXCEEDED)
    }

    /// Inserts an already-connected socket produced by [`connect_proxy_socket`],
    /// enforcing `max_open_sockets`.
    pub fn insert_connected(
        &mut self,
        session_id: u16,
        socket: ConnectedProxySocket,
        max_open_sockets: usize,
    ) -> Result<u16, u16> {
        if self.open_count_for_session(session_id) >= max_open_sockets {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }
        let handle = self.alloc_handle()?;
        self.handles.insert(
            handle,
            ProxySocketEntry {
                session_id,
                socket: socket.0,
            },
        );
        Ok(handle)
    }

    /// Opens a non-blocking TCP or connected UDP socket to `(host, remote_port)`
    /// owned by `session_id`, returning its session-scoped handle.
    pub fn open(
        &mut self,
        session_id: u16,
        proto: u16,
        host: &str,
        remote_port: u16,
        flags: u16,
        max_open_sockets: usize,
    ) -> Result<u16, u16> {
        validate_net_open_params(proto, host, remote_port, flags)?;
        if self.open_count_for_session(session_id) >= max_open_sockets {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }
        let socket = connect_proxy_socket(proto, host, remote_port)?;
        self.insert_connected(session_id, socket, max_open_sockets)
    }

    /// Closes a proxy socket handle owned by `session_id`.
    pub fn close(&mut self, session_id: u16, handle: u16) -> Result<(), u16> {
        match self.handles.get(&handle) {
            Some(entry) if entry.session_id == session_id => {
                self.handles.remove(&handle);
                Ok(())
            }
            _ => Err(THINS_ERR_BAD_HANDLE),
        }
    }

    /// Reads up to `max_bytes` (clamped to `THINS_NET_MAX_IO_BYTES`) from `handle`.
    /// Returns `(bytes, eof)`. A non-blocking `WouldBlock` returns empty bytes
    /// with `eof = false` so 16-bit clients can poll without stalling the server.
    pub fn read(
        &mut self,
        session_id: u16,
        handle: u16,
        max_bytes: u16,
    ) -> Result<(Vec<u8>, bool), u16> {
        let entry = self
            .handles
            .get_mut(&handle)
            .filter(|e| e.session_id == session_id)
            .ok_or(THINS_ERR_BAD_HANDLE)?;

        let cap = (max_bytes as usize).min(THINS_NET_MAX_IO_BYTES);
        if cap == 0 {
            return Ok((Vec::new(), false));
        }

        let mut buf = vec![0u8; cap];
        let res = match &mut entry.socket {
            ProxySocket::Tcp(stream) => match stream.read(&mut buf) {
                Ok(0) => return Ok((Vec::new(), true)),
                Ok(n) => Ok(n),
                Err(e) => Err(e),
            },
            ProxySocket::Udp(udp) => udp.recv(&mut buf),
        };

        match res {
            Ok(n) => {
                buf.truncate(n);
                Ok((buf, false))
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok((Vec::new(), false)),
            Err(_) => Err(THINS_ERR_IO_ERROR),
        }
    }

    /// Writes `data` to `handle`, returning the number of bytes written (`0` on `WouldBlock`).
    pub fn write(&mut self, session_id: u16, handle: u16, data: &[u8]) -> Result<u16, u16> {
        let entry = self
            .handles
            .get_mut(&handle)
            .filter(|e| e.session_id == session_id)
            .ok_or(THINS_ERR_BAD_HANDLE)?;

        if data.is_empty() {
            return Ok(0);
        }

        let res = match &mut entry.socket {
            ProxySocket::Tcp(stream) => stream.write(data),
            ProxySocket::Udp(udp) => udp.send(data),
        };

        match res {
            Ok(n) => Ok(n.min(u16::MAX as usize) as u16),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(0),
            Err(_) => Err(THINS_ERR_IO_ERROR),
        }
    }
}
