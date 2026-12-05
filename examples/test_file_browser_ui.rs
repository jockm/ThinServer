use std::net::UdpSocket;
use std::time::{Duration, Instant};

use thinsrv::proto::codec::{Cursor, ElementRecord, Header, Writer, encode_element_record};
use thinsrv::proto::constants::*;

fn send_recv(
    sock: &UdpSocket,
    sid: u16,
    seq: &mut u16,
    msg_type: u8,
    payload: &[u8],
) -> Result<(Header, Vec<u8>), String> {
    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags: 0,
        session_id: sid,
        seq: *seq,
        payload_len: payload.len() as u16,
        status: THINS_OK,
    };
    *seq = seq.wrapping_add(1);
    let wire = hdr.encode(payload).map_err(|e| format!("encode {e}"))?;
    sock.send(&wire).map_err(|e| format!("send {e}"))?;

    let mut buf = [0u8; THINS_MAX_PAYLOAD_BYTES + 64];
    loop {
        let n = sock.recv(&mut buf).map_err(|e| format!("recv {e}"))?;
        let (rhdr, rpay) = Header::decode(&buf[..n]).map_err(|e| format!("decode {e}"))?;
        if rhdr.msg_type == THINS_MSG_ACK {
            continue;
        }
        return Ok((rhdr, rpay.to_vec()));
    }
}

fn read_file_preview(sock: &UdpSocket, sid: u16, seq: &mut u16, name: &str) -> Result<String, String> {
    let mut ow = Writer::new(8 + name.len());
    ow.write_u16(THINS_OPEN_READ);
    ow.write_u16(name.len() as u16);
    ow.write_padded_bytes(name.as_bytes());
    let (ohdr, opay) = send_recv(sock, sid, seq, THINS_MSG_FILE_OPEN, &ow.into_bytes())?;
    if ohdr.status != THINS_OK {
        return Err(format!("open failed: {}", ohdr.status));
    }
    let mut oc = Cursor::new(&opay);
    let handle = oc.read_u16().map_err(|e| format!("parse {e}"))?;

    let mut rw = Writer::new(8);
    rw.write_u16(handle);
    rw.write_u16(THINS_MAX_TEXT_BYTES as u16);
    rw.write_u32_words(0);
    let (rhdr, rpay) = send_recv(sock, sid, seq, THINS_MSG_FILE_READ, &rw.into_bytes())?;
    let mut cw = Writer::new(2);
    cw.write_u16(handle);
    let _ = send_recv(sock, sid, seq, THINS_MSG_FILE_CLOSE, &cw.into_bytes());

    if rhdr.status != THINS_OK {
        return Err(format!("read failed: {}", rhdr.status));
    }
    let mut rc = Cursor::new(&rpay);
    let _h = rc.read_u16().map_err(|e| format!("parse {e}"))?;
    let dlen = rc.read_u16().map_err(|e| format!("parse {e}"))? as usize;
    let _off = rc.read_u32_words().map_err(|e| format!("parse {e}"))?;
    let bytes = rc.read_padded_bytes(dlen).map_err(|e| format!("parse {e}"))?;
    Ok(String::from_utf8_lossy(bytes).into_owned())
}

