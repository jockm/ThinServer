//! Out-of-element code buffer storage and edit synchronization for `THINS_TYPE_CODE`.
//!
//! Buffers live outside `UiElement` so `UiHost::render_session` never clones large
//! source files every frame.

use std::collections::{BTreeMap, HashMap, VecDeque};

use crate::proto::codec::{Cursor, Writer};
use crate::proto::constants::*;

/// Computes IEEE 802.3 / zlib CRC-32 over `bytes`.
pub fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Wire payload for `CODE_LOAD` (`0x25`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeLoadMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub total: u32,
    pub offset: u32,
    pub data: Vec<u8>,
}

/// Wire payload for `CODE_EDIT` (`0x26`) and `CODE_EVT` (`0x31`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeEditMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub edit_no: u32,
    pub base: u32,
    pub at: u32,
    pub removed: u32,
    pub data: Vec<u8>,
    pub more: bool,
}

/// Wire payload for `CODE_ACK` (`0x27`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeAckMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub edit_no: u32,
}

/// Wire payload for `CODE_CHECK` (`0x28`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeCheckMsg {
    pub tab_id: u16,
    pub elem_id: u16,
}

/// Wire payload for `CODE_CHECK_RESP` (`0x35`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeCheckRespMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub edit_no: u32,
    pub client_edit_no: u32,
    pub length: u32,
    pub crc: u32,
}

pub fn decode_code_load(payload: &[u8]) -> Result<CodeLoadMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let generation = c.read_u16()?;
    let len = c.read_u16()? as usize;
    let total = c.read_u32_words()?;
    let offset = c.read_u32_words()?;
    let data = c.read_padded_bytes(len)?.to_vec();
    Ok(CodeLoadMsg {
        tab_id,
        elem_id,
        generation,
        total,
        offset,
        data,
    })
}

pub fn encode_code_load(msg: &CodeLoadMsg) -> Result<Vec<u8>, u16> {
    let len = u16::try_from(msg.data.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
    let mut w = Writer::new(16 + msg.data.len() + 2);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.generation);
    w.write_u16(len);
    w.write_u32_words(msg.total);
    w.write_u32_words(msg.offset);
    w.write_padded_bytes(&msg.data);
    Ok(w.into_bytes())
}

pub fn decode_code_edit(payload: &[u8], flags: u16) -> Result<CodeEditMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let generation = c.read_u16()?;
    let _reserved0 = c.read_u16()?;
    let edit_no = c.read_u32_words()?;
    let base = c.read_u32_words()?;
    let at = c.read_u32_words()?;
    let removed = c.read_u32_words()?;
    let len = c.read_u16()? as usize;
    let _reserved1 = c.read_u16()?;
    let data = c.read_padded_bytes(len)?.to_vec();
    Ok(CodeEditMsg {
        tab_id,
        elem_id,
        generation,
        edit_no,
        base,
        at,
        removed,
        data,
        more: (flags & THINS_FLAG_MORE) != 0,
    })
}

pub fn encode_code_edit(msg: &CodeEditMsg) -> Result<Vec<u8>, u16> {
    let len = u16::try_from(msg.data.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
    let mut w = Writer::new(28 + msg.data.len() + 2);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.generation);
    w.write_u16(0);
    w.write_u32_words(msg.edit_no);
    w.write_u32_words(msg.base);
    w.write_u32_words(msg.at);
    w.write_u32_words(msg.removed);
    w.write_u16(len);
    w.write_u16(0);
    w.write_padded_bytes(&msg.data);
    Ok(w.into_bytes())
}

pub fn decode_code_ack(payload: &[u8]) -> Result<CodeAckMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let generation = c.read_u16()?;
    let _reserved = c.read_u16()?;
    let edit_no = c.read_u32_words()?;
    Ok(CodeAckMsg {
        tab_id,
        elem_id,
        generation,
        edit_no,
    })
}

pub fn decode_code_check(payload: &[u8]) -> Result<CodeCheckMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    Ok(CodeCheckMsg { tab_id, elem_id })
}

pub fn encode_code_check_resp(msg: &CodeCheckRespMsg) -> Vec<u8> {
    let mut w = Writer::new(24);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.generation);
    w.write_u16(0);
    w.write_u32_words(msg.edit_no);
    w.write_u32_words(msg.client_edit_no);
    w.write_u32_words(msg.length);
    w.write_u32_words(msg.crc);
    w.into_bytes()
}

pub fn decode_code_check_resp(payload: &[u8]) -> Result<CodeCheckRespMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let generation = c.read_u16()?;
    let _reserved = c.read_u16()?;
    let edit_no = c.read_u32_words()?;
    let client_edit_no = c.read_u32_words()?;
    let length = c.read_u32_words()?;
    let crc = c.read_u32_words()?;
    Ok(CodeCheckRespMsg {
        tab_id,
        elem_id,
        generation,
        edit_no,
        client_edit_no,
        length,
        crc,
    })
}

