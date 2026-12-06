use std::collections::HashMap;
use thinsrv::core::router::ConsoleSessionState;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use thinsrv::core::router::{advertised_capabilities, PacketRouter};
use thinsrv::fs::sandbox::{ClientFsManager, FsSandbox};
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{
    decode_element_record, decode_long_list_entry, decode_server_hello_resp, decode_time_get_resp,
    encode_element_record, Cursor, ElementRecord, Header, Writer,
};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_test_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn send_pkt(
    router: &mut PacketRouter<'_>,
    src: SocketAddrV4,
    msg_type: u8,
    flags: u16,
    session_id: u16,
    seq: u16,
    payload: &[u8],
    now_ms: u64,
) -> (Header, Vec<u8>) {
    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags,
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

#[test]
fn test_header_and_element_roundtrip() {
    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_DISPLAY_SET,
        flags: THINS_FLAG_ACK_REQ,
        session_id: 7,
        seq: 42,
        payload_len: 0,
        status: THINS_OK,
    };
    let elem = ElementRecord {
        elem_id: 1,
        elem_type: THINS_TYPE_BUTTON,
        elem_flags: 0,
        layout_hint: THINS_HINT_NEW_ROW,
        val: 0x1234_5678,
        aux0: 10,
        aux1: 20,
        text: "Odd".to_string(),
    };
    let mut w = Writer::new(32);
    encode_element_record(&mut w, &elem).unwrap();
    let payload = w.into_bytes();
    let wire = hdr.encode(&payload).unwrap();
    let (dhdr, dpay) = Header::decode(&wire).unwrap();
    assert_eq!(dhdr.session_id, 7);
    assert_eq!(dhdr.seq, 42);
    let mut c = Cursor::new(dpay);
    let delem = decode_element_record(&mut c).unwrap();
    assert_eq!(delem, elem);
}

