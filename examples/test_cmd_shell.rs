use std::io::{BufRead, BufReader};
use std::net::{SocketAddrV4, UdpSocket};
use std::time::Duration;

use thinsrv::proto::codec::{encode_element_record, Cursor, ElementRecord, Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::{THINS_ELEM_UPD_AUX, THINS_ELEM_UPD_TEXT};

const LOG_ELEM_ID: u16 = 10;
const CMD_INPUT_ELEM_ID: u16 = 11;
const SEND_BTN_ELEM_ID: u16 = 12;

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

fn send_log_update(
    sock: &UdpSocket,
    server: SocketAddrV4,
    session_id: u16,
    tab_id: u16,
    seq: &mut u16,
    log_op: u16,
    text: &str,
) -> Result<(), String> {
    let bytes = text.as_bytes();
    if bytes.len() > THINS_MAX_TEXT_BYTES {
        return Err(format!(
            "Log chunk too large ({} bytes > {})",
            bytes.len(),
            THINS_MAX_TEXT_BYTES
        ));
    }

    let mask = if log_op == THINS_LOG_CLEAR {
        THINS_ELEM_UPD_AUX
    } else {
        THINS_ELEM_UPD_TEXT | THINS_ELEM_UPD_AUX
    };

    let mut w = Writer::new(16 + bytes.len() + 2);
    w.write_u16(tab_id);
    w.write_u16(LOG_ELEM_ID);
    w.write_u16(mask);
    w.write_u32_words(0);
    w.write_u16(log_op);
    w.write_u16(0);
    w.write_u16(THINS_ELEM_FLAG_READONLY);
    w.write_u16(bytes.len() as u16);
    w.write_padded_bytes(bytes);

    send_pkt(
        sock,
        server,
        THINS_MSG_ELEM_UPDATE,
        THINS_FLAG_ACK_REQ,
        session_id,
        *seq,
        &w.into_bytes(),
    )?;
    *seq = seq.wrapping_add(1);
    if *seq == 0 {
        *seq = 1;
    }
    Ok(())
}

fn send_log_multi_chunk(
    sock: &UdpSocket,
    server: SocketAddrV4,
    session_id: u16,
    tab_id: u16,
    seq: &mut u16,
    full_text: &str,
) -> Result<(), String> {
    let raw = full_text.as_bytes();
    for chunk in raw.chunks(THINS_MAX_TEXT_BYTES) {
        let part = String::from_utf8_lossy(chunk).into_owned();
        send_log_update(sock, server, session_id, tab_id, seq, THINS_LOG_APPEND, &part)?;
    }
    Ok(())
}

fn run_command_output(cmd_line: &str) -> String {
    let trimmed = cmd_line.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed == "help" {
        return "Commands: help, clear, echo <msg>, date, uname\n".to_string();
    }
    if trimmed == "clear" {
        return "__CLEAR__".to_string();
    }
    if let Some(rest) = trimmed.strip_prefix("echo ") {
        return format!("{rest}\n");
    }

    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    if let Some((&prog, args)) = parts.split_first() {
        match std::process::Command::new(prog).args(args).output() {
            Ok(out) => {
                let mut combined = String::from_utf8_lossy(&out.stdout).into_owned();
                let err_s = String::from_utf8_lossy(&out.stderr);
                if !err_s.is_empty() {
                    combined.push_str(&err_s);
                }
                if combined.is_empty() {
                    combined.push_str(&format!("[exit {}]\n", out.status.code().unwrap_or(0)));
                }
                combined
            }
            Err(e) => format!("[failed to run '{prog}': {e}]\n"),
        }
    } else {
        String::new()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server: SocketAddrV4 = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:9000".to_string())
        .parse()?;

    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_read_timeout(Some(Duration::from_millis(100)))?;

    let session_id: u16 = 30;
    let tab_id: u16 = 1;
    let mut seq: u16 = 1;

    // 1. Open session
    let mut sw = Writer::new(16);
    sw.write_u16(0);
    sw.write_u16(820);
    sw.write_u16(540);
    sw.write_u16(8);
    sw.write_padded_bytes(b"CmdShell");
    send_pkt(
        &sock,
        server,
        THINS_MSG_SESSION_OPEN,
        0,
        session_id,
        seq,
        &sw.into_bytes(),
    )?;
    seq += 1;
    let _ = recv_pkt(&sock)?;

    // 2. Build display list: scrolling read-only log (aux1=0 -> 32KB hard cap; set aux1>0 to cap lower) + input + Send button
    let records = vec![
        ElementRecord {
            elem_id: LOG_ELEM_ID,
            elem_type: THINS_TYPE_LOG,
            elem_flags: THINS_ELEM_FLAG_READONLY,
            layout_hint: THINS_HINT_FULL_WIDTH,
            val: 0,
            aux0: THINS_LOG_SET,
            aux1: 0,
            text: "Shell ready. Type a command and click Send (or enter text in stdin).\n".to_string(),
        },
        ElementRecord {
            elem_id: CMD_INPUT_ELEM_ID,
            elem_type: THINS_TYPE_INPUT,
            elem_flags: 0,
            layout_hint: THINS_HINT_NEW_ROW,
            val: 0,
            aux0: 0,
            aux1: 120,
            text: String::new(),
        },
        ElementRecord {
            elem_id: SEND_BTN_ELEM_ID,
            elem_type: THINS_TYPE_BUTTON,
            elem_flags: 0,
            layout_hint: THINS_HINT_AUTO,
            val: 0,
            aux0: 0,
            aux1: 0,
            text: "Send".to_string(),
        },
    ];

    let mut dw = Writer::new(256);
    dw.write_u16(tab_id);
    dw.write_u16(THINS_LAYOUT_AUTO);
    dw.write_u16(0);
    dw.write_u16(records.len() as u16);
    for rec in &records {
        encode_element_record(&mut dw, rec).map_err(|e| format!("codec err {e}"))?;
    }

    send_pkt(
        &sock,
        server,
        THINS_MSG_DISPLAY_SET,
        THINS_FLAG_ACK_REQ,
        session_id,
        seq,
        &dw.into_bytes(),
    )?;
    seq += 1;
    let _ = recv_pkt(&sock)?;

    println!("CmdShell active on session {session_id}. Click 'Send' in UI or enter commands here:");

    let mut latest_cmd = String::new();
    let stdin = std::io::stdin();
    let mut lines = BufReader::new(stdin.lock()).lines();

    loop {
        if let Some((hdr, payload)) = recv_pkt(&sock)? {
            if hdr.msg_type == THINS_MSG_UI_EVT && payload.len() >= 12 {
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
                let mut c = Cursor::new(&payload);
                let ev_tab = c.read_u16().unwrap_or(tab_id);
                let ev_elem = c.read_u16().unwrap_or(0);
                let ev_type = c.read_u16().unwrap_or(0);
                let _val = c.read_u32_words().unwrap_or(0);
                let tlen = c.read_u16().unwrap_or(0) as usize;
                let tbytes = c.read_padded_bytes(tlen).unwrap_or(&[]);
                let ev_text = String::from_utf8_lossy(tbytes).to_string();

                if ev_elem == CMD_INPUT_ELEM_ID && ev_type == THINS_EVT_CHANGE {
                    latest_cmd = ev_text.clone();
                }

                if ev_elem == SEND_BTN_ELEM_ID && ev_type == THINS_EVT_CLICK {
                    let cmd_to_run = latest_cmd.clone();
                    let prompt_line = format!("$ {}\n", cmd_to_run.trim());
                    if !cmd_to_run.trim().is_empty() {
                        send_log_multi_chunk(
                            &sock,
                            server,
                            session_id,
                            ev_tab,
                            &mut seq,
                            &prompt_line,
                        )?;
                    }
                    let result = run_command_output(&cmd_to_run);
                    if result == "__CLEAR__" {
                        send_log_update(
                            &sock,
                            server,
                            session_id,
                            ev_tab,
                            &mut seq,
                            THINS_LOG_CLEAR,
                            "",
                        )?;
                    } else if !result.is_empty() {
                        send_log_multi_chunk(
                            &sock,
                            server,
                            session_id,
                            ev_tab,
                            &mut seq,
                            &result,
                        )?;
                    }
                }
            }
        }

        if let Some(Ok(line)) = lines.next() {
            let prompt_line = format!("$ {}\n", line.trim());
            send_log_multi_chunk(&sock, server, session_id, tab_id, &mut seq, &prompt_line)?;
            let result = run_command_output(&line);
            if result == "__CLEAR__" {
                send_log_update(
                    &sock,
                    server,
                    session_id,
                    tab_id,
                    &mut seq,
                    THINS_LOG_CLEAR,
                    "",
                )?;
            } else if !result.is_empty() {
                send_log_multi_chunk(&sock, server, session_id, tab_id, &mut seq, &result)?;
            }
        }
    }
}
