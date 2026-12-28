//! The network thread over a real loopback socket: requests are answered as they arrive
//! (not once per window frame), several reads can be in flight, and a retransmitted
//! request gets its original reply again.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use thinsrv::core::server::{spawn_network_thread, ServerCore};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::net::udp::UdpBridge;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{Cursor, Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_net_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Client {
    sock: UdpSocket,
    server: SocketAddr,
}

impl Client {
    fn send(&self, msg_type: u8, session_id: u16, seq: u16, payload: &[u8]) {
        let hdr = Header {
            version: THINS_PROTO_VER,
            msg_type,
            flags: 0,
            session_id,
            seq,
            payload_len: payload.len() as u16,
            status: THINS_OK,
        };
        self.sock
            .send_to(&hdr.encode(payload).unwrap(), self.server)
            .unwrap();
    }

    fn recv(&self) -> (Header, Vec<u8>) {
        let mut buf = vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES];
        let (len, _) = self.sock.recv_from(&mut buf).expect("no reply within 2 s");
        let (hdr, payload) = Header::decode(&buf[..len]).unwrap();
        (hdr, payload.to_vec())
    }

    fn call(&self, msg_type: u8, session_id: u16, seq: u16, payload: &[u8]) -> (Header, Vec<u8>) {
        self.send(msg_type, session_id, seq, payload);
        self.recv()
    }
}

