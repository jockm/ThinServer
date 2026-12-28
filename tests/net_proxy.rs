use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use thinsrv::core::router::{advertised_capabilities, ConsoleSessionState, PacketRouter};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::net::proxy::NetProxyManager;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{Cursor, Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_net_proxy_test_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn send_pkt(
    router: &mut PacketRouter<'_>,
    src: SocketAddrV4,
    msg_type: u8,
    session_id: u16,
    seq: u16,
    payload: &[u8],
    now_ms: u64,
) -> (Header, Vec<u8>) {
    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags: 0,
        session_id,
        seq,
        payload_len: payload.len() as u16,
        status: THINS_OK,
    };
    let raw = hdr.encode(payload).unwrap();
    let mut replies = router.handle_datagram(src, &raw, now_ms);
    assert_eq!(replies.len(), 1);
    let r = replies.remove(0);
    (r.header, r.payload)
}

fn open_session(
    router: &mut PacketRouter<'_>,
    src: SocketAddrV4,
    session_id: u16,
    seq: u16,
    now_ms: u64,
) {
    let mut sw = Writer::new(16);
    sw.write_u16(0);
    sw.write_u16(800);
    sw.write_u16(600);
    sw.write_u16(5);
    sw.write_padded_bytes(b"Proxy");
    let (ohdr, _) = send_pkt(
        router,
        src,
        THINS_MSG_SESSION_OPEN,
        session_id,
        seq,
        &sw.into_bytes(),
        now_ms,
    );
    assert_eq!(ohdr.msg_type, THINS_MSG_SESSION_OPEN_RESP);
}

fn encode_net_open(proto: u16, port: u16, flags: u16, host: &str) -> Vec<u8> {
    let mut w = Writer::new(8 + host.len() + 2);
    w.write_u16(proto);
    w.write_u16(port);
    w.write_u16(flags);
    w.write_u16(host.len() as u16);
    w.write_padded_bytes(host.as_bytes());
    w.into_bytes()
}

fn encode_net_write(handle: u16, data: &[u8]) -> Vec<u8> {
    let mut w = Writer::new(4 + data.len() + 2);
    w.write_u16(handle);
    w.write_u16(data.len() as u16);
    w.write_padded_bytes(data);
    w.into_bytes()
}

fn encode_net_read(handle: u16, max_bytes: u16) -> Vec<u8> {
    let mut w = Writer::new(4);
    w.write_u16(handle);
    w.write_u16(max_bytes);
    w.into_bytes()
}

