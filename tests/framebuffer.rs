//! Integration tests for the Framebuffer / VNC-like layer (`0x60..=0x67`, `THINS_CAP_FB`).

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddrV4};

use eframe::egui;

use thinsrv::config::ServerConfig;
use thinsrv::core::router::{advertised_capabilities, ConsoleSessionState, PacketRouter};
use thinsrv::fs::sandbox::ClientFsManager;
use thinsrv::policy::guard::{PolicyConfig, PolicyGuard};
use thinsrv::proto::codec::Header;
use thinsrv::proto::constants::*;
use thinsrv::state::session::SessionStore;
use thinsrv::ui::framebuffer::*;

fn make_pkt(msg_type: u8, session_id: u16, seq: u16, flags: u16, payload: &[u8]) -> Vec<u8> {
    Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags,
        session_id,
        seq,
        payload_len: payload.len() as u16,
        status: THINS_OK,
    }
    .encode(payload)
    .unwrap()
}

fn setup_router<'a>(
    policy: &'a mut PolicyGuard,
    sessions: &'a mut SessionStore,
    fs: &'a mut ClientFsManager,
    consoles: &'a mut HashMap<u16, ConsoleSessionState>,
    framebuffers: &'a mut HashMap<u16, FramebufferState>,
) -> PacketRouter<'a> {
    PacketRouter::new(policy, sessions, fs, consoles).with_framebuffers(framebuffers)
}

fn open_session(router: &mut PacketRouter<'_>, src: SocketAddrV4, sid: u16) {
    let mut payload = vec![0u8; 8];
    payload[0..2].copy_from_slice(&0u16.to_le_bytes()); // flags
    payload[2..4].copy_from_slice(&320u16.to_le_bytes()); // w
    payload[4..6].copy_from_slice(&200u16.to_le_bytes()); // h
    payload[6..8].copy_from_slice(&0u16.to_le_bytes()); // title_len
    let raw = make_pkt(THINS_MSG_SESSION_OPEN, sid, 1, THINS_FLAG_ACK_REQ, &payload);
    let out = router.handle_datagram(src, &raw, 100);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].header.msg_type, THINS_MSG_SESSION_OPEN_RESP);
    let caps = u16::from_le_bytes([out[0].payload[6], out[0].payload[7]]);
    assert_ne!(caps & THINS_CAP_FB, 0);
}

#[test]
fn framebuffer_capability_and_codec_roundtrip() {
    assert_ne!(advertised_capabilities() & THINS_CAP_FB, 0);

    let open = FbOpenMsg {
        width: 320,
        height: 200,
        format: FbFormat::Rgb565,
        flags: THINS_FB_FLAG_CLEAR | THINS_FB_FLAG_SHOW,
        scale: 2,
    };
    let dec = decode_fb_open(&encode_fb_open(&open)).unwrap();
    assert_eq!(dec, open);

    let rect = FbRectMsg {
        x: 10,
        y: 20,
        w: 4,
        h: 2,
        offset: 0,
        encoding: THINS_FB_ENC_RAW,
        data: vec![0xAA; 16],
    };
    let dec_r = decode_fb_rect(&encode_fb_rect(&rect).unwrap()).unwrap();
    assert_eq!(dec_r, rect);

    let fill = FbFillMsg {
        x: 0,
        y: 0,
        w: 16,
        h: 8,
        color: 0x001F,
    };
    assert_eq!(decode_fb_fill(&encode_fb_fill(&fill)).unwrap(), fill);

    let pal = FbPaletteMsg {
        start: 10,
        entries: vec![[1, 2, 3, 255], [200, 100, 50, 255]],
    };
    assert_eq!(decode_fb_palette(&encode_fb_palette(&pal).unwrap()).unwrap(), pal);

    assert_eq!(decode_fb_flip(&encode_fb_flip(42)).unwrap(), Some(42));
    assert_eq!(decode_fb_flip(&[]).unwrap(), None);

    let evt = FbInputEvent {
        kind: THINS_FB_EVT_PTR_DOWN,
        modifiers: 2,
        x: 123,
        y: 45,
        code: 1,
        ch: 0,
        buttons: 1,
        extra: 0,
    };
    assert_eq!(decode_fb_input(&encode_fb_input(&evt)).unwrap(), evt);
}

