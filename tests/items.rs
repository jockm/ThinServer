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
use thinsrv::ui::items::{
    decode_item_evt, decode_keys_set, decode_list_remove, decode_list_rows, decode_menu_set,
    encode_item_evt, encode_keys_set, encode_list_remove, encode_list_rows, encode_menu_set,
    is_reserved_shortcut, ItemEvtMsg, KeyShortcut, ListRemoveMsg, ListRow, ListRowsMsg, ListTree,
    MenuEntry, MenuSetMsg,
};

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_items_{tag}_{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn test_list_4096_rows_subtree_remove_and_preserve_selection() {
    let mut tree = ListTree::default();
    let mut prev = 0u32;
    let mut rows = Vec::with_capacity(THINS_LIST_MAX_ROWS);
    for id in 1..=THINS_LIST_MAX_ROWS as u32 {
        rows.push(ListRow {
            row_id: id,
            parent: 0,
            after: prev,
            flags: if id == 2000 { THINS_LIST_ROW_SELECTED } else { 0 },
            icon: 1,
            menu_no: 0,
            text: format!("row-{id}"),
        });
        prev = id;
    }
    tree.apply_rows(&ListRowsMsg {
        tab_id: 1,
        elem_id: 1,
        flags: THINS_LIST_FLAG_CLEAR_FIRST,
        rows,
    })
    .unwrap();
    tree.scroll_offset_px = 420.0;
    assert_eq!(tree.rows.len(), THINS_LIST_MAX_ROWS);
    assert_eq!(tree.selected_row, Some(2000));

    // Updating a row above the selection preserves selection and scroll offset.
    tree.apply_rows(&ListRowsMsg {
        tab_id: 1,
        elem_id: 1,
        flags: 0,
        rows: vec![ListRow {
            row_id: 10,
            parent: 0,
            after: 9,
            flags: THINS_LIST_ROW_BOLD,
            icon: 2,
            menu_no: 1,
            text: "updated-10".to_string(),
        }],
    })
    .unwrap();
    assert_eq!(tree.selected_row, Some(2000));
    assert_eq!(tree.scroll_offset_px, 420.0);

    // 4097th row exceeds quota.
    assert_eq!(
        tree.apply_rows(&ListRowsMsg {
            tab_id: 1,
            elem_id: 1,
            flags: 0,
            rows: vec![ListRow {
                row_id: 5000,
                parent: 0,
                after: 0,
                flags: 0,
                icon: 0,
                menu_no: 0,
                text: "overflow".to_string(),
            }],
        }),
        Err(THINS_ERR_QUOTA_EXCEEDED)
    );

    // Unknown parent/after returns THINS_ERR_BAD_ID.
    let mut small = ListTree::default();
    assert_eq!(
        small.apply_rows(&ListRowsMsg {
            tab_id: 1,
            elem_id: 1,
            flags: 0,
            rows: vec![ListRow {
                row_id: 1,
                parent: 999,
                after: 0,
                flags: 0,
                icon: 0,
                menu_no: 0,
                text: "orphan".to_string(),
            }],
        }),
        Err(THINS_ERR_BAD_ID)
    );

    // Subtree removal removes parent and all descendants.
    small
        .apply_rows(&ListRowsMsg {
            tab_id: 1,
            elem_id: 1,
            flags: 0,
            rows: vec![
                ListRow {
                    row_id: 1,
                    parent: 0,
                    after: 0,
                    flags: THINS_LIST_ROW_HAS_CHILDREN | THINS_LIST_ROW_EXPANDED,
                    icon: 2,
                    menu_no: 0,
                    text: "dir".to_string(),
                },
                ListRow {
                    row_id: 2,
                    parent: 1,
                    after: 0,
                    flags: 0,
                    icon: 1,
                    menu_no: 0,
                    text: "child".to_string(),
                },
            ],
        })
        .unwrap();
    assert_eq!(small.visible_rows(), vec![(1, 0), (2, 1)]);
    small.remove_subtrees(&[1]);
    assert!(small.rows.is_empty());
}

#[test]
fn test_items_wire_roundtrips_and_reserved_shortcuts() {
    let lr = ListRowsMsg {
        tab_id: 1,
        elem_id: 2,
        flags: THINS_LIST_FLAG_CLEAR_FIRST,
        rows: vec![ListRow {
            row_id: 7,
            parent: 0,
            after: 0,
            flags: THINS_LIST_ROW_BOLD,
            icon: 1,
            menu_no: 2,
            text: "main.rs".to_string(),
        }],
    };
    assert_eq!(decode_list_rows(&encode_list_rows(&lr).unwrap()).unwrap(), lr);

    let lrm = ListRemoveMsg {
        tab_id: 1,
        elem_id: 2,
        row_ids: vec![7, 8],
    };
    assert_eq!(
        decode_list_remove(&encode_list_remove(&lrm).unwrap()).unwrap(),
        lrm
    );

    let menu = MenuSetMsg {
        tab_id: 1,
        elem_id: 2,
        menu_no: 1,
        entries: vec![MenuEntry {
            entry_id: 10,
            flags: 0,
            text: "Open".to_string(),
        }],
    };
    assert_eq!(decode_menu_set(&encode_menu_set(&menu).unwrap()).unwrap(), menu);

    let evt = ItemEvtMsg {
        tab_id: 1,
        elem_id: 2,
        kind: THINS_ITEM_EVT_OPEN,
        entry_id: 0,
        item: 7,
    };
    assert_eq!(decode_item_evt(&encode_item_evt(&evt)).unwrap(), evt);

    let shortcuts = vec![
        KeyShortcut {
            key_id: 1,
            modifiers: 1,
            key: b'S' as u16,
        },
        KeyShortcut {
            key_id: 2,
            modifiers: 1,
            key: b'C' as u16, // reserved copy
        },
    ];
    assert!(!is_reserved_shortcut(&shortcuts[0]));
    assert!(is_reserved_shortcut(&shortcuts[1]));
    assert_eq!(
        decode_keys_set(&encode_keys_set(&shortcuts).unwrap()).unwrap(),
        shortcuts
    );
}

#[test]
fn test_router_items_cap_and_handlers() {
    assert_ne!(advertised_capabilities() & THINS_CAP_ITEMS, 0);

    let root = unique_temp_dir("router");
    let allowed = Ipv4Addr::new(127, 0, 0, 1);
    let mut pcfg = PolicyConfig::default();
    pcfg.enforce_allowlist = true;
    pcfg.allowed_ips.insert(allowed);
    let mut pol = PolicyGuard::new(pcfg);
    let mut sessions = SessionStore::new();
    let mut scfg = ServerConfig::default();
    scfg.default_root_dir = root.clone();
    scfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&scfg).unwrap();
    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut pol, &mut sessions, &mut fs_mgr, &mut consoles);
    let src = SocketAddrV4::new(allowed, 5000);

    let send = |r: &mut PacketRouter<'_>, msg_type: u8, seq: u16, payload: &[u8]| {
        let h = Header {
            version: THINS_PROTO_VER,
            msg_type,
            flags: 0,
            session_id: 1,
            seq,
            payload_len: payload.len() as u16,
            status: 0,
        };
        let out = r.handle_datagram(src, &h.encode(payload).unwrap(), 10);
        assert_eq!(out[0].header.msg_type, THINS_MSG_ACK);
    };

    let mut open = Writer::new(16);
    open.write_u16(0);
    open.write_u16(640);
    open.write_u16(480);
    open.write_u16(3);
    open.write_padded_bytes(b"IDE");
    let oh = Header {
        version: THINS_PROTO_VER,
        msg_type: THINS_MSG_SESSION_OPEN,
        flags: 0,
        session_id: 1,
        seq: 1,
        payload_len: 0,
        status: 0,
    };
    let _ = router.handle_datagram(src, &oh.encode(&open.into_bytes()).unwrap(), 10);

    let keys_p = encode_keys_set(&[
        KeyShortcut {
            key_id: 1,
            modifiers: 1,
            key: b'S' as u16,
        },
        KeyShortcut {
            key_id: 2,
            modifiers: 1,
            key: b'V' as u16, // reserved paste, must be dropped
        },
    ])
    .unwrap();
    send(&mut router, THINS_MSG_KEYS_SET, 2, &keys_p);

    let menu_p = encode_menu_set(&MenuSetMsg {
        tab_id: 1,
        elem_id: 2,
        menu_no: 1,
        entries: vec![MenuEntry {
            entry_id: 5,
            flags: 0,
            text: "Build".to_string(),
        }],
    })
    .unwrap();
    send(&mut router, THINS_MSG_MENU_SET, 3, &menu_p);

    assert_eq!(sessions.sessions[&1].shortcuts.len(), 1);
    assert_eq!(sessions.sessions[&1].shortcuts[0].key_id, 1);
    assert!(sessions.sessions[&1].menus.get(1, 2, 1).is_some());

    let _ = std::fs::remove_dir_all(&root);
}
