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

    let raw_text = c.read_padded_bytes(text_len)?;
    let text = String::from_utf8(raw_text.to_vec()).map_err(|_| THINS_ERR_BAD_PACKET)?;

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