#[test]
fn test_file_sandbox_and_paginated_list() {
    let root = unique_temp_dir("sandbox");
    let mut sb = FsSandbox::new(&root, false).unwrap();

    assert_eq!(
        sb.open(1, "../escape.txt", THINS_OPEN_READ, 8).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );

    let (h, _) = sb
        .open(1, "hello.txt", THINS_OPEN_READ | THINS_OPEN_WRITE | THINS_OPEN_CREATE, 8)
        .unwrap();
    assert_eq!(sb.write(1, h, 0, b"Hello Pano G2").unwrap(), 13);
    sb.close(1, h).unwrap();

    let page = sb.list_paginated(".", 0, 10, 0).unwrap();
    assert_eq!(page.entry_count, 1);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_allowlist_session_and_particleman_additions() {
    let allowed = Ipv4Addr::new(127, 0, 0, 1);
    let denied = Ipv4Addr::new(10, 99, 99, 99);

    let mut cfg = PolicyConfig::default();
    cfg.enforce_allowlist = true;
    cfg.allowed_ips.insert(allowed);

    let mut policy = PolicyGuard::new(cfg);
    let mut sessions = SessionStore::new();
    let root = unique_temp_dir("particleman");

    let mut cfg_with_root = ServerConfig::default();
    cfg_with_root.default_root_dir = root.clone();
    cfg_with_root.clients[0].root_dir = Some(root.clone());
    cfg_with_root.server_name = "TestNode".to_string();
    cfg_with_root.bind_addr = "0.0.0.0:9123".to_string();
    let mut fs_mgr = ClientFsManager::from_config(&cfg_with_root).unwrap();

    let src = SocketAddrV4::new(allowed, 5000);
    let denied_src = SocketAddrV4::new(denied, 5000);

    // 1. SERVER_HELLO discovery: unapproved IP gets no reply; approved IP gets SERVER_HELLO_RESP
    {
        let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
        let mut router = PacketRouter::with_server_info(
            &mut policy,
            &mut sessions,
            &mut fs_mgr,
            &cfg_with_root.server_name,
            cfg_with_root.advertise_port(),
            &mut consoles,
        );
        let hello_hdr = Header {
            version: THINS_PROTO_VER,
            msg_type: THINS_MSG_SERVER_HELLO,
            flags: 0,
            session_id: 0,
            seq: 1,
            payload_len: 0,
            status: THINS_OK,
        };
        let hello_raw = hello_hdr.encode(&[]).unwrap();
        assert!(router.handle_datagram(denied_src, &hello_raw, 10).is_empty());

        let (hhdr, hpay) = send_pkt(&mut router, src, THINS_MSG_SERVER_HELLO, 0, 0, 2, &[], 11);
        assert_eq!(hhdr.msg_type, THINS_MSG_SERVER_HELLO_RESP);
        let hinfo = decode_server_hello_resp(&hpay).unwrap();
        assert_eq!(hinfo.server_name, "TestNode");
        assert_eq!(hinfo.port, 9123);
        assert_eq!(hinfo.capabilities, advertised_capabilities());

        // 2. Sessionless TIME_GET
        let (thdr, tpay) = send_pkt(&mut router, src, THINS_MSG_TIME_GET, 0, 0, 3, &[], 12);
        assert_eq!(thdr.msg_type, THINS_MSG_TIME_GET_RESP);
        let tinfo = decode_time_get_resp(&tpay).unwrap();
        assert!(tinfo.secs_utc > 0);
    }

    // 3. Unapproved IP rejected on SESSION_OPEN
    let mut w = Writer::new(16);
    w.write_u16(0);
    w.write_u16(640);
    w.write_u16(480);
    w.write_u16(4);
    w.write_padded_bytes(b"Main");
    let open_pay = w.into_bytes();
    let open_hdr = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_SESSION_OPEN,
        flags: 0,
        session_id: 3,
        seq: 1,
        payload_len: open_pay.len() as u16,
        status: THINS_OK,
    };
    let open_raw = open_hdr.encode(&open_pay).unwrap();

    {
        let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles);
        let replies = router.handle_datagram(denied_src, &open_raw, 100);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].header.status, THINS_ERR_UNAPPROVED_IP);
    }

    // 4. Approved IP opens session 3 & session 4, checks capability bits, file ops & long names
    {
        let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles);
        let replies = router.handle_datagram(src, &open_raw, 100);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].header.msg_type, THINS_MSG_SESSION_OPEN_RESP);
        let mut c = Cursor::new(&replies[0].payload);
        let _ = c.read_u16().unwrap();
        let _ = c.read_u16().unwrap();
        let _ = c.read_u16().unwrap();
        assert_eq!(c.read_u16().unwrap(), advertised_capabilities());

        let _ = send_pkt(&mut router, src, THINS_MSG_SESSION_OPEN, 0, 4, 1, &open_pay, 101);

        // DIR_CREATE with THINS_DIR_PARENTS
        let mut dc = Writer::new(16);
        dc.write_u16(THINS_DIR_PARENTS);
        dc.write_u16(7);
        dc.write_padded_bytes(b"sub/dir");
        let (dchdr, _) = send_pkt(&mut router, src, THINS_MSG_DIR_CREATE, 0, 3, 2, &dc.into_bytes(), 102);
        assert_eq!(dchdr.msg_type, THINS_MSG_ACK);

        // Without THINS_DIR_PARENTS -> THINS_ERR_EXISTS
        let mut dc_dup = Writer::new(16);
        dc_dup.write_u16(0);
        dc_dup.write_u16(7);
        dc_dup.write_padded_bytes(b"sub/dir");
        let (dup_hdr, _) = send_pkt(&mut router, src, THINS_MSG_DIR_CREATE, 0, 3, 3, &dc_dup.into_bytes(), 103);
        assert_eq!(dup_hdr.status, THINS_ERR_EXISTS);

        // Open file in session 3; session 4 cannot delete or rename it (IN_USE)
        let mut fo = Writer::new(16);
        fo.write_u16(THINS_OPEN_READ | THINS_OPEN_WRITE | THINS_OPEN_CREATE);
        fo.write_u16(9);
        fo.write_padded_bytes(b"sub/a.txt");
        let (_, fopay) = send_pkt(&mut router, src, THINS_MSG_FILE_OPEN, 0, 3, 4, &fo.into_bytes(), 104);
        let handle = Cursor::new(&fopay).read_u16().unwrap();

        let mut del_in_use = Writer::new(16);
        del_in_use.write_u16(0);
        del_in_use.write_u16(9);
        del_in_use.write_padded_bytes(b"sub/a.txt");
        let (diu, _) = send_pkt(&mut router, src, THINS_MSG_FILE_DELETE, 0, 4, 2, &del_in_use.into_bytes(), 105);
        assert_eq!(diu.status, THINS_ERR_IN_USE);

        // Close handle -> rename succeeds
        let mut fc = Writer::new(2);
        fc.write_u16(handle);
        let _ = send_pkt(&mut router, src, THINS_MSG_FILE_CLOSE, 0, 3, 5, &fc.into_bytes(), 106);

        let mut ren = Writer::new(28);
        ren.write_u16(0);
        ren.write_u16(9);
        ren.write_u16(9);
        ren.write_u16(0);
        ren.write_padded_bytes(b"sub/a.txt");
        ren.write_padded_bytes(b"sub/b.txt");
        let (rhdr, _) = send_pkt(&mut router, src, THINS_MSG_FILE_RENAME, 0, 4, 3, &ren.into_bytes(), 107);
        assert_eq!(rhdr.msg_type, THINS_MSG_ACK);

        // FILE_SETMETA + FILE_STAT mtime
        let mut sm = Writer::new(24);
        sm.write_u16(THINS_META_MTIME);
        sm.write_u16(0);
        sm.write_u32_words(1_700_000_000);
        sm.write_u16(9);
        sm.write_padded_bytes(b"sub/b.txt");
        let (smhdr, _) = send_pkt(&mut router, src, THINS_MSG_FILE_SETMETA, 0, 3, 6, &sm.into_bytes(), 108);
        assert_eq!(smhdr.msg_type, THINS_MSG_ACK);

        let mut st = Writer::new(16);
        st.write_u16(9);
        st.write_padded_bytes(b"sub/b.txt");
        let (_, stpay) = send_pkt(&mut router, src, THINS_MSG_FILE_STAT, 0, 3, 7, &st.into_bytes(), 109);
        let mut stc = Cursor::new(&stpay);
        let _ = stc.read_u16().unwrap();
        let _ = stc.read_u16().unwrap();
        let _ = stc.read_u32_words().unwrap();
        assert_eq!(stc.read_u32_words().unwrap(), 1_700_000_000);

        // LONG_NAMES listing with 255-byte filename
        let long_name = "Z".repeat(THINS_MAX_NAME_BYTES);
        std::fs::write(root.join("sub").join(&long_name), b"data").unwrap();

        let mut lw = Writer::new(16);
        lw.write_u16(0);
        lw.write_u16(10);
        lw.write_u16(THINS_LIST_FLAG_LONG_NAMES);
        lw.write_u16(3);
        lw.write_padded_bytes(b"sub");
        let (_, lpay) = send_pkt(&mut router, src, THINS_MSG_FILE_LIST, 0, 3, 8, &lw.into_bytes(), 110);
        let mut lc = Cursor::new(&lpay);
        let _ = lc.read_u16().unwrap();
        let count = lc.read_u16().unwrap();
        let _ = lc.read_u16().unwrap();
        assert_eq!(count, 3);
        let mut found = false;
        for _ in 0..count {
            if decode_long_list_entry(&mut lc).unwrap().name == long_name {
                found = true;
            }
        }
        assert!(found);
    }

    let _ = std::fs::remove_dir_all(&root);
}