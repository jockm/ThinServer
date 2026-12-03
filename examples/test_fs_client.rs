use std::net::{SocketAddrV4, UdpSocket};
use std::time::Duration;

use thinsrv::fs::sandbox::{THINS_LIST_RESP_HAS_MORE, THINS_OPEN_READ};
use thinsrv::proto::codec::{Cursor, Header, Writer};
use thinsrv::proto::constants::*;

fn send_and_recv(
    sock: &UdpSocket,
    server: SocketAddrV4,
    msg_type: u8,
    flags: u16,
    session_id: u16,
    seq: u16,
    payload: &[u8],
) -> Result<(Header, Vec<u8>), String> {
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

    let mut buf = vec![0u8; THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64];
    let (len, _) = sock
        .recv_from(&mut buf)
        .map_err(|e| format!("recv err {e}"))?;
    let (rhdr, rpayload) = Header::decode(&buf[..len]).map_err(|e| format!("decode err {e}"))?;
    Ok((rhdr, rpayload.to_vec()))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let server: SocketAddrV4 = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:9000".to_string())
        .parse()?;
    let target_file = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "readme.txt".to_string());

    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_read_timeout(Some(Duration::from_secs(2)))?;

    let session_id: u16 = 10;
    let mut seq: u16 = 1;

    // 1. SESSION_OPEN
    let mut w = Writer::new(16);
    w.write_u16(0);
    w.write_u16(640);
    w.write_u16(480);
    w.write_u16(8);
    w.write_padded_bytes(b"FsClient");
    let (rhdr, _) = send_and_recv(
        &sock,
        server,
        THINS_MSG_SESSION_OPEN,
        0,
        session_id,
        seq,
        &w.into_bytes(),
    )?;
    seq += 1;
    println!("SESSION_OPEN status={}", rhdr.status);
    if rhdr.status != THINS_OK {
        return Ok(());
    }

    // 2. Paginated FILE_LIST on "."
    let mut idx: u16 = 0;
    loop {
        let mut lw = Writer::new(16);
        lw.write_u16(idx);
        lw.write_u16(8);
        lw.write_u16(0);
        lw.write_u16(1);
        lw.write_padded_bytes(b".");
        let (lhdr, lpayload) = send_and_recv(
            &sock,
            server,
            THINS_MSG_FILE_LIST,
            0,
            session_id,
            seq,
            &lw.into_bytes(),
        )?;
        seq += 1;
        if lhdr.status != THINS_OK {
            println!("FILE_LIST error status={}", lhdr.status);
            break;
        }
        let mut c = Cursor::new(&lpayload);
        let next_idx = c.read_u16().map_err(|e| format!("codec err {e}"))?;
        let entry_count = c.read_u16().map_err(|e| format!("codec err {e}"))?;
        let list_status = c.read_u16().map_err(|e| format!("codec err {e}"))?;
        for _ in 0..entry_count {
            let etype = c.read_u16().map_err(|e| format!("codec err {e}"))?;
            let _attr = c.read_u16().map_err(|e| format!("codec err {e}"))?;
            let size = c.read_u32_words().map_err(|e| format!("codec err {e}"))?;
            let name_bytes = c
                .read_padded_bytes(THINS_LIST_ENTRY_NAME_BYTES)
                .map_err(|e| format!("codec err {e}"))?;
            let name = String::from_utf8_lossy(name_bytes)
                .trim_end_matches('\0')
                .to_string();
            let kind = if etype == 2 { "DIR " } else { "FILE" };
            println!("  [{kind}] {name} ({size} bytes)");
        }
        idx = next_idx;
        if (list_status & THINS_LIST_RESP_HAS_MORE) == 0 {
            break;
        }
    }

    // 3. FILE_OPEN + FILE_READ + FILE_CLOSE
    let mut ow = Writer::new(8 + target_file.len());
    ow.write_u16(THINS_OPEN_READ);
    ow.write_u16(target_file.len() as u16);
    ow.write_padded_bytes(target_file.as_bytes());
    let (ohdr, opayload) = send_and_recv(
        &sock,
        server,
        THINS_MSG_FILE_OPEN,
        0,
        session_id,
        seq,
        &ow.into_bytes(),
    )?;
    seq += 1;
    if ohdr.status != THINS_OK {
        println!("FILE_OPEN('{target_file}') status={}", ohdr.status);
    } else {
        let mut oc = Cursor::new(&opayload);
        let handle = oc.read_u16().map_err(|e| format!("codec err {e}"))?;
        let _res = oc.read_u16().map_err(|e| format!("codec err {e}"))?;
        let file_size = oc.read_u32_words().map_err(|e| format!("codec err {e}"))?;
        println!("Opened '{target_file}' handle={handle} size={file_size}");

        let mut offset: u32 = 0;
        let mut content = Vec::new();
        loop {
            let mut rw = Writer::new(8);
            rw.write_u16(handle);
            rw.write_u16(512);
            rw.write_u32_words(offset);
            let (rd_hdr, rd_payload) = send_and_recv(
                &sock,
                server,
                THINS_MSG_FILE_READ,
                0,
                session_id,
                seq,
                &rw.into_bytes(),
            )?;
            seq += 1;
            if rd_hdr.status != THINS_OK {
                println!("FILE_READ status={}", rd_hdr.status);
                break;
            }
            let mut rc = Cursor::new(&rd_payload);
            let _h = rc.read_u16().map_err(|e| format!("codec err {e}"))?;
            let dlen = rc.read_u16().map_err(|e| format!("codec err {e}"))? as usize;
            let _off = rc.read_u32_words().map_err(|e| format!("codec err {e}"))?;
            let chunk = rc
                .read_padded_bytes(dlen)
                .map_err(|e| format!("codec err {e}"))?;
            content.extend_from_slice(chunk);
            offset += dlen as u32;
            if dlen == 0 || (rd_hdr.flags & THINS_FLAG_EOF) != 0 {
                break;
            }
        }
        println!(
            "--- Content of {target_file} ---\n{}",
            String::from_utf8_lossy(&content)
        );

        let mut cw = Writer::new(2);
        cw.write_u16(handle);
        let _ = send_and_recv(
            &sock,
            server,
            THINS_MSG_FILE_CLOSE,
            0,
            session_id,
            seq,
            &cw.into_bytes(),
        )?;
    }

    Ok(())
}
