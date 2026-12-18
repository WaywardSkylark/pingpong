// SPDX-License-Identifier: GPL-2.0-or-later
//! The terminal: `vt100` keeps the screen, this draws it and turns keys into what a shell expects.
use egui::{Color32, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke, Vec2};

use crate::config::{Colours, Rgb};

/// How the terminal looks: the font and the colours, from the settings.
#[derive(Clone)]
pub struct Style {
    pub font: FontId,
    pub colours: Colours,
}

pub fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn nz(v: u16) -> std::num::NonZeroU16 {
    std::num::NonZeroU16::new(v.max(1)).unwrap()
}

fn indexed(i: u8, palette: &[Rgb; 16]) -> Color32 {
    match i {
        0..=15 => rgb(palette[i as usize]),
        16..=231 => {
            let i = i - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + 40 * v };
            Color32::from_rgb(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        _ => {
            let v = 8 + 10 * (i - 232);
            Color32::from_rgb(v, v, v)
        }
    }
}

fn colour(c: vt100::Color, default: Color32, bold: bool, palette: &[Rgb; 16]) -> Color32 {
    match c {
        vt100::Color::Default => default,
        vt100::Color::Idx(i) if bold && i < 8 => indexed(i + 8, palette),
        vt100::Color::Idx(i) => indexed(i, palette),
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
    }
}

/// What the terminal wants done after a frame.
#[derive(Default)]
pub struct TermOut {
    /// Bytes to send to the shell.
    pub input: Vec<u8>,
    /// The grid changed size: (columns, rows).
    pub resize: Option<(u16, u16)>,
}

pub struct Terminal {
    parser: vt100::Parser,
    cols: u16,
    rows: u16,
    /// A selection, as (row, column) where the drag started and where it is now.
    sel: Option<((u16, u16), (u16, u16))>,
    wheel: f32,
    /// The mouse button held down in a program that asked for the mouse, and the cell last reported.
    mouse_down: Option<u8>,
    mouse_cell: (u16, u16),
    /// The widget's id, once drawn (to give it the keyboard).
    id: Option<egui::Id>,
}

impl Terminal {
    /// `scrollback`: how many lines of earlier output to keep.
    pub fn new(scrollback: usize) -> Self {
        Terminal { parser: vt100::Parser::new(nz(24), nz(80), scrollback), cols: 80, rows: 24, sel: None, wheel: 0.0, mouse_down: None, mouse_cell: (0, 0), id: None }
    }

    pub fn id(&self) -> Option<egui::Id> {
        self.id
    }

    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    /// The screen as text (for tests).
    pub fn text(&self) -> String {
        self.parser.screen().contents()
    }

    /// The last `lines` lines: earlier ones from the scrollback, then what the screen shows.
    pub fn history(&mut self, lines: usize) -> String {
        let rows = self.rows as usize;
        let was = self.parser.screen().scrollback();
        let mut all: Vec<String> = Vec::new();
        let mut prev = 0;
        self.parser.screen_mut().set_scrollback(0);
        all.extend(self.parser.screen().rows(0, self.cols));
        while all.len() < lines {
            // a screenful further back; at the top it stops short, and only the rows not seen yet are new
            self.parser.screen_mut().set_scrollback(prev + rows);
            let at = self.parser.screen().scrollback();
            if at == prev {
                break;
            }
            let page: Vec<String> = self.parser.screen().rows(0, self.cols).take(at - prev).collect();
            all.splice(0..0, page);
            prev = at;
        }
        self.parser.screen_mut().set_scrollback(was);
        while all.last().is_some_and(|l| l.trim().is_empty()) {
            all.pop();
        }
        let from = all.len().saturating_sub(lines);
        all[from..].iter().map(|l| l.trim_end().to_string() + "\n").collect()
    }

    fn selected_text(&self) -> Option<String> {
        let (a, b) = self.sel?;
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        if start == end {
            return None;
        }
        let text = self.parser.screen().contents_between(start.0, start.1, end.0, end.1 + 1);
        (!text.is_empty()).then_some(text)
    }

    fn is_selected(&self, row: u16, col: u16) -> bool {
        let Some((a, b)) = self.sel else { return false };
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        start != end && (row, col) >= start && (row, col) <= end
    }

    /// Draws the terminal in the space left and handles the keyboard and mouse.
    pub fn ui(&mut self, ui: &mut egui::Ui, interactive: bool, style: &Style) -> TermOut {
        let mut out = TermOut::default();
        let font = style.font.clone();
        let palette = &style.colours.palette;
        #[allow(non_snake_case)]
        let (BG, FG, SELECTION, CURSOR) = (rgb(style.colours.background), rgb(style.colours.text), rgb(style.colours.selection), rgb(style.colours.cursor));
        let (cw, ch) = ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let avail = ui.available_rect_before_wrap();
        let (resp, painter) = ui.allocate_painter(avail.size(), Sense::click_and_drag());
        let rect = resp.rect;
        self.id = Some(resp.id);
        painter.rect_filled(rect, 0.0, BG);
        let pad = 4.0;
        let cols = (((rect.width() - 2.0 * pad) / cw).floor() as i32).clamp(2, 500) as u16;
        let rows = (((rect.height() - 2.0 * pad) / ch).floor() as i32).clamp(1, 300) as u16;
        if (cols, rows) != (self.cols, self.rows) {
            self.cols = cols;
            self.rows = rows;
            self.parser.screen_mut().set_size(nz(rows), nz(cols));
            self.sel = None;
            out.resize = Some((cols, rows));
        }
        let origin = rect.min + Vec2::splat(pad);
        let cell_at = |p: Pos2| -> (u16, u16) {
            let c = ((p.x - origin.x) / cw).floor().clamp(0.0, cols as f32 - 1.0) as u16;
            let r = ((p.y - origin.y) / ch).floor().clamp(0.0, rows as f32 - 1.0) as u16;
            (r, c)
        };

        // ---- the mouse. A program that asked for it (vim, htop, tmux) gets the clicks, drags and
        // wheel; holding Shift keeps them here, for selecting, as in xterm.
        let (mode, enc) = (self.parser.screen().mouse_protocol_mode(), self.parser.screen().mouse_protocol_encoding());
        let mods = ui.input(|i| i.modifiers);
        let reporting = interactive && mode != vt100::MouseProtocolMode::None && !mods.shift;
        let mod_bits = 8 * mods.alt as u8 + 16 * mods.ctrl as u8;
        if resp.clicked() || resp.drag_started() {
            resp.request_focus();
        }
        if reporting {
            self.sel = None;
            let motion = matches!(mode, vt100::MouseProtocolMode::ButtonMotion | vt100::MouseProtocolMode::AnyMotion);
            for ev in ui.input(|i| i.events.clone()) {
                match ev {
                    egui::Event::PointerButton { pos, button, pressed, .. } => {
                        let b = match button {
                            egui::PointerButton::Primary => 0,
                            egui::PointerButton::Middle => 1,
                            egui::PointerButton::Secondary => 2,
                            _ => continue,
                        };
                        let (r, c) = cell_at(pos);
                        if pressed {
                            if rect.contains(pos) && resp.contains_pointer() {
                                self.mouse_down = Some(b);
                                self.mouse_cell = (r, c);
                                resp.request_focus();
                                mouse_bytes(enc, b + mod_bits, c, r, false, &mut out.input);
                            }
                        } else if self.mouse_down.take().is_some() && mode != vt100::MouseProtocolMode::Press {
                            mouse_bytes(enc, b + mod_bits, c, r, true, &mut out.input);
                        }
                    }
                    egui::Event::PointerMoved(pos) if motion => {
                        let (r, c) = cell_at(pos);
                        if (r, c) == self.mouse_cell {
                            continue;
                        }
                        if let Some(b) = self.mouse_down {
                            self.mouse_cell = (r, c);
                            mouse_bytes(enc, b + 32 + mod_bits, c, r, false, &mut out.input);
                        } else if mode == vt100::MouseProtocolMode::AnyMotion && rect.contains(pos) && resp.contains_pointer() {
                            self.mouse_cell = (r, c);
                            mouse_bytes(enc, 3 + 32 + mod_bits, c, r, false, &mut out.input);
                        }
                    }
                    _ => {}
                }
            }
        } else {
            self.mouse_down = None;
            if resp.drag_started() {
                if let Some(p) = resp.interact_pointer_pos() {
                    let c = cell_at(p);
                    self.sel = Some((c, c));
                }
            } else if resp.dragged() {
                if let (Some(p), Some(sel)) = (resp.interact_pointer_pos(), self.sel.as_mut()) {
                    sel.1 = cell_at(p);
                }
            } else if resp.clicked() {
                self.sel = None;
            }
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.smooth_scroll_delta.y);
            self.wheel += dy / ch;
            let lines = self.wheel.trunc() as i32;
            if lines != 0 {
                self.wheel -= lines as f32;
                let screen = self.parser.screen();
                if reporting {
                    let (r, c) = ui.input(|i| i.pointer.hover_pos()).map(cell_at).unwrap_or((0, 0));
                    for _ in 0..lines.unsigned_abs().min(20) {
                        mouse_bytes(enc, if lines > 0 { 64 } else { 65 } + mod_bits, c, r, false, &mut out.input);
                    }
                } else if screen.alternate_screen() {
                    // full-screen programs (less, man) get the wheel as arrow keys
                    let app = screen.application_cursor();
                    let seq: &[u8] = match (lines > 0, app) {
                        (true, false) => b"\x1b[A",
                        (true, true) => b"\x1bOA",
                        (false, false) => b"\x1b[B",
                        (false, true) => b"\x1bOB",
                    };
                    for _ in 0..lines.unsigned_abs().min(20) {
                        out.input.extend_from_slice(seq);
                    }
                } else {
                    let now = screen.scrollback() as i32;
                    self.parser.screen_mut().set_scrollback((now + lines).max(0) as usize);
                }
            }
        }
        let typed_before = out.input.len(); // what the mouse sent doesn't count as typing

        // ---- the keyboard
        let focused = resp.has_focus() && interactive;
        if focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(resp.id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })
            });
            let events = ui.input(|i| i.events.clone());
            let mut copy = false;
            for ev in events {
                match ev {
                    egui::Event::Text(t) => {
                        let alt = ui.input(|i| i.modifiers.alt && !i.modifiers.ctrl);
                        if alt {
                            out.input.push(0x1b);
                        }
                        out.input.extend_from_slice(t.as_bytes());
                    }
                    egui::Event::Paste(t) => self.paste(&t, &mut out.input),
                    egui::Event::Key { key, pressed: true, modifiers, .. } => {
                        if modifiers.ctrl && modifiers.shift && key == Key::C {
                            copy = true;
                        } else if modifiers.ctrl && !modifiers.shift && key == Key::C && self.selected_text().is_some() {
                            copy = true; // Ctrl+C copies when something is selected, and interrupts when not
                        } else if modifiers.ctrl && key == Key::V {
                            // the paste arrives as its own event
                        } else if modifiers.shift && key == Key::PageUp {
                            let now = self.parser.screen().scrollback();
                            self.parser.screen_mut().set_scrollback(now + rows as usize / 2);
                        } else if modifiers.shift && key == Key::PageDown {
                            let now = self.parser.screen().scrollback();
                            self.parser.screen_mut().set_scrollback(now.saturating_sub(rows as usize / 2));
                        } else {
                            key_bytes(key, modifiers, self.parser.screen().application_cursor(), &mut out.input);
                        }
                    }
                    _ => {}
                }
            }
            if copy {
                if let Some(t) = self.selected_text() {
                    ui.ctx().copy_text(t);
                }
                self.sel = None;
            }
            if out.input.len() > typed_before {
                self.parser.screen_mut().set_scrollback(0); // typing jumps back to the newest line
                self.sel = None;
            }
        }
        if !reporting {
            resp.context_menu(|ui| {
                if ui.add_enabled(self.selected_text().is_some(), egui::Button::new("Copy")).clicked() {
                    if let Some(t) = self.selected_text() {
                        ui.ctx().copy_text(t);
                    }
                    self.sel = None;
                    ui.close();
                }
                if ui.button("Paste").clicked() {
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                    resp.request_focus();
                    ui.close();
                }
            });
        }

        // ---- drawing: backgrounds cell by cell, text in runs of one style
        let painter = painter.with_clip_rect(rect);
        let screen = self.parser.screen();
        let cell_rect = |r: u16, c: u16, n: u16| Rect::from_min_size(origin + Vec2::new(c as f32 * cw, r as f32 * ch), Vec2::new(n as f32 * cw, ch));
        for r in 0..rows {
            let mut run = String::new();
            let mut run_start = 0u16;
            let mut run_colour = FG;
            let flush = |run: &mut String, start: u16, col: Color32| {
                if !run.trim_end().is_empty() {
                    painter.text(cell_rect(r, start, 1).min, egui::Align2::LEFT_TOP, run.as_str(), font.clone(), col);
                }
                run.clear();
            };
            for c in 0..cols {
                let Some(cell) = screen.cell(r, c) else { continue };
                if cell.is_wide_continuation() {
                    continue;
                }
                let mut fg = colour(cell.fgcolor(), FG, cell.bold(), palette);
                let mut bg = colour(cell.bgcolor(), BG, false, palette);
                if cell.inverse() {
                    std::mem::swap(&mut fg, &mut bg);
                }
                if cell.dim() {
                    fg = fg.gamma_multiply(0.6);
                }
                let width = if cell.is_wide() { 2 } else { 1 };
                if self.is_selected(r, c) {
                    bg = SELECTION;
                }
                if bg != BG {
                    painter.rect_filled(cell_rect(r, c, width).expand2(Vec2::new(0.3, 0.0)), 0.0, bg);
                }
                let text = cell.contents();
                let plain = text.len() == 1 && text.as_bytes()[0] < 0x7f;
                if text.is_empty() || text == " " {
                    if !run.is_empty() {
                        run.push(' ');
                    }
                } else if plain {
                    if run.is_empty() {
                        run_start = c;
                        run_colour = fg;
                    } else if run_colour != fg {
                        flush(&mut run, run_start, run_colour);
                        run_start = c;
                        run_colour = fg;
                    }
                    run.push_str(text);
                } else {
                    // anything that might not be one cell wide is placed on its own, so the grid holds
                    flush(&mut run, run_start, run_colour);
                    painter.text(cell_rect(r, c, 1).min, egui::Align2::LEFT_TOP, text, font.clone(), fg);
                }
                if cell.underline() {
                    let y = cell_rect(r, c, 1).max.y - 1.5;
                    painter.line_segment([Pos2::new(cell_rect(r, c, 1).min.x, y), Pos2::new(cell_rect(r, c, width).max.x, y)], Stroke::new(1.0, fg));
                }
            }
            flush(&mut run, run_start, run_colour);
        }
        if !screen.hide_cursor() && screen.scrollback() == 0 {
            let (r, c) = screen.cursor_position();
            if r < rows && c < cols {
                let cr = cell_rect(r, c, 1);
                if focused {
                    painter.rect_filled(cr, 1.0, CURSOR.gamma_multiply(0.85));
                    if let Some(cell) = screen.cell(r, c) {
                        painter.text(cr.min, egui::Align2::LEFT_TOP, cell.contents(), font.clone(), BG);
                    }
                } else {
                    painter.rect_stroke(cr, 1.0, Stroke::new(1.0, CURSOR.gamma_multiply(0.7)), egui::StrokeKind::Inside);
                }
            }
        }
        if screen.scrollback() > 0 {
            let label = format!(" {} lines back ", screen.scrollback());
            let pos = Pos2::new(rect.max.x - 8.0, rect.min.y + 6.0);
            let galley = painter.layout_no_wrap(label, FontId::proportional(12.0), BG);
            let r = Rect::from_min_size(Pos2::new(pos.x - galley.size().x, pos.y), galley.size());
            painter.rect_filled(r.expand(2.0), 3.0, rgb(palette[3]));
            painter.galley(r.min, galley, BG);
        }
        out
    }

    fn paste(&self, text: &str, out: &mut Vec<u8>) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.parser.screen().bracketed_paste() {
            out.extend_from_slice(b"\x1b[200~");
            out.extend_from_slice(text.replace('\x1b', "").as_bytes());
            out.extend_from_slice(b"\x1b[201~");
        } else {
            out.extend_from_slice(text.as_bytes());
        }
    }
}

