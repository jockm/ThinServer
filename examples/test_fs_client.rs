use std::net::UdpSocket;
use std::time::Duration;

use thinsrv::proto::codec::{Cursor, Header, Writer};
use thinsrv::proto::constants::*;

fn send_recv(
    sock: &UdpSocket,
    session_id: u16,
    seq: &mut u16,
    msg_type: u8,
    payload: &[u8],
) -> Result<(Header, Vec<u8>), String> {
    let hdr = Header {
        version: THINS_PROTO_VER,
        msg_type,
        flags: 0,
        session_id,
        seq: *seq,
        payload_len: payload.len() as u16,
        status: THINS_OK,
    };
    *seq = seq.wrapping_add(1);
    let wire = hdr.encode(payload).map_err(|e| format!("encode err {e}"))?;
    sock.send(&wire).map_err(|e| format!("send err {e}"))?;
    let mut buf = [0u8; THINS_MAX_PAYLOAD_BYTES + 64];
    let n = sock.recv(&mut buf).map_err(|e| format!("recv err {e}"))?;
    let (rhdr, rpay) = Header::decode(&buf[..n]).map_err(|e| format!("decode err {e}"))?;
    Ok((rhdr, rpay.to_vec()))
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let addr = args.get(1).map(String::as_str).unwrap_or("127.0.0.1:9000");
    let target = args.get(2).map(String::as_str).unwrap_or("readme.txt");

    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("bind err {e}"))?;
    sock.set_read_timeout(Some(Duration::from_secs(2)))
        .map_err(|e| format!("timeout err {e}"))?;
    sock.connect(addr).map_err(|e| format!("connect err {e}"))?;

    let sid: u16 = 10;
    let mut seq: u16 = 1;

    let mut ow = Writer::new(16);
    ow.write_u16(THINS_SESS_FLAG_ALLOW_TAKEOVER);
    ow.write_u16(640);
    ow.write_u16(480);
    ow.write_u16(7);
    ow.write_padded_bytes(b"FsCheck");
    let (shdr, _) = send_recv(&sock, sid, &mut seq, THINS_MSG_SESSION_OPEN, &ow.into_bytes())?;
    println!("SESSION_OPEN status={}", shdr.status);

    let mut start_idx = 0u16;
    loop {
        let mut lw = Writer::new(12);
        lw.write_u16(start_idx);
        lw.write_u16(8);
        lw.write_u16(0);
        lw.write_u16(1);
        lw.write_padded_bytes(b".");
        let (lhdr, lpay) = send_recv(&sock, sid, &mut seq, THINS_MSG_FILE_LIST, &lw.into_bytes())?;
        if lhdr.status != THINS_OK {
            return Err(format!("FILE_LIST error {}", lhdr.status));
        }
        let mut c = Cursor::new(&lpay);
        let next_idx = c.read_u16().map_err(|e| format!("parse {e}"))?;
        let count = c.read_u16().map_err(|e| format!("parse {e}"))?;
        let status = c.read_u16().map_err(|e| format!("parse {e}"))?;
        for _ in 0..count {
            let etype = c.read_u16().map_err(|e| format!("parse {e}"))?;
            let _attr = c.read_u16().map_err(|e| format!("parse {e}"))?;
            let size = c.read_u32_words().map_err(|e| format!("parse {e}"))?;
            let raw_name = c
                .read_padded_bytes(THINS_LIST_ENTRY_NAME_BYTES)
                .map_err(|e| format!("parse {e}"))?;
            let end = raw_name.iter().position(|&b| b == 0).unwrap_or(raw_name.len());
            let name = String::from_utf8_lossy(&raw_name[..end]);
            let tag = if etype == THINS_ENTRY_DIR { "DIR " } else { "FILE" };
            println!("  [{tag}] {name} ({size} bytes)");
        }
        if (status & THINS_LIST_RESP_HAS_MORE) == 0 {
            break;
        }
        start_idx = next_idx;
    }

    let mut fw = Writer::new(8 + target.len());
    fw.write_u16(THINS_OPEN_READ);
    fw.write_u16(target.len() as u16);
    fw.write_padded_bytes(target.as_bytes());
    let (fhdr, fpay) = send_recv(&sock, sid, &mut seq, THINS_MSG_FILE_OPEN, &fw.into_bytes())?;
    if fhdr.status != THINS_OK {
        return Err(format!("FILE_OPEN '{}' failed: {}", target, fhdr.status));
    }
    let mut fc = Cursor::new(&fpay);
    let handle = fc.read_u16().map_err(|e| format!("parse {e}"))?;
    let _res = fc.read_u16().map_err(|e| format!("parse {e}"))?;
    let size = fc.read_u32_words().map_err(|e| format!("parse {e}"))?;
    println!("Opened '{target}' handle={handle} size={size}");

    let mut offset = 0u32;
    let mut body = Vec::new();
    loop {
        let mut rw = Writer::new(8);
        rw.write_u16(handle);
        rw.write_u16(256);
        rw.write_u32_words(offset);
        let (rhdr, rpay) = send_recv(&sock, sid, &mut seq, THINS_MSG_FILE_READ, &rw.into_bytes())?;
        if rhdr.status != THINS_OK {
            return Err(format!("FILE_READ error {}", rhdr.status));
        }
        let mut rc = Cursor::new(&rpay);
        let _h = rc.read_u16().map_err(|e| format!("parse {e}"))?;
        let dlen = rc.read_u16().map_err(|e| format!("parse {e}"))? as usize;
        let _off = rc.read_u32_words().map_err(|e| format!("parse {e}"))?;
        let chunk = rc.read_padded_bytes(dlen).map_err(|e| format!("parse {e}"))?;
        body.extend_from_slice(chunk);
        offset += dlen as u32;
        if (rhdr.flags & THINS_FLAG_EOF) != 0 || dlen == 0 {
            break;
        }
    }
    println!("--- Content of {target} ---\n{}", String::from_utf8_lossy(&body));

    let mut cw = Writer::new(2);
    cw.write_u16(handle);
    let _ = send_recv(&sock, sid, &mut seq, THINS_MSG_FILE_CLOSE, &cw.into_bytes());
    let _ = send_recv(&sock, sid, &mut seq, THINS_MSG_SESSION_CLOSE, &[]);
    Ok(())
}