/// Server-side code buffer state for a single `(tab_id, elem_id)` element.
#[derive(Debug, Clone)]
pub struct CodeBuffer {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub text: String,
    pub loaded: bool,
    pub server_edit_no: u32,
    pub client_edit_no: u32,
    pub unacked_edits: VecDeque<CodeEditMsg>,
    pub pending_client_edits: BTreeMap<u32, CodeEditMsg>,
    load_total: Option<u32>,
    load_buf: Vec<u8>,
    received_ranges: Vec<(u32, u32)>,
    grouped_lock_until_ms: Option<u64>,
    line_starts: Vec<usize>,
    line_starts_dirty: bool,
}

impl CodeBuffer {
    pub fn new(tab_id: u16, elem_id: u16) -> Self {
        Self {
            tab_id,
            elem_id,
            generation: 0,
            text: String::new(),
            loaded: false,
            server_edit_no: 0,
            client_edit_no: 0,
            unacked_edits: VecDeque::new(),
            pending_client_edits: BTreeMap::new(),
            load_total: None,
            load_buf: Vec::new(),
            received_ranges: Vec::new(),
            grouped_lock_until_ms: None,
            line_starts: vec![0],
            line_starts_dirty: false,
        }
    }

    /// Returns true if typing is temporarily disabled (not yet loaded, or inside
    /// a grouped client edit lock that has not yet expired).
    pub fn is_typing_locked(&self, now_ms: u64) -> bool {
        if !self.loaded {
            return true;
        }
        self.grouped_lock_until_ms
            .is_some_and(|until| now_ms < until)
    }

    /// Returns byte length currently held (including in-progress load buffer).
    pub fn allocated_bytes(&self) -> usize {
        if self.loaded {
            self.text.len()
        } else {
            self.load_buf.len().max(self.text.len())
        }
    }

    /// Applies a `CODE_LOAD` chunk (may arrive out of order). Returns `true`
    /// once all `total` bytes have been received and committed as UTF-8.
    pub fn apply_load_chunk(
        &mut self,
        msg: &CodeLoadMsg,
        max_elem_bytes: usize,
    ) -> Result<bool, u16> {
        let total = msg.total as usize;
        let offset = msg.offset as usize;
        let end = offset
            .checked_add(msg.data.len())
            .ok_or(THINS_ERR_BAD_PACKET)?;
        if total > max_elem_bytes {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }
        if end > total {
            return Err(THINS_ERR_BAD_PACKET);
        }

        // Ignore stale generations once a newer generation has started.
        if msg.generation < self.generation {
            return Ok(false);
        }

        // A new generation resets the buffer and edit counters.
        if msg.generation > self.generation || self.load_total != Some(msg.total) {
            self.generation = msg.generation;
            self.loaded = false;
            self.load_total = Some(msg.total);
            self.load_buf = vec![0u8; total];
            self.received_ranges.clear();
            self.server_edit_no = 0;
            self.client_edit_no = 0;
            self.unacked_edits.clear();
            self.pending_client_edits.clear();
            self.grouped_lock_until_ms = None;
        }

        if !msg.data.is_empty() {
            self.load_buf[offset..end].copy_from_slice(&msg.data);
            self.record_range(msg.offset, end as u32);
        }

        if total == 0 || self.is_load_complete(msg.total) {
            let loaded_text =
                String::from_utf8(std::mem::take(&mut self.load_buf)).map_err(|_| THINS_ERR_BAD_PACKET)?;
            self.text = loaded_text;
            self.loaded = true;
            self.line_starts_dirty = true;
            self.received_ranges.clear();
            return Ok(true);
        }

        Ok(false)
    }

    fn record_range(&mut self, start: u32, end: u32) {
        if start >= end {
            return;
        }
        self.received_ranges.push((start, end));
        self.received_ranges.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(self.received_ranges.len());
        for (s, e) in self.received_ranges.drain(..) {
            if let Some(last) = merged.last_mut() {
                if s <= last.1 {
                    last.1 = last.1.max(e);
                    continue;
                }
            }
            merged.push((s, e));
        }
        self.received_ranges = merged;
    }

    fn is_load_complete(&self, total: u32) -> bool {
        self.received_ranges.len() == 1
            && self.received_ranges[0].0 == 0
            && self.received_ranges[0].1 == total
    }

    fn apply_splice(text: &mut String, at: usize, removed: usize, data: &[u8]) -> Result<(), u16> {
        let end = at.checked_add(removed).ok_or(THINS_ERR_BAD_PACKET)?;
        if end > text.len() || !text.is_char_boundary(at) || !text.is_char_boundary(end) {
            return Err(THINS_ERR_BAD_PACKET);
        }
        let inserted = std::str::from_utf8(data).map_err(|_| THINS_ERR_BAD_PACKET)?;
        text.replace_range(at..end, inserted);
        Ok(())
    }