fn main() -> Result<(), String> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:9000".to_string());
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("bind {e}"))?;
    sock.set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| format!("timeout {e}"))?;
    sock.connect(&addr).map_err(|e| format!("connect {e}"))?;

    let sid: u16 = 20;
    let mut seq: u16 = 1;

    let mut sw = Writer::new(20);
    sw.write_u16(THINS_SESS_FLAG_ALLOW_TAKEOVER);
    sw.write_u16(640);
    sw.write_u16(480);
    sw.write_u16(12);
    sw.write_padded_bytes(b"File Browser");
    let (shdr, _) = send_recv(&sock, sid, &mut seq, THINS_MSG_SESSION_OPEN, &sw.into_bytes())?;
    if shdr.status != THINS_OK {
        return Err(format!("SESSION_OPEN failed: {}", shdr.status));
    }

    let mut lw = Writer::new(12);
    lw.write_u16(0);
    lw.write_u16(16);
    lw.write_u16(THINS_LIST_FLAG_FILES_ONLY);
    lw.write_u16(1);
    lw.write_padded_bytes(b".");
    let (lhdr, lpay) = send_recv(&sock, sid, &mut seq, THINS_MSG_FILE_LIST, &lw.into_bytes())?;
    if lhdr.status != THINS_OK {
        return Err(format!("FILE_LIST failed: {}", lhdr.status));
    }
    let mut lc = Cursor::new(&lpay);
    let _next = lc.read_u16().map_err(|e| format!("parse {e}"))?;
    let count = lc.read_u16().map_err(|e| format!("parse {e}"))?;
    let _st = lc.read_u16().map_err(|e| format!("parse {e}"))?;
    let mut files = Vec::new();
    for _ in 0..count {
        let etype = lc.read_u16().map_err(|e| format!("parse {e}"))?;
        let _attr = lc.read_u16().map_err(|e| format!("parse {e}"))?;
        let _sz = lc.read_u32_words().map_err(|e| format!("parse {e}"))?;
        let raw = lc
            .read_padded_bytes(THINS_LIST_ENTRY_NAME_BYTES)
            .map_err(|e| format!("parse {e}"))?;
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        if etype == THINS_ENTRY_FILE {
            files.push(String::from_utf8_lossy(&raw[..end]).into_owned());
        }
    }

    let mut elements = Vec::new();
    elements.push(ElementRecord {
        elem_id: 1,
        elem_type: THINS_TYPE_LABEL,
        elem_flags: 0,
        layout_hint: THINS_HINT_NEW_ROW,
        val: 0,
        aux0: 0,
        aux1: 0,
        text: "Click a file below to view:".to_string(),
    });
    for (idx, fname) in files.iter().enumerate() {
        elements.push(ElementRecord {
            elem_id: 100 + idx as u16,
            elem_type: THINS_TYPE_BUTTON,
            elem_flags: 0,
            layout_hint: THINS_HINT_NEW_ROW,
            val: 0,
            aux0: 0,
            aux1: 0,
            text: fname.clone(),
        });
    }
    elements.push(ElementRecord {
        elem_id: 2,
        elem_type: THINS_TYPE_DIVIDER,
        elem_flags: 0,
        layout_hint: THINS_HINT_NEW_ROW,
        val: 0,
        aux0: 0,
        aux1: 0,
        text: String::new(),
    });
    let viewer_id: u16 = 3;
    elements.push(ElementRecord {
        elem_id: viewer_id,
        elem_type: THINS_TYPE_LABEL,
        elem_flags: THINS_ELEM_FLAG_READONLY,
        layout_hint: THINS_HINT_NEW_ROW,
        val: 0,
        aux0: 0,
        aux1: 0,
        text: "(No file selected)".to_string(),
    });

    let mut dw = Writer::new(256);
    dw.write_u16(1);
    dw.write_u16(THINS_LAYOUT_ROWS);
    dw.write_u16(1);
    dw.write_u16(elements.len() as u16);
    for el in &elements {
        encode_element_record(&mut dw, el).map_err(|e| format!("encode elem {e}"))?;
    }
    let (dhdr, _) = send_recv(&sock, sid, &mut seq, THINS_MSG_DISPLAY_SET, &dw.into_bytes())?;
    if dhdr.status != THINS_OK {
        return Err(format!("DISPLAY_SET failed: {}", dhdr.status));
    }
    println!("File browser UI pushed ({} files). Click a file in the window!", files.len());

    sock.set_read_timeout(Some(Duration::from_millis(250)))
        .map_err(|e| format!("timeout {e}"))?;
    let mut last_ping = Instant::now();
    let mut buf = [0u8; THINS_MAX_PAYLOAD_BYTES + 64];

    loop {
        if last_ping.elapsed() >= Duration::from_secs(15) {
            let phdr = Header {
                version: THINS_PROTO_VER,
                msg_type: THINS_MSG_SESSION_PING,
                flags: 0,
                session_id: sid,
                seq,
                payload_len: 0,
                status: THINS_OK,
            };
            seq = seq.wrapping_add(1);
            let _ = sock.send(&phdr.encode(&[]).unwrap());
            last_ping = Instant::now();
        }

        if let Ok(n) = sock.recv(&mut buf) {
            if let Ok((ehdr, epay)) = Header::decode(&buf[..n]) {
                if (ehdr.flags & THINS_FLAG_ACK_REQ) != 0 {
                    let ack = Header {
                        version: THINS_PROTO_VER,
                        msg_type: THINS_MSG_ACK,
                        flags: THINS_FLAG_IS_REPLY,
                        session_id: sid,
                        seq: ehdr.seq,
                        payload_len: 0,
                        status: THINS_OK,
                    };
                    let _ = sock.send(&ack.encode(&[]).unwrap());
                }
                if ehdr.msg_type == THINS_MSG_UI_EVT {
                    let mut ec = Cursor::new(epay);
                    if let (Ok(_tab), Ok(elem_id), Ok(evt_type)) =
                        (ec.read_u16(), ec.read_u16(), ec.read_u16())
                    {
                        if evt_type == THINS_EVT_WINDOW_CLOSE {
                            println!("Window closed; exiting.");
                            break;
                        }
                        if evt_type == THINS_EVT_CLICK && elem_id >= 100 {
                            let idx = (elem_id - 100) as usize;
                            if let Some(fname) = files.get(idx) {
                                let preview = read_file_preview(&sock, sid, &mut seq, fname)
                                    .unwrap_or_else(|e| format!("Error: {e}"));
                                let mut uw = Writer::new(20 + preview.len());
                                uw.write_u16(1);
                                uw.write_u16(viewer_id);
                                uw.write_u16(THINS_ELEM_UPD_TEXT);
                                uw.write_u32_words(0);
                                uw.write_u16(0);
                                uw.write_u16(0);
                                uw.write_u16(THINS_ELEM_FLAG_READONLY);
                                uw.write_u16(preview.len() as u16);
                                uw.write_padded_bytes(preview.as_bytes());
                                let uhdr = Header {
                                    version: THINS_PROTO_VER,
                                    msg_type: THINS_MSG_ELEM_UPDATE,
                                    flags: 0,
                                    session_id: sid,
                                    seq,
                                    payload_len: uw.len() as u16,
                                    status: THINS_OK,
                                };
                                seq = seq.wrapping_add(1);
                                let _ = sock.send(&uhdr.encode(&uw.into_bytes()).unwrap());
                                println!("Displayed '{fname}' ({} bytes)", preview.len());
                            }
                        }
                    }
                }
            }
        }
    }
    Ok(())
}