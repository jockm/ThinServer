use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use thinsrv::config::ServerConfig;
use std::collections::HashMap;
use thinsrv::core::router::{advertised_capabilities, ConsoleSessionState, PacketRouter};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::{Cursor, Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;
use thinsrv::ui::serial_console::{
    format_baud_rate, ConsoleTheme, SerialConsoleWindow, DEFAULT_SCROLLBACK_LIMIT, TERMINAL_ROWS,
};

fn unique_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("thinsrv_console_test_{tag}_{nanos}"));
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
fn test_serial_console_window_zoom_theme_and_tx_rx() {
    let mut win = SerialConsoleWindow::new("Test Console", 1);
    assert!(!win.attached);
    assert_eq!(win.theme, ConsoleTheme::Light);

    assert!(!win.on_console_tx(b"ignored"));
    assert!(win.drain_tx().is_empty());

    win.on_console_attach(true);
    assert!(win.attached);
    let sample = b"\x1b[2J\x1b[H\x1b[32mOK\x1b[0m \xE2\x9C\x93\r\nnext";
    win.on_console_rx(sample);
    assert_eq!(win.rx_bytes_total, sample.len() as u64);

    assert!(win.on_console_tx(b"help\r"));
    assert_eq!(win.tx_bytes_total, 5);
    assert_eq!(win.drain_tx(), vec![b"help\r".to_vec()]);
    assert!(win.drain_tx().is_empty());

    let initial_size = win.font_size;
    win.zoom_in();
    assert!(win.font_size > initial_size);
    win.zoom_out();
    assert_eq!(win.font_size, initial_size);

    win.theme = ConsoleTheme::Ocean;
    assert_eq!(
        win.theme.default_fg(),
        eframe::egui::Color32::from_rgb(255, 255, 255)
    );
    assert_eq!(
        win.theme.default_bg(),
        eframe::egui::Color32::from_rgb(40, 91, 191)
    );

    win.theme = ConsoleTheme::Dark;
    assert_eq!(
        win.theme.default_fg(),
        eframe::egui::Color32::from_rgb(255, 255, 255)
    );
    assert_eq!(
        win.theme.default_bg(),
        eframe::egui::Color32::from_rgb(0, 0, 0)
    );

    win.on_console_detach(Some("host closed"));
    assert!(!win.attached);
    assert!(!win.on_console_tx(b"after detach"));
}