/// What a mouse event sends to a program that asked for the mouse. `code` is the button (0 left,
/// 1 middle, 2 right, 64/65 the wheel) plus 32 for a move and 8/16 for Alt/Ctrl; col and row count from 0.
pub fn mouse_bytes(enc: vt100::MouseProtocolEncoding, code: u8, col: u16, row: u16, release: bool, out: &mut Vec<u8>) {
    match enc {
        vt100::MouseProtocolEncoding::Sgr => {
            out.extend_from_slice(format!("\x1b[<{code};{};{}{}", col + 1, row + 1, if release { 'm' } else { 'M' }).as_bytes());
        }
        other => {
            // the old form has no button in a release (it says "3"), and one byte or character a number
            let code = if release { (code & !3) | 3 } else { code };
            let utf8 = matches!(other, vt100::MouseProtocolEncoding::Utf8);
            let limit = if utf8 { 2015 } else { 223 };
            if col + 1 > limit || row + 1 > limit {
                return; // past what this form can say
            }
            out.extend_from_slice(b"\x1b[M");
            for v in [code as u32, col as u32 + 1, row as u32 + 1] {
                let v = v + 32;
                if utf8 {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(char::from_u32(v).unwrap_or(' ').encode_utf8(&mut buf).as_bytes());
                } else {
                    out.push(v as u8);
                }
            }
        }
    }
}

