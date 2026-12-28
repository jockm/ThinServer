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

/// A single syntax-highlight run inside a line of `CODE_STYLE` (`0x29`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StyleRun {
    pub start: u16,
    pub len: u16,
    pub style: u16,
}

/// Wire payload for `CODE_STYLE` (`0x29`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeStyleMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub edit_no: u32,
    pub first_line: u32,
    pub lines: Vec<Vec<StyleRun>>,
}

/// Wire payload for `CODE_MARK` (`0x2A`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeMarkMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub kind: u16,
    pub edit_no: u32,
    pub lines: Vec<u32>,
}

/// Wire payload for `CODE_VIEW` (`0x2B`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeViewMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub flags: u16,
    pub edit_no: u32,
    pub cursor: u32,
    pub anchor: u32,
}

/// Wire payload for `CODE_STATE` (`0x32`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeStateMsg {
    pub tab_id: u16,
    pub elem_id: u16,
    pub generation: u16,
    pub line_count: u16,
    pub edit_no: u32,
    pub top_line: u32,
    pub cursor: u32,
    pub anchor: u32,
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

pub fn encode_code_style(msg: &CodeStyleMsg) -> Result<Vec<u8>, u16> {
    let line_count = u16::try_from(msg.lines.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
    let mut w = Writer::new(16 + msg.lines.len() * 14);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.generation);
    w.write_u16(line_count);
    w.write_u32_words(msg.edit_no);
    w.write_u32_words(msg.first_line);
    for runs in &msg.lines {
        let rc = u16::try_from(runs.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
        w.write_u16(rc);
        for r in runs {
            w.write_u16(r.start);
            w.write_u16(r.len);
            w.write_u16(r.style);
        }
    }
    Ok(w.into_bytes())
}

pub fn decode_code_style(payload: &[u8]) -> Result<CodeStyleMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let generation = c.read_u16()?;
    let line_count = c.read_u16()? as usize;
    let edit_no = c.read_u32_words()?;
    let first_line = c.read_u32_words()?;
    let mut lines = Vec::with_capacity(line_count);
    for _ in 0..line_count {
        let run_count = c.read_u16()? as usize;
        let mut runs = Vec::with_capacity(run_count);
        for _ in 0..run_count {
            let start = c.read_u16()?;
            let len = c.read_u16()?;
            let style = c.read_u16()?;
            runs.push(StyleRun { start, len, style });
        }
        lines.push(runs);
    }
    Ok(CodeStyleMsg {
        tab_id,
        elem_id,
        generation,
        edit_no,
        first_line,
        lines,
    })
}

pub fn encode_code_mark(msg: &CodeMarkMsg) -> Result<Vec<u8>, u16> {
    let count = u16::try_from(msg.lines.len()).map_err(|_| THINS_ERR_BAD_PACKET)?;
    let mut w = Writer::new(16 + msg.lines.len() * 4);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.generation);
    w.write_u16(msg.kind);
    w.write_u32_words(msg.edit_no);
    w.write_u16(count);
    w.write_u16(0);
    for &line in &msg.lines {
        w.write_u32_words(line);
    }
    Ok(w.into_bytes())
}

pub fn decode_code_mark(payload: &[u8]) -> Result<CodeMarkMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let generation = c.read_u16()?;
    let kind = c.read_u16()?;
    let edit_no = c.read_u32_words()?;
    let count = c.read_u16()? as usize;
    let _reserved = c.read_u16()?;
    let mut lines = Vec::with_capacity(count);
    for _ in 0..count {
        lines.push(c.read_u32_words()?);
    }
    Ok(CodeMarkMsg {
        tab_id,
        elem_id,
        generation,
        kind,
        edit_no,
        lines,
    })
}

pub fn encode_code_view(msg: &CodeViewMsg) -> Vec<u8> {
    let mut w = Writer::new(20);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.generation);
    w.write_u16(msg.flags);
    w.write_u32_words(msg.edit_no);
    w.write_u32_words(msg.cursor);
    w.write_u32_words(msg.anchor);
    w.into_bytes()
}

pub fn decode_code_view(payload: &[u8]) -> Result<CodeViewMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let generation = c.read_u16()?;
    let flags = c.read_u16()?;
    let edit_no = c.read_u32_words()?;
    let cursor = c.read_u32_words()?;
    let anchor = c.read_u32_words()?;
    Ok(CodeViewMsg {
        tab_id,
        elem_id,
        generation,
        flags,
        edit_no,
        cursor,
        anchor,
    })
}

