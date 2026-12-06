use std::io::{BufRead, BufReader};
use std::net::{SocketAddrV4, UdpSocket};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use thinsrv::proto::codec::{Cursor, Header, Writer};
use thinsrv::proto::constants::*;

fn send_pkt(
    sock: &UdpSocket,
    server: SocketAddrV4,
    msg_type: u8,
    flags: u16,
    session_id: u16,
    seq: u16,
    payload: &[u8],
) -> Result<(), String> {
    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags,
        session_id,
        seq,
        payload_len: payload.len() as u16,
        status: THINS_OK,
    };
    let raw = hdr.encode(payload).map_err(|e| format!("encode err {e}"))?;
    sock.send_to(&raw, server)
        .map_err(|e| format!("send err {e}"))?;
    Ok(())
}

fn next_seq(seq: &mut u16) -> u16 {
    let current = *seq;
    *seq = seq.wrapping_add(1);
    if *seq == 0 {
        *seq = 1;
    }
    current
}

fn recv_pkt(sock: &UdpSocket) -> Result<Option<(Header, Vec<u8>)>, String> {
    let mut buf = vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64];
    match sock.recv_from(&mut buf) {
        Ok((len, _)) => {
            let (hdr, payload) =
                Header::decode(&buf[..len]).map_err(|e| format!("decode err {e}"))?;
            Ok(Some((hdr, payload.to_vec())))
        }
        Err(ref e)
            if e.kind() == std::io::ErrorKind::WouldBlock
                || e.kind() == std::io::ErrorKind::TimedOut =>
        {
            Ok(None)
        }
        Err(e) => Err(format!("recv err {e}")),
    }
}

fn wait_for_reply(sock: &UdpSocket, timeout_ms: u64) -> Result<Option<(Header, Vec<u8>)>, String> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if let Some(pkt) = recv_pkt(sock)? {
            if (pkt.0.flags & THINS_FLAG_IS_REPLY) != 0 || pkt.0.msg_type == THINS_MSG_ACK {
                return Ok(Some(pkt));
            }
        }
    }
    Ok(None)
}

fn send_console_tx(
    sock: &UdpSocket,
    server: SocketAddrV4,
    session_id: u16,
    seq: &mut u16,
    data: &[u8],
) -> Result<(), String> {
    let max_chunk = THINS_MAX_PAYLOAD_BYTES.saturating_sub(4).max(1);
    for chunk in data.chunks(max_chunk) {
        let mut w = Writer::new(4 + chunk.len() + 2);
        w.write_u16(chunk.len() as u16);
        w.write_u16(0);
        w.write_padded_bytes(chunk);
        let s = next_seq(seq);
        send_pkt(
            sock,
            server,
            THINS_MSG_CONSOLE_TX,
            THINS_FLAG_ACK_REQ,
            session_id,
            s,
            &w.into_bytes(),
        )?;
    }
    Ok(())
}

fn send_session_ping(
    sock: &UdpSocket,
    server: SocketAddrV4,
    session_id: u16,
    seq: &mut u16,
) -> Result<(), String> {
    let s = next_seq(seq);
    send_pkt(
        sock,
        server,
        THINS_MSG_SESSION_PING,
        0,
        session_id,
        s,
        &[],
    )
}

