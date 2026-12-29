use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use thinsrv::core::router::{advertised_capabilities, ConsoleSessionState, PacketRouter};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;
use thinsrv::ui::code_editor::{
    crc32_ieee, decode_code_check_resp, decode_code_edit, decode_code_load, decode_code_mark,
    decode_code_state, decode_code_style, decode_code_view, encode_code_edit, encode_code_load,
    encode_code_mark, encode_code_state, encode_code_style, encode_code_view, CodeBuffer,
    CodeEditMsg, CodeLoadMsg, CodeMarkMsg, CodeStateMsg, CodeStyleMsg, CodeViewMsg, StyleRun,
};

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_code_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn test_crc32_ieee_standard_vector() {
    assert_eq!(crc32_ieee(b"123456789"), 0xCBF4_3926);
    assert_eq!(crc32_ieee(b""), 0x0000_0000);
}

#[test]
fn test_code_wire_roundtrips() {
    let load = CodeLoadMsg {
        tab_id: 1,
        elem_id: 42,
        generation: 3,
        total: 1000,
        offset: 500,
        data: b"fn main() {}\n".to_vec(),
    };
    let enc = encode_code_load(&load).unwrap();
    assert_eq!(decode_code_load(&enc).unwrap(), load);

    let edit = CodeEditMsg {
        tab_id: 1,
        elem_id: 42,
        generation: 3,
        edit_no: 7,
        base: 2,
        at: 10,
        removed: 3,
        data: b"hello".to_vec(),
        more: true,
    };
    let enc_e = encode_code_edit(&edit).unwrap();
    assert_eq!(decode_code_edit(&enc_e, THINS_FLAG_MORE).unwrap(), edit);
}

#[test]
fn test_out_of_order_load_232kb_and_viewport_slicing() {
    // Build a 6,567-line (~232 KB) synthetic source file.
    let mut big = String::new();
    for i in 0..6_567 {
        big.push_str(&format!("line {i:04}: const VALUE_{i:04} = {i};\n"));
    }
    assert!(big.len() > 200_000);

    let bytes = big.as_bytes();
    let total = bytes.len() as u32;
    let chunk_size = 900usize;
    let mut chunks: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut off = 0usize;
    while off < bytes.len() {
        let end = (off + chunk_size).min(bytes.len());
        chunks.push((off as u32, bytes[off..end].to_vec()));
        off = end;
    }

    let mut buf = CodeBuffer::new(1, 10);
    assert!(buf.is_typing_locked(0));

    // Deliver chunks in reverse order.
    for (idx, (offset, data)) in chunks.into_iter().rev().enumerate() {
        let done = buf
            .apply_load_chunk(
                &CodeLoadMsg {
                    tab_id: 1,
                    elem_id: 10,
                    generation: 1,
                    total,
                    offset,
                    data,
                },
                THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
            )
            .unwrap();
        if idx == 0 {
            assert!(!done);
            assert!(buf.is_typing_locked(0));
        }
    }

    assert!(buf.loaded);
    assert!(!buf.is_typing_locked(0));
    let check = buf.check_resp();
    assert_eq!(check.length, total);
    assert_eq!(check.crc, crc32_ieee(bytes));
    assert_eq!(buf.line_count(), 6_568); // 6,567 lines + trailing empty line after final \n

    let slice = buf.visible_lines(100, 3);
    assert_eq!(slice.len(), 3);
    assert_eq!(slice[0], "line 0100: const VALUE_0100 = 100;");
    assert_eq!(slice[2], "line 0102: const VALUE_0102 = 102;");
}

