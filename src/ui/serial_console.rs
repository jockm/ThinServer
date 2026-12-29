use std::collections::VecDeque;

use eframe::egui;

/// Serial console protocol opcodes.
pub const CONSOLE_ATTACH: u8 = 0x80;
pub const CONSOLE_DETACH: u8 = 0x81;
pub const CONSOLE_TX: u8 = 0x82;
pub const CONSOLE_RX: u8 = 0x83;

pub const TERMINAL_COLS: usize = 80;
pub const TERMINAL_ROWS: usize = 25;

const DEFAULT_FONT_SIZE: f32 = 14.0_f32;
const MIN_FONT_SIZE: f32 = 8.0_f32;
const MAX_FONT_SIZE: f32 = 36.0_f32;
const FONT_STEP: f32 = 2.0_f32;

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
    }

    fn cell_idx(col: usize, row: usize) -> usize {
        row * TERMINAL_COLS + col
    }

    fn scroll_up(&mut self, lines: usize) {
        if lines == 0 {
            return;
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
                    2 | 3 => {
                        self.cells.fill(TerminalCell::default());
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
                if ui.small_button("Clear").clicked() {
                    self.clear_screen();
                }
                ui.checkbox(&mut self.cr_on_enter, "CR");
            });
        });
    }

    fn render_grid(&mut self, ui: &mut egui::Ui) {
        let font_id = egui::FontId::monospace(self.font_size);
        let (cell_w, cell_h) = ui.fonts_mut(|f| {
            let w = f.glyph_width(&font_id, 'M').max(4.0_f32);
            let h = f.row_height(&font_id).max(6.0_f32);
            (w, h)
        });

        let desired_size = egui::vec2(
            cell_w * TERMINAL_COLS as f32,
            cell_h * TERMINAL_ROWS as f32,
        );
        let (rect, resp) = ui.allocate_exact_size(desired_size, egui::Sense::click());
        if resp.clicked() {
            resp.request_focus();
        }

        let has_focus = resp.has_focus();
        self.capture_keyboard_input(ui.ctx(), has_focus);

        let default_bg = self.theme.default_bg();
        let default_fg = self.theme.default_fg();
        let painter = ui.painter_at(rect);

        painter.rect_filled(rect, 0.0_f32, default_bg);

        // Pass 1: cell backgrounds
        for row in 0..TERMINAL_ROWS {
            for col in 0..TERMINAL_COLS {
                let cell = self.cells[Self::cell_idx(col, row)];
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

        // Pass 2: glyphs and underlines
        for row in 0..TERMINAL_ROWS {
            for col in 0..TERMINAL_COLS {
                let cell = self.cells[Self::cell_idx(col, row)];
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

        // Pass 3: cursor
        if self.cursor_visible {
            let c_col = self.cursor_col.min(TERMINAL_COLS - 1);
            let c_row = self.cursor_row.min(TERMINAL_ROWS - 1);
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
        self.sync_clipboard_events(ui);

        ui.horizontal(|ui| {
            ui.label(&self.last_status);
            ui.separator();
            ui.label(format!(
                "Cursor R:{} C:{}",
                self.cursor_row + 1,
                self.cursor_col.min(TERMINAL_COLS - 1) + 1
            ));

            let copy_button = ui
                .add(egui::Button::new("Copy"))
                .on_hover_text("Copy whole terminal screen to clipboard");
            if copy_button.clicked() {
                let mut text = String::new();
                for row in 0..TERMINAL_ROWS {
                    for col in 0..TERMINAL_COLS {
                        let cell = self.cells[Self::cell_idx(col, row)];
                        text.push(cell.ch);
                    }
                    text.push('\n');
                }
                self.clipboard_cache = text.clone();
                ui.ctx().copy_text(text);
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
                let payload = self.clipboard_cache.clone();
                let bytes = if self.cr_on_enter {
                    payload.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
                } else {
                    payload.into_bytes()
                };
                let _ = self.on_console_tx(&bytes);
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
