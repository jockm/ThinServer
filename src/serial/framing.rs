//! Low-overhead SLIP (RFC 1055) + CRC-16/CCITT framing for ThinServer over serial.
//!
//! Wire format per frame:
//!   `[SLIP_END] + slip_escape(packet || crc16_lo || crc16_hi) + [SLIP_END]`
//!
//! Inner ThinServer v1 packets (12-byte header + up to 1024-byte payload) are unchanged.
//! Empty frames are ignored so either side can emit a leading `SLIP_END` to flush boot
//! garbage and resynchronize cleanly.

use crate::proto::constants::{THINS_HEADER_BYTES, THINS_MAX_PAYLOAD_BYTES};

pub const SLIP_END: u8 = 0xC0;
pub const SLIP_ESC: u8 = 0xDB;
pub const SLIP_ESC_END: u8 = 0xDC;
pub const SLIP_ESC_ESC: u8 = 0xDD;

/// Maximum unescaped frame size: ThinServer header + max payload + 64B slack + 2B CRC-16.
pub const SLIP_MAX_FRAME_BYTES: usize = THINS_HEADER_BYTES + THINS_MAX_PAYLOAD_BYTES + 64 + 2;

/// CRC-16/CCITT-FALSE (poly 0x1021, init 0xFFFF, no reflection, no final xor).
/// Trivial to implement on pin-constrained MCUs and small FPGAs (16 FFs + XORs).
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &byte in data {
        crc ^= (byte as u16) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

#[inline]
fn push_escaped(out: &mut Vec<u8>, byte: u8) {
    match byte {
        SLIP_END => {
            out.push(SLIP_ESC);
            out.push(SLIP_ESC_END);
        }
        SLIP_ESC => {
            out.push(SLIP_ESC);
            out.push(SLIP_ESC_ESC);
        }
        b => out.push(b),
    }
}

/// Encodes a ThinServer packet as a SLIP frame with a little-endian CRC-16/CCITT trailer.
pub fn slip_encode_frame(packet: &[u8]) -> Vec<u8> {
    let crc = crc16_ccitt(packet);
    let [crc_lo, crc_hi] = crc.to_le_bytes();
    let mut out = Vec::with_capacity(packet.len() + 6);
    out.push(SLIP_END);
    for &b in packet {
        push_escaped(&mut out, b);
    }
    push_escaped(&mut out, crc_lo);
    push_escaped(&mut out, crc_hi);
    out.push(SLIP_END);
    out
}

/// Incremental byte-by-byte SLIP + CRC-16/CCITT decoder.
#[derive(Debug, Clone)]
pub struct SlipDecoder {
    buf: Vec<u8>,
    escaped: bool,
    overflowed: bool,
    pub crc_errors: u64,
    pub framing_errors: u64,
    pub overflow_errors: u64,
}

impl Default for SlipDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl SlipDecoder {
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(256),
            escaped: false,
            overflowed: false,
            crc_errors: 0,
            framing_errors: 0,
            overflow_errors: 0,
        }
    }

    /// Feeds one byte from the serial stream. Returns `Some(packet)` when a valid
    /// CRC-checked frame finishes at `SLIP_END`.
    pub fn push_byte(&mut self, byte: u8) -> Option<Vec<u8>> {
        if byte == SLIP_END {
            let result = self.finish_frame();
            self.buf.clear();
            self.escaped = false;
            self.overflowed = false;
            return result;
        }

        if self.overflowed {
            return None;
        }

        let decoded = if self.escaped {
            self.escaped = false;
            match byte {
                SLIP_ESC_END => SLIP_END,
                SLIP_ESC_ESC => SLIP_ESC,
                _ => {
                    // Invalid escape sequence: discard until next SLIP_END.
                    self.framing_errors = self.framing_errors.saturating_add(1);
                    self.overflowed = true;
                    return None;
                }
            }
        } else if byte == SLIP_ESC {
            self.escaped = true;
            return None;
        } else {
            byte
        };

        if self.buf.len() >= SLIP_MAX_FRAME_BYTES {
            self.overflow_errors = self.overflow_errors.saturating_add(1);
            self.overflowed = true;
            return None;
        }

        self.buf.push(decoded);
        None
    }

    /// Feeds a chunk of bytes and returns all complete valid packets decoded from it.
    pub fn push_slice(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for &b in bytes {
            if let Some(pkt) = self.push_byte(b) {
                out.push(pkt);
            }
        }
        out
    }

    fn finish_frame(&mut self) -> Option<Vec<u8>> {
        if self.overflowed || self.buf.is_empty() {
            return None;
        }
        if self.escaped {
            self.framing_errors = self.framing_errors.saturating_add(1);
            return None;
        }
        if self.buf.len() < 2 {
            self.framing_errors = self.framing_errors.saturating_add(1);
            return None;
        }
        let split = self.buf.len() - 2;
        let payload = &self.buf[..split];
        let expected = u16::from_le_bytes([self.buf[split], self.buf[split + 1]]);
        let actual = crc16_ccitt(payload);
        if actual != expected {
            self.crc_errors = self.crc_errors.saturating_add(1);
            return None;
        }
        Some(payload.to_vec())
    }
}