#[test]
fn test_edit_sync_conflict_ack_and_grouping() {
    let mut buf = CodeBuffer::new(1, 5);
    buf.apply_load_chunk(
        &CodeLoadMsg {
            tab_id: 1,
            elem_id: 5,
            generation: 1,
            total: 5,
            offset: 0,
            data: b"hello".to_vec(),
        },
        THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
    )
    .unwrap();

    // Emit 6 user edits; all 6 retained while unacked, at most 4 in flight.
    for i in 0..6 {
        let emitted = buf
            .apply_user_edit(
                buf.text.len() as u32,
                0,
                b"!",
                i * 10,
                THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
            )
            .unwrap();
        assert_eq!(emitted.len(), 1);
        assert_eq!(emitted[0].edit_no, (i + 1) as u32);
    }
    assert_eq!(buf.text, "hello!!!!!!");
    assert_eq!(buf.unacked_edits.len(), 6);
    assert_eq!(buf.edits_in_flight().count(), 4);

    // Ack through 4 leaves 5 and 6.
    buf.ack_edit(1, 4);
    assert_eq!(buf.unacked_edits.len(), 2);
    assert_eq!(buf.unacked_edits[0].edit_no, 5);

    // Stale client edit (base=0 != server_edit_no=6) rejected without mutating.
    let stale = CodeEditMsg {
        tab_id: 1,
        elem_id: 5,
        generation: 1,
        edit_no: 1,
        base: 0,
        at: 0,
        removed: 0,
        data: b"BAD".to_vec(),
        more: false,
    };
    assert_eq!(
        buf.apply_client_edit(&stale, 100, THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM),
        Err(THINS_ERR_CONFLICT)
    );
    assert_eq!(buf.text, "hello!!!!!!");

    // Out-of-order client edit 2 waits until edit 1 arrives, then both apply.
    let c2 = CodeEditMsg {
        tab_id: 1,
        elem_id: 5,
        generation: 1,
        edit_no: 2,
        base: 6,
        at: 3,
        removed: 0,
        data: b"world".to_vec(),
        more: false,
    };
    assert_eq!(
        buf.apply_client_edit(&c2, 100, THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM),
        Ok(0)
    );
    assert_eq!(buf.text, "hello!!!!!!");

    let c1 = CodeEditMsg {
        tab_id: 1,
        elem_id: 5,
        generation: 1,
        edit_no: 1,
        base: 6,
        at: 0,
        removed: 0,
        data: b"hi ".to_vec(),
        more: true, // locks typing until c2 completes group
    };
    assert_eq!(
        buf.apply_client_edit(&c1, 100, THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM),
        Ok(2)
    );
    assert_eq!(buf.text, "hi worldhello!!!!!!");
    assert!(!buf.is_typing_locked(100));

    // Large paste splits with THINS_FLAG_MORE.
    let big_paste = vec![b'x'; 2500];
    let split = buf
        .apply_user_edit(0, 0, &big_paste, 200, THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM)
        .unwrap();
    assert!(split.len() >= 3);
    assert!(split[0].more);
    assert!(!split.last().unwrap().more);
}