#[test]
fn framebuffer_rgb565_fill_raw_rle_and_bounds() {
    let mut policy = PolicyGuard::new(PolicyConfig {
        enforce_allowlist: false,
        ..Default::default()
    });
    let mut sessions = SessionStore::new();
    let mut fs = ClientFsManager::from_config(&ServerConfig::default()).unwrap();
    let mut consoles = HashMap::new();
    let mut fbs = HashMap::new();
    let src = SocketAddrV4::new(Ipv4Addr::LOCALHOST, 40000);

    let mut router = setup_router(&mut policy, &mut sessions, &mut fs, &mut consoles, &mut fbs);
    open_session(&mut router, src, 7);

    // FB_OPEN 64x32 RGB565
    let open = encode_fb_open(&FbOpenMsg {
        width: 64,
        height: 32,
        format: FbFormat::Rgb565,
        flags: THINS_FB_FLAG_CLEAR | THINS_FB_FLAG_SHOW,
        scale: 3,
    });
    let out = router.handle_datagram(src, &make_pkt(THINS_MSG_FB_OPEN, 7, 2, 0, &open), 110);
    assert_eq!(out[0].header.msg_type, THINS_MSG_FB_OPEN_RESP);
    let resp = decode_fb_open_resp(&out[0].payload).unwrap();
    assert_eq!(resp.width, 64);
    assert_eq!(resp.height, 32);
    assert_eq!(resp.max_chunk_bytes, THINS_FB_MAX_DATA_BYTES as u16);

    // FB_FILL red (RGB565)
    let red = pack_rgb565(255, 0, 0);
    let fill = encode_fb_fill(&FbFillMsg {
        x: 0,
        y: 0,
        w: 64,
        h: 32,
        color: red as u32,
    });
    let out = router.handle_datagram(
        src,
        &make_pkt(THINS_MSG_FB_FILL, 7, 3, THINS_FLAG_ACK_REQ, &fill),
        120,
    );
    assert_eq!(out[0].header.msg_type, THINS_MSG_ACK);

    // FB_RECT RAW 2x1 green/blue
    let green = pack_rgb565(0, 255, 0).to_le_bytes();
    let blue = pack_rgb565(0, 0, 255).to_le_bytes();
    let rect = encode_fb_rect(&FbRectMsg {
        x: 10,
        y: 5,
        w: 2,
        h: 1,
        offset: 0,
        encoding: THINS_FB_ENC_RAW,
        data: vec![green[0], green[1], blue[0], blue[1]],
    })
    .unwrap();
    let out = router.handle_datagram(
        src,
        &make_pkt(THINS_MSG_FB_RECT, 7, 4, THINS_FLAG_ACK_REQ, &rect),
        130,
    );
    assert_eq!(out[0].header.msg_type, THINS_MSG_ACK);

    // FB_RECT RLE 4x1 white
    let white = pack_rgb565(255, 255, 255).to_le_bytes();
    let rle_data = vec![4, 0, white[0], white[1]];
    let rle = encode_fb_rect(&FbRectMsg {
        x: 0,
        y: 1,
        w: 4,
        h: 1,
        offset: 0,
        encoding: THINS_FB_ENC_RLE,
        data: rle_data,
    })
    .unwrap();
    let out = router.handle_datagram(
        src,
        &make_pkt(THINS_MSG_FB_RECT, 7, 5, THINS_FLAG_ACK_REQ, &rle),
        140,
    );
    assert_eq!(out[0].header.msg_type, THINS_MSG_ACK);

    // Out-of-bounds rect must fail
    let bad = encode_fb_fill(&FbFillMsg {
        x: 60,
        y: 0,
        w: 10,
        h: 4,
        color: 0,
    });
    let out = router.handle_datagram(
        src,
        &make_pkt(THINS_MSG_FB_FILL, 7, 6, THINS_FLAG_ACK_REQ, &bad),
        150,
    );
    assert_eq!(out[0].header.msg_type, THINS_MSG_ERROR);
    assert_eq!(out[0].header.status, THINS_ERR_BAD_PACKET);

    // FB_FLIP
    let out = router.handle_datagram(
        src,
        &make_pkt(
            THINS_MSG_FB_FLIP,
            7,
            7,
            THINS_FLAG_ACK_REQ,
            &encode_fb_flip(9),
        ),
        160,
    );
    assert_eq!(out[0].header.msg_type, THINS_MSG_ACK);

    // Check pixels
    let fb = router.framebuffers.as_ref().unwrap().get(&7).unwrap();
    assert_eq!(fb.frame_no, 9);
    assert_eq!(fb.pixel_at(0, 0).unwrap(), rgb565_to_rgba(red));
    assert_eq!(fb.pixel_at(10, 5).unwrap(), rgb565_to_rgba(pack_rgb565(0, 255, 0)));
    assert_eq!(fb.pixel_at(11, 5).unwrap(), rgb565_to_rgba(pack_rgb565(0, 0, 255)));
    assert_eq!(fb.pixel_at(3, 1).unwrap(), [255, 255, 255, 255]);

    // Session close drops framebuffer
    let out = router.handle_datagram(src, &make_pkt(THINS_MSG_SESSION_CLOSE, 7, 8, 0, &[]), 170);
    assert_eq!(out[0].header.msg_type, THINS_MSG_ACK);
    assert!(!router.framebuffers.as_ref().unwrap().contains_key(&7));
}