    /// Applies a local user edit immediately, splitting large pastes into chunks
    /// with `THINS_FLAG_MORE`. Records every chunk in `unacked_edits` so edits
    /// are never lost or reordered.
    pub fn apply_user_edit(
        &mut self,
        at: u32,
        removed: u32,
        data: &[u8],
        now_ms: u64,
        max_elem_bytes: usize,
    ) -> Result<Vec<CodeEditMsg>, u16> {
        if self.is_typing_locked(now_ms) {
            return Err(THINS_ERR_CONFLICT);
        }
        let at_usize = at as usize;
        let rem_usize = removed as usize;
        let new_len = self
            .text
            .len()
            .checked_sub(rem_usize)
            .and_then(|l| l.checked_add(data.len()))
            .ok_or(THINS_ERR_BAD_PACKET)?;
        if new_len > max_elem_bytes {
            return Err(THINS_ERR_QUOTA_EXCEEDED);
        }

        Self::apply_splice(&mut self.text, at_usize, rem_usize, data)?;
        self.line_starts_dirty = true;

        let mut emitted = Vec::new();
        if data.len() <= THINS_CODE_MAX_EDIT_DATA_BYTES {
            self.server_edit_no = self.server_edit_no.wrapping_add(1);
            let msg = CodeEditMsg {
                tab_id: self.tab_id,
                elem_id: self.elem_id,
                generation: self.generation,
                edit_no: self.server_edit_no,
                base: self.client_edit_no,
                at,
                removed,
                data: data.to_vec(),
                more: false,
            };
            self.unacked_edits.push_back(msg.clone());
            emitted.push(msg);
        } else {
            // Split large UTF-8 insertion along valid char boundaries.
            let text_ins = std::str::from_utf8(data).map_err(|_| THINS_ERR_BAD_PACKET)?;
            let mut pos = 0usize;
            let mut cur_at = at_usize;
            let mut first = true;
            while pos < text_ins.len() {
                let mut end = (pos + THINS_CODE_MAX_EDIT_DATA_BYTES).min(text_ins.len());
                while end > pos && !text_ins.is_char_boundary(end) {
                    end -= 1;
                }
                let chunk = &text_ins.as_bytes()[pos..end];
                let more = end < text_ins.len();
                self.server_edit_no = self.server_edit_no.wrapping_add(1);
                let msg = CodeEditMsg {
                    tab_id: self.tab_id,
                    elem_id: self.elem_id,
                    generation: self.generation,
                    edit_no: self.server_edit_no,
                    base: self.client_edit_no,
                    at: cur_at as u32,
                    removed: if first { removed } else { 0 },
                    data: chunk.to_vec(),
                    more,
                };
                self.unacked_edits.push_back(msg.clone());
                emitted.push(msg);
                cur_at += chunk.len();
                pos = end;
                first = false;
            }
        }

        Ok(emitted)
    }

    /// Applies a client `CODE_EDIT` message.
    ///
    /// - Rejects stale `base != self.server_edit_no` with `THINS_ERR_CONFLICT` without mutating.
    /// - Buffers out-of-order `edit_no > self.client_edit_no + 1` until earlier edits arrive.
    /// - Ignores duplicate `edit_no <= self.client_edit_no`.
    /// - Returns the count of newly applied edits.
    pub fn apply_client_edit(
        &mut self,
        msg: &CodeEditMsg,
        now_ms: u64,
        max_elem_bytes: usize,
    ) -> Result<usize, u16> {
        if msg.generation != self.generation || !self.loaded {
            return Err(THINS_ERR_CONFLICT);
        }
        if msg.edit_no <= self.client_edit_no {
            return Ok(0);
        }
        let expected = self.client_edit_no.wrapping_add(1);
        if msg.edit_no > expected {
            // Hold out-of-order edits until the missing sequence arrives.
            self.pending_client_edits
                .entry(msg.edit_no)
                .or_insert_with(|| msg.clone());
            return Ok(0);
        }

        let mut applied = 0usize;
        let mut cur = msg.clone();
        loop {
            if cur.base != self.server_edit_no {
                return Err(THINS_ERR_CONFLICT);
            }
            let new_len = self
                .text
                .len()
                .checked_sub(cur.removed as usize)
                .and_then(|l| l.checked_add(cur.data.len()))
                .ok_or(THINS_ERR_BAD_PACKET)?;
            if new_len > max_elem_bytes {
                return Err(THINS_ERR_QUOTA_EXCEEDED);
            }
            Self::apply_splice(&mut self.text, cur.at as usize, cur.removed as usize, &cur.data)?;
            self.line_starts_dirty = true;
            self.client_edit_no = cur.edit_no;
            applied += 1;

            if cur.more {
                self.grouped_lock_until_ms = Some(now_ms.saturating_add(THINS_CODE_GROUP_LOCK_MS));
            } else {
                self.grouped_lock_until_ms = None;
            }

            let next_no = self.client_edit_no.wrapping_add(1);
            match self.pending_client_edits.remove(&next_no) {
                Some(next) => cur = next,
                None => break,
            }
        }

        Ok(applied)
    }

