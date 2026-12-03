use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{SystemTime, UNIX_EPOCH};

use thinsrv::core::router::PacketRouter;
use thinsrv::config::ServerConfig;
use thinsrv::fs::sandbox::{ClientFsManager, FsSandbox, THINS_OPEN_CREATE, THINS_OPEN_READ, THINS_OPEN_WRITE};
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{
    decode_element_record, encode_element_record, Cursor, ElementRecord, Header, Writer,
};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;

fn temp_dir(name: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_test_{name}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn test_header_and_element_roundtrip() {
    let rec = ElementRecord {
        elem_id: 7,
        elem_type: THINS_TYPE_SLIDER,
        elem_flags: 0,
        layout_hint: THINS_HINT_NEW_ROW,
        val: 0x0001_002A,
        aux0: 0,
        aux1: 100,
        text: "Gain".to_string(),
    };

    let mut w = Writer::new(64);
    encode_element_record(&mut w, &rec).unwrap();
    let raw_elem = w.into_bytes();
    assert_eq!(raw_elem.len() % 2, 0);

    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_ELEM_UPSERT,
        flags: THINS_FLAG_ACK_REQ,
        session_id: 42,
        seq: 9,
        payload_len: raw_elem.len() as u16,
        status: THINS_OK,
    };

    let pkt = hdr.encode(&raw_elem).unwrap();
    let (decoded_hdr, decoded_payload) = Header::decode(&pkt).unwrap();
    assert_eq!(decoded_hdr, hdr);

    let mut c = Cursor::new(decoded_payload);
    let decoded_rec = decode_element_record(&mut c).unwrap();
    assert_eq!(decoded_rec, rec);
    assert_eq!(c.remaining(), 0);
}

#[test]
fn test_allowlist_and_session_lifecycle() {
    let root = temp_dir("session");
    let mut cfg = PolicyConfig::default();
    let allowed = Ipv4Addr::new(10, 0, 0, 5);
    let denied = Ipv4Addr::new(10, 0, 0, 99);
    cfg.allowed_ips.insert(allowed);

    let mut policy = PolicyGuard::new(cfg);
    let mut sessions = SessionStore::new();
    let mut cfg_with_root = ServerConfig::default();
    cfg_with_root.default_root_dir = root.clone();
    cfg_with_root.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&cfg_with_root).unwrap();

    let mut w = Writer::new(16);
    w.write_u16(0); // flags
    w.write_u16(640);
    w.write_u16(480);
    w.write_u16(4);
    w.write_padded_bytes(b"Core");
    let payload = w.into_bytes();

    let req = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_SESSION_OPEN,
        flags: 0,
        session_id: 3,
        seq: 1,
        payload_len: payload.len() as u16,
        status: 0,
    };
    let raw = req.encode(&payload).unwrap();

    // Unapproved IP rejected
    {
        let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr);
        let replies = router.handle_datagram(SocketAddrV4::new(denied, 5000), &raw, 100);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].header.status, THINS_ERR_UNAPPROVED_IP);
    }

    // Approved IP opens session 3
    {
        let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr);
        let replies = router.handle_datagram(SocketAddrV4::new(allowed, 5000), &raw, 100);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].header.msg_type, THINS_MSG_SESSION_OPEN_RESP);
        assert_eq!(replies[0].header.status, THINS_OK);
        assert!(sessions.sessions.contains_key(&3));
    }
}

#[test]
fn test_file_sandbox_and_paginated_list() {
    let root = temp_dir("files");
    let mut fs = FsSandbox::new(&root, false).unwrap();

    // Path traversal blocked
    assert_eq!(
        fs.open(1, "../escape.txt", THINS_OPEN_READ, 8),
        Err(THINS_ERR_ACCESS_DENIED)
    );

    // Create and write file
    let (h, _) = fs
        .open(
            1,
            "hello.txt",
            THINS_OPEN_READ | THINS_OPEN_WRITE | THINS_OPEN_CREATE,
            8,
        )
        .unwrap();
    let written = fs.write(1, h, 0, b"hello thin world").unwrap();
    assert_eq!(written, 16);
    fs.close(1, h).unwrap();

    // Create a second file for pagination check
    let (h2, _) = fs
        .open(1, "second.bin", THINS_OPEN_WRITE | THINS_OPEN_CREATE, 8)
        .unwrap();
    fs.write(1, h2, 0, b"1234").unwrap();
    fs.close(1, h2).unwrap();

    // Paginated list 1 entry at a time
    let page1 = fs.list_paginated(".", 0, 1, 0).unwrap();
    assert_eq!(page1.entry_count, 1);
    assert_eq!(page1.next_idx, 1);
    assert_ne!(page1.list_status, 0);

    let page2 = fs.list_paginated(".", page1.next_idx, 1, 0).unwrap();
    assert_eq!(page2.entry_count, 1);
    assert_eq!(page2.list_status, 0);
}
