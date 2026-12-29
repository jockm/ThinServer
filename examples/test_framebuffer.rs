//! Interactive example client for the ThinServer Framebuffer layer (`0x60..=0x67`).
//!
//! Opens a 320x200 `RGB565` framebuffer (2x scaled), draws animated color bars
//! and a bouncing sprite, and echoes incoming `THINS_MSG_FB_INPUT` events.
//!
//! Usage:
//!   cargo run --example test_framebuffer -- [server_addr:port]

use std::net::UdpSocket;
use std::time::{Duration, Instant};

use thinsrv::proto::codec::Header;
use thinsrv::proto::constants::*;
use thinsrv::ui::framebuffer::*;

const W: u16 = 320;
const H: u16 = 200;
const SID: u16 = 42;

fn send_pkt(sock: &UdpSocket, msg_type: u8, seq: u16, flags: u16, payload: &[u8]) {
    let raw = Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags,
        session_id: SID,
        seq,
        payload_len: payload.len() as u16,
        status: THINS_OK,
    }
    .encode(payload)
    .expect("encode packet");
    sock.send(&raw).expect("udp send");
}

fn recv_drain(sock: &UdpSocket, cursor: &mut (i32, i32), quit: &mut bool) {
    let mut buf = [0u8; 2048];
    while let Ok(n) = sock.recv(&mut buf) {
        if let Ok((hdr, payload)) = Header::decode(&buf[..n]) {
            match hdr.msg_type {
                THINS_MSG_FB_INPUT => {
                    if let Ok(evt) = decode_fb_input(payload) {
                        match evt.kind {
                            THINS_FB_EVT_PTR_MOVE | THINS_FB_EVT_PTR_DOWN => {
                                *cursor = (evt.x as i32, evt.y as i32);
                                if evt.kind == THINS_FB_EVT_PTR_DOWN {
                                    println!("FB pointer down at ({}, {}) btn={}", evt.x, evt.y, evt.code);
                                }
                            }
                            THINS_FB_EVT_KEY_DOWN => {
                                println!("FB key down code={} ch={} mods={}", evt.code, evt.ch, evt.modifiers);
                                if evt.code == 269 {
                                    *quit = true;
                                }
                            }
                            THINS_FB_EVT_CLOSE => {
                                println!("FB window closed by user");
                                *quit = true;
                            }
                            _ => {}
                        }
                    }
                }
                THINS_MSG_ERROR => {
                    eprintln!("Server error status={} seq={}", hdr.status, hdr.seq);
                }
                _ => {}
            }
        }
    }
}

