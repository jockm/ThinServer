use std::collections::VecDeque;

use eframe::egui;

/// Serial console protocol opcodes.
pub const CONSOLE_ATTACH: u8 = 0x80;
pub const CONSOLE_DETACH: u8 = 0x81;
pub const CONSOLE_TX: u8 = 0x82;
pub const CONSOLE_RX: u8 = 0x83;

pub const TERMINAL_COLS: usize = 80;
pub const TERMINAL_ROWS: usize = 25;
pub const DEFAULT_SCROLLBACK_LIMIT: usize = 5_000;

const DEFAULT_FONT_SIZE: f32 = 14.0_f32;
const MIN_FONT_SIZE: f32 = 8.0_f32;
const MAX_FONT_SIZE: f32 = 36.0_f32;
const FONT_STEP: f32 = 2.0_f32;
const SCROLLBAR_WIDTH: f32 = 10.0_f32;

/// Formats a baud rate concisely (e.g. `1_000_000` -> `"1M"`, `115_200` -> `"115.2K"`, `9_600` -> `"9.6K"`).
pub fn format_baud_rate(baud: u32) -> String {
    if baud >= 1_000_000 {
        let whole = baud / 1_000_000;
        let rem = baud % 1_000_000;
        if rem == 0 {
            format!("{whole}M")
        } else {
            let frac = format!("{rem:06}");
            format!("{whole}.{}M", frac.trim_end_matches('0'))
        }
    } else if baud >= 1_000 {
        let whole = baud / 1_000;
        let rem = baud % 1_000;
        if rem == 0 {
            format!("{whole}K")
        } else {
            let frac = format!("{rem:03}");
            format!("{whole}.{}K", frac.trim_end_matches('0'))
        }
    } else {
        baud.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsoleTheme {
    Light,
    Dark,
    Ocean,
}

impl ConsoleTheme {
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::Ocean];

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::Ocean => "Ocean",
        }
    }

    pub fn default_fg(self) -> egui::Color32 {
        match self {
            Self::Light => egui::Color32::from_rgb(0, 0, 0),
            Self::Dark => egui::Color32::from_rgb(255, 255, 255),
            Self::Ocean => egui::Color32::from_rgb(255, 255, 255),
        }
    }

    pub fn default_bg(self) -> egui::Color32 {
        match self {
            Self::Light => egui::Color32::from_rgb(255, 255, 255),
            Self::Dark => egui::Color32::from_rgb(0, 0, 0),
            Self::Ocean => egui::Color32::from_rgb(40, 91, 191),
        }
    }

    pub fn selection_bg(self) -> egui::Color32 {
        match self {
            Self::Light => egui::Color32::from_rgba_unmultiplied(60, 120, 220, 90),
            Self::Dark => egui::Color32::from_rgba_unmultiplied(120, 175, 255, 95),
            Self::Ocean => egui::Color32::from_rgba_unmultiplied(255, 255, 255, 85),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCell {
    pub ch: char,
    pub fg: Option<egui::Color32>,
    pub bg: Option<egui::Color32>,
    pub bold: bool,
    pub underline: bool,
    pub inverse: bool,
}

impl Default for TerminalCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: None,
            bg: None,
            bold: false,
            underline: false,
            inverse: false,
        }
    }
}

#[derive(Debug, Clone)]
enum AnsiParseState {
    Normal,
    Escape,
    Csi { params: String, intermediates: String },
}

#[derive(Debug, Clone, Copy)]
struct PenStyle {
    fg: Option<egui::Color32>,
    bg: Option<egui::Color32>,
    bold: bool,
    underline: bool,
    inverse: bool,
}

impl Default for PenStyle {
    fn default() -> Self {
        Self {
            fg: None,
            bg: None,
            bold: false,
            underline: false,
            inverse: false,
        }
    }
}

/// 80x25 ANSI terminal emulator UI for `egui` with `+` / `-` font scaling and theme selector.
pub struct SerialConsoleWindow {
    pub title: String,
    pub session_id: u16,
    pub attached: bool,
    pub font_size: f32,
    pub theme: ConsoleTheme,
    pub cr_on_enter: bool,

    cells: Vec<TerminalCell>,
    scrollback: VecDeque<Vec<TerminalCell>>,
    pub scrollback_limit: usize,
    scroll_offset: usize,
    scroll_pixel_accum: f32,
    selection_anchor: Option<(usize, usize)>,
    selection_cursor: Option<(usize, usize)>,
    cursor_col: usize,
    cursor_row: usize,
    saved_cursor: (usize, usize),
    cursor_visible: bool,
    autowrap: bool,
    pen: PenStyle,
    parse_state: AnsiParseState,
    utf8_buf: Vec<u8>,

    tx_queue: VecDeque<Vec<u8>>,
    pub clipboard_cache: String,
    pub tx_bytes_total: u64,
    pub rx_bytes_total: u64,
    pub last_status: String,
}

impl Default for SerialConsoleWindow {
    fn default() -> Self {
        Self::new("Serial Console (80x25)", 1)
    }
}

