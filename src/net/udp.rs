use std::net::SocketAddr;
use std::time::Duration;

use crate::proto::codec::{decode_server_hello_resp, ServerHelloResp};

#[derive(Debug, Clone)]
pub struct DiscoveredServer {
    pub addr: SocketAddrV4,
    pub info: ServerHelloResp,
}

impl UdpBridge {
    pub fn discover_servers(
        &self,
        broadcast_ip: Ipv4Addr,
        port: u16,
        wait_timeout: Duration,
    ) -> Result<Vec<DiscoveredServer>, std::io::Error> {
        let req_hdr = Header {
            version: THINS_PROTO_VER,
            msg_type: THINS_MSG_SERVER_HELLO,
            flags: 0,
            session_id: 0,
            seq: 1,
            payload_len: 0,
            status: THINS_OK,
        };
        let wire = req_hdr.encode(&[]).map_err(|e| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("encode err {e}"))
        })?;

        let target = SocketAddrV4::new(broadcast_ip, port);
        self.socket.send_to(&wire, SocketAddr::V4(target))?;

        let prev_timeout = self.socket.read_timeout()?;
        self.socket.set_read_timeout(Some(wait_timeout))?;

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
                                    if info.port != 0 { info.port } else { src.port() },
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
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    break;
                }
                Err(e) => {
                    let _ = self.socket.set_read_timeout(prev_timeout);
                    return Err(e);
                }
            }
        }

        let _ = self.socket.set_read_timeout(prev_timeout);
        Ok(found)
    }
}