use std::collections::HashMap;
use std::net::{SocketAddrV4, UdpSocket};
use std::time::Duration;

use thinsrv::fs::sandbox::{THINS_ENTRY_FILE, THINS_LIST_RESP_HAS_MORE, THINS_OPEN_READ};
use thinsrv::proto::codec::{encode_element_record, Cursor, ElementRecord, Header, Writer};
use thinsrv::proto::constants::*;
use thinsrv::state::session::THINS_ELEM_UPD_TEXT;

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

fn recv_pkt(sock: &UdpSocket) -> Result<(Header, Vec<u8>), String> {
    let mut buf = vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64];
    let (len, _) = sock
        .recv_from(&mut buf)
        .map_err(|e| format!("recv err {e}"))?;
    let (hdr, payload) = Header::decode(&buf[..len]).map_err(|e| format!("decode err {e}"))?;
    Ok((hdr, payload.to_vec()))
}

fn read_file_readonly(
    sock: &UdpSocket,
    server: SocketAddrV4,
    session_id: u16,
    seq: &mut u16,
    filename: &str,
) -> String {
    let mut ow = Writer::new(8 + filename.len());
    ow.write_u16(THINS_OPEN_READ);
    ow.write_u16(filename.len() as u16);
    ow.write_padded_bytes(filename.as_bytes());
    if send_pkt(
        sock,
        server,
        THINS_MSG_FILE_OPEN,
        0,
        session_id,
        *seq,
        &ow.into_bytes(),
    )
    .is_err()
    {
        return "[Send error opening file]".to_string();
    }
    *seq += 1;

    let (ohdr, opayload) = match recv_pkt(sock) {
        Ok(r) => r,
        Err(e) => return format!("[Recv error: {e}]"),
    };
    if ohdr.status != THINS_OK {
        return format!("[Cannot open '{filename}': error code {}]", ohdr.status);
    }

    let mut oc = Cursor::new(&opayload);
    let handle = match oc.read_u16() {
        Ok(h) => h,
        Err(_) => return "[Bad open response]".to_string(),
    };
    let _ = oc.read_u16();
    let _size = oc.read_u32_words();

    let mut out = Vec::new();
    let mut offset: u32 = 0;
    loop {
        let mut rw = Writer::new(8);
        rw.write_u16(handle);
        rw.write_u16(128);
        rw.write_u32_words(offset);
        if send_pkt(
            sock,
            server,
            THINS_MSG_FILE_READ,
            0,
            session_id,
            *seq,
            &rw.into_bytes(),
        )
        .is_err()
        {
            break;
        }
        *seq += 1;

        let (rd_hdr, rd_payload) = match recv_pkt(sock) {
            Ok(r) => r,
            Err(_) => break,
        };
        if rd_hdr.status != THINS_OK {
            break;
        }
        let mut rc = Cursor::new(&rd_payload);
        let _h = rc.read_u16().unwrap_or(0);
        let dlen = rc.read_u16().unwrap_or(0) as usize;
        let _off = rc.read_u32_words().unwrap_or(0);
        let chunk = rc.read_padded_bytes(dlen).unwrap_or(&[]);
        out.extend_from_slice(chunk);
        offset += dlen as u32;
        if dlen == 0 || (rd_hdr.flags & THINS_FLAG_EOF) != 0 || out.len() >= THINS_MAX_TEXT_BYTES {
            break;
        }
    }

    let mut cw = Writer::new(2);
    cw.write_u16(handle);
    let _ = send_pkt(
        sock,
        server,
        THINS_MSG_FILE_CLOSE,
        0,
        session_id,
        *seq,
        &cw.into_bytes(),
    );
    *seq += 1;
    let _ = recv_pkt(sock);

    String::from_utf8_lossy(&out).to_string()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server: SocketAddrV4 = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:9000".to_string())
        .parse()?;

    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_read_timeout(Some(Duration::from_millis(500)))?;

    let session_id: u16 = 20;
    let tab_id: u16 = 1;
    let viewer_elem_id: u16 = 100;
    let mut seq: u16 = 1;

    let mut sw = Writer::new(16);
    sw.write_u16(0);
    sw.write_u16(800);
    sw.write_u16(600);
    sw.write_u16(12);
    sw.write_padded_bytes(b"FileBrowser ");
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

    let mut files: Vec<String> = Vec::new();
    let mut idx: u16 = 0;
    loop {
        let mut lw = Writer::new(16);
        lw.write_u16(idx);
        lw.write_u16(16);
        lw.write_u16(0);
        lw.write_u16(1);
        lw.write_padded_bytes(b".");
        send_pkt(
            &sock,
            server,
            THINS_MSG_FILE_LIST,
            0,
            session_id,
            seq,
            &lw.into_bytes(),
        )?;
        seq += 1;
        let (lhdr, lpayload) = recv_pkt(&sock)?;
        if lhdr.status != THINS_OK {
            break;
        }
        let mut c = Cursor::new(&lpayload);
        let next_idx = c.read_u16().map_err(|e| format!("codec err {e}"))?;
        let entry_count = c.read_u16().map_err(|e| format!("codec err {e}"))?;
        let list_status = c.read_u16().map_err(|e| format!("codec err {e}"))?;
        for _ in 0..entry_count {
            let etype = c.read_u16().map_err(|e| format!("codec err {e}"))?;
            let _attr = c.read_u16().map_err(|e| format!("codec err {e}"))?;
            let _size = c.read_u32_words().map_err(|e| format!("codec err {e}"))?;
            let name_bytes = c
                .read_padded_bytes(THINS_LIST_ENTRY_NAME_BYTES)
                .map_err(|e| format!("codec err {e}"))?;
            let name = String::from_utf8_lossy(name_bytes)
                .trim_end_matches('\0')
                .to_string();
            if etype == THINS_ENTRY_FILE && !name.is_empty() {
                files.push(name);
            }
        }
        idx = next_idx;
        if (list_status & THINS_LIST_RESP_HAS_MORE) == 0 {
            break;
        }
    }

    let mut elem_to_file: HashMap<u16, String> = HashMap::new();
    let mut records: Vec<ElementRecord> = Vec::new();

    records.push(ElementRecord {
        elem_id: 200,
        elem_type: THINS_TYPE_LABEL,
        elem_flags: THINS_ELEM_FLAG_READONLY,
        layout_hint: THINS_HINT_NEW_ROW,
        val: 0,
        aux0: 0,
        aux1: 0,
        text: "Files (click to view read-only):".to_string(),
    });

    let mut next_eid: u16 = 1;
    for fname in files {
        let eid = next_eid;
        next_eid += 1;
        elem_to_file.insert(eid, fname.clone());
        records.push(ElementRecord {
            elem_id: eid,
            elem_type: THINS_TYPE_BUTTON,
            elem_flags: 0,
            layout_hint: THINS_HINT_NEW_ROW,
            val: eid as u32,
            aux0: 0,
            aux1: 0,
            text: fname,
        });
    }

    records.push(ElementRecord {
        elem_id: THINS_TYPE_DIVIDER as u16 + 300,
        elem_type: THINS_TYPE_DIVIDER,
        elem_flags: 0,
        layout_hint: THINS_HINT_NEW_ROW,
        val: 0,
        aux0: 0,
        aux1: 0,
        text: String::new(),
    });

    records.push(ElementRecord {
        elem_id: viewer_elem_id,
        elem_type: THINS_TYPE_LABEL,
        elem_flags: THINS_ELEM_FLAG_READONLY,
        layout_hint: THINS_HINT_FULL_WIDTH,
        val: 0,
        aux0: 0,
        aux1: 0,
        text: "[Select a file button to display read-only contents]".to_string(),
    });

    let mut dw = Writer::new(512);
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
    println!(
        "Display list sent with {} file buttons. Listening for UI_EVT...",
        elem_to_file.len()
    );

    loop {
        match recv_pkt(&sock) {
            Ok((hdr, payload)) => {
                if hdr.msg_type == THINS_MSG_UI_EVT {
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
                    let ev_tab = c.read_u16().map_err(|e| format!("codec err {e}"))?;
                    let ev_elem = c.read_u16().map_err(|e| format!("codec err {e}"))?;
                    let ev_type = c.read_u16().map_err(|e| format!("codec err {e}"))?;
                    let _val = c.read_u32_words().map_err(|e| format!("codec err {e}"))?;
                    let tlen = c.read_u16().map_err(|e| format!("codec err {e}"))? as usize;
                    let _ = c
                        .read_padded_bytes(tlen)
                        .map_err(|e| format!("codec err {e}"))?;

                    if ev_type == THINS_EVT_CLICK {
                        if let Some(fname) = elem_to_file.get(&ev_elem) {
                            println!("Clicked '{fname}' (elem {ev_elem}) -> loading read-only view");
                            let mut body =
                                read_file_readonly(&sock, server, session_id, &mut seq, fname);
                            let header_prefix = format!("[READ-ONLY: {fname}]\n");
                            if header_prefix.len() + body.len() > THINS_MAX_TEXT_BYTES {
                                body.truncate(
                                    THINS_MAX_TEXT_BYTES.saturating_sub(header_prefix.len()),
                                );
                            }
                            let view_text = format!("{header_prefix}{body}");
                            let tbytes = view_text.as_bytes();

                            let mut uw = Writer::new(16 + tbytes.len() + 2);
                            uw.write_u16(ev_tab);
                            uw.write_u16(viewer_elem_id);
                            uw.write_u16(THINS_ELEM_UPD_TEXT);
                            uw.write_u32_words(0);
                            uw.write_u16(0);
                            uw.write_u16(0);
                            uw.write_u16(THINS_ELEM_FLAG_READONLY);
                            uw.write_u16(tbytes.len() as u16);
                            uw.write_padded_bytes(tbytes);

                            send_pkt(
                                &sock,
                                server,
                                THINS_MSG_ELEM_UPDATE,
                                0,
                                session_id,
                                seq,
                                &uw.into_bytes(),
                            )?;
                            seq += 1;
                        }
                    }
                }
            }
            Err(_) => {}
        }
    }
}