#[test]
fn test_net_proxy_validation_and_capabilities() {
    assert_ne!(advertised_capabilities() & THINS_CAP_NET_PROXY, 0);

    let ip = Ipv4Addr::new(127, 0, 0, 1);
    let src = SocketAddrV4::new(ip, 6200);
    let mut policy = PolicyGuard::new(PolicyConfig::default());
    policy.allow_ip(ip);
    let mut sessions = SessionStore::new();
    let root = unique_temp_dir("validation");
    let mut cfg = ServerConfig::default();
    cfg.default_root_dir = root.clone();
    cfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&cfg).unwrap();
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut net_proxy = NetProxyManager::new();

    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles)
        .with_net_proxy(&mut net_proxy);

    // Requires an open session.
    let (hdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_NET_OPEN,
        1,
        1,
        &encode_net_open(THINS_NET_PROTO_TCP, 80, 0, "127.0.0.1"),
        10,
    );
    assert_eq!(hdr.msg_type, THINS_MSG_ERROR);
    assert_eq!(hdr.status, THINS_ERR_NO_SESSION);

    open_session(&mut router, src, 1, 2, 11);

    // Rejects nonzero flags, port 0, empty host, and unknown proto.
    for (seq, payload) in [
        (3, encode_net_open(THINS_NET_PROTO_TCP, 80, 1, "127.0.0.1")),
        (4, encode_net_open(THINS_NET_PROTO_TCP, 0, 0, "127.0.0.1")),
        (5, encode_net_open(THINS_NET_PROTO_TCP, 80, 0, "")),
        (6, encode_net_open(99, 80, 0, "127.0.0.1")),
    ] {
        let (ehdr, _) = send_pkt(&mut router, src, THINS_MSG_NET_OPEN, 1, seq, &payload, 12);
        assert_eq!(ehdr.msg_type, THINS_MSG_ERROR);
        assert_eq!(ehdr.status, THINS_ERR_BAD_PACKET);
    }

    // Unknown handle returns BAD_HANDLE.
    let (chdr, _) = send_pkt(&mut router, src, THINS_MSG_NET_CLOSE, 1, 7, &42u16.to_le_bytes(), 13);
    assert_eq!(chdr.msg_type, THINS_MSG_ERROR);
    assert_eq!(chdr.status, THINS_ERR_BAD_HANDLE);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_net_proxy_tcp_udp_isolation_and_quota() {
    // Spawn a local TCP server that echoes one message and closes.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let tcp_port = listener.local_addr().unwrap().port();
    let tcp_thread = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 64];
        let n = stream.read(&mut buf).unwrap();
        stream.write_all(&buf[..n]).unwrap();
        // Keep connection open briefly? No, drop closes it so client observes EOF.
    });

    // Spawn a local UDP echo server.
    let udp_srv = UdpSocket::bind("127.0.0.1:0").unwrap();
    let udp_port = udp_srv.local_addr().unwrap().port();
    let udp_thread = thread::spawn(move || {
        let mut buf = [0u8; 64];
        let (n, peer) = udp_srv.recv_from(&mut buf).unwrap();
        udp_srv.send_to(&buf[..n], peer).unwrap();
    });

    let ip = Ipv4Addr::new(127, 0, 0, 1);
    let src = SocketAddrV4::new(ip, 6201);
    let mut pcfg = PolicyConfig::default();
    pcfg.max_open_sockets_per_session = 2;
    let mut policy = PolicyGuard::new(pcfg);
    policy.allow_ip(ip);
    let mut sessions = SessionStore::new();
    let root = unique_temp_dir("tcp_udp");
    let mut cfg = ServerConfig::default();
    cfg.default_root_dir = root.clone();
    cfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&cfg).unwrap();
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut net_proxy = NetProxyManager::new();

    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles)
        .with_net_proxy(&mut net_proxy);

    open_session(&mut router, src, 1, 1, 100);
    open_session(&mut router, src, 2, 1, 101);

    // Open TCP handle on session 1.
    let (ohdr, opay) = send_pkt(
        &mut router,
        src,
        THINS_MSG_NET_OPEN,
        1,
        2,
        &encode_net_open(THINS_NET_PROTO_TCP, tcp_port, 0, "127.0.0.1"),
        102,
    );
    assert_eq!(ohdr.msg_type, THINS_MSG_NET_OPEN_RESP);
    let tcp_handle = Cursor::new(&opay).read_u16().unwrap();
    assert_ne!(tcp_handle, 0);

    // Session 2 cannot read or close session 1's handle.
    let (iso_hdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_NET_READ,
        2,
        2,
        &encode_net_read(tcp_handle, 64),
        103,
    );
    assert_eq!(iso_hdr.msg_type, THINS_MSG_ERROR);
    assert_eq!(iso_hdr.status, THINS_ERR_BAD_HANDLE);

    // Write over TCP.
    let (whdr, wpay) = send_pkt(
        &mut router,
        src,
        THINS_MSG_NET_WRITE,
        1,
        3,
        &encode_net_write(tcp_handle, b"ping-tcp"),
        104,
    );
    assert_eq!(whdr.msg_type, THINS_MSG_NET_WRITE_RESP);
    let mut wc = Cursor::new(&wpay);
    assert_eq!(wc.read_u16().unwrap(), tcp_handle);
    assert_eq!(wc.read_u16().unwrap(), 8);

    // Poll NET_READ until we receive the echoed bytes and then EOF.
    let mut received = Vec::new();
    let mut saw_eof = false;
    for i in 0..50 {
        let (rhdr, rpay) = send_pkt(
            &mut router,
            src,
            THINS_MSG_NET_READ,
            1,
            10 + i,
            &encode_net_read(tcp_handle, 64),
            105 + i as u64,
        );
        assert_eq!(rhdr.msg_type, THINS_MSG_NET_READ_RESP);
        let mut rc = Cursor::new(&rpay);
        assert_eq!(rc.read_u16().unwrap(), tcp_handle);
        let dlen = rc.read_u16().unwrap() as usize;
        if dlen > 0 {
            received.extend_from_slice(rc.read_padded_bytes(dlen).unwrap());
        }
        if (rhdr.flags & THINS_FLAG_EOF) != 0 {
            saw_eof = true;
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(received, b"ping-tcp");
    assert!(saw_eof);

    // Open UDP handle on session 1 (2nd socket, hits max_open_sockets_per_session=2).
    let (uhdr, upay) = send_pkt(
        &mut router,
        src,
        THINS_MSG_NET_OPEN,
        1,
        100,
        &encode_net_open(THINS_NET_PROTO_UDP, udp_port, 0, "127.0.0.1"),
        200,
    );
    assert_eq!(uhdr.msg_type, THINS_MSG_NET_OPEN_RESP);
    let udp_handle = Cursor::new(&upay).read_u16().unwrap();

    // 3rd socket on session 1 hits quota.
    let (qhdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_NET_OPEN,
        1,
        101,
        &encode_net_open(THINS_NET_PROTO_UDP, udp_port, 0, "127.0.0.1"),
        201,
    );
    assert_eq!(qhdr.msg_type, THINS_MSG_ERROR);
    assert_eq!(qhdr.status, THINS_ERR_QUOTA_EXCEEDED);

    // Write & read over UDP.
    let (uwhdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_NET_WRITE,
        1,
        102,
        &encode_net_write(udp_handle, b"ping-udp"),
        202,
    );
    assert_eq!(uwhdr.msg_type, THINS_MSG_NET_WRITE_RESP);

    let mut udp_received = Vec::new();
    for i in 0..50 {
        let (rhdr, rpay) = send_pkt(
            &mut router,
            src,
            THINS_MSG_NET_READ,
            1,
            110 + i,
            &encode_net_read(udp_handle, 64),
            203 + i as u64,
        );
        assert_eq!(rhdr.msg_type, THINS_MSG_NET_READ_RESP);
        let mut rc = Cursor::new(&rpay);
        assert_eq!(rc.read_u16().unwrap(), udp_handle);
        let dlen = rc.read_u16().unwrap() as usize;
        if dlen > 0 {
            udp_received.extend_from_slice(rc.read_padded_bytes(dlen).unwrap());
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(udp_received, b"ping-udp");

    // Closing session 1 cleans up all its proxy handles.
    let (clhdr, _) = send_pkt(&mut router, src, THINS_MSG_SESSION_CLOSE, 1, 200, &[], 300);
    assert_eq!(clhdr.msg_type, THINS_MSG_ACK);
    assert_eq!(router.net_proxy.as_ref().unwrap().open_count_for_session(1), 0);

    tcp_thread.join().unwrap();
    udp_thread.join().unwrap();
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_net_open_multi_addr_and_error_codes() {
    let mut proxy = NetProxyManager::new();

    // Unknown host must return THINS_ERR_NOT_FOUND (distinct from connection refused).
    assert_eq!(
        proxy.open(
            1,
            THINS_NET_PROTO_TCP,
            "nonexistent.invalid.thinsrv.test",
            80,
            0,
            4
        ),
        Err(THINS_ERR_NOT_FOUND)
    );

    // Grab an unused ephemeral port on 127.0.0.1 and drop the listener so connect is refused.
    let closed_port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    assert_eq!(
        proxy.open(1, THINS_NET_PROTO_TCP, "127.0.0.1", closed_port, 0, 4),
        Err(THINS_ERR_IO_ERROR)
    );

    // `localhost` must succeed even when it resolves to `::1` before `127.0.0.1`.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let accept_thread = thread::spawn(move || {
        let _ = listener.accept();
    });
    let h = proxy
        .open(1, THINS_NET_PROTO_TCP, "localhost", port, 0, 4)
        .expect("localhost should connect to 127.0.0.1 listener");
    proxy.close(1, h).unwrap();
    accept_thread.join().unwrap();
}