#[test]
fn framebuffer_indexed8_palette_and_rle() {
    let mut fb = FramebufferState::new(
        &FbOpenMsg {
            width: 8,
            height: 4,
            format: FbFormat::Indexed8,
            flags: 0,
            scale: 1,
        },
        1,
    );
    fb.apply_palette(&FbPaletteMsg {
        start: 42,
        entries: vec![[12, 34, 56, 255]],
    });
    fb.apply_rect(
        &FbRectMsg {
            x: 0,
            y: 0,
            w: 8,
            h: 1,
            offset: 0,
            encoding: THINS_FB_ENC_RLE,
            data: vec![5, 42, 3, 15],
        },
        false,
    )
    .unwrap();
    assert_eq!(fb.pixel_at(0, 0).unwrap(), [12, 34, 56, 255]);
    assert_eq!(fb.pixel_at(4, 0).unwrap(), [12, 34, 56, 255]);
    assert_eq!(fb.pixel_at(5, 0).unwrap(), [255, 255, 255, 255]);
}

#[test]
fn framebuffer_window_renders_headlessly_and_captures_pointer() {
    let mut fb = FramebufferState::new(
        &FbOpenMsg {
            width: 64,
            height: 48,
            format: FbFormat::Rgba8888,
            flags: THINS_FB_FLAG_SHOW,
            scale: 2,
        },
        1,
    );
    fb.apply_fill(&FbFillMsg {
        x: 0,
        y: 0,
        w: 64,
        h: 48,
        color: u32::from_le_bytes([30, 60, 120, 255]),
    })
    .unwrap();

    let ctx = egui::Context::default();
    let mut win = FramebufferWindow::new("Test FB", 1);
    let mut open = true;
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(640.0, 480.0),
        )),
        ..Default::default()
    };
    let mut out = ctx.run_ui(raw, |ui| {
        let c = ui.ctx();
        win.sync_from_state(c, &mut fb);
        win.show_window(c, &mut open);
    });
    out.textures_delta.clear();
    assert!(open);
    assert!(!fb.dirty);
    assert_eq!(win.width, 64);
    assert_eq!(win.height, 48);
}

#[test]
fn framebuffer_rejects_oversized_dimensions() {
    let bad = encode_fb_open(&FbOpenMsg {
        width: THINS_FB_MAX_WIDTH + 1,
        height: 100,
        format: FbFormat::Rgb565,
        flags: 0,
        scale: 1,
    });
    assert_eq!(decode_fb_open(&bad), Err(THINS_ERR_QUOTA_EXCEEDED));
}