impl SerialConsoleWindow {
    pub fn new(title: impl Into<String>, session_id: u16) -> Self {
        Self {
            title: title.into(),
            session_id,
            attached: false,
            font_size: DEFAULT_FONT_SIZE,
            theme: ConsoleTheme::Light,
            cr_on_enter: true,
            cells: vec![TerminalCell::default(); TERMINAL_COLS * TERMINAL_ROWS],
            scrollback: VecDeque::new(),
            scrollback_limit: DEFAULT_SCROLLBACK_LIMIT,
            scroll_offset: 0,
            scroll_pixel_accum: 0.0,
            selection_anchor: None,
            selection_cursor: None,
            cursor_col: 0,
            cursor_row: 0,
            saved_cursor: (0, 0),
            cursor_visible: true,
            autowrap: true,
            pen: PenStyle::default(),
            parse_state: AnsiParseState::Normal,
            utf8_buf: Vec::new(),
            tx_queue: VecDeque::new(),
            clipboard_cache: String::new(),
            tx_bytes_total: 0,
            rx_bytes_total: 0,
            last_status: "Detached".to_string(),
        }
    }

    /// Call when `CONSOLE_ATTACH` (`0x80`) is received.
    pub fn on_console_attach(&mut self, reset_screen: bool) {
        self.attached = true;
        self.cursor_visible = true;
        self.last_status = format!("Attached (session {})", self.session_id);
        if reset_screen {
            self.clear_screen();
        }
    }

    /// Call when `CONSOLE_DETACH` (`0x81`) is received.
    pub fn on_console_detach(&mut self, reason: Option<&str>) {
        self.attached = false;
        self.last_status = match reason {
            Some(r) if !r.is_empty() => format!("Detached: {r}"),
            _ => "Detached".to_string(),
        };
    }

    /// Call when `CONSOLE_RX` (`0x83`) delivers incoming bytes from the serial target.
    pub fn on_console_rx(&mut self, bytes: &[u8]) {
        self.rx_bytes_total = self.rx_bytes_total.saturating_add(bytes.len() as u64);
        for &b in bytes {
            self.process_rx_byte(b);
        }
    }

    /// Queue outbound bytes to emit as `CONSOLE_TX` (`0x82`) when attached.
    pub fn on_console_tx(&mut self, bytes: &[u8]) -> bool {
        if !self.attached || bytes.is_empty() {
            return false;
        }
        self.scroll_offset = 0;
        self.scroll_pixel_accum = 0.0;
        self.tx_bytes_total = self.tx_bytes_total.saturating_add(bytes.len() as u64);
        self.tx_queue.push_back(bytes.to_vec());
        true
    }

    /// Drain pending `CONSOLE_TX` (`0x82`) byte chunks for your transport/router layer.
    pub fn drain_tx(&mut self) -> Vec<Vec<u8>> {
        self.tx_queue.drain(..).collect()
    }

    /// Enlarge terminal text size using the `+` action.
    pub fn zoom_in(&mut self) {
        self.font_size = (self.font_size + FONT_STEP).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    }

    /// Shrink terminal text size using the `-` action.
    pub fn zoom_out(&mut self) {
        self.font_size = (self.font_size - FONT_STEP).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
    }

    /// Reset terminal text size back to default.
    pub fn reset_zoom(&mut self) {
        self.font_size = DEFAULT_FONT_SIZE;
    }

    pub fn clear_screen(&mut self) {
        self.cells.fill(TerminalCell::default());
        self.cursor_col = 0;
        self.cursor_row = 0;
        self.pen = PenStyle::default();
        self.parse_state = AnsiParseState::Normal;
        self.utf8_buf.clear();
        self.clear_selection();
    }

    pub fn clear_scrollback(&mut self) {
        self.scrollback.clear();
        self.scroll_offset = 0;
        self.scroll_pixel_accum = 0.0;
        self.clear_selection();
    }

