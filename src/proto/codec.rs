use crate::proto::constants::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub version: u8,
    pub msg_type: u8,
    pub flags: u16,
    pub session_id: u16,
    pub seq: u16,
    pub payload_len: u16,
    pub status: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementRecord {
    pub elem_id: u16,
    pub elem_type: u16,
    pub elem_flags: u16,
    pub layout_hint: u16,
    pub val: u32,
    pub aux0: u16,
    pub aux1: u16,
    pub text: String,
}

/// Extended element record for `THINS_CAP_UI_ADVANCED` (`0x36`..=`0x38`).
/// Leaves the legacy 18-byte `ElementRecord` untouched for v1/0.2.0 clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvElementRecord {
    pub elem_id: u16,
    pub elem_type: u16,
    pub elem_flags: u16,
    pub layout_hint: u16,
    pub val: u32,
    pub min_v: u32,
    pub max_v: u32,
    pub step: u32,
    pub aux0: u16,
    pub aux1: u16,
    pub text: String,
}

impl AdvElementRecord {
    pub fn from_legacy(rec: ElementRecord) -> Self {
        let min_v = rec.aux0 as u32;
        let max_v = rec.aux1 as u32;
        Self {
            elem_id: rec.elem_id,
            elem_type: rec.elem_type,
            elem_flags: rec.elem_flags,
            layout_hint: rec.layout_hint,
            val: rec.val,
            min_v,
            max_v,
            step: 1,
            aux0: rec.aux0,
            aux1: rec.aux1,
            text: rec.text,
        }
    }