fn main() {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:9000".to_string());
    let sock = UdpSocket::bind("0.0.0.0:0").expect("bind local udp");
    sock.connect(&addr).expect("connect server");
    sock.set_nonblocking(true).expect("set nonblocking");

    let mut seq = 1u16;
    let mut next_seq = || {
        let s = seq;
        seq = seq.wrapping_add(1).max(1);
        s
    };

    // SESSION_OPEN
    let title = b"Framebuffer Demo";
    let mut open_sess = Vec::new();
    open_sess.extend_from_slice(&THINS_SESS_FLAG_ALLOW_TAKEOVER.to_le_bytes());
    open_sess.extend_from_slice(&720u16.to_le_bytes());
    open_sess.extend_from_slice(&480u16.to_le_bytes());
    open_sess.extend_from_slice(&(title.len() as u16).to_le_bytes());
    open_sess.extend_from_slice(title);
    send_pkt(&sock, THINS_MSG_SESSION_OPEN, next_seq(), THINS_FLAG_ACK_REQ, &open_sess);
    std::thread::sleep(Duration::from_millis(50));

    // FB_OPEN 320x200 RGB565, scale 2x, show immediately
    let fb_open = encode_fb_open(&FbOpenMsg {
        width: W,
        height: H,
        format: FbFormat::Rgb565,
        flags: THINS_FB_FLAG_CLEAR | THINS_FB_FLAG_SHOW,
        scale: 2,
    });
    send_pkt(&sock, THINS_MSG_FB_OPEN, next_seq(), THINS_FLAG_ACK_REQ, &fb_open);
    std::thread::sleep(Duration::from_millis(50));

    // Draw initial gradient background in scanline chunks (RAW RGB565).
    for y in 0..H {
        let mut row = Vec::with_capacity(W as usize * 2);
        for x in 0..W {
            let r = (x as u32 * 255 / W as u32) as u8;
            let g = (y as u32 * 255 / H as u32) as u8;
            let b = 96u8;
            row.extend_from_slice(&pack_rgb565(r, g, b).to_le_bytes());
        }
        let rect = encode_fb_rect(&FbRectMsg {
            x: 0,
            y,
            w: W,
            h: 1,
            offset: 0,
            encoding: THINS_FB_ENC_RAW,
            data: row,
        })
        .expect("encode row");
        let flags = if y + 1 < H { THINS_FLAG_MORE } else { 0 };
        send_pkt(&sock, THINS_MSG_FB_RECT, next_seq(), flags, &rect);
    }
    send_pkt(&sock, THINS_MSG_FB_FLIP, next_seq(), 0, &encode_fb_flip(0));

    println!("Connected to {addr} — streaming animated 320x200 RGB565 framebuffer (Esc or close window to quit)");

    let mut bx = 40i32;
    let mut by = 40i32;
    let mut vx = 3i32;
    let mut vy = 2i32;
    let mut prev_box = (bx, by);
    let mut cursor = (160i32, 100i32);
    let mut quit = false;
    let mut frame = 1u32;
    let start = Instant::now();

    while !quit && start.elapsed() < Duration::from_secs(120) {
        recv_drain(&sock, &mut cursor, &mut quit);

        // Erase old box with dark navy fill
        let erase = encode_fb_fill(&FbFillMsg {
            x: prev_box.0.max(0) as u16,
            y: prev_box.1.max(0) as u16,
            w: 16,
            h: 16,
            color: pack_rgb565(20, 30, 80) as u32,
        });
        send_pkt(&sock, THINS_MSG_FB_FILL, next_seq(), THINS_FLAG_MORE, &erase);

        bx += vx;
        by += vy;
        if bx <= 0 || bx + 16 >= W as i32 {
            vx = -vx;
            bx = bx.clamp(0, W as i32 - 16);
        }
        if by <= 0 || by + 16 >= H as i32 {
            vy = -vy;
            by = by.clamp(0, H as i32 - 16);
        }
        prev_box = (bx, by);

        // Draw bright bouncing box
        let color = pack_rgb565(
            ((frame * 5) & 0xFF) as u8,
            220,
            (255u32.saturating_sub((frame * 3) & 0xFF)) as u8,
        );
        let draw = encode_fb_fill(&FbFillMsg {
            x: bx as u16,
            y: by as u16,
            w: 16,
            h: 16,
            color: color as u32,
        });
        send_pkt(&sock, THINS_MSG_FB_FILL, next_seq(), THINS_FLAG_MORE, &draw);

        // Draw tiny cursor crosshair dot
        let cx = cursor.0.clamp(0, W as i32 - 4) as u16;
        let cy = cursor.1.clamp(0, H as i32 - 4) as u16;
        let dot = encode_fb_fill(&FbFillMsg {
            x: cx,
            y: cy,
            w: 4,
            h: 4,
            color: pack_rgb565(255, 255, 255) as u32,
        });
        send_pkt(&sock, THINS_MSG_FB_FILL, next_seq(), 0, &dot);

        send_pkt(&sock, THINS_MSG_FB_FLIP, next_seq(), 0, &encode_fb_flip(frame));
        frame += 1;
        std::thread::sleep(Duration::from_millis(33));
    }

    send_pkt(&sock, THINS_MSG_FB_CLOSE, next_seq(), THINS_FLAG_ACK_REQ, &[]);
    send_pkt(&sock, THINS_MSG_SESSION_CLOSE, next_seq(), THINS_FLAG_ACK_REQ, &[]);
    println!("Done ({frame} frames sent).");
}