#[test]
fn test_router_console_attach_tx_rx_and_detach() {
    let ip = Ipv4Addr::new(127, 0, 0, 1);
    let src = SocketAddrV4::new(ip, 6100);

    let mut policy = PolicyGuard::new(PolicyConfig::default());
    policy.allow_ip(ip);
    let mut sessions = SessionStore::new();
    let root = unique_temp_dir("router");

    let mut cfg = ServerConfig::default();
    cfg.default_root_dir = root.clone();
    cfg.clients[0].root_dir = Some(root.clone());
    let mut fs_mgr = ClientFsManager::from_config(&cfg).unwrap();

    let mut consoles: HashMap<u16, ConsoleSessionState> = HashMap::new();
    let mut router = PacketRouter::new(&mut policy, &mut sessions, &mut fs_mgr, &mut consoles);
    assert_ne!(advertised_capabilities() & THINS_CAP_CONSOLE, 0);

    let mut sw = Writer::new(16);
    sw.write_u16(0);
    sw.write_u16(800);
    sw.write_u16(600);
    sw.write_u16(7);
    sw.write_padded_bytes(b"Console");
    let (ohdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_SESSION_OPEN,
        0,
        5,
        1,
        &sw.into_bytes(),
        10,
    );
    assert_eq!(
        ohdr.msg_type,
        THINS_MSG_SESSION_OPEN_RESP,
        "SESSION_OPEN failed with status {}",
        ohdr.status
    );

    let msg = b"boot\r\n";
    let mut tw = Writer::new(12);
    tw.write_u16(msg.len() as u16);
    tw.write_u16(0);
    tw.write_padded_bytes(msg);
    let tx_payload = tw.into_bytes();

    let (err_hdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_CONSOLE_TX,
        0,
        5,
        2,
        &tx_payload,
        11,
    );
    assert_eq!(err_hdr.msg_type, THINS_MSG_ERROR);

    let mut aw = Writer::new(2);
    aw.write_u16(1);
    let (ahdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_CONSOLE_ATTACH,
        0,
        5,
        3,
        &aw.into_bytes(),
        12,
    );
    assert_eq!(ahdr.msg_type, THINS_MSG_ACK);

    let (thdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_CONSOLE_TX,
        0,
        5,
        4,
        &tx_payload,
        13,
    );
    assert_eq!(thdr.msg_type, THINS_MSG_ACK);

    let (attached, reset, chunks) = router.take_console_rx_for_ui(5);
    assert!(attached);
    assert!(reset);
    assert_eq!(chunks, vec![msg.to_vec()]);

    let (rxhdr, rxpay) = PacketRouter::encode_console_rx(5, 9, b"ls\r").unwrap();
    assert_eq!(rxhdr.msg_type, THINS_MSG_CONSOLE_RX);
    assert_eq!(rxhdr.session_id, 5);
    assert_ne!(rxhdr.flags & THINS_FLAG_ACK_REQ, 0);
    assert_eq!(rxpay.len(), 8);
    let mut c = Cursor::new(&rxpay);
    let dlen = c.read_u16().unwrap() as usize;
    let _res = c.read_u16().unwrap();
    let dbytes = c.read_padded_bytes(dlen).unwrap();
    assert_eq!(dbytes, b"ls\r");

    let (dhdr, _) = send_pkt(
        &mut router,
        src,
        THINS_MSG_CONSOLE_DETACH,
        0,
        5,
        5,
        &[],
        14,
    );
    assert_eq!(dhdr.msg_type, THINS_MSG_ACK);
    let (attached_after, _, _) = router.take_console_rx_for_ui(5);
    assert!(!attached_after);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn test_serial_console_scrollback_selection_and_clear_all() {
    let mut win = SerialConsoleWindow::new("Scrollback Test", 42);
    assert_eq!(win.scrollback_limit, DEFAULT_SCROLLBACK_LIMIT);
    win.scrollback_limit = 10;
    win.on_console_attach(true);

    // Emit more lines than TERMINAL_ROWS + scrollback_limit
    let total_lines = TERMINAL_ROWS + 15;
    for i in 0..total_lines {
        let line = format!("line-{i:02}\r\n");
        win.on_console_rx(line.as_bytes());
    }

    // Scrollback should be capped at 10
    assert_eq!(win.scrollback_len(), 10);
    assert_eq!(win.scroll_offset(), 0);

    // Scroll up into history and confirm view stays pinned when new output arrives
    win.set_scroll_offset(5);
    assert_eq!(win.scroll_offset(), 5);
    win.on_console_rx(b"extra\r\n");
    assert_eq!(win.scroll_offset(), 6);

    // Selection across scrollback + screen (reversed drag order)
    win.set_selection((6, 2), (0, 0));
    let selected = win.extract_selected_text().expect("selection expected");
    assert!(selected.contains("line-"));
    assert_eq!(selected.lines().count(), 3);

    // Sending TX snaps back to live bottom view
    assert!(win.on_console_tx(b"x"));
    assert_eq!(win.scroll_offset(), 0);

    // CSI 3J clears screen and scrollback
    win.on_console_rx(b"\x1b[3J");
    assert_eq!(win.scrollback_len(), 0);
    assert_eq!(win.scroll_offset(), 0);
    assert!(win.extract_selected_text().is_none());

    // Populate again and verify clear_all() clears screen, scrollback, and selection
    for i in 0..(TERMINAL_ROWS + 5) {
        win.on_console_rx(format!("row-{i}\r\n").as_bytes());
    }
    assert!(win.scrollback_len() > 0);
    win.set_selection((0, 0), (5, 0));
    assert!(win.extract_selected_text().is_some());

    win.clear_all();
    assert_eq!(win.scrollback_len(), 0);
    assert_eq!(win.scroll_offset(), 0);
    assert!(win.extract_selected_text().is_none());
    assert!(win.extract_visible_text().trim().is_empty());

    // Headless egui render sanity check (egui 0.38)
    let ctx = eframe::egui::Context::default();
    let mut open = true;
    let mut out = ctx.run_ui(eframe::egui::RawInput::default(), |ui| {
        win.show_window(ui.ctx(), &mut open);
    });
    out.textures_delta.clear();
    assert!(open);
}

#[test]
fn test_format_baud_rate() {
    assert_eq!(format_baud_rate(1_000_000), "1M");
    assert_eq!(format_baud_rate(1_500_000), "1.5M");
    assert_eq!(format_baud_rate(921_600), "921.6K");
    assert_eq!(format_baud_rate(115_200), "115.2K");
    assert_eq!(format_baud_rate(9_600), "9.6K");
    assert_eq!(format_baud_rate(100_000), "100K");
    assert_eq!(format_baud_rate(300), "300");
}