    pub fn encoded_len(&self) -> usize {
        THINS_ADV_ELEM_FIXED_BYTES + align2(self.text.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LongListEntry {
    pub entry_type: u16,
    pub attr_flags: u16,
    pub size: u32,
    pub name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeGetResp {
    pub secs_utc: u32,
    pub millis: u16,
    pub tz_west: u16,
    pub tz_minutes: u16,
    pub dst: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerHelloResp {
    pub proto_ver: u16,
    pub capabilities: u16,
    pub port: u16,
    pub server_name: String,
}

pub fn align2(len: usize) -> usize {
    (len + (THINS_WORD_BYTES - 1)) & !(THINS_WORD_BYTES - 1)
}

pub struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }

    pub fn read_u8(&mut self) -> Result<u8, u16> {
        let b = *self.buf.get(self.pos).ok_or(THINS_ERR_BAD_PACKET)?;
        self.pos += 1;
        Ok(b)
    }

    pub fn read_u16(&mut self) -> Result<u16, u16> {
        let slice = self
            .buf
            .get(self.pos..self.pos + 2)
            .ok_or(THINS_ERR_BAD_PACKET)?;
        self.pos += 2;
        Ok(u16::from_le_bytes([slice[0], slice[1]]))
    }

    pub fn read_u32_words(&mut self) -> Result<u32, u16> {
        let lo = self.read_u16()? as u32;
        let hi = self.read_u16()? as u32;
        Ok((hi << 16) | lo)
    }

    pub fn read_padded_bytes(&mut self, byte_len: usize) -> Result<&'a [u8], u16> {
        let padded = align2(byte_len);
        let slice = self
            .buf
            .get(self.pos..self.pos + padded)
            .ok_or(THINS_ERR_BAD_PACKET)?;
        self.pos += padded;
        Ok(&slice[..byte_len])
    }

    pub fn read_padded_string(&mut self, byte_len: usize, max_len: usize) -> Result<String, u16> {
        if byte_len > max_len {
            return Err(THINS_ERR_BAD_PACKET);
        }
        let raw = self.read_padded_bytes(byte_len)?;
        String::from_utf8(raw.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)
    }
}

pub struct Writer {
    pub buf: Vec<u8>,
}

impl Writer {
    pub fn new(cap: usize) -> Self {
        Self {
            buf: Vec::with_capacity(cap),
        }
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn write_u8(&mut self, v: u8) {
        self.buf.push(v);
    }

    pub fn write_u16(&mut self, v: u16) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    pub fn write_u32_words(&mut self, v: u32) {
        let lo = (v & 0xFFFF) as u16;
        let hi = (v >> 16) as u16;
        self.write_u16(lo);
        self.write_u16(hi);
    }

    pub fn write_padded_bytes(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
        let padded = align2(data.len());
        for _ in data.len()..padded {
            self.buf.push(0);
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }
}

impl Header {
    pub fn decode(packet: &[u8]) -> Result<(Self, &[u8]), u16> {
        if packet.len() < THINS_HEADER_BYTES {
            return Err(THINS_ERR_BAD_PACKET);
        }
        let mut c = Cursor::new(packet);
        let version = c.read_u8()?;
        let msg_type = c.read_u8()?;
        let flags = c.read_u16()?;
        let session_id = c.read_u16()?;
        let seq = c.read_u16()?;
        let payload_len = c.read_u16()?;
        let status = c.read_u16()?;

        if version != THINS_PROTO_VER {
            return Err(THINS_ERR_UNSUPPORTED_VER);
        }

        let pay_len_usize = payload_len as usize;
        if pay_len_usize > THINS_MAX_PAYLOAD_BYTES || c.remaining() != pay_len_usize {
            return Err(THINS_ERR_BAD_PACKET);
        }

        let payload = &packet[THINS_HEADER_BYTES..THINS_HEADER_BYTES + pay_len_usize];
        Ok((
            Self {
                version,
                msg_type,
                flags,
                session_id,
                seq,
                payload_len,
                status,
            },
            payload,
        ))
    }

    pub fn encode(&self, payload: &[u8]) -> Result<Vec<u8>, u16> {
        if payload.len() > THINS_MAX_PAYLOAD_BYTES {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }
        let mut w = Writer::new(THINS_HEADER_BYTES + payload.len());
        w.write_u8(self.version);
        w.write_u8(self.msg_type);
        w.write_u16(self.flags);
        w.write_u16(self.session_id);
        w.write_u16(self.seq);
        w.write_u16(payload.len() as u16);
        w.write_u16(self.status);
        w.buf.extend_from_slice(payload);
        Ok(w.into_bytes())
    }
}

pub fn decode_element_record(c: &mut Cursor<'_>) -> Result<ElementRecord, u16> {
    let elem_id = c.read_u16()?;
    let elem_type = c.read_u16()?;
    let elem_flags = c.read_u16()?;
    let layout_hint = c.read_u16()?;
    let val = c.read_u32_words()?;
    let aux0 = c.read_u16()?;
    let aux1 = c.read_u16()?;
    let text_len = c.read_u16()? as usize;

    if elem_id == 0 || text_len > THINS_MAX_TEXT_BYTES {
        return Err(THINS_ERR_BAD_PACKET);
    }

    let text = c.read_padded_string(text_len, THINS_MAX_TEXT_BYTES)?;

    Ok(ElementRecord {
        elem_id,
        elem_type,
        elem_flags,
        layout_hint,
        val,
        aux0,
        aux1,
        text,
    })
}

pub fn encode_element_record(w: &mut Writer, rec: &ElementRecord) -> Result<(), u16> {
    let bytes = rec.text.as_bytes();
    if rec.elem_id == 0 || bytes.len() > THINS_MAX_TEXT_BYTES {
        return Err(THINS_ERR_BAD_PACKET);
    }
    w.write_u16(rec.elem_id);
    w.write_u16(rec.elem_type);
    w.write_u16(rec.elem_flags);
    w.write_u16(rec.layout_hint);
    w.write_u32_words(rec.val);
    w.write_u16(rec.aux0);
    w.write_u16(rec.aux1);
    w.write_u16(bytes.len() as u16);
    w.write_padded_bytes(bytes);
    Ok(())
}

pub fn decode_adv_element_record(c: &mut Cursor<'_>) -> Result<AdvElementRecord, u16> {
    let elem_id = c.read_u16()?;
    let elem_type = c.read_u16()?;
    let elem_flags = c.read_u16()?;
    let layout_hint = c.read_u16()?;
    let val = c.read_u32_words()?;
    let min_v = c.read_u32_words()?;
    let max_v = c.read_u32_words()?;
    let step = c.read_u32_words()?;
    let aux0 = c.read_u16()?;
    let aux1 = c.read_u16()?;
    let text_len = c.read_u16()? as usize;

    if elem_id == 0 {
        return Err(THINS_ERR_BAD_PACKET);
    }
    if text_len > THINS_ADV_MAX_TEXT_BYTES {
        return Err(THINS_ERR_QUOTA_EXCEEDED);
    }

    let text = c.read_padded_string(text_len, THINS_ADV_MAX_TEXT_BYTES)?;

    Ok(AdvElementRecord {
        elem_id,
        elem_type,
        elem_flags,
        layout_hint,
        val,
        min_v,
        max_v,
        step,
        aux0,
        aux1,
        text,
    })
}

pub fn encode_adv_element_record(w: &mut Writer, rec: &AdvElementRecord) -> Result<(), u16> {
    let bytes = rec.text.as_bytes();
    if rec.elem_id == 0 {
        return Err(THINS_ERR_BAD_PACKET);
    }
    if bytes.len() > THINS_ADV_MAX_TEXT_BYTES {
        return Err(THINS_ERR_QUOTA_EXCEEDED);
    }
    w.write_u16(rec.elem_id);
    w.write_u16(rec.elem_type);
    w.write_u16(rec.elem_flags);
    w.write_u16(rec.layout_hint);
    w.write_u32_words(rec.val);
    w.write_u32_words(rec.min_v);
    w.write_u32_words(rec.max_v);
    w.write_u32_words(rec.step);
    w.write_u16(rec.aux0);
    w.write_u16(rec.aux1);
    w.write_u16(bytes.len() as u16);
    w.write_padded_bytes(bytes);
    Ok(())
}

pub fn encode_long_list_entry(w: &mut Writer, entry: &LongListEntry) -> Result<(), u16> {
    let bytes = entry.name.as_bytes();
    if bytes.is_empty() || bytes.len() > THINS_MAX_NAME_BYTES {
        return Err(THINS_ERR_BAD_PACKET);
    }
    w.write_u16(entry.entry_type);
    w.write_u16(entry.attr_flags);
    w.write_u32_words(entry.size);
    w.write_u16(bytes.len() as u16);
    w.write_padded_bytes(bytes);
    Ok(())
}

pub fn decode_long_list_entry(c: &mut Cursor<'_>) -> Result<LongListEntry, u16> {
    let entry_type = c.read_u16()?;
    let attr_flags = c.read_u16()?;
    let size = c.read_u32_words()?;
    let name_len = c.read_u16()? as usize;
    if name_len == 0 || name_len > THINS_MAX_NAME_BYTES {
        return Err(THINS_ERR_BAD_PACKET);
    }
    let name = c.read_padded_string(name_len, THINS_MAX_NAME_BYTES)?;
    Ok(LongListEntry {
        entry_type,
        attr_flags,
        size,
        name,
    })
}

pub fn encode_time_get_resp(t: &TimeGetResp) -> Vec<u8> {
    let mut w = Writer::new(12);
    w.write_u32_words(t.secs_utc);
    w.write_u16(t.millis);
    w.write_u16(t.tz_west);
    w.write_u16(t.tz_minutes);
    w.write_u16(t.dst);
    w.into_bytes()
}

pub fn decode_time_get_resp(payload: &[u8]) -> Result<TimeGetResp, u16> {
    let mut c = Cursor::new(payload);
    let secs_utc = c.read_u32_words()?;
    let millis = c.read_u16()?;
    let tz_west = c.read_u16()?;
    let tz_minutes = c.read_u16()?;
    let dst = c.read_u16()?;
    Ok(TimeGetResp {
        secs_utc,
        millis,
        tz_west,
        tz_minutes,
        dst,
    })
}

pub fn encode_server_hello_resp(r: &ServerHelloResp) -> Result<Vec<u8>, u16> {
    let bytes = r.server_name.as_bytes();
    if bytes.len() > THINS_MAX_SERVER_NAME_BYTES {
        return Err(THINS_ERR_BAD_PACKET);
    }
    let mut w = Writer::new(8 + align2(bytes.len()));
    w.write_u16(r.proto_ver);
    w.write_u16(r.capabilities);
    w.write_u16(r.port);
    w.write_u16(bytes.len() as u16);
    w.write_padded_bytes(bytes);
    Ok(w.into_bytes())
}

pub fn decode_server_hello_resp(payload: &[u8]) -> Result<ServerHelloResp, u16> {
    let mut c = Cursor::new(payload);
    let proto_ver = c.read_u16()?;
    let capabilities = c.read_u16()?;
    let port = c.read_u16()?;
    let name_len = c.read_u16()? as usize;
    let server_name = c.read_padded_string(name_len, THINS_MAX_SERVER_NAME_BYTES)?;
    Ok(ServerHelloResp {
        proto_ver,
        capabilities,
        port,
        server_name,
    })
}