#[test]
fn test_router_code_load_edit_check_and_cap() {
    assert_ne!(advertised_capabilities() & THINS_CAP_CODE, 0);

    let root = unique_temp_dir("router");
    let allowed = Ipv4Addr::new(127, 0, 0, 1);
    let mut cfg = PolicyConfig::default();
    cfg.enforce_allowlist = true;
    cfg.allowed_ips.insert(allowed);
    let mut policy = PolicyGuard::new(cfg);
    let mut sessions = SessionStore::new();
    let mut server_cfg = ServerConfig::default();
    server_cfg.default_root_dir = root.clone();
    server_cfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&server_cfg).unwrap();
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles);
    let src = SocketAddrV4::new(allowed, 5000);

    let send = |r: &mut PacketRouter<'_>, msg_type: u8, seq: u16, payload: &[u8]| {
        let hdr = Header {
            version: THINS_PROTO_VER,
            msg_type,
            flags: 0,
            session_id: 1,
            seq,
            payload_len: payload.len() as u16,
            status: 0,
        };
        let raw = hdr.encode(payload).unwrap();
        let out = r.handle_datagram(src, &raw, 100);
        assert_eq!(out.len(), 1);
        (out[0].header.clone(), out[0].payload.clone())
    };

    let mut open = Writer::new(16);
    open.write_u16(0);
    open.write_u16(640);
    open.write_u16(480);
    open.write_u16(3);
    open.write_padded_bytes(b"IDE");
    let (h, _) = send(&mut router, THINS_MSG_SESSION_OPEN, 1, &open.into_bytes());
    assert_eq!(h.msg_type, THINS_MSG_SESSION_OPEN_RESP);

    let load_p = encode_code_load(&CodeLoadMsg {
        tab_id: 1,
        elem_id: 7,
        generation: 1,
        total: 6,
        offset: 0,
        data: b"abc\ndef".to_vec()[..6].to_vec(),
    })
    .unwrap();
    let (h, _) = send(&mut router, THINS_MSG_CODE_LOAD, 2, &load_p);
    assert_eq!(h.msg_type, THINS_MSG_ACK);

    let edit_p = encode_code_edit(&CodeEditMsg {
        tab_id: 1,
        elem_id: 7,
        generation: 1,
        edit_no: 1,
        base: 0,
        at: 6,
        removed: 0,
        data: b"f\n".to_vec(),
        more: false,
    })
    .unwrap();
    let (h, _) = send(&mut router, THINS_MSG_CODE_EDIT, 3, &edit_p);
    assert_eq!(h.msg_type, THINS_MSG_ACK);

    let mut chk = Writer::new(4);
    chk.write_u16(1);
    chk.write_u16(7);
    let (h, p) = send(&mut router, THINS_MSG_CODE_CHECK, 4, &chk.into_bytes());
    assert_eq!(h.msg_type, THINS_MSG_CODE_CHECK_RESP);
    let resp = decode_code_check_resp(&p).unwrap();
    assert_eq!(resp.client_edit_no, 1);
    assert_eq!(resp.length, 8);
    assert_eq!(resp.crc, crc32_ieee(b"abc\ndef\n"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_style_mark_view_state_sync() {
    let style_msg = CodeStyleMsg {
        tab_id: 1,
        elem_id: 2,
        generation: 1,
        edit_no: 5,
        first_line: 0,
        lines: vec![
            vec![StyleRun {
                start: 0,
                len: 2,
                style: 1,
            }],
            vec![StyleRun {
                start: 0,
                len: 4,
                style: 6,
            }],
        ],
    };
    assert_eq!(
        decode_code_style(&encode_code_style(&style_msg).unwrap()).unwrap(),
        style_msg
    );

    let mark_msg = CodeMarkMsg {
        tab_id: 1,
        elem_id: 2,
        generation: 1,
        kind: 1,
        edit_no: 0,
        lines: vec![1, 2],
    };
    assert_eq!(
        decode_code_mark(&encode_code_mark(&mark_msg).unwrap()).unwrap(),
        mark_msg
    );

    let view_msg = CodeViewMsg {
        tab_id: 1,
        elem_id: 2,
        generation: 1,
        flags: THINS_CODE_VIEW_FLAG_FOCUS,
        edit_no: 0,
        cursor: 999,
        anchor: 2,
    };
    assert_eq!(decode_code_view(&encode_code_view(&view_msg)).unwrap(), view_msg);

    let state_msg = CodeStateMsg {
        tab_id: 1,
        elem_id: 2,
        generation: 1,
        line_count: 3,
        edit_no: 4,
        top_line: 1,
        cursor: 2,
        anchor: 0,
    };
    assert_eq!(
        decode_code_state(&encode_code_state(&state_msg)).unwrap(),
        state_msg
    );

    // Load 3 lines: "aa\nbb\ncc"
    let mut buf = CodeBuffer::new(1, 2);
    buf.apply_load_chunk(
        &CodeLoadMsg {
            tab_id: 1,
            elem_id: 2,
            generation: 1,
            total: 8,
            offset: 0,
            data: b"aa\nbb\ncc".to_vec(),
        },
        THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
    )
    .unwrap();

    // Set initial mark on line 2 (0-indexed) and style on lines 0 and 2.
    buf.apply_mark(&CodeMarkMsg {
        tab_id: 1,
        elem_id: 2,
        generation: 1,
        kind: 1,
        edit_no: 0,
        lines: vec![2],
    })
    .unwrap();

    // User inserts a newline on line 0 (server_edit_no becomes 1):
    // line 0 is edited at edit_no=1; mark on line 2 shifts to line 3.
    buf.apply_user_edit(0, 0, b"X\n", 10, THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM)
        .unwrap();
    assert_eq!(buf.marks.get(&1), Some(&vec![3]));

    // Stale CODE_STYLE (edit_no=0) must NOT overwrite newly inserted line 0,
    // and maps old lines 0..=2 forward onto their shifted positions 1..=3 (Step 53).
    let updated = buf
        .apply_style(&CodeStyleMsg {
            tab_id: 1,
            elem_id: 2,
            generation: 1,
            edit_no: 0,
            first_line: 0,
            lines: vec![
                vec![StyleRun {
                    start: 0,
                    len: 1,
                    style: 1,
                }],
                vec![],
                vec![StyleRun {
                    start: 0,
                    len: 2,
                    style: 4,
                }],
            ],
        })
        .unwrap();
    assert_eq!(updated, 3);
    assert!(buf.style_lines[0].is_empty());
    assert_eq!(
        buf.style_lines[1],
        vec![StyleRun {
            start: 0,
            len: 1,
            style: 1
        }]
    );
    assert_eq!(
        buf.style_lines[3],
        vec![StyleRun {
            start: 0,
            len: 2,
            style: 4
        }]
    );

    // CODE_VIEW clamps cursor to buffer length and sets focus_requested.
    buf.apply_view(&view_msg).unwrap();
    assert_eq!(buf.cursor, buf.text.len() as u32);
    assert_eq!(buf.anchor, 2);
    assert!(buf.focus_requested);

    // CODE_STATE rate-limited to <= 10 Hz (100 ms interval) and suppressed when unchanged (Step 44).
    assert!(buf.take_state_if_due(100, 10).is_some());
    assert!(buf.take_state_if_due(150, 10).is_none());
    assert!(buf.take_state_if_due(200, 10).is_none());
    buf.cursor = 0;
    assert!(buf.take_state_if_due(200, 10).is_some());
}
