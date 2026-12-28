//! Edge cases of the ParticleMan additions (delete, rename, mkdir, setmeta, long names),
//! read-only mode, sandbox escapes, session reopen, and duplicate handling.

use std::collections::HashMap;
use thinsrv::core::router::ConsoleSessionState;

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use thinsrv::core::router::PacketRouter;
use thinsrv::fs::sandbox::{ClientFsManager, FsSandbox};
use thinsrv::net::udp::{InboundCheck, UdpBridge, THINS_RECENT_SEQ_CAP};
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{decode_long_list_entry, Cursor, Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;

const RW_CREATE: u16 = THINS_OPEN_READ | THINS_OPEN_WRITE | THINS_OPEN_CREATE;

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_edge_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn header(msg_type: u8, session_id: u16, seq: u16) -> Header {
    Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags: 0,
        session_id,
        seq,
        payload_len: 0,
        status: THINS_OK,
    }
}

// ---------------------------------------------------------------------------
// Sandbox: delete
// ---------------------------------------------------------------------------

#[test]
fn test_delete_errors() {
    let root = unique_temp_dir("delete");
    let mut sb = FsSandbox::new(&root, false).unwrap();
    std::fs::create_dir_all(root.join("full")).unwrap();
    std::fs::write(root.join("full/f.txt"), b"x").unwrap();
    std::fs::create_dir_all(root.join("empty")).unwrap();
    std::fs::write(root.join("file.txt"), b"x").unwrap();

    assert_eq!(
        sb.delete("missing.txt", false).unwrap_err(),
        THINS_ERR_NOT_FOUND
    );
    assert_eq!(
        sb.delete("file.txt", true).unwrap_err(),
        THINS_ERR_WRONG_TYPE
    );
    assert_eq!(sb.delete("empty", false).unwrap_err(), THINS_ERR_WRONG_TYPE);
    assert_eq!(sb.delete("full", true).unwrap_err(), THINS_ERR_NOT_EMPTY);

    // The sandbox root and anything outside it can't be deleted.
    assert_eq!(sb.delete(".", true).unwrap_err(), THINS_ERR_ACCESS_DENIED);
    assert_eq!(
        sb.delete("../file.txt", false).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    assert_eq!(
        sb.delete("/etc/passwd", false).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );

    // A file open in any session can't be deleted, nor can a directory holding one.
    let (h, _) = sb.open(1, "full/f.txt", THINS_OPEN_READ, 8).unwrap();
    assert_eq!(
        sb.delete("full/f.txt", false).unwrap_err(),
        THINS_ERR_IN_USE
    );
    sb.close(1, h).unwrap();
    sb.delete("full/f.txt", false).unwrap();

    sb.delete("full", true).unwrap();
    sb.delete("empty", true).unwrap();
    sb.delete("file.txt", false).unwrap();
    assert!(!root.join("file.txt").exists());

    // A retried delete finds nothing: the client treats NOT_FOUND after a retry as success.
    assert_eq!(
        sb.delete("file.txt", false).unwrap_err(),
        THINS_ERR_NOT_FOUND
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// Sandbox: rename
// ---------------------------------------------------------------------------

#[test]
fn test_rename_errors() {
    let root = unique_temp_dir("rename");
    let mut sb = FsSandbox::new(&root, false).unwrap();
    std::fs::create_dir_all(root.join("d/inner")).unwrap();
    std::fs::write(root.join("d/inner/f.txt"), b"x").unwrap();
    std::fs::write(root.join("a.txt"), b"a").unwrap();
    std::fs::write(root.join("b.txt"), b"b").unwrap();

    assert_eq!(
        sb.rename("missing.txt", "z.txt", false).unwrap_err(),
        THINS_ERR_NOT_FOUND
    );
    assert_eq!(
        sb.rename("a.txt", "nodir/a.txt", false).unwrap_err(),
        THINS_ERR_NOT_FOUND
    );
    assert_eq!(
        sb.rename("a.txt", "b.txt", false).unwrap_err(),
        THINS_ERR_EXISTS
    );
    assert_eq!(sb.rename("a.txt", "d", true).unwrap_err(), THINS_ERR_EXISTS);
    assert_eq!(
        sb.rename("d", "d/inner/moved", false).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    assert_eq!(
        sb.rename("a.txt", "../a.txt", false).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    assert_eq!(
        sb.rename(".", "x", false).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );

    // Open files block renaming the file, its directory, and replacing it.
    let (h, _) = sb.open(2, "d/inner/f.txt", THINS_OPEN_READ, 8).unwrap();
    assert_eq!(
        sb.rename("d/inner/f.txt", "g.txt", false).unwrap_err(),
        THINS_ERR_IN_USE
    );
    assert_eq!(sb.rename("d", "e", false).unwrap_err(), THINS_ERR_IN_USE);
    sb.close(2, h).unwrap();
    let (h, _) = sb.open(2, "b.txt", THINS_OPEN_READ, 8).unwrap();
    assert_eq!(
        sb.rename("a.txt", "b.txt", true).unwrap_err(),
        THINS_ERR_IN_USE
    );
    sb.close(2, h).unwrap();

    // REPLACE replaces a file; a move into another directory works.
    sb.rename("a.txt", "b.txt", true).unwrap();
    assert_eq!(std::fs::read(root.join("b.txt")).unwrap(), b"a");
    sb.rename("b.txt", "d/b.txt", false).unwrap();
    assert!(root.join("d/b.txt").exists());
    sb.rename("d", "e", false).unwrap();
    assert!(root.join("e/inner/f.txt").exists());

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// Sandbox: make a directory
// ---------------------------------------------------------------------------

#[test]
fn test_create_dir_errors() {
    let root = unique_temp_dir("mkdir");
    let mut sb = FsSandbox::new(&root, false).unwrap();
    std::fs::write(root.join("file.txt"), b"x").unwrap();

    assert_eq!(
        sb.create_dir("a/b", false).unwrap_err(),
        THINS_ERR_NOT_FOUND
    );
    sb.create_dir("a/b", true).unwrap();
    assert!(root.join("a/b").is_dir());
    assert_eq!(sb.create_dir("a/b", false).unwrap_err(), THINS_ERR_EXISTS);
    sb.create_dir("a/b", true).unwrap(); // PARENTS: an existing directory is success
    assert_eq!(
        sb.create_dir("file.txt", false).unwrap_err(),
        THINS_ERR_WRONG_TYPE
    );
    assert_eq!(
        sb.create_dir("file.txt", true).unwrap_err(),
        THINS_ERR_WRONG_TYPE
    );
    assert_eq!(
        sb.create_dir("file.txt/sub", false).unwrap_err(),
        THINS_ERR_WRONG_TYPE
    );
    assert_eq!(
        sb.create_dir("../out", true).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    assert_eq!(
        sb.create_dir(".", true).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// Sandbox: set attributes and times
// ---------------------------------------------------------------------------

#[test]
fn test_set_meta() {
    let root = unique_temp_dir("setmeta");
    let mut sb = FsSandbox::new(&root, false).unwrap();
    std::fs::write(root.join("f.txt"), b"x").unwrap();
    std::fs::create_dir_all(root.join("d")).unwrap();

    assert_eq!(
        sb.set_meta("f.txt", 1 << 7, 0, 0).unwrap_err(),
        THINS_ERR_BAD_PACKET
    );
    assert_eq!(
        sb.set_meta("missing", THINS_META_ATTR, 0, 0).unwrap_err(),
        THINS_ERR_NOT_FOUND
    );
    assert_eq!(
        sb.set_meta("../f.txt", THINS_META_ATTR, 0, 0).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    // A directory's time can't be set (documented as ACCESS_DENIED).
    assert_eq!(
        sb.set_meta("d", THINS_META_MTIME, 0, 1_600_000_000)
            .unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );

    sb.set_meta("f.txt", THINS_META_MTIME, 0, 1_600_000_000)
        .unwrap();
    assert_eq!(sb.stat("f.txt").unwrap().mtime_secs, 1_600_000_000);

    sb.set_meta("f.txt", THINS_META_ATTR, THINS_ATTR_READONLY, 0)
        .unwrap();
    assert_ne!(
        sb.stat("f.txt").unwrap().attr_flags & THINS_ATTR_READONLY,
        0
    );
    sb.set_meta("f.txt", THINS_META_ATTR, 0, 0).unwrap();
    assert_eq!(
        sb.stat("f.txt").unwrap().attr_flags & THINS_ATTR_READONLY,
        0
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// Sandbox: read-only mode
// ---------------------------------------------------------------------------

#[test]
fn test_read_only_sandbox_refuses_changes() {
    let root = unique_temp_dir("readonly");
    std::fs::write(root.join("f.txt"), b"x").unwrap();
    std::fs::create_dir_all(root.join("d")).unwrap();
    let mut sb = FsSandbox::new(&root, true).unwrap();

    assert_eq!(
        sb.delete("f.txt", false).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    assert_eq!(sb.delete("d", true).unwrap_err(), THINS_ERR_ACCESS_DENIED);
    assert_eq!(
        sb.rename("f.txt", "g.txt", false).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    assert_eq!(
        sb.create_dir("new", true).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    assert_eq!(
        sb.set_meta("f.txt", THINS_META_ATTR, 0, 0).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );
    assert_eq!(
        sb.open(1, "f.txt", RW_CREATE, 8).unwrap_err(),
        THINS_ERR_ACCESS_DENIED
    );

    // Reading and listing still work, and every entry is marked read-only.
    let (h, _) = sb.open(1, "f.txt", THINS_OPEN_READ, 8).unwrap();
    sb.close(1, h).unwrap();
    let page = sb
        .list_paginated(".", 0, 10, THINS_LIST_FLAG_LONG_NAMES)
        .unwrap();
    assert_eq!(page.entry_count, 2);
    let mut c = Cursor::new(&page.encoded_entries);
    for _ in 0..page.entry_count {
        let e = decode_long_list_entry(&mut c).unwrap();
        assert_ne!(e.attr_flags & THINS_ATTR_READONLY, 0);
    }
    assert!(root.join("f.txt").exists());

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// Sandbox: long names, paging, and the old fixed format
// ---------------------------------------------------------------------------

#[test]
fn test_long_names_paging_and_fixed_format() {
    let root = unique_temp_dir("longnames");
    let sb = FsSandbox::new(&root, false).unwrap();

    // 12 names of the full 255 bytes: each long entry takes 10 + 256 bytes, so only a
    // few fit in one 1,024-byte payload and the listing must page.
    let mut expected = HashSet::new();
    for i in 0..12u8 {
        let mut name = String::from((b'a' + i) as char);
        name.push_str(&"N".repeat(THINS_MAX_NAME_BYTES - 1));
        std::fs::write(root.join(&name), b"").unwrap();
        expected.insert(name);
    }

    let mut seen = HashSet::new();
    let mut start = 0u16;
    let mut pages = 0;
    loop {
        let page = sb
            .list_paginated(".", start, 0, THINS_LIST_FLAG_LONG_NAMES)
            .unwrap();
        assert!(page.encoded_entries.len() + 6 <= THINS_MAX_PAYLOAD_BYTES);
        assert!(page.entry_count > 0);
        let mut c = Cursor::new(&page.encoded_entries);
        for _ in 0..page.entry_count {
            let e = decode_long_list_entry(&mut c).unwrap();
            assert_eq!(e.name.len(), THINS_MAX_NAME_BYTES);
            assert!(seen.insert(e.name));
        }
        pages += 1;
        if page.list_status & THINS_LIST_RESP_HAS_MORE == 0 {
            break;
        }
        assert_eq!(page.next_idx, start + page.entry_count);
        start = page.next_idx;
    }
    assert!(pages > 1);
    assert_eq!(seen, expected);

    // Without the flag: fixed 40-byte entries with names cut to 32 bytes, as before.
    let page = sb.list_paginated(".", 0, 5, 0).unwrap();
    assert_eq!(page.entry_count, 5);
    assert_eq!(page.encoded_entries.len(), 5 * THINS_LIST_ENTRY_BYTES);
    let first_name = &page.encoded_entries[8..8 + THINS_LIST_ENTRY_NAME_BYTES];
    assert_eq!(first_name[0], b'a');
    assert!(first_name[1..].iter().all(|&b| b == b'N'));

    // Unknown listing flags are refused, so a client can tell an old server.
    assert_eq!(
        sb.list_paginated(".", 0, 5, 1 << 9).unwrap_err(),
        THINS_ERR_BAD_PACKET
    );

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// Router: reopening a session closes its files; new messages need a session
// ---------------------------------------------------------------------------

fn send(
    router: &mut PacketRouter<'_>,
    src: SocketAddrV4,
    msg_type: u8,
    session_id: u16,
    seq: u16,
    payload: &[u8],
) -> (Header, Vec<u8>) {
    let mut hdr = header(msg_type, session_id, seq);
    hdr.payload_len = payload.len() as u16;
    let raw = hdr.encode(payload).unwrap();
    let mut replies = router.handle_datagram(src, &raw, 1000 + seq as u64);
    assert_eq!(replies.len(), 1);
    let r = replies.remove(0);
    (r.header, r.payload)
}

fn session_open_payload() -> Vec<u8> {
    let mut w = Writer::new(16);
    w.write_u16(0);
    w.write_u16(640);
    w.write_u16(480);
    w.write_u16(4);
    w.write_padded_bytes(b"Main");
    w.into_bytes()
}

fn path_payload(flags: u16, path: &[u8]) -> Vec<u8> {
    let mut w = Writer::new(8 + path.len());
    w.write_u16(flags);
    w.write_u16(path.len() as u16);
    w.write_padded_bytes(path);
    w.into_bytes()
}

#[test]
fn test_reopen_closes_files_and_session_required() {
    let allowed = Ipv4Addr::new(127, 0, 0, 1);
    let mut cfg = PolicyConfig::default();
    cfg.enforce_allowlist = true;
    cfg.allowed_ips.insert(allowed);
    let mut policy = PolicyGuard::new(cfg);
    let mut sessions = SessionStore::new();
    let root = unique_temp_dir("reopen");
    let mut server_cfg = ServerConfig::default();
    server_cfg.default_root_dir = root.clone();
    server_cfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&server_cfg).unwrap();
    let src = SocketAddrV4::new(allowed, 5000);
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles);

    // The new messages need an open session.
    let (h, _) = send(
        &mut router,
        src,
        THINS_MSG_FILE_DELETE,
        9,
        1,
        &path_payload(0, b"x"),
    );
    assert_eq!(h.msg_type, THINS_MSG_ERROR);
    assert_ne!(h.status, THINS_OK);

    // Session 3 opens a file, then the client "resets" and opens session 3 again.
    let open = session_open_payload();
    let (h, _) = send(&mut router, src, THINS_MSG_SESSION_OPEN, 3, 1, &open);
    assert_eq!(h.msg_type, THINS_MSG_SESSION_OPEN_RESP);
    let (h, _) = send(
        &mut router,
        src,
        THINS_MSG_FILE_OPEN,
        3,
        2,
        &path_payload(RW_CREATE, b"f.txt"),
    );
    assert_eq!(h.msg_type, THINS_MSG_FILE_OPEN_RESP);
    let (h, _) = send(
        &mut router,
        src,
        THINS_MSG_FILE_DELETE,
        3,
        3,
        &path_payload(0, b"f.txt"),
    );
    assert_eq!(h.status, THINS_ERR_IN_USE);

    let (h, _) = send(&mut router, src, THINS_MSG_SESSION_OPEN, 3, 1, &open);
    assert_eq!(h.msg_type, THINS_MSG_SESSION_OPEN_RESP);

    // The previous life's handle is gone, so the file can be deleted.
    let (h, _) = send(
        &mut router,
        src,
        THINS_MSG_FILE_DELETE,
        3,
        2,
        &path_payload(0, b"f.txt"),
    );
    assert_eq!(h.msg_type, THINS_MSG_ACK);
    assert!(!root.join("f.txt").exists());

    // Paths outside the sandbox are refused over the wire too.
    for (msg, payload) in [
        (THINS_MSG_FILE_DELETE, path_payload(0, b"../x")),
        (
            THINS_MSG_DIR_CREATE,
            path_payload(THINS_DIR_PARENTS, b"/tmp/x"),
        ),
    ] {
        let (h, _) = send(&mut router, src, msg, 3, 10 + msg as u16, &payload);
        assert_eq!(h.status, THINS_ERR_ACCESS_DENIED);
    }

    let _ = std::fs::remove_dir_all(&root);
}

// ---------------------------------------------------------------------------
// UDP bridge: duplicates, reopening, sessionless requests
// ---------------------------------------------------------------------------

fn bridge() -> UdpBridge {
    UdpBridge::bind("127.0.0.1:0").unwrap()
}

#[test]
fn test_duplicate_is_answered_with_the_cached_reply() {
    let mut udp = bridge();
    let src = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 50), 4000);
    let req = header(THINS_MSG_FILE_READ, 3, 5);

    assert_eq!(udp.check_inbound(src, &req), InboundCheck::Fresh);
    let reply = vec![1u8, 2, 3, 4];
    udp.remember_reply(src, &req, src, reply.clone());

    // The retry (same seq) isn't handled again, and gets the original reply.
    assert_eq!(
        udp.check_inbound(src, &req),
        InboundCheck::Duplicate(vec![(src, reply)])
    );
    assert!(!udp.record_and_check_fresh(src, &req));

    // The same seq from another session, or another address, is a different request.
    assert_eq!(
        udp.check_inbound(src, &header(THINS_MSG_FILE_READ, 4, 5)),
        InboundCheck::Fresh
    );
    let other = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 51), 4000);
    assert_eq!(udp.check_inbound(other, &req), InboundCheck::Fresh);
}

#[test]
fn test_session_open_starts_a_new_sequence_space() {
    let mut udp = bridge();
    let src = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 50), 4000);

    assert_eq!(
        udp.check_inbound(src, &header(THINS_MSG_SESSION_OPEN, 1, 1)),
        InboundCheck::Fresh
    );
    for seq in 2..=5 {
        assert_eq!(
            udp.check_inbound(src, &header(THINS_MSG_FILE_STAT, 1, seq)),
            InboundCheck::Fresh
        );
    }

    // The board resets and starts again from seq 1: its open and its next requests are new.
    assert_eq!(
        udp.check_inbound(src, &header(THINS_MSG_SESSION_OPEN, 1, 1)),
        InboundCheck::Fresh
    );
    for seq in 2..=5 {
        assert_eq!(
            udp.check_inbound(src, &header(THINS_MSG_FILE_STAT, 1, seq)),
            InboundCheck::Fresh
        );
    }
    // ...and within the new life, retries are still recognised.
    assert!(matches!(
        udp.check_inbound(src, &header(THINS_MSG_FILE_STAT, 1, 3)),
        InboundCheck::Duplicate(_)
    ));
}

#[test]
fn test_sessionless_requests_are_never_deduplicated() {
    let mut udp = bridge();
    let src = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 50), 4000);
    for _ in 0..3 {
        assert_eq!(
            udp.check_inbound(src, &header(THINS_MSG_TIME_GET, 0, 1)),
            InboundCheck::Fresh
        );
        assert_eq!(
            udp.check_inbound(src, &header(THINS_MSG_SERVER_HELLO, 0, 1)),
            InboundCheck::Fresh
        );
    }
}

#[test]
fn test_recent_window_is_bounded() {
    let mut udp = bridge();
    let src = SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 50), 4000);
    let cap = THINS_RECENT_SEQ_CAP as u16;
    for seq in 1..=cap + 1 {
        assert_eq!(
            udp.check_inbound(src, &header(THINS_MSG_FILE_STAT, 2, seq)),
            InboundCheck::Fresh
        );
    }
    // seq 1 has fallen out of the window; the last cap are still remembered.
    assert_eq!(
        udp.check_inbound(src, &header(THINS_MSG_FILE_STAT, 2, 1)),
        InboundCheck::Fresh
    );
    assert!(matches!(
        udp.check_inbound(src, &header(THINS_MSG_FILE_STAT, 2, cap + 1)),
        InboundCheck::Duplicate(_)
    ));
}

#[test]
fn test_ack_req_failure_sends_only_error() {
    let allowed = Ipv4Addr::new(127, 0, 0, 1);
    let mut cfg = PolicyConfig::default();
    cfg.enforce_allowlist = true;
    cfg.allowed_ips.insert(allowed);
    let mut policy = PolicyGuard::new(cfg);
    let mut sessions = SessionStore::new();
    let root = unique_temp_dir("ack_req_error");
    let mut server_cfg = ServerConfig::default();
    server_cfg.default_root_dir = root.clone();
    server_cfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&server_cfg).unwrap();
    let src = SocketAddrV4::new(allowed, 5000);
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles);

    let open = session_open_payload();
    let (h, _) = send(&mut router, src, THINS_MSG_SESSION_OPEN, 3, 1, &open);
    assert_eq!(h.msg_type, THINS_MSG_SESSION_OPEN_RESP);

    // Deleting a non-existent file with ACK_REQ must return ONLY ERROR, never ACK.
    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_FILE_DELETE,
        flags: THINS_FLAG_ACK_REQ,
        session_id: 3,
        seq: 2,
        payload_len: 0,
        status: 0,
    };
    let raw = hdr.encode(&path_payload(0, b"does_not_exist.txt")).unwrap();
    let out = router.handle_datagram(src, &raw, 100);
    assert_eq!(out.len(), 1, "expected only ERROR reply");
    assert_eq!(out[0].header.msg_type, THINS_MSG_ERROR);
    assert_eq!(out[0].header.status, THINS_ERR_NOT_FOUND);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_time_get_reports_host_timezone() {
    let allowed = Ipv4Addr::new(127, 0, 0, 1);
    let mut cfg = PolicyConfig::default();
    cfg.enforce_allowlist = true;
    cfg.allowed_ips.insert(allowed);
    let mut policy = PolicyGuard::new(cfg);
    let mut sessions = SessionStore::new();
    let root = unique_temp_dir("time_get_tz");
    let mut server_cfg = ServerConfig::default();
    server_cfg.default_root_dir = root.clone();
    server_cfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&server_cfg).unwrap();
    let src = SocketAddrV4::new(allowed, 5000);
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles);

    let (h, p) = send(&mut router, src, THINS_MSG_TIME_GET, 0, 1, &[]);
    assert_eq!(h.msg_type, THINS_MSG_TIME_GET_RESP);
    let resp = thinsrv::proto::codec::decode_time_get_resp(&p).unwrap();
    assert!(resp.secs_utc > 0);
    assert!(resp.tz_west <= 1);
    assert!(resp.tz_minutes <= 14 * 60);
    assert!(resp.dst <= 1);

    let _ = std::fs::remove_dir_all(&root);
}