    /// Acknowledges all server user edits up to and including `edit_no`.
    pub fn ack_edit(&mut self, generation: u16, edit_no: u32) {
        if generation != self.generation {
            return;
        }
        while self
            .unacked_edits
            .front()
            .is_some_and(|e| e.edit_no <= edit_no)
        {
            self.unacked_edits.pop_front();
        }
    }

    /// Returns up to `THINS_CODE_MAX_IN_FLIGHT` unacknowledged edits ready to send.
    pub fn edits_in_flight(&self) -> impl Iterator<Item = &CodeEditMsg> {
        self.unacked_edits.iter().take(THINS_CODE_MAX_IN_FLIGHT)
    }

    /// Builds a `CODE_CHECK_RESP` with IEEE CRC-32 over the current buffer.
    pub fn check_resp(&self) -> CodeCheckRespMsg {
        let bytes = self.text.as_bytes();
        CodeCheckRespMsg {
            tab_id: self.tab_id,
            elem_id: self.elem_id,
            generation: self.generation,
            edit_no: self.server_edit_no,
            client_edit_no: self.client_edit_no,
            length: bytes.len() as u32,
            crc: crc32_ieee(bytes),
        }
    }

    /// Recomputes cached line-start byte offsets if dirty and returns them.
    pub fn line_starts(&mut self) -> &[usize] {
        if self.line_starts_dirty {
            self.line_starts.clear();
            self.line_starts.push(0);
            for (i, b) in self.text.bytes().enumerate() {
                if b == b'\n' {
                    self.line_starts.push(i + 1);
                }
            }
            self.line_starts_dirty = false;
        }
        &self.line_starts
    }

    /// Returns the number of lines in the buffer (at least 1).
    pub fn line_count(&mut self) -> usize {
        self.line_starts().len()
    }

    /// Returns the text slice for a 0-indexed visible line range (without cloning the buffer).
    pub fn visible_lines(&mut self, first_line: usize, count: usize) -> Vec<&str> {
        let starts = self.line_starts().to_vec();
        let text = self.text.as_str();
        let last = (first_line + count).min(starts.len());
        let mut out = Vec::with_capacity(last.saturating_sub(first_line));
        for line_idx in first_line..last {
            let start = starts[line_idx];
            let mut end = if line_idx + 1 < starts.len() {
                starts[line_idx + 1]
            } else {
                text.len()
            };
            if end > start && text.as_bytes()[end - 1] == b'\n' {
                end -= 1;
            }
            out.push(&text[start..end]);
        }
        out
    }
}

/// Manages all `THINS_TYPE_CODE` buffers for a session outside `UiElement`.
#[derive(Debug, Default, Clone)]
pub struct CodeBufferStore {
    buffers: HashMap<(u16, u16), CodeBuffer>,
    pub max_bytes_per_elem: usize,
    pub max_bytes_per_session: usize,
}

impl CodeBufferStore {
    pub fn new() -> Self {
        Self {
            buffers: HashMap::new(),
            max_bytes_per_elem: THINS_DEFAULT_MAX_CODE_BYTES_PER_ELEM,
            max_bytes_per_session: THINS_DEFAULT_MAX_CODE_BYTES_PER_SESSION,
        }
    }

    pub fn total_bytes(&self) -> usize {
        self.buffers.values().map(|b| b.allocated_bytes()).sum()
    }

    pub fn get(&self, tab_id: u16, elem_id: u16) -> Option<&CodeBuffer> {
        self.buffers.get(&(tab_id, elem_id))
    }

    pub fn get_mut(&mut self, tab_id: u16, elem_id: u16) -> Option<&mut CodeBuffer> {
        self.buffers.get_mut(&(tab_id, elem_id))
    }

    pub fn get_or_create(&mut self, tab_id: u16, elem_id: u16) -> &mut CodeBuffer {
        self.buffers
            .entry((tab_id, elem_id))
            .or_insert_with(|| CodeBuffer::new(tab_id, elem_id))
    }

    pub fn remove_tab(&mut self, tab_id: u16) {
        self.buffers.retain(|(tid, _), _| *tid != tab_id);
    }

    pub fn remove_elem(&mut self, tab_id: u16, elem_id: u16) {
        self.buffers.remove(&(tab_id, elem_id));
    }
}