    /// Clears the active screen, scrollback history, and selection (like ⌘K on macOS Terminal).
    pub fn clear_all(&mut self) {
        self.clear_screen();
        self.clear_scrollback();
    }

    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
        self.selection_cursor = None;
    }

    /// Number of lines currently stored in the scrollback buffer.
    pub fn scrollback_len(&self) -> usize {
        self.scrollback.len()
    }

    /// Current upward scroll offset in lines (`0` = live bottom view).
    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// Set the upward scroll offset, clamped to `0..=scrollback_len()`.
    pub fn set_scroll_offset(&mut self, offset: usize) {
        self.scroll_offset = offset.min(self.scrollback.len());
    }

    /// Programmatically set a mouse selection using `(col, abs_row)` coordinates
    /// where `abs_row` indexes across `scrollback` followed by active screen rows.
    pub fn set_selection(&mut self, anchor: (usize, usize), cursor: (usize, usize)) {
        let max_row = self.scrollback.len() + TERMINAL_ROWS - 1;
        let clamp = |(c, r): (usize, usize)| (c.min(TERMINAL_COLS - 1), r.min(max_row));
        self.selection_anchor = Some(clamp(anchor));
        self.selection_cursor = Some(clamp(cursor));
    }

    /// Returns normalized selection bounds `((start_col, start_abs_row), (end_col, end_abs_row))`.
    pub fn selected_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let a = self.selection_anchor?;
        let b = self.selection_cursor?;
        let key = |p: (usize, usize)| (p.1, p.0);
        if key(a) <= key(b) {
            Some((a, b))
        } else {
            Some((b, a))
        }
    }

    fn cell_at_abs(&self, col: usize, abs_row: usize) -> TerminalCell {
        let sb_len = self.scrollback.len();
        if abs_row < sb_len {
            self.scrollback[abs_row]
                .get(col)
                .copied()
                .unwrap_or_default()
        } else {
            let screen_row = abs_row - sb_len;
            if screen_row < TERMINAL_ROWS {
                self.cells[Self::cell_idx(col, screen_row)]
            } else {
                TerminalCell::default()
            }
        }
    }

    /// Extracts the currently selected text across scrollback and visible screen, if any.
    pub fn extract_selected_text(&self) -> Option<String> {
        let ((start_col, start_row), (end_col, end_row)) = self.selected_range()?;
        let mut lines = Vec::with_capacity(end_row.saturating_sub(start_row) + 1);
        for abs_row in start_row..=end_row {
            let c_start = if abs_row == start_row { start_col } else { 0 };
            let c_end = if abs_row == end_row {
                end_col.min(TERMINAL_COLS - 1)
            } else {
                TERMINAL_COLS - 1
            };
            let mut line = String::new();
            if c_start <= c_end {
                for col in c_start..=c_end {
                    line.push(self.cell_at_abs(col, abs_row).ch);
                }
            }
            lines.push(line.trim_end().to_string());
        }
        Some(lines.join("\n"))
    }

    /// Extracts the visible terminal screen text.
    pub fn extract_visible_text(&self) -> String {
        let top_abs_row = self.scrollback.len().saturating_sub(self.scroll_offset);
        let mut text = String::new();
        for row in 0..TERMINAL_ROWS {
            let abs_row = top_abs_row + row;
            for col in 0..TERMINAL_COLS {
                text.push(self.cell_at_abs(col, abs_row).ch);
            }
            text.push('\n');
        }
        text
    }

    fn copy_to_clipboard(&mut self, ctx: &egui::Context) {
        let text = self
            .extract_selected_text()
            .unwrap_or_else(|| self.extract_visible_text());
        self.clipboard_cache = text.clone();
        ctx.copy_text(text);
    }

    fn paste_from_clipboard(&mut self) {
        if !self.attached || self.clipboard_cache.is_empty() {
            return;
        }
        let payload = self.clipboard_cache.clone();
        let bytes = if self.cr_on_enter {
            payload.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
        } else {
            payload.into_bytes()
        };
        let _ = self.on_console_tx(&bytes);
    }

    fn cell_idx(col: usize, row: usize) -> usize {
        row * TERMINAL_COLS + col
    }

    fn scroll_up(&mut self, lines: usize) {
        if lines == 0 {
            return;
        }
        let save_count = lines.min(TERMINAL_ROWS);
        let mut evicted = 0usize;
        if self.scrollback_limit > 0 {
            for r in 0..save_count {
                let row_start = r * TERMINAL_COLS;
                let row_slice = self.cells[row_start..row_start + TERMINAL_COLS].to_vec();
                self.scrollback.push_back(row_slice);
                if self.scrollback.len() > self.scrollback_limit {
                    self.scrollback.pop_front();
                    evicted += 1;
                }
            }
            if self.scroll_offset > 0 {
                self.scroll_offset =
                    (self.scroll_offset + save_count).min(self.scrollback.len());
            }
        }
        if evicted > 0 {
            let shift_point = |p: (usize, usize)| -> Option<(usize, usize)> {
                p.1.checked_sub(evicted).map(|new_r| (p.0, new_r))
            };
            match (self.selection_anchor, self.selection_cursor) {
                (Some(a), Some(b)) => match (shift_point(a), shift_point(b)) {
                    (Some(na), Some(nb)) => {
                        self.selection_anchor = Some(na);
                        self.selection_cursor = Some(nb);
                    }
                    _ => self.clear_selection(),
                },
                _ => {}
            }
        }

        if lines >= TERMINAL_ROWS {
            self.cells.fill(TerminalCell::default());
            return;
        }
        let shift = lines * TERMINAL_COLS;
        self.cells.copy_within(shift.., 0);
        let blank_start = (TERMINAL_ROWS - lines) * TERMINAL_COLS;
        for cell in &mut self.cells[blank_start..] {
            *cell = TerminalCell::default();
        }
    }

    fn line_feed(&mut self) {
        if self.cursor_row + 1 < TERMINAL_ROWS {
            self.cursor_row += 1;
        } else {
            self.scroll_up(1);
            self.cursor_row = TERMINAL_ROWS - 1;
        }
    }

    fn put_char(&mut self, ch: char) {
        if ch == '\0' {
            return;
        }
        if self.cursor_col >= TERMINAL_COLS {
            if self.autowrap {
                self.cursor_col = 0;
                self.line_feed();
            } else {
                self.cursor_col = TERMINAL_COLS - 1;
            }
        }
        let idx = Self::cell_idx(self.cursor_col, self.cursor_row);
        self.cells[idx] = TerminalCell {
            ch,
            fg: self.pen.fg,
            bg: self.pen.bg,
            bold: self.pen.bold,
            underline: self.pen.underline,
            inverse: self.pen.inverse,
        };
        if self.cursor_col + 1 < TERMINAL_COLS {
            self.cursor_col += 1;
        } else if self.autowrap {
            self.cursor_col = TERMINAL_COLS;
        }
    }

    fn handle_control_char(&mut self, b: u8) {
        match b {
            0x07 => {} // BEL
            0x08 => {
                if self.cursor_col > 0 {
                    self.cursor_col -= 1;
                }
            }
            0x09 => {
                let next_tab = ((self.cursor_col / 8) + 1) * 8;
                self.cursor_col = next_tab.min(TERMINAL_COLS - 1);
            }
            0x0A | 0x0B | 0x0C => {
                self.line_feed();
            }
            0x0D => {
                self.cursor_col = 0;
            }
            _ => {}
        }
    }

    fn process_rx_byte(&mut self, b: u8) {
        match self.parse_state.clone() {
            AnsiParseState::Normal => {
                if b == 0x1B {
                    self.utf8_buf.clear();
                    self.parse_state = AnsiParseState::Escape;
                    return;
                }
                if b < 0x20 || b == 0x7F {
                    self.utf8_buf.clear();
                    self.handle_control_char(b);
                    return;
                }
                if b.is_ascii() {
                    self.utf8_buf.clear();
                    self.put_char(b as char);
                } else {
                    self.utf8_buf.push(b);
                    let decoded: Option<Vec<char>> = std::str::from_utf8(&self.utf8_buf)
                        .ok()
                        .map(|s| s.chars().collect());
                    if let Some(chars) = decoded {
                        self.utf8_buf.clear();
                        for ch in chars {
                            self.put_char(ch);
                        }
                    } else if self.utf8_buf.len() >= 4 {
                        self.utf8_buf.clear();
                        self.put_char('\u{FFFD}');
                    }
                }
            }
            AnsiParseState::Escape => {
                if b == b'[' {
                    self.parse_state = AnsiParseState::Csi {
                        params: String::new(),
                        intermediates: String::new(),
                    };
                } else if b == b'7' {
                    self.saved_cursor = (self.cursor_col.min(TERMINAL_COLS - 1), self.cursor_row);
                    self.parse_state = AnsiParseState::Normal;
                } else if b == b'8' {
                    let (c, r) = self.saved_cursor;
                    self.cursor_col = c.min(TERMINAL_COLS - 1);
                    self.cursor_row = r.min(TERMINAL_ROWS - 1);
                    self.parse_state = AnsiParseState::Normal;
                } else if b == b'c' {
                    self.clear_screen();
                    self.parse_state = AnsiParseState::Normal;
                } else {
                    self.parse_state = AnsiParseState::Normal;
                }
            }
            AnsiParseState::Csi {
                mut params,
                mut intermediates,
            } => {
                if (0x30..=0x3F).contains(&b) {
                    params.push(b as char);
                    self.parse_state = AnsiParseState::Csi {
                        params,
                        intermediates,
                    };
                } else if (0x20..=0x2F).contains(&b) {
                    intermediates.push(b as char);
                    self.parse_state = AnsiParseState::Csi {
                        params,
                        intermediates,
                    };
                } else if (0x40..=0x7E).contains(&b) {
                    self.execute_csi(b as char, &params, &intermediates);
                    self.parse_state = AnsiParseState::Normal;
                } else {
                    self.parse_state = AnsiParseState::Normal;
                }
            }
        }
    }

    fn execute_csi(&mut self, cmd: char, params: &str, intermediates: &str) {
        let clean_params = params.trim_start_matches('?');
        let nums: Vec<usize> = if clean_params.is_empty() {
            Vec::new()
        } else {
            clean_params
                .split(';')
                .map(|s| s.parse::<usize>().unwrap_or(0))
                .collect()
        };

        let n0 = nums.first().copied().filter(|&v| v > 0).unwrap_or(1);
        let _n1 = nums.get(1).copied().filter(|&v| v > 0).unwrap_or(1);

        match cmd {
            'A' => {
                self.cursor_row = self.cursor_row.saturating_sub(n0);
            }
            'B' => {
                self.cursor_row = (self.cursor_row + n0).min(TERMINAL_ROWS - 1);
            }
            'C' => {
                self.cursor_col = (self.cursor_col + n0).min(TERMINAL_COLS - 1);
            }
            'D' => {
                self.cursor_col = self.cursor_col.saturating_sub(n0);
            }
            'H' | 'f' => {
                let r = nums.first().copied().filter(|&v| v > 0).unwrap_or(1);
                let c = nums.get(1).copied().filter(|&v| v > 0).unwrap_or(1);
                self.cursor_row = (r - 1).min(TERMINAL_ROWS - 1);
                self.cursor_col = (c - 1).min(TERMINAL_COLS - 1);
            }
            'J' => {
                let mode = nums.first().copied().unwrap_or(0);
                match mode {
                    0 => {
                        let start = Self::cell_idx(
                            self.cursor_col.min(TERMINAL_COLS - 1),
                            self.cursor_row,
                        );
                        for cell in &mut self.cells[start..] {
                            *cell = TerminalCell::default();
                        }
                    }
                    1 => {
                        let end = Self::cell_idx(
                            self.cursor_col.min(TERMINAL_COLS - 1),
                            self.cursor_row,
                        )
                        .min(self.cells.len() - 1);
                        for cell in &mut self.cells[..=end] {
                            *cell = TerminalCell::default();
                        }
                    }
                    2 => {
                        self.cells.fill(TerminalCell::default());
                    }
                    3 => {
                        self.cells.fill(TerminalCell::default());
                        self.clear_scrollback();
                    }
                    _ => {}
                }
            }
            'K' => {
                let mode = nums.first().copied().unwrap_or(0);
                let row = self.cursor_row;
                let col = self.cursor_col.min(TERMINAL_COLS - 1);
                match mode {
                    0 => {
                        for c in col..TERMINAL_COLS {
                            let idx = Self::cell_idx(c, row);
                            self.cells[idx] = TerminalCell::default();
                        }
                    }
                    1 => {
                        for c in 0..=col {
                            let idx = Self::cell_idx(c, row);
                            self.cells[idx] = TerminalCell::default();
                        }
                    }
                    2 => {
                        for c in 0..TERMINAL_COLS {
                            let idx = Self::cell_idx(c, row);
                            self.cells[idx] = TerminalCell::default();
                        }
                    }
                    _ => {}
                }
            }
            's' => {
                self.saved_cursor = (self.cursor_col.min(TERMINAL_COLS - 1), self.cursor_row);
            }
            'u' => {
                let (c, r) = self.saved_cursor;
                self.cursor_col = c.min(TERMINAL_COLS - 1);
                self.cursor_row = r.min(TERMINAL_ROWS - 1);
            }
            'm' => {
                self.apply_sgr(&nums);
            }
            'h' if params.starts_with('?') && intermediates.is_empty() => {
                for &code in &nums {
                    if code == 25 {
                        self.cursor_visible = true;
                    } else if code == 7 {
                        self.autowrap = true;
                    }
                }
            }
            'l' if params.starts_with('?') && intermediates.is_empty() => {
                for &code in &nums {
                    if code == 25 {
                        self.cursor_visible = false;
                    } else if code == 7 {
                        self.autowrap = false;
                    }
                }
            }
            _ => {}
        }
    }

    fn ansi_palette_color(idx: usize, bright: bool) -> egui::Color32 {
        match (idx, bright) {
            (0, false) => egui::Color32::from_rgb(24, 26, 31),
            (1, false) => egui::Color32::from_rgb(214, 72, 72),
            (2, false) => egui::Color32::from_rgb(76, 175, 108),
            (3, false) => egui::Color32::from_rgb(218, 176, 68),
            (4, false) => egui::Color32::from_rgb(82, 136, 224),
            (5, false) => egui::Color32::from_rgb(176, 96, 206),
            (6, false) => egui::Color32::from_rgb(68, 184, 196),
            (7, false) => egui::Color32::from_rgb(206, 212, 220),

            (0, true) => egui::Color32::from_rgb(92, 99, 112),
            (1, true) => egui::Color32::from_rgb(240, 108, 108),
            (2, true) => egui::Color32::from_rgb(112, 214, 144),
            (3, true) => egui::Color32::from_rgb(244, 206, 102),
            (4, true) => egui::Color32::from_rgb(122, 174, 248),
            (5, true) => egui::Color32::from_rgb(208, 138, 236),
            (6, true) => egui::Color32::from_rgb(108, 218, 230),
            (_, true) => egui::Color32::from_rgb(242, 245, 248),
            (8.., false) => egui::Color32::from_rgb(206, 212, 220),
        }
    }

    fn apply_sgr(&mut self, codes: &[usize]) {
        if codes.is_empty() {
            self.pen = PenStyle::default();
            return;
        }
        for &code in codes {
            match code {
                0 => self.pen = PenStyle::default(),
                1 => self.pen.bold = true,
                4 => self.pen.underline = true,
                7 => self.pen.inverse = true,
                22 => self.pen.bold = false,
                24 => self.pen.underline = false,
                27 => self.pen.inverse = false,
                30..=37 => self.pen.fg = Some(Self::ansi_palette_color(code - 30, self.pen.bold)),
                39 => self.pen.fg = None,
                40..=47 => self.pen.bg = Some(Self::ansi_palette_color(code - 40, false)),
                49 => self.pen.bg = None,
                90..=97 => self.pen.fg = Some(Self::ansi_palette_color(code - 90, true)),
                100..=107 => self.pen.bg = Some(Self::ansi_palette_color(code - 100, true)),
                _ => {}
            }
        }
    }

    fn translate_key_event(&self, key: egui::Key, modifiers: egui::Modifiers) -> Option<Vec<u8>> {
        if modifiers.ctrl && !modifiers.alt && !modifiers.command {
            let letter = format!("{key:?}");
            if letter.len() == 1 {
                let ch = letter.chars().next()?.to_ascii_uppercase();
                if ('A'..='Z').contains(&ch) {
                    let ctrl_byte = (ch as u8) - b'A' + 1;
                    return Some(vec![ctrl_byte]);
                }
            }
        }

        match key {
            egui::Key::Enter => {
                if self.cr_on_enter {
                    Some(vec![b'\r'])
                } else {
                    Some(vec![b'\n'])
                }
            }
            egui::Key::Backspace => Some(vec![0x7F]),
            egui::Key::Tab => Some(vec![b'\t']),
            egui::Key::Escape => Some(vec![0x1B]),
            egui::Key::ArrowUp => Some(b"\x1b[A".to_vec()),
            egui::Key::ArrowDown => Some(b"\x1b[B".to_vec()),
            egui::Key::ArrowRight => Some(b"\x1b[C".to_vec()),
            egui::Key::ArrowLeft => Some(b"\x1b[D".to_vec()),
            egui::Key::Home => Some(b"\x1b[H".to_vec()),
            egui::Key::End => Some(b"\x1b[F".to_vec()),
            egui::Key::Delete => Some(b"\x1b[3~".to_vec()),
            _ => None,
        }
    }

    fn capture_keyboard_input(&mut self, ctx: &egui::Context, has_focus: bool) {
        if !has_focus || !self.attached {
            return;
        }

        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            match ev {
                egui::Event::Text(text) => {
                    if !text.is_empty() {
                        let bytes = if self.cr_on_enter {
                            text.replace('\n', "\r").into_bytes()
                        } else {
                            text.into_bytes()
                        };
                        let _ = self.on_console_tx(&bytes);
                    }
                }
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if modifiers.command && key == egui::Key::V {
                        continue;
                    }
                    if modifiers.command && key == egui::Key::C {
                        self.copy_to_clipboard(ctx);
                        continue;
                    }
                    if modifiers.command && key == egui::Key::K {
                        self.clear_all();
                        continue;
                    }
                    if let Some(bytes) = self.translate_key_event(key, modifiers) {
                        let _ = self.on_console_tx(&bytes);
                    }
                }
                egui::Event::Paste(pasted) => {
                    if !pasted.is_empty() {
                        let bytes = if self.cr_on_enter {
                            pasted.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
                        } else {
                            pasted.into_bytes()
                        };
                        let _ = self.on_console_tx(&bytes);
                    }
                }
                _ => {}
            }
        }
    }

    fn render_theme_and_zoom_controls(
        ui: &mut egui::Ui,
        theme: &mut ConsoleTheme,
        font_size: &mut f32,
    ) {
        let plus_resp = ui
            .add_enabled(*font_size < MAX_FONT_SIZE, egui::Button::new("+").small())
            .on_hover_text("Enlarge terminal text");
        if plus_resp.clicked() {
            *font_size = (*font_size + FONT_STEP).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        }

        ui.label(format!("{:.0}pt", *font_size))
            .on_hover_text("Terminal font size");

        let minus_resp = ui
            .add_enabled(*font_size > MIN_FONT_SIZE, egui::Button::new("-").small())
            .on_hover_text("Shrink terminal text");
        if minus_resp.clicked() {
            *font_size = (*font_size - FONT_STEP).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        }

        egui::ComboBox::from_id_salt("serial_console_theme_combo")
            .selected_text(theme.label())
            .show_ui(ui, |combo_ui| {
                for candidate in ConsoleTheme::ALL {
                    combo_ui.selectable_value(theme, candidate, candidate.label());
                }
            });
    }

    fn render_title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let badge_color = if self.attached {
                egui::Color32::from_rgb(76, 175, 108)
            } else {
                egui::Color32::from_rgb(190, 95, 95)
            };
            ui.colored_label(
                badge_color,
                if self.attached {
                    "● ATTACHED"
                } else {
                    "○ DETACHED"
                },
            );
            ui.strong(&self.title);
            ui.label(format!("({}x{})", TERMINAL_COLS, TERMINAL_ROWS));

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                Self::render_theme_and_zoom_controls(ui, &mut self.theme, &mut self.font_size);

                if ui.small_button("Reset").clicked() {
                    self.reset_zoom();
                }
                ui.checkbox(&mut self.cr_on_enter, "CR");
            });
        });
    }

    fn pointer_to_cell(
        pos: egui::Pos2,
        rect: egui::Rect,
        cell_w: f32,
        cell_h: f32,
        top_abs_row: usize,
    ) -> (usize, usize) {
        let col = ((pos.x - rect.min.x) / cell_w).floor().clamp(0.0, (TERMINAL_COLS - 1) as f32)
            as usize;
        let row = ((pos.y - rect.min.y) / cell_h).floor().clamp(0.0, (TERMINAL_ROWS - 1) as f32)
            as usize;
        (col, top_abs_row + row)
    }

    fn render_grid(&mut self, ui: &mut egui::Ui) {
        self.sync_clipboard_events(ui);

        let font_id = egui::FontId::monospace(self.font_size);
        let (cell_w, cell_h) = ui.fonts_mut(|f| {
            let w = f.glyph_width(&font_id, 'M').max(4.0_f32);
            let h = f.row_height(&font_id).max(6.0_f32);
            (w, h)
        });

        let grid_w = cell_w * TERMINAL_COLS as f32;
        let grid_h = cell_h * TERMINAL_ROWS as f32;
        let show_scrollbar = !self.scrollback.is_empty();
        let sb_reserve = if show_scrollbar {
            SCROLLBAR_WIDTH + 2.0_f32
        } else {
            0.0_f32
        };

        let (outer_rect, _) =
            ui.allocate_exact_size(egui::vec2(grid_w + sb_reserve, grid_h), egui::Sense::hover());
        let rect = egui::Rect::from_min_size(outer_rect.min, egui::vec2(grid_w, grid_h));
        let resp = ui.interact(
            rect,
            ui.scope_id().with("serial_console_grid").with(self.session_id),
            egui::Sense::click_and_drag(),
        );

        let sb_len = self.scrollback.len();
        self.scroll_offset = self.scroll_offset.min(sb_len);

        // Mouse wheel / trackpad scrolling over the terminal grid
        if resp.hovered() && sb_len > 0 {
            let delta_y = ui.input(|i| i.smooth_scroll_delta.y);
            if delta_y.abs() > 0.01_f32 {
                self.scroll_pixel_accum += delta_y;
                let lines = (self.scroll_pixel_accum / cell_h).trunc() as isize;
                if lines != 0 {
                    self.scroll_pixel_accum -= lines as f32 * cell_h;
                    if lines > 0 {
                        self.scroll_offset =
                            self.scroll_offset.saturating_add(lines as usize).min(sb_len);
                    } else {
                        self.scroll_offset =
                            self.scroll_offset.saturating_sub(lines.unsigned_abs());
                    }
                }
            }
        }

        let top_abs_row = sb_len.saturating_sub(self.scroll_offset);

        // Click to focus and clear selection; drag to select text
        if resp.drag_started_by(egui::PointerButton::Primary) {
            resp.request_focus();
            if let Some(pos) = resp.interact_pointer_pos() {
                let cell = Self::pointer_to_cell(pos, rect, cell_w, cell_h, top_abs_row);
                self.selection_anchor = Some(cell);
                self.selection_cursor = Some(cell);
            }
        } else if resp.dragged_by(egui::PointerButton::Primary) {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let cell = Self::pointer_to_cell(pos, rect, cell_w, cell_h, top_abs_row);
                self.selection_cursor = Some(cell);
            }
        } else if resp.clicked_by(egui::PointerButton::Primary) {
            resp.request_focus();
            self.clear_selection();
        }

        // Right-click context menu with Copy and Paste
        resp.context_menu(|cui| {
            let has_selection = self.selected_range().is_some();
            let copy_label = if has_selection { "Copy" } else { "Copy Screen" };
            if cui.button(copy_label).clicked() {
                self.copy_to_clipboard(cui.ctx());
                cui.close();
            }

            let can_paste = self.attached && !self.clipboard_cache.is_empty();
            if cui
                .add_enabled(can_paste, egui::Button::new("Paste"))
                .clicked()
            {
                self.paste_from_clipboard();
                cui.close();
            }
        });

        let has_focus = resp.has_focus();
        self.capture_keyboard_input(ui.ctx(), has_focus);

        let default_bg = self.theme.default_bg();
        let default_fg = self.theme.default_fg();
        let selection_bg = self.theme.selection_bg();
        let selection = self.selected_range();
        let painter = ui.painter_at(rect);

        painter.rect_filled(rect, 0.0_f32, default_bg);

        // Pass 1: cell backgrounds
        for row in 0..TERMINAL_ROWS {
            let abs_row = top_abs_row + row;
            for col in 0..TERMINAL_COLS {
                let cell = self.cell_at_abs(col, abs_row);
                let bg = if cell.inverse {
                    cell.fg.unwrap_or(default_fg)
                } else if let Some(c) = cell.bg {
                    c
                } else {
                    continue;
                };
                let cell_rect = egui::Rect::from_min_size(
                    rect.min + egui::vec2(col as f32 * cell_w, row as f32 * cell_h),
                    egui::vec2(cell_w, cell_h),
                );
                painter.rect_filled(cell_rect, 0.0_f32, bg);
            }
        }

        // Pass 1.5: selection highlight overlay
        if let Some(((sc, sr), (ec, er))) = selection {
            for row in 0..TERMINAL_ROWS {
                let abs_row = top_abs_row + row;
                if abs_row < sr || abs_row > er {
                    continue;
                }
                let c_start = if abs_row == sr { sc } else { 0 };
                let c_end = if abs_row == er {
                    ec.min(TERMINAL_COLS - 1)
                } else {
                    TERMINAL_COLS - 1
                };
                if c_start <= c_end {
                    let sel_rect = egui::Rect::from_min_size(
                        rect.min + egui::vec2(c_start as f32 * cell_w, row as f32 * cell_h),
                        egui::vec2((c_end - c_start + 1) as f32 * cell_w, cell_h),
                    );
                    painter.rect_filled(sel_rect, 0.0_f32, selection_bg);
                }
            }
        }

        // Pass 2: glyphs and underlines
        for row in 0..TERMINAL_ROWS {
            let abs_row = top_abs_row + row;
            for col in 0..TERMINAL_COLS {
                let cell = self.cell_at_abs(col, abs_row);
                let cell_min = rect.min + egui::vec2(col as f32 * cell_w, row as f32 * cell_h);

                if cell.ch != ' ' && cell.ch != '\0' {
                    let fg = if cell.inverse {
                        cell.bg.unwrap_or(default_bg)
                    } else {
                        cell.fg.unwrap_or(default_fg)
                    };
                    painter.text(
                        cell_min,
                        egui::Align2::LEFT_TOP,
                        cell.ch,
                        font_id.clone(),
                        fg,
                    );
                    if cell.bold {
                        painter.text(
                            cell_min + egui::vec2(0.6_f32, 0.0_f32),
                            egui::Align2::LEFT_TOP,
                            cell.ch,
                            font_id.clone(),
                            fg,
                        );
                    }
                }

                if cell.underline {
                    let fg = if cell.inverse {
                        cell.bg.unwrap_or(default_bg)
                    } else {
                        cell.fg.unwrap_or(default_fg)
                    };
                    let y = cell_min.y + cell_h - 1.5_f32;
                    painter.line_segment(
                        [
                            egui::pos2(cell_min.x, y),
                            egui::pos2(cell_min.x + cell_w, y),
                        ],
                        egui::Stroke::new(1.0_f32, fg),
                    );
                }
            }
        }

        // Pass 3: cursor (only when within visible viewport)
        if self.cursor_visible {
            let cursor_abs_row = sb_len + self.cursor_row.min(TERMINAL_ROWS - 1);
            if cursor_abs_row >= top_abs_row && cursor_abs_row < top_abs_row + TERMINAL_ROWS {
                let c_col = self.cursor_col.min(TERMINAL_COLS - 1);
                let c_row = cursor_abs_row - top_abs_row;
                let cur_rect = egui::Rect::from_min_size(
                    rect.min + egui::vec2(c_col as f32 * cell_w, c_row as f32 * cell_h),
                    egui::vec2(cell_w, cell_h),
                );
                if has_focus && self.attached {
                    painter.rect_stroke(
                        cur_rect,
                        0.0_f32,
                        egui::Stroke::new(1.2_f32, egui::Color32::from_rgb(120, 210, 145)),
                        egui::StrokeKind::Inside,
                    );
                } else {
                    painter.rect_stroke(
                        cur_rect,
                        0.0_f32,
                        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(130, 140, 155)),
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }

        // Optional scrollbar on the right edge when scrollback has lines
        if show_scrollbar {
            let sb_rect = egui::Rect::from_min_size(
                egui::pos2(rect.max.x + 2.0_f32, rect.min.y),
                egui::vec2(SCROLLBAR_WIDTH, grid_h),
            );
            let sb_resp = ui.interact(
                sb_rect,
                ui.scope_id()
                    .with("serial_console_scrollbar")
                    .with(self.session_id),
                egui::Sense::click_and_drag(),
            );
            let total_rows = (sb_len + TERMINAL_ROWS) as f32;
            let thumb_h = (TERMINAL_ROWS as f32 / total_rows * grid_h)
                .clamp(16.0_f32, grid_h);
            let track_travel = (grid_h - thumb_h).max(1.0_f32);
            let frac_from_top = if sb_len > 0 {
                (sb_len - self.scroll_offset) as f32 / sb_len as f32
            } else {
                1.0_f32
            };
            let thumb_y = sb_rect.min.y + frac_from_top * track_travel;
            let thumb_rect = egui::Rect::from_min_size(
                egui::pos2(sb_rect.min.x + 1.0_f32, thumb_y),
                egui::vec2(SCROLLBAR_WIDTH - 2.0_f32, thumb_h),
            );

            if sb_resp.dragged() || sb_resp.clicked() {
                if let Some(pos) = sb_resp.interact_pointer_pos() {
                    let rel = ((pos.y - sb_rect.min.y - thumb_h * 0.5_f32) / track_travel)
                        .clamp(0.0_f32, 1.0_f32);
                    let target_top = (rel * sb_len as f32).round() as usize;
                    self.scroll_offset = sb_len.saturating_sub(target_top);
                    self.scroll_pixel_accum = 0.0;
                }
            }

            let sb_painter = ui.painter_at(sb_rect);
            let track_color = egui::Color32::from_rgba_unmultiplied(128, 128, 128, 35);
            let thumb_color = if sb_resp.hovered() || sb_resp.dragged() {
                egui::Color32::from_rgba_unmultiplied(160, 160, 160, 190)
            } else {
                egui::Color32::from_rgba_unmultiplied(140, 140, 140, 125)
            };
            sb_painter.rect_filled(sb_rect, 3.0_f32, track_color);
            sb_painter.rect_filled(thumb_rect, 3.0_f32, thumb_color);
        }
    }

    fn read_system_clipboard() -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            let out = std::process::Command::new("pbpaste").output().ok()?;
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).into_owned();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
        None
    }

    fn sync_clipboard_events(&mut self, ui: &egui::Ui) {
        let (has_events, pasted) = ui.input(|i| {
            let pasted: Vec<String> = i
                .events
                .iter()
                .filter_map(|ev| match ev {
                    egui::Event::Paste(s) if !s.is_empty() => Some(s.clone()),
                    _ => None,
                })
                .collect();
            (!i.events.is_empty(), pasted)
        });

        if has_events {
            if let Some(sys_text) = Self::read_system_clipboard() {
                self.clipboard_cache = sys_text;
            }
        }

        for chunk in pasted {
            self.clipboard_cache = chunk;
        }
    }

    fn render_footer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(&self.last_status);
            ui.separator();
            ui.label(format!(
                "Cursor R:{} C:{}",
                self.cursor_row + 1,
                self.cursor_col.min(TERMINAL_COLS - 1) + 1
            ));
            if self.scroll_offset > 0 {
                ui.separator();
                ui.label(format!(
                    "↑ {}/{}",
                    self.scroll_offset,
                    self.scrollback.len()
                ));
            }

            if ui
                .add(egui::Button::new("Clear"))
                .on_hover_text("Clear screen and scrollback (⌘K)")
                .clicked()
            {
                self.clear_all();
            }

            let has_selection = self.selected_range().is_some();
            let copy_button = ui
                .add(egui::Button::new("Copy"))
                .on_hover_text(if has_selection {
                    "Copy selected text to clipboard"
                } else {
                    "Copy whole terminal screen to clipboard"
                });
            if copy_button.clicked() {
                self.copy_to_clipboard(ui.ctx());
            }

            let can_paste = self.attached && !self.clipboard_cache.is_empty();
            let paste_button = ui
                .add_enabled(can_paste, egui::Button::new("Paste"))
                .on_hover_text(if self.attached {
                    "Paste clipboard text into console"
                } else {
                    "Attach console before pasting"
                });
            if paste_button.clicked() {
                self.paste_from_clipboard();
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(format!(
                    "RX: {}B  TX: {}B",
                    self.rx_bytes_total, self.tx_bytes_total
                ));
            });
        });
    }

    pub fn show_window(&mut self, ctx: &egui::Context, open: &mut bool) {
        let mut is_open = *open;
        egui::Window::new(format!("{} — Session {}", self.title, self.session_id))
            .open(&mut is_open)
            .show(ctx, |ui| {
                self.render_title_bar(ui);
                ui.separator();
                self.render_grid(ui);
                ui.separator();
                self.render_footer(ui);
            });
        *open = is_open;
    }
}
