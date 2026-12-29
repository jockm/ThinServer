//! Framebuffer / VNC-like layer (`0x60..=0x67`, `THINS_CAP_FB`).
//!
//! All wire records are unsigned, little-endian, 16-bit aligned, and bounded
//! within `THINS_MAX_PAYLOAD_BYTES` (1024 bytes). Supports `RGB565`,
//! `RGBA8888`, and `INDEXED8` (256-entry palette), `RAW` and `RLE` rectangle
//! uploads with explicit offsets (idempotent over UDP), solid fills, explicit
//! `FB_FLIP` commits, and bidirectional pointer/keyboard input events.

use std::collections::VecDeque;

use eframe::egui;

use crate::proto::codec::{Cursor, Writer};
use crate::proto::constants::*;

// ---------------------------------------------------------------------------
// Wire message structs & codecs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FbFormat {
    Rgb565,
    Rgba8888,
    Indexed8,
}

impl FbFormat {
    pub fn from_u16(v: u16) -> Result<Self, u16> {
        match v {
            THINS_FB_FMT_RGB565 => Ok(Self::Rgb565),
            THINS_FB_FMT_RGBA8888 => Ok(Self::Rgba8888),
            THINS_FB_FMT_INDEXED8 => Ok(Self::Indexed8),
            _ => Err(THINS_ERR_BAD_PACKET),
        }
    }