/// xterm's number for a set of modifiers (used in sequences like ESC [ 1 ; 5 C).
fn modifier_code(m: Modifiers) -> u8 {
    1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.ctrl as u8
}

/// The bytes a key sends, as xterm does it.
pub fn key_bytes(key: Key, m: Modifiers, app_cursor: bool, out: &mut Vec<u8>) {
    let code = modifier_code(m);
    // keys of the form ESC [ <letter>, which take a modifier as ESC [ 1 ; <mod> <letter>
    let letter = match key {
        Key::ArrowUp => Some('A'),
        Key::ArrowDown => Some('B'),
        Key::ArrowRight => Some('C'),
        Key::ArrowLeft => Some('D'),
        Key::Home => Some('H'),
        Key::End => Some('F'),
        Key::F1 => Some('P'),
        Key::F2 => Some('Q'),
        Key::F3 => Some('R'),
        Key::F4 => Some('S'),
        _ => None,
    };
    if let Some(l) = letter {
        let fkey = matches!(key, Key::F1 | Key::F2 | Key::F3 | Key::F4);
        if code > 1 {
            out.extend_from_slice(format!("\x1b[1;{code}{l}").as_bytes());
        } else if fkey || app_cursor {
            out.extend_from_slice(format!("\x1bO{l}").as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b[{l}").as_bytes());
        }
        return;
    }
    // keys of the form ESC [ <number> ~
    let number = match key {
        Key::Insert => Some(2),
        Key::Delete => Some(3),
        Key::PageUp => Some(5),
        Key::PageDown => Some(6),
        Key::F5 => Some(15),
        Key::F6 => Some(17),
        Key::F7 => Some(18),
        Key::F8 => Some(19),
        Key::F9 => Some(20),
        Key::F10 => Some(21),
        Key::F11 => Some(23),
        Key::F12 => Some(24),
        _ => None,
    };
    if let Some(n) = number {
        if code > 1 {
            out.extend_from_slice(format!("\x1b[{n};{code}~").as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b[{n}~").as_bytes());
        }
        return;
    }
    match key {
        Key::Enter => {
            if m.alt {
                out.push(0x1b);
            }
            out.push(b'\r');
        }
        Key::Tab => {
            if m.shift {
                out.extend_from_slice(b"\x1b[Z");
            } else {
                out.push(b'\t');
            }
        }
        Key::Backspace => {
            if m.alt {
                out.push(0x1b);
            }
            out.push(if m.ctrl { 0x08 } else { 0x7f });
        }
        Key::Escape => out.push(0x1b),
        _ if m.ctrl => {
            // Ctrl with a letter or one of @ [ \ ] ^ _ : the control characters
            let byte = match key {
                Key::Space => Some(0),
                Key::OpenBracket => Some(0x1b),
                Key::Backslash => Some(0x1c),
                Key::CloseBracket => Some(0x1d),
                Key::Num6 => Some(0x1e),
                Key::Minus => Some(0x1f),
                Key::Num2 => Some(0),
                _ => {
                    let name = key.name();
                    let b = name.as_bytes();
                    (b.len() == 1 && b[0].is_ascii_uppercase()).then(|| b[0] - b'A' + 1)
                }
            };
            if let Some(b) = byte {
                if m.alt {
                    out.push(0x1b);
                }
                out.push(b);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(key: Key, m: Modifiers, app: bool) -> Vec<u8> {
        let mut v = Vec::new();
        key_bytes(key, m, app, &mut v);
        v
    }

    #[test]
    fn keys_send_what_xterm_sends() {
        assert_eq!(keys(Key::ArrowUp, Modifiers::NONE, false), b"\x1b[A");
        assert_eq!(keys(Key::ArrowUp, Modifiers::NONE, true), b"\x1bOA");
        assert_eq!(keys(Key::ArrowRight, Modifiers::CTRL, false), b"\x1b[1;5C");
        assert_eq!(keys(Key::Delete, Modifiers::NONE, false), b"\x1b[3~");
        assert_eq!(keys(Key::F5, Modifiers::NONE, false), b"\x1b[15~");
        assert_eq!(keys(Key::F1, Modifiers::NONE, false), b"\x1bOP");
        assert_eq!(keys(Key::C, Modifiers::CTRL, false), [3]);
        assert_eq!(keys(Key::D, Modifiers::CTRL, false), [4]);
        assert_eq!(keys(Key::Backspace, Modifiers::NONE, false), [0x7f]);
        assert_eq!(keys(Key::Tab, Modifiers::SHIFT, false), b"\x1b[Z");
        assert_eq!(keys(Key::Enter, Modifiers::NONE, false), b"\r");
        assert_eq!(keys(Key::A, Modifiers::NONE, false), b"", "plain letters arrive as text, not keys");
    }

    #[test]
    fn the_screen_follows_what_the_shell_prints() {
        let mut t = Terminal::new(100);
        t.feed(b"hello\r\n\x1b[31mred\x1b[0m world");
        assert_eq!(t.text(), "hello\nred world");
        t.feed(b"\x1b[2J\x1b[Hcleared");
        assert_eq!(t.text(), "cleared");
    }

    #[test]
    fn history_reaches_back_past_the_screen() {
        let mut t = Terminal::new(1000);
        for i in 1..=60 {
            t.feed(format!("line {i}\r\n").as_bytes());
        }
        let last = t.history(3);
        assert_eq!(last, "line 58\nline 59\nline 60\n");
        let more = t.history(40);
        assert_eq!(more.lines().count(), 40);
        assert_eq!(more.lines().next(), Some("line 21"));
        assert_eq!(t.history(500).lines().next(), Some("line 1"), "asking for more than there is gives all of it");
        assert_eq!(t.parser.screen().scrollback(), 0, "and the view is left where it was");
    }

    #[test]
    fn the_256_colours() {
        let p = &crate::config::THEMES[0].1.palette;
        assert_eq!(indexed(16, p), Color32::from_rgb(0, 0, 0));
        assert_eq!(indexed(231, p), Color32::from_rgb(255, 255, 255));
        assert_eq!(indexed(196, p), Color32::from_rgb(255, 0, 0));
        assert_eq!(indexed(232, p), Color32::from_rgb(8, 8, 8));
        assert_eq!(indexed(1, p), rgb(p[1]), "the first 16 come from the theme");
    }

    #[test]
    fn the_mouse_as_programs_expect_it() {
        use vt100::MouseProtocolEncoding as E;
        let m = |enc, code, col, row, release| {
            let mut v = Vec::new();
            mouse_bytes(enc, code, col, row, release, &mut v);
            v
        };
        assert_eq!(m(E::Sgr, 0, 9, 4, false), b"\x1b[<0;10;5M");
        assert_eq!(m(E::Sgr, 0, 9, 4, true), b"\x1b[<0;10;5m");
        assert_eq!(m(E::Sgr, 64, 0, 0, false), b"\x1b[<64;1;1M", "the wheel");
        assert_eq!(m(E::Sgr, 32, 299, 99, false), b"\x1b[<32;300;100M", "a drag, far out");
        assert_eq!(m(E::Default, 0, 0, 0, false), b"\x1b[M !!");
        assert_eq!(m(E::Default, 2, 1, 2, true), b"\x1b[M#\"#", "a release doesn't say which button");
        assert_eq!(m(E::Default, 0, 300, 0, false), b"", "the old form can't reach past column 223");
        assert_eq!(m(E::Utf8, 0, 300, 0, false), "\x1b[M \u{14d}!".as_bytes());

        // a program turning the mouse on is seen
        let mut t = Terminal::new(100);
        assert_eq!(t.parser.screen().mouse_protocol_mode(), vt100::MouseProtocolMode::None);
        t.feed(b"\x1b[?1002h\x1b[?1006h");
        assert_eq!(t.parser.screen().mouse_protocol_mode(), vt100::MouseProtocolMode::ButtonMotion);
        assert_eq!(t.parser.screen().mouse_protocol_encoding(), E::Sgr);
    }
}