#[test]
fn test_network_thread_serves_requests_as_they_arrive() {
    let root = unique_temp_dir("thread");
    let data: Vec<u8> = (0..65_536u32).map(|i| (i * 7 + 3) as u8).collect();
    std::fs::write(root.join("big.bin"), &data).unwrap();

    let mut policy_cfg = PolicyConfig::default();
    policy_cfg.enforce_allowlist = true;
    policy_cfg.allowed_ips.insert(Ipv4Addr::LOCALHOST);
    let mut server_cfg = ServerConfig::default();
    server_cfg.default_root_dir = root.clone();
    server_cfg.clients[0].root_dir = Some(root.clone());
    let fs = ClientFsManager::from_config(&server_cfg).unwrap();
    let udp = UdpBridge::bind("127.0.0.1:0").unwrap();
    let server = udp.local_addr().unwrap();
    let core = Arc::new(Mutex::new(ServerCore::new(
        PolicyGuard::new(policy_cfg),
        SessionStore::new(),
        fs,
        udp,
        "NetTest".to_string(),
        server.port(),
    )));

    let changes = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&changes);
    let net = spawn_network_thread(
        Arc::clone(&core),
        Box::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }),
    )
    .unwrap();

    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let client = Client { sock, server };

    // 1. Round trips don't wait for a window frame: 200 sessionless TIME_GETs, one at a
    //    time, take well under the 16 ms a frame-driven server needed for each.
    let started = Instant::now();
    for _ in 0..200 {
        let (hdr, _) = client.call(THINS_MSG_TIME_GET, 0, 1, &[]);
        assert_eq!(hdr.msg_type, THINS_MSG_TIME_GET_RESP);
    }
    let per_trip = started.elapsed() / 200;
    assert!(
        per_trip < Duration::from_millis(5),
        "round trip took {per_trip:?}"
    );

    // 2. A session, then a 64 KiB file read with 8 reads in flight at a time.
    let mut w = Writer::new(16);
    w.write_u16(0);
    w.write_u16(640);
    w.write_u16(480);
    w.write_u16(4);
    w.write_padded_bytes(b"Main");
    let (hdr, _) = client.call(THINS_MSG_SESSION_OPEN, 2, 1, &w.into_bytes());
    assert_eq!(hdr.msg_type, THINS_MSG_SESSION_OPEN_RESP);

    let mut w = Writer::new(16);
    w.write_u16(THINS_OPEN_READ);
    w.write_u16(7);
    w.write_padded_bytes(b"big.bin");
    let (hdr, payload) = client.call(THINS_MSG_FILE_OPEN, 2, 2, &w.into_bytes());
    assert_eq!(hdr.msg_type, THINS_MSG_FILE_OPEN_RESP);
    let handle = Cursor::new(&payload).read_u16().unwrap();

    const CHUNK: u32 = 1000;
    const WINDOW: u32 = 8;
    let read_payload = |offset: u32| {
        let mut w = Writer::new(8);
        w.write_u16(handle);
        w.write_u16(CHUNK as u16);
        w.write_u32_words(offset);
        w.into_bytes()
    };

    let mut got = vec![0u8; data.len()];
    let mut received = 0usize;
    let mut next_offset = 0u32;
    let mut seq = 10u16;
    let mut in_flight = 0;
    while received < data.len() {
        while in_flight < WINDOW && (next_offset as usize) < data.len() {
            client.send(THINS_MSG_FILE_READ, 2, seq, &read_payload(next_offset));
            seq += 1;
            next_offset += CHUNK;
            in_flight += 1;
        }
        let (hdr, payload) = client.recv();
        assert_eq!(hdr.msg_type, THINS_MSG_FILE_READ_RESP);
        in_flight -= 1;
        let mut c = Cursor::new(&payload);
        let _ = c.read_u16().unwrap();
        let len = c.read_u16().unwrap() as usize;
        let offset = c.read_u32_words().unwrap() as usize;
        let bytes = c.read_padded_bytes(len).unwrap();
        got[offset..offset + len].copy_from_slice(bytes);
        received += len;
    }
    assert_eq!(got, data);

    // 3. A retransmitted read (same seq) gets the same reply again.
    let (first, first_payload) = client.call(THINS_MSG_FILE_READ, 2, 500, &read_payload(0));
    let (again, again_payload) = client.call(THINS_MSG_FILE_READ, 2, 500, &read_payload(0));
    assert_eq!(first.seq, again.seq);
    assert_eq!(first_payload, again_payload);

    // 4. The window was told to redraw, and the thread stops cleanly.
    assert!(changes.load(Ordering::Relaxed) > 0);
    net.stop();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_async_net_open_does_not_block_other_requests() {
    let root = unique_temp_dir("async_net_open");

    let mut policy_cfg = PolicyConfig::default();
    policy_cfg.enforce_allowlist = true;
    policy_cfg.allowed_ips.insert(Ipv4Addr::LOCALHOST);
    let mut server_cfg = ServerConfig::default();
    server_cfg.default_root_dir = root.clone();
    server_cfg.clients[0].root_dir = Some(root.clone());
    let fs = ClientFsManager::from_config(&server_cfg).unwrap();
    let udp = UdpBridge::bind("127.0.0.1:0").unwrap();
    let server = udp.local_addr().unwrap();
    let core = Arc::new(Mutex::new(ServerCore::new(
        PolicyGuard::new(policy_cfg),
        SessionStore::new(),
        fs,
        udp,
        "NetOpenAsyncTest".to_string(),
        server.port(),
    )));
    let net = spawn_network_thread(Arc::clone(&core), Box::new(|| {})).unwrap();

    let sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    sock.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let client = Client { sock, server };

    // Open session 1.
    let mut open = Writer::new(16);
    open.write_u16(0);
    open.write_u16(640);
    open.write_u16(480);
    open.write_u16(4);
    open.write_padded_bytes(b"Main");
    let (hdr, _) = client.call(THINS_MSG_SESSION_OPEN, 1, 1, &open.into_bytes());
    assert_eq!(hdr.msg_type, THINS_MSG_SESSION_OPEN_RESP);

    // Send a NET_OPEN to an unknown host (runs off the network thread).
    let mut req = Writer::new(64);
    req.write_u16(THINS_NET_PROTO_TCP);
    req.write_u16(80);
    req.write_u16(0);
    let host = b"nonexistent.invalid.thinsrv.test";
    req.write_u16(host.len() as u16);
    req.write_padded_bytes(host);
    client.send(THINS_MSG_NET_OPEN, 1, 2, &req.into_bytes());

    // Immediately send a TIME_GET from another session/client; it must respond quickly.
    let t_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
    t_sock.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let other = Client {
        sock: t_sock,
        server,
    };
    let started = Instant::now();
    let (thdr, _) = other.call(THINS_MSG_TIME_GET, 0, 1, &[]);
    assert_eq!(thdr.msg_type, THINS_MSG_TIME_GET_RESP);
    assert!(
        started.elapsed() < Duration::from_millis(200),
        "TIME_GET stalled for {:?}",
        started.elapsed()
    );

    // The async NET_OPEN must finish with THINS_ERR_NOT_FOUND.
    let (nhdr, _) = client.recv();
    assert_eq!(nhdr.msg_type, THINS_MSG_ERROR);
    assert_eq!(nhdr.seq, 2);
    assert_eq!(nhdr.status, THINS_ERR_NOT_FOUND);

    // Now test a successful async NET_OPEN to a real loopback TCP listener.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let accept_thread = std::thread::spawn(move || {
        let _ = listener.accept();
    });
    let mut req = Writer::new(32);
    req.write_u16(THINS_NET_PROTO_TCP);
    req.write_u16(port);
    req.write_u16(0);
    let host = b"localhost";
    req.write_u16(host.len() as u16);
    req.write_padded_bytes(host);
    let (ok_hdr, ok_payload) = client.call(THINS_MSG_NET_OPEN, 1, 3, &req.into_bytes());
    assert_eq!(ok_hdr.msg_type, THINS_MSG_NET_OPEN_RESP);
    let handle = Cursor::new(&ok_payload).read_u16().unwrap();
    assert!(handle > 0);

    accept_thread.join().unwrap();
    net.stop();
    let _ = std::fs::remove_dir_all(&root);
}