fn spawn_stdin_reader() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in BufReader::new(stdin.lock()).lines() {
            match line {
                Ok(l) => {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    rx
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let server: SocketAddrV4 = args
        .next()
        .unwrap_or_else(|| "127.0.0.1:9000".to_string())
        .parse()?;
    let ping_interval_secs: u64 = args
        .next()
        .and_then(|s| s.parse().ok())
        .unwrap_or(20);
    let ping_interval = Duration::from_secs(ping_interval_secs.max(1));

    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_read_timeout(Some(Duration::from_millis(50)))?;

    let session_id: u16 = 41;
    let mut seq: u16 = 1;

    // 1. Open session
    let mut sw = Writer::new(16);
    sw.write_u16(0);
    sw.write_u16(800);
    sw.write_u16(600);
    sw.write_u16(7);
    sw.write_padded_bytes(b"Console");
    let open_seq = next_seq(&mut seq);
    send_pkt(
        &sock,
        server,
        THINS_MSG_SESSION_OPEN,
        0,
        session_id,
        open_seq,
        &sw.into_bytes(),
    )?;

    match wait_for_reply(&sock, 1000)? {
        Some((hdr, _)) => println!(
            "SESSION_OPEN reply: msg_type=0x{:02x} status={}",
            hdr.msg_type, hdr.status
        ),
        None => println!("SESSION_OPEN: timed out waiting for reply from {server}"),
    }

    // 2. Attach serial console (0x80) with screen reset
    let mut aw = Writer::new(2);
    aw.write_u16(1);
    let attach_seq = next_seq(&mut seq);
    send_pkt(
        &sock,
        server,
        THINS_MSG_CONSOLE_ATTACH,
        THINS_FLAG_ACK_REQ,
        session_id,
        attach_seq,
        &aw.into_bytes(),
    )?;

    match wait_for_reply(&sock, 1000)? {
        Some((hdr, _)) => println!(
            "CONSOLE_ATTACH reply: msg_type=0x{:02x} status={}",
            hdr.msg_type, hdr.status
        ),
        None => println!("CONSOLE_ATTACH: timed out waiting for reply from {server}"),
    }

    // 3. Send initial ANSI output to console (0x82)
    let banner = b"\x1b[2J\x1b[H\x1b[36m=== ThinServer Serial Console Ready ===\x1b[0m\r\nType in the UI window or enter lines here (/detach to detach):\r\n> ";
    send_console_tx(&sock, server, session_id, &mut seq, banner)?;

    println!(
        "Keepalive ping enabled every {}s (THINS_MSG_SESSION_PING 0x{:02x})",
        ping_interval.as_secs(),
        THINS_MSG_SESSION_PING
    );
    println!("  - Type/paste in the UI window -> printed here as CONSOLE_RX (0x83)");
    println!("  - Type lines here + Enter       -> sent to UI as CONSOLE_TX (0x82)");
    println!("  - Type '/detach' + Enter      -> sends CONSOLE_DETACH (0x81)");

    let stdin_rx = spawn_stdin_reader();
    let mut last_ping = Instant::now();

    loop {
        if last_ping.elapsed() >= ping_interval {
            send_session_ping(&sock, server, session_id, &mut seq)?;
            last_ping = Instant::now();
        }

        if let Some((hdr, payload)) = recv_pkt(&sock)? {
            if (hdr.flags & THINS_FLAG_ACK_REQ) != 0 {
                let _ = send_pkt(
                    &sock,
                    server,
                    THINS_MSG_ACK,
                    THINS_FLAG_IS_REPLY,
                    hdr.session_id,
                    hdr.seq,
                    &[],
                );
            }

            if hdr.msg_type == THINS_MSG_SESSION_PONG {
                // Lease refreshed on server
            } else if hdr.msg_type == THINS_MSG_CONSOLE_RX && payload.len() >= 4 {
                let mut c = Cursor::new(&payload);
                if let (Ok(dlen), Ok(_res)) = (c.read_u16(), c.read_u16()) {
                    if let Ok(bytes) = c.read_padded_bytes(dlen as usize) {
                        print!("{}", String::from_utf8_lossy(bytes));
                        let _ = std::io::Write::flush(&mut std::io::stdout());
                        let _ = send_console_tx(&sock, server, session_id, &mut seq, bytes);
                    }
                }
            }
        }

        while let Ok(line) = stdin_rx.try_recv() {
            if line.trim() == "/detach" {
                let det_seq = next_seq(&mut seq);
                send_pkt(
                    &sock,
                    server,
                    THINS_MSG_CONSOLE_DETACH,
                    THINS_FLAG_ACK_REQ,
                    session_id,
                    det_seq,
                    &[],
                )?;
                println!("\n[Sent CONSOLE_DETACH]");
            } else {
                let mut out = line.into_bytes();
                out.extend_from_slice(b"\r\n");
                send_console_tx(&sock, server, session_id, &mut seq, &out)?;
            }
        }
    }
}