    pub fn to_u16(self) -> u16 {
        match self {
            Self::Rgb565 => THINS_FB_FMT_RGB565,
            Self::Rgba8888 => THINS_FB_FMT_RGBA8888,
            Self::Indexed8 => THINS_FB_FMT_INDEXED8,
        }
    }

    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb565 => 2,
            Self::Rgba8888 => 4,
            Self::Indexed8 => 1,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rgb565 => "RGB565",
            Self::Rgba8888 => "RGBA8888",
            Self::Indexed8 => "INDEXED8",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FbOpenMsg {
    pub width: u16,
    pub height: u16,
    pub format: FbFormat,
    pub flags: u16,
    pub scale: u16,
}

pub fn encode_fb_open(msg: &FbOpenMsg) -> Vec<u8> {
    let mut w = Writer::new(12);
    w.write_u16(msg.width);
    w.write_u16(msg.height);
    w.write_u16(msg.format.to_u16());
    w.write_u16(msg.flags);
    w.write_u16(msg.scale);
    w.write_u16(0);
    w.into_bytes()
}

pub fn decode_fb_open(payload: &[u8]) -> Result<FbOpenMsg, u16> {
    let mut c = Cursor::new(payload);
    let width = c.read_u16()?;
    let height = c.read_u16()?;
    let format = FbFormat::from_u16(c.read_u16()?)?;
    let flags = c.read_u16()?;
    let scale = c.read_u16()?;
    let _reserved = c.read_u16()?;
    if width == 0 || height == 0 {
        return Err(THINS_ERR_BAD_PACKET);
    }
    if width > THINS_FB_MAX_WIDTH || height > THINS_FB_MAX_HEIGHT {
        return Err(THINS_ERR_QUOTA_EXCEEDED);
    }
    let backing = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4))
        .ok_or(THINS_ERR_QUOTA_EXCEEDED)?;
    if backing > THINS_FB_MAX_BYTES {
        return Err(THINS_ERR_QUOTA_EXCEEDED);
    }
    Ok(FbOpenMsg {
        width,
        height,
        format,
        flags,
        scale: scale.min(8),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FbOpenResp {
    pub width: u16,
    pub height: u16,
    pub format: u16,
    pub max_chunk_bytes: u16,
    pub fb_id: u16,
    pub flags: u16,
}

pub fn encode_fb_open_resp(resp: &FbOpenResp) -> Vec<u8> {
    let mut w = Writer::new(12);
    w.write_u16(resp.width);
    w.write_u16(resp.height);
    w.write_u16(resp.format);
    w.write_u16(resp.max_chunk_bytes);
    w.write_u16(resp.fb_id);
    w.write_u16(resp.flags);
    w.into_bytes()
}

pub fn decode_fb_open_resp(payload: &[u8]) -> Result<FbOpenResp, u16> {
    let mut c = Cursor::new(payload);
    Ok(FbOpenResp {
        width: c.read_u16()?,
        height: c.read_u16()?,
        format: c.read_u16()?,
        max_chunk_bytes: c.read_u16()?,
        fb_id: c.read_u16()?,
        flags: c.read_u16()?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FbRectMsg {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub offset: u32,
    pub encoding: u16,
    pub data: Vec<u8>,
}

pub fn encode_fb_rect(msg: &FbRectMsg) -> Result<Vec<u8>, u16> {
    if msg.data.len() > THINS_FB_MAX_DATA_BYTES {
        return Err(THINS_ERR_QUOTA_EXCEEDED);
    }
    let mut w = Writer::new(16 + msg.data.len() + 2);
    w.write_u16(msg.x);
    w.write_u16(msg.y);
    w.write_u16(msg.w);
    w.write_u16(msg.h);
    w.write_u32_words(msg.offset);
    w.write_u16(msg.data.len() as u16);
    w.write_u16(msg.encoding);
    w.write_padded_bytes(&msg.data);
    Ok(w.into_bytes())
}

pub fn decode_fb_rect(payload: &[u8]) -> Result<FbRectMsg, u16> {
    let mut c = Cursor::new(payload);
    let x = c.read_u16()?;
    let y = c.read_u16()?;
    let w = c.read_u16()?;
    let h = c.read_u16()?;
    let offset = c.read_u32_words()?;
    let data_len = c.read_u16()? as usize;
    let encoding = c.read_u16()?;
    if w == 0 || h == 0 || data_len > THINS_FB_MAX_DATA_BYTES {
        return Err(THINS_ERR_BAD_PACKET);
    }
    if encoding != THINS_FB_ENC_RAW && encoding != THINS_FB_ENC_RLE {
        return Err(THINS_ERR_BAD_PACKET);
    }
    let data = c.read_padded_bytes(data_len)?.to_vec();
    Ok(FbRectMsg {
        x,
        y,
        w,
        h,
        offset,
        encoding,
        data,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FbFillMsg {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub color: u32,
}

pub fn encode_fb_fill(msg: &FbFillMsg) -> Vec<u8> {
    let mut w = Writer::new(16);
    w.write_u16(msg.x);
    w.write_u16(msg.y);
    w.write_u16(msg.w);
    w.write_u16(msg.h);
    w.write_u32_words(msg.color);
    w.write_u16(0);
    w.write_u16(0);
    w.into_bytes()
}

pub fn decode_fb_fill(payload: &[u8]) -> Result<FbFillMsg, u16> {
    let mut c = Cursor::new(payload);
    let x = c.read_u16()?;
    let y = c.read_u16()?;
    let w = c.read_u16()?;
    let h = c.read_u16()?;
    let color = c.read_u32_words()?;
    let _r0 = c.read_u16()?;
    let _r1 = c.read_u16()?;
    if w == 0 || h == 0 {
        return Err(THINS_ERR_BAD_PACKET);
    }
    Ok(FbFillMsg { x, y, w, h, color })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FbPaletteMsg {
    pub start: u16,
    pub entries: Vec<[u8; 4]>,
}

pub fn encode_fb_palette(msg: &FbPaletteMsg) -> Result<Vec<u8>, u16> {
    if msg.entries.len() > THINS_FB_MAX_PALETTE_PER_MSG {
        return Err(THINS_ERR_QUOTA_EXCEEDED);
    }
    let mut w = Writer::new(4 + msg.entries.len() * 4);
    w.write_u16(msg.start);
    w.write_u16(msg.entries.len() as u16);
    for e in &msg.entries {
        let lo = u16::from_le_bytes([e[0], e[1]]);
        let hi = u16::from_le_bytes([e[2], e[3]]);
        w.write_u16(lo);
        w.write_u16(hi);
    }
    Ok(w.into_bytes())
}

pub fn decode_fb_palette(payload: &[u8]) -> Result<FbPaletteMsg, u16> {
    let mut c = Cursor::new(payload);
    let start = c.read_u16()?;
    let count = c.read_u16()? as usize;
    if count > THINS_FB_MAX_PALETTE_PER_MSG || (start as usize) + count > 256 {
        return Err(THINS_ERR_BAD_PACKET);
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let lo = c.read_u16()?.to_le_bytes();
        let hi = c.read_u16()?.to_le_bytes();
        entries.push([lo[0], lo[1], hi[0], hi[1]]);
    }
    Ok(FbPaletteMsg { start, entries })
}

pub fn encode_fb_flip(frame_no: u32) -> Vec<u8> {
    let mut w = Writer::new(4);
    w.write_u32_words(frame_no);
    w.into_bytes()
}

pub fn decode_fb_flip(payload: &[u8]) -> Result<Option<u32>, u16> {
    if payload.is_empty() {
        return Ok(None);
    }
    let mut c = Cursor::new(payload);
    Ok(Some(c.read_u32_words()?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FbInputEvent {
    pub kind: u16,
    pub modifiers: u16,
    pub x: u16,
    pub y: u16,
    pub code: u16,
    pub ch: u16,
    pub buttons: u16,
    pub extra: u16,
}

pub fn encode_fb_input(evt: &FbInputEvent) -> Vec<u8> {
    let mut w = Writer::new(16);
    w.write_u16(evt.kind);
    w.write_u16(evt.modifiers);
    w.write_u16(evt.x);
    w.write_u16(evt.y);
    w.write_u16(evt.code);
    w.write_u16(evt.ch);
    w.write_u16(evt.buttons);
    w.write_u16(evt.extra);
    w.into_bytes()
}

pub fn decode_fb_input(payload: &[u8]) -> Result<FbInputEvent, u16> {
    let mut c = Cursor::new(payload);
    Ok(FbInputEvent {
        kind: c.read_u16()?,
        modifiers: c.read_u16()?,
        x: c.read_u16()?,
        y: c.read_u16()?,
        code: c.read_u16()?,
        ch: c.read_u16()?,
        buttons: c.read_u16()?,
        extra: c.read_u16()?,
    })
}

// ---------------------------------------------------------------------------
// Pixel helpers
// ---------------------------------------------------------------------------

#[inline]
pub fn rgb565_to_rgba(v: u16) -> [u8; 4] {
    let r5 = ((v >> 11) & 0x1F) as u8;
    let g6 = ((v >> 5) & 0x3F) as u8;
    let b5 = (v & 0x1F) as u8;
    let r = (r5 << 3) | (r5 >> 2);
    let g = (g6 << 2) | (g6 >> 4);
    let b = (b5 << 3) | (b5 >> 2);
    [r, g, b, 255]
}

#[inline]
pub fn pack_rgb565(r: u8, g: u8, b: u8) -> u16 {
    (((r as u16) & 0xF8) << 8) | (((g as u16) & 0xFC) << 3) | ((b as u16) >> 3)
}

fn default_palette() -> Vec<[u8; 4]> {
    // Classic 16-color CGA/EGA base + 6x6x6 cube + grayscale ramp.
    let mut pal = vec![[0u8, 0, 0, 255]; 256];
    let base: [[u8; 3]; 16] = [
        [0, 0, 0],
        [0, 0, 170],
        [0, 170, 0],
        [0, 170, 170],
        [170, 0, 0],
        [170, 0, 170],
        [170, 85, 0],
        [170, 170, 170],
        [85, 85, 85],
        [85, 85, 255],
        [85, 255, 85],
        [85, 255, 255],
        [255, 85, 85],
        [255, 85, 255],
        [255, 255, 85],
        [255, 255, 255],
    ];
    for (i, rgb) in base.iter().enumerate() {
        pal[i] = [rgb[0], rgb[1], rgb[2], 255];
    }
    let mut idx = 16;
    for r in 0..6 {
        for g in 0..6 {
            for b in 0..6 {
                pal[idx] = [r * 51, g * 51, b * 51, 255];
                idx += 1;
            }
        }
    }
    for i in 0..24 {
        let v = (8 + i * 10) as u8;
        pal[idx + i] = [v, v, v, 255];
    }
    pal
}

// ---------------------------------------------------------------------------
// Server-side framebuffer state (shared between PacketRouter and UI)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct FramebufferState {
    pub width: u16,
    pub height: u16,
    pub format: FbFormat,
    pub scale: u16,
    pub rgba: Vec<u8>,
    pub palette: Vec<[u8; 4]>,
    pub dirty: bool,
    pub pending_show: bool,
    pub frame_no: u32,
    pub revision: u64,
    pub rects_received: u64,
    pub bytes_received: u64,
    pub open_seq: u64,
}

impl FramebufferState {
    pub fn new(msg: &FbOpenMsg, open_seq: u64) -> Self {
        let len = (msg.width as usize) * (msg.height as usize) * 4;
        let mut rgba = vec![0u8; len];
        // Opaque black background by default.
        for px in rgba.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Self {
            width: msg.width,
            height: msg.height,
            format: msg.format,
            scale: if msg.scale == 0 { 1 } else { msg.scale.min(8) },
            rgba,
            palette: default_palette(),
            dirty: true,
            pending_show: (msg.flags & THINS_FB_FLAG_SHOW) != 0,
            frame_no: 0,
            revision: 1,
            rects_received: 0,
            bytes_received: 0,
            open_seq,
        }
    }

    pub fn clear(&mut self) {
        for px in self.rgba.chunks_exact_mut(4) {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
            px[3] = 255;
        }
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    fn check_rect(&self, x: u16, y: u16, w: u16, h: u16) -> Result<(), u16> {
        if w == 0 || h == 0 {
            return Err(THINS_ERR_BAD_PACKET);
        }
        let x2 = (x as u32).saturating_add(w as u32);
        let y2 = (y as u32).saturating_add(h as u32);
        if x2 > self.width as u32 || y2 > self.height as u32 {
            return Err(THINS_ERR_BAD_PACKET);
        }
        Ok(())
    }

    #[inline]
    fn set_pixel_rgba(&mut self, x: usize, y: usize, color: [u8; 4]) {
        let idx = (y * self.width as usize + x) * 4;
        if idx + 4 <= self.rgba.len() {
            self.rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }

    #[inline]
    fn decode_color_word(&self, color: u32) -> [u8; 4] {
        match self.format {
            FbFormat::Rgb565 => rgb565_to_rgba((color & 0xFFFF) as u16),
            FbFormat::Rgba8888 => color.to_le_bytes(),
            FbFormat::Indexed8 => self.palette[(color & 0xFF) as usize],
        }
    }

    pub fn apply_palette(&mut self, msg: &FbPaletteMsg) {
        let start = msg.start as usize;
        for (i, entry) in msg.entries.iter().enumerate() {
            if let Some(slot) = self.palette.get_mut(start + i) {
                *slot = *entry;
            }
        }
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn apply_fill(&mut self, msg: &FbFillMsg) -> Result<(), u16> {
        self.check_rect(msg.x, msg.y, msg.w, msg.h)?;
        let color = self.decode_color_word(msg.color);
        let x0 = msg.x as usize;
        let y0 = msg.y as usize;
        let x1 = x0 + msg.w as usize;
        let y1 = y0 + msg.h as usize;
        let stride = self.width as usize;
        for y in y0..y1 {
            let row = y * stride * 4;
            for x in x0..x1 {
                let idx = row + x * 4;
                self.rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
        self.rects_received = self.rects_received.saturating_add(1);
        Ok(())
    }

    pub fn apply_rect(&mut self, msg: &FbRectMsg, more: bool) -> Result<(), u16> {
        self.check_rect(msg.x, msg.y, msg.w, msg.h)?;
        let rect_pixels = (msg.w as usize) * (msg.h as usize);
        let bpp = self.format.bytes_per_pixel();

        match msg.encoding {
            THINS_FB_ENC_RAW => {
                if msg.data.len() % bpp != 0 {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let start_byte = msg.offset as usize;
                if start_byte % bpp != 0 {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let total_bytes = rect_pixels * bpp;
                if start_byte.saturating_add(msg.data.len()) > total_bytes {
                    return Err(THINS_ERR_BAD_PACKET);
                }
                let mut px_index = start_byte / bpp;
                let rw = msg.w as usize;
                let rx = msg.x as usize;
                let ry = msg.y as usize;
                for chunk in msg.data.chunks_exact(bpp) {
                    let dx = px_index % rw;
                    let dy = px_index / rw;
                    let color = match self.format {
                        FbFormat::Rgb565 => rgb565_to_rgba(u16::from_le_bytes([chunk[0], chunk[1]])),
                        FbFormat::Rgba8888 => [chunk[0], chunk[1], chunk[2], chunk[3]],
                        FbFormat::Indexed8 => self.palette[chunk[0] as usize],
                    };
                    self.set_pixel_rgba(rx + dx, ry + dy, color);
                    px_index += 1;
                }
            }
            THINS_FB_ENC_RLE => {
                let mut px_index = msg.offset as usize;
                let rw = msg.w as usize;
                let rx = msg.x as usize;
                let ry = msg.y as usize;
                let mut pos = 0usize;
                while pos < msg.data.len() {
                    let (count, color) = match self.format {
                        FbFormat::Indexed8 => {
                            if pos + 2 > msg.data.len() {
                                return Err(THINS_ERR_BAD_PACKET);
                            }
                            let c = msg.data[pos] as usize;
                            let idx = msg.data[pos + 1] as usize;
                            pos += 2;
                            (c, self.palette[idx])
                        }
                        FbFormat::Rgb565 => {
                            if pos + 4 > msg.data.len() {
                                return Err(THINS_ERR_BAD_PACKET);
                            }
                            let c = u16::from_le_bytes([msg.data[pos], msg.data[pos + 1]]) as usize;
                            let v = u16::from_le_bytes([msg.data[pos + 2], msg.data[pos + 3]]);
                            pos += 4;
                            (c, rgb565_to_rgba(v))
                        }
                        FbFormat::Rgba8888 => {
                            if pos + 6 > msg.data.len() {
                                return Err(THINS_ERR_BAD_PACKET);
                            }
                            let c = u16::from_le_bytes([msg.data[pos], msg.data[pos + 1]]) as usize;
                            let col = [
                                msg.data[pos + 2],
                                msg.data[pos + 3],
                                msg.data[pos + 4],
                                msg.data[pos + 5],
                            ];
                            pos += 6;
                            (c, col)
                        }
                    };
                    if count == 0 || px_index.saturating_add(count) > rect_pixels {
                        return Err(THINS_ERR_BAD_PACKET);
                    }
                    for _ in 0..count {
                        let dx = px_index % rw;
                        let dy = px_index / rw;
                        self.set_pixel_rgba(rx + dx, ry + dy, color);
                        px_index += 1;
                    }
                }
            }
            _ => return Err(THINS_ERR_BAD_PACKET),
        }

        self.bytes_received = self.bytes_received.saturating_add(msg.data.len() as u64);
        self.rects_received = self.rects_received.saturating_add(1);
        if !more {
            self.dirty = true;
            self.revision = self.revision.wrapping_add(1);
        }
        Ok(())
    }

    pub fn flip(&mut self, frame_no: Option<u32>) {
        self.frame_no = frame_no.unwrap_or_else(|| self.frame_no.wrapping_add(1));
        self.dirty = true;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn to_color_image(&self) -> egui::ColorImage {
        egui::ColorImage::from_rgba_unmultiplied(
            [self.width as usize, self.height as usize],
            &self.rgba,
        )
    }

    pub fn pixel_at(&self, x: u16, y: u16) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let idx = (y as usize * self.width as usize + x as usize) * 4;
        Some([
            self.rgba[idx],
            self.rgba[idx + 1],
            self.rgba[idx + 2],
            self.rgba[idx + 3],
        ])
    }
}

// ---------------------------------------------------------------------------
// egui Window / Texture presenter
// ---------------------------------------------------------------------------

pub struct FramebufferWindow {
    pub title: String,
    pub session_id: u16,
    pub width: u16,
    pub height: u16,
    pub format: FbFormat,
    pub zoom: f32,
    pub frame_no: u32,
    pub rects_received: u64,
    pub bytes_received: u64,
    pub last_pointer: Option<(u16, u16)>,
    pub held_buttons: u16,
    texture: Option<egui::TextureHandle>,
    uploaded_revision: u64,
    uploaded_open_seq: u64,
    input_queue: VecDeque<FbInputEvent>,
}

impl FramebufferWindow {
    pub fn new(title: impl Into<String>, session_id: u16) -> Self {
        Self {
            title: title.into(),
            session_id,
            width: 0,
            height: 0,
            format: FbFormat::Rgb565,
            zoom: 1.0,
            frame_no: 0,
            rects_received: 0,
            bytes_received: 0,
            last_pointer: None,
            held_buttons: 0,
            texture: None,
            uploaded_revision: 0,
            uploaded_open_seq: 0,
            input_queue: VecDeque::new(),
        }
    }

    pub fn sync_from_state(&mut self, ctx: &egui::Context, fb: &mut FramebufferState) {
        let reopened = self.uploaded_open_seq != fb.open_seq;
        if reopened {
            self.width = fb.width;
            self.height = fb.height;
            self.format = fb.format;
            self.zoom = (fb.scale.max(1) as f32).clamp(1.0, 8.0);
            self.uploaded_open_seq = fb.open_seq;
            self.texture = None;
        }
        self.frame_no = fb.frame_no;
        self.rects_received = fb.rects_received;
        self.bytes_received = fb.bytes_received;

        if reopened || fb.dirty || self.uploaded_revision != fb.revision || self.texture.is_none() {
            let image = fb.to_color_image();
            if let Some(tex) = &mut self.texture {
                if !reopened {
                    tex.set(image, egui::TextureOptions::NEAREST);
                } else {
                    *tex = ctx.load_texture(
                        format!("thinsrv_fb_{}", self.session_id),
                        image,
                        egui::TextureOptions::NEAREST,
                    );
                }
            } else {
                self.texture = Some(ctx.load_texture(
                    format!("thinsrv_fb_{}", self.session_id),
                    image,
                    egui::TextureOptions::NEAREST,
                ));
            }
            self.uploaded_revision = fb.revision;
            fb.dirty = false;
        }
    }

    pub fn drain_input(&mut self) -> Vec<FbInputEvent> {
        self.input_queue.drain(..).collect()
    }

    pub fn show_window(&mut self, ctx: &egui::Context, open: &mut bool) {
        let was_open = *open;
        let title = self.title.clone();
        egui::Window::new(title)
            .id(egui::Id::unique(("fb_window", self.session_id)))
            .open(open)
            .resizable(true)
            .show(ctx, |ui| {
                self.render(ui);
            });
        if was_open && !*open {
            self.input_queue.push_back(FbInputEvent {
                kind: THINS_FB_EVT_CLOSE,
                modifiers: 0,
                x: 0,
                y: 0,
                code: 0,
                ch: 0,
                buttons: 0,
                extra: 0,
            });
        }
    }

    pub fn render(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong(format!("{}x{}", self.width, self.height));
            ui.label(self.format.label());
            ui.separator();
            if ui.small_button("-").clicked() {
                self.zoom = (self.zoom - 1.0).clamp(1.0, 8.0);
            }
            ui.label(format!("{:.0}x", self.zoom));
            if ui.small_button("+").clicked() {
                self.zoom = (self.zoom + 1.0).clamp(1.0, 8.0);
            }
            if ui.small_button("1x").clicked() {
                self.zoom = 1.0;
            }
            ui.separator();
            ui.label(format!(
                "frame {}  rects {}  {} B",
                self.frame_no, self.rects_received, self.bytes_received
            ));
            if let Some((px, py)) = self.last_pointer {
                ui.label(format!("({px},{py})"));
            }
        });
        ui.separator();

        let Some(tex) = self.texture.as_ref() else {
            ui.label("No framebuffer allocated.");
            return;
        };

        let display_size = egui::vec2(self.width as f32 * self.zoom, self.height as f32 * self.zoom);
        let (rect, resp) = ui.allocate_exact_size(display_size, egui::Sense::click_and_drag());
        if resp.clicked() || resp.drag_started() {
            resp.request_focus();
        }
        ui.painter().image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );

        let fb_w = self.width;
        let fb_h = self.height;
        let to_fb = |pos: egui::Pos2| -> (u16, u16) {
            let rx = ((pos.x - rect.min.x) / rect.width().max(1.0)).clamp(0.0, 1.0);
            let ry = ((pos.y - rect.min.y) / rect.height().max(1.0)).clamp(0.0, 1.0);
            let x = ((rx * fb_w as f32).floor() as i32).clamp(0, fb_w.saturating_sub(1) as i32);
            let y = ((ry * fb_h as f32).floor() as i32).clamp(0, fb_h.saturating_sub(1) as i32);
            (x as u16, y as u16)
        };

        let mods = ui.ctx().input(|i| modifiers_bits(i.modifiers));

        if let Some(pos) = resp.hover_pos().or_else(|| resp.interact_pointer_pos()) {
            let (fx, fy) = to_fb(pos);
            if self.last_pointer != Some((fx, fy)) {
                self.last_pointer = Some((fx, fy));
                self.input_queue.push_back(FbInputEvent {
                    kind: THINS_FB_EVT_PTR_MOVE,
                    modifiers: mods,
                    x: fx,
                    y: fy,
                    code: 0,
                    ch: 0,
                    buttons: self.held_buttons,
                    extra: 0,
                });
            }
        }

        let (px, py) = self.last_pointer.unwrap_or((0, 0));
        let ptr_events: Vec<egui::Event> = ui.ctx().input(|i| i.events.clone());
        for ev in ptr_events {
            match ev {
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                } if rect.contains(pos) || (!pressed && self.held_buttons != 0) => {
                    let (fx, fy) = to_fb(pos);
                    let (code, bit) = match button {
                        egui::PointerButton::Primary => (1u16, 1u16 << 0),
                        egui::PointerButton::Secondary => (2u16, 1u16 << 1),
                        egui::PointerButton::Middle => (3u16, 1u16 << 2),
                        _ => continue,
                    };
                    if pressed {
                        self.held_buttons |= bit;
                    } else {
                        self.held_buttons &= !bit;
                    }
                    self.input_queue.push_back(FbInputEvent {
                        kind: if pressed {
                            THINS_FB_EVT_PTR_DOWN
                        } else {
                            THINS_FB_EVT_PTR_UP
                        },
                        modifiers: modifiers_bits(modifiers),
                        x: fx,
                        y: fy,
                        code,
                        ch: 0,
                        buttons: self.held_buttons,
                        extra: 0,
                    });
                }
                egui::Event::MouseWheel {
                    delta, modifiers, ..
                } if resp.hovered() || resp.has_focus() => {
                    let dx = (delta.x.round() as i16) as u16;
                    let dy = (delta.y.round() as i16) as u16;
                    if dx != 0 || dy != 0 {
                        self.input_queue.push_back(FbInputEvent {
                            kind: THINS_FB_EVT_SCROLL,
                            modifiers: modifiers_bits(modifiers),
                            x: px,
                            y: py,
                            code: dx,
                            ch: 0,
                            buttons: self.held_buttons,
                            extra: dy,
                        });
                    }
                }
                egui::Event::Key {
                    key,
                    pressed,
                    modifiers,
                    ..
                } if resp.has_focus() => {
                    if let Some(code) = map_egui_key(key) {
                        self.input_queue.push_back(FbInputEvent {
                            kind: if pressed {
                                THINS_FB_EVT_KEY_DOWN
                            } else {
                                THINS_FB_EVT_KEY_UP
                            },
                            modifiers: modifiers_bits(modifiers),
                            x: px,
                            y: py,
                            code,
                            ch: 0,
                            buttons: self.held_buttons,
                            extra: 0,
                        });
                    }
                }
                egui::Event::Text(text) if resp.has_focus() => {
                    for ch in text.chars() {
                        let c = ch as u32;
                        if c <= u16::MAX as u32 {
                            self.input_queue.push_back(FbInputEvent {
                                kind: THINS_FB_EVT_KEY_DOWN,
                                modifiers: mods,
                                x: px,
                                y: py,
                                code: ch.to_ascii_uppercase() as u16,
                                ch: c as u16,
                                buttons: self.held_buttons,
                                extra: 0,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn modifiers_bits(m: egui::Modifiers) -> u16 {
    let mut bits = 0u16;
    if m.command {
        bits |= 1 << 0;
    }
    if m.shift {
        bits |= 1 << 1;
    }
    if m.alt {
        bits |= 1 << 2;
    }
    if m.ctrl {
        bits |= 1 << 3;
    }
    bits
}

fn map_egui_key(key: egui::Key) -> Option<u16> {
    use egui::Key;
    let code = match key {
        Key::F1 => 257,
        Key::F2 => 258,
        Key::F3 => 259,
        Key::F4 => 260,
        Key::F5 => 261,
        Key::F6 => 262,
        Key::F7 => 263,
        Key::F8 => 264,
        Key::F9 => 265,
        Key::F10 => 266,
        Key::F11 => 267,
        Key::F12 => 268,
        Key::Escape => 269,
        Key::Enter => 270,
        Key::Tab => 271,
        Key::Backspace => 272,
        Key::Delete => 273,
        Key::ArrowLeft => 274,
        Key::ArrowRight => 275,
        Key::ArrowUp => 276,
        Key::ArrowDown => 277,
        Key::Home => 278,
        Key::End => 279,
        Key::PageUp => 280,
        Key::PageDown => 281,
        Key::Space => b' ' as u16,
        Key::A => b'A' as u16,
        Key::B => b'B' as u16,
        Key::C => b'C' as u16,
        Key::D => b'D' as u16,
        Key::E => b'E' as u16,
        Key::F => b'F' as u16,
        Key::G => b'G' as u16,
        Key::H => b'H' as u16,
        Key::I => b'I' as u16,
        Key::J => b'J' as u16,
        Key::K => b'K' as u16,
        Key::L => b'L' as u16,
        Key::M => b'M' as u16,
        Key::N => b'N' as u16,
        Key::O => b'O' as u16,
        Key::P => b'P' as u16,
        Key::Q => b'Q' as u16,
        Key::R => b'R' as u16,
        Key::S => b'S' as u16,
        Key::T => b'T' as u16,
        Key::U => b'U' as u16,
        Key::V => b'V' as u16,
        Key::W => b'W' as u16,
        Key::X => b'X' as u16,
        Key::Y => b'Y' as u16,
        Key::Z => b'Z' as u16,
        Key::Num0 => b'0' as u16,
        Key::Num1 => b'1' as u16,
        Key::Num2 => b'2' as u16,
        Key::Num3 => b'3' as u16,
        Key::Num4 => b'4' as u16,
        Key::Num5 => b'5' as u16,
        Key::Num6 => b'6' as u16,
        Key::Num7 => b'7' as u16,
        Key::Num8 => b'8' as u16,
        Key::Num9 => b'9' as u16,
        _ => return None,
    };
    Some(code)
}