pub fn encode_code_state(msg: &CodeStateMsg) -> Vec<u8> {
    let mut w = Writer::new(24);
    w.write_u16(msg.tab_id);
    w.write_u16(msg.elem_id);
    w.write_u16(msg.generation);
    w.write_u16(msg.line_count);
    w.write_u32_words(msg.edit_no);
    w.write_u32_words(msg.top_line);
    w.write_u32_words(msg.cursor);
    w.write_u32_words(msg.anchor);
    w.into_bytes()
}

pub fn decode_code_state(payload: &[u8]) -> Result<CodeStateMsg, u16> {
    let mut c = Cursor::new(payload);
    let tab_id = c.read_u16()?;
    let elem_id = c.read_u16()?;
    let generation = c.read_u16()?;
    let line_count = c.read_u16()?;
    let edit_no = c.read_u32_words()?;
    let top_line = c.read_u32_words()?;
    let cursor = c.read_u32_words()?;
    let anchor = c.read_u32_words()?;
    Ok(CodeStateMsg {
        tab_id,
        elem_id,
        generation,
        line_count,
        edit_no,
        top_line,
        cursor,
        anchor,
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
    pub style_lines: Vec<Vec<StyleRun>>,
    pub line_edited_at: Vec<u32>,
    pub marks: BTreeMap<u16, Vec<u32>>,
    pub cursor: u32,
    pub anchor: u32,
    pub top_line: u32,
    pub focus_requested: bool,
    pub pending_code_events: Vec<CodeEditMsg>,
    pub pending_margin_clicks: Vec<u32>,
    last_state_sent_ms: Option<u64>,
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
            style_lines: Vec::new(),
            line_edited_at: Vec::new(),
            marks: BTreeMap::new(),
            cursor: 0,
            anchor: 0,
            top_line: 0,
            focus_requested: false,
            pending_code_events: Vec::new(),
            pending_margin_clicks: Vec::new(),
            last_state_sent_ms: None,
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
            self.style_lines.clear();
            self.line_edited_at.clear();
            self.marks.clear();
            self.cursor = 0;
            self.anchor = 0;
            self.top_line = 0;
            self.focus_requested = false;
            self.last_state_sent_ms = None;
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

    fn shift_lines_after_edit(
        &mut self,
        start_line: usize,
        old_newlines: usize,
        new_newlines: usize,
        edit_no: u32,
    ) {
        let needed = start_line + old_newlines + 1;
        if self.style_lines.len() < needed {
            self.style_lines.resize(needed, Vec::new());
        }
        if self.line_edited_at.len() < needed {
            self.line_edited_at.resize(needed, 0);
        }

        let delta = new_newlines as isize - old_newlines as isize;
        if delta > 0 {
            let add = delta as usize;
            let insert_at = start_line + 1;
            self.style_lines
                .splice(insert_at..insert_at, std::iter::repeat_n(Vec::new(), add));
            self.line_edited_at
                .splice(insert_at..insert_at, std::iter::repeat_n(edit_no, add));
        } else if delta < 0 {
            let rem = (-delta) as usize;
            let remove_start = start_line + 1;
            let remove_end = (remove_start + rem).min(self.style_lines.len());
            self.style_lines.drain(remove_start..remove_end);
            let remove_end_at = (remove_start + rem).min(self.line_edited_at.len());
            self.line_edited_at.drain(remove_start..remove_end_at);
        }

        // Clear style and record edit_no on the modified line itself.
        if start_line < self.style_lines.len() {
            self.style_lines[start_line].clear();
        }
        if start_line < self.line_edited_at.len() {
            self.line_edited_at[start_line] = edit_no;
        }

        // Shift margin marks below the edited line.
        if delta != 0 {
            for lines in self.marks.values_mut() {
                for line in lines.iter_mut() {
                    let ln = *line as usize;
                    if ln > start_line {
                        let shifted = (ln as isize + delta).max(start_line as isize);
                        *line = shifted as u32;
                    }
                }
            }
        }
    }

    fn count_newlines(bytes: &[u8]) -> usize {
        bytes.iter().filter(|&&b| b == b'\n').count()
    }

    fn byte_to_line(&self, byte_off: usize) -> usize {
        let end = byte_off.min(self.text.len());
        Self::count_newlines(&self.text.as_bytes()[..end])
    }

    /// Applies syntax-highlight runs from `CODE_STYLE` (`0x29`).
    /// Lines whose `line_edited_at[line] > msg.edit_no` are skipped so stale
    /// style packets never overwrite freshly edited lines.
    pub fn apply_style(&mut self, msg: &CodeStyleMsg) -> Result<usize, u16> {
        if msg.generation != self.generation {
            return Ok(0);
        }
        let first = msg.first_line as usize;
        let needed = first.saturating_add(msg.lines.len());
        if self.style_lines.len() < needed {
            self.style_lines.resize(needed, Vec::new());
        }
        if self.line_edited_at.len() < needed {
            self.line_edited_at.resize(needed, 0);
        }
        let mut updated = 0usize;
        for (i, runs) in msg.lines.iter().enumerate() {
            let line_idx = first + i;
            if self.line_edited_at[line_idx] > msg.edit_no {
                continue;
            }
            self.style_lines[line_idx] = runs.clone();
            updated += 1;
        }
        Ok(updated)
    }

    /// Replaces all margin marks of `msg.kind` from `CODE_MARK` (`0x2A`).
    pub fn apply_mark(&mut self, msg: &CodeMarkMsg) -> Result<(), u16> {
        if msg.generation != self.generation {
            return Ok(());
        }
        if msg.lines.is_empty() {
            self.marks.remove(&msg.kind);
        } else {
            self.marks.insert(msg.kind, msg.lines.clone());
        }
        Ok(())
    }

    /// Updates cursor/anchor/focus from `CODE_VIEW` (`0x2B`).
    pub fn apply_view(&mut self, msg: &CodeViewMsg) -> Result<(), u16> {
        if msg.generation != self.generation {
            return Ok(());
        }
        let max_off = self.text.len() as u32;
        self.cursor = msg.cursor.min(max_off);
        self.anchor = msg.anchor.min(max_off);
        if (msg.flags & THINS_CODE_VIEW_FLAG_FOCUS) != 0 {
            self.focus_requested = true;
        }
        Ok(())
    }

    /// Builds a `CODE_STATE` (`0x32`) message if at least
    /// `THINS_CODE_STATE_MIN_INTERVAL_MS` has elapsed since the previous one (≤10 Hz).
    pub fn take_state_if_due(&mut self, now_ms: u64, visible_line_count: u16) -> Option<CodeStateMsg> {
        if let Some(last) = self.last_state_sent_ms {
            if now_ms.saturating_sub(last) < THINS_CODE_STATE_MIN_INTERVAL_MS {
                return None;
            }
        }
        self.last_state_sent_ms = Some(now_ms);
        Some(CodeStateMsg {
            tab_id: self.tab_id,
            elem_id: self.elem_id,
            generation: self.generation,
            line_count: visible_line_count,
            edit_no: self.server_edit_no,
            top_line: self.top_line,
            cursor: self.cursor,
            anchor: self.anchor,
        })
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

        let start_line = self.byte_to_line(at_usize);
        let old_newlines = at_usize
            .checked_add(rem_usize)
            .and_then(|end| self.text.as_bytes().get(at_usize..end))
            .map(Self::count_newlines)
            .unwrap_or(0);
        let new_newlines = Self::count_newlines(data);
        Self::apply_splice(&mut self.text, at_usize, rem_usize, data)?;
        self.line_starts_dirty = true;
        let next_edit_no = self.server_edit_no.wrapping_add(1);
        self.shift_lines_after_edit(start_line, old_newlines, new_newlines, next_edit_no);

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
            let at_u = cur.at as usize;
            let rem_u = cur.removed as usize;
            let start_line = self.byte_to_line(at_u);
            let old_nl = at_u
                .checked_add(rem_u)
                .and_then(|end| self.text.as_bytes().get(at_u..end))
                .map(Self::count_newlines)
                .unwrap_or(0);
            let new_nl = Self::count_newlines(&cur.data);
            Self::apply_splice(&mut self.text, at_u, rem_u, &cur.data)?;
            self.line_starts_dirty = true;
            self.shift_lines_after_edit(start_line, old_nl, new_nl, self.server_edit_no);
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
