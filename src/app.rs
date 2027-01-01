// SPDX-License-Identifier: GPL-2.0-or-later
//! The window: saved connections on the left, a tab for each open one, and in each tab the
//! terminal with a file panel beside it.
use crate::adapter::{self, Adapter, Listen};
use crate::config::{self, CUSTOM_THEME, Config, Forward, ForwardKind, Host, SavedCommand, Settings, THEMES};
use crate::chat;
use crate::clip;
use crate::control;
use crate::plain::Plain;
use crate::running;
use crate::schedule;
use crate::shot;
use crate::ssh::{self, Answer, Cmd, Conn, Entry, Event};
use crate::sshconfig;
use crate::terminal::{self, Style, Terminal};
use egui::{Color32, RichText};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The yellow behind the bars that need you (with dark ink on it, in every look).
const BAR: Color32 = Color32::from_rgb(0xff, 0xd7, 0x6a);

/// How many times a shared file's carry (or fetch) is tried before it's given up.
const CARRY_TRIES: u32 = 6;

/// How long to wait before trying a carry again after its `n`th failure: 10 s, then doubling, two
/// minutes at most; None once it's been tried CARRY_TRIES times.
fn carry_wait(n: u32) -> Option<Duration> {
    (n < CARRY_TRIES).then(|| Duration::from_secs((10u64 << (n.max(1) - 1).min(10)).min(120)))
}
/// Waiting, failing and fine, plus two more for names in the chat: for the light window that
/// isn't a skin (the "Light" theme). Each skin has its own (`Skin::status`).
const LIGHT_STATUS: [Color32; 5] = [c(0x8a5300), c(0xb0213a), c(0x1d6b37), c(0x7a3a9e), c(0x0b6470)];

fn status(i: usize) -> Color32 {
    if LIGHT.load(std::sync::atomic::Ordering::Relaxed) && !skin().light { LIGHT_STATUS[i] } else { skin().status[i] }
}
#[allow(non_snake_case)]
fn WARN() -> Color32 {
    status(0)
}
#[allow(non_snake_case)]
fn BAD() -> Color32 {
    status(1)
}
#[allow(non_snake_case)]
fn GOOD() -> Color32 {
    status(2)
}

/// The window's look: the panels' and buttons' colours, how round the corners are, and the
/// picture that goes with it (`scene`). Each is worn with the terminal theme of its name; any
/// other dark theme wears the first, Technozen.
struct Skin {
    theme: &'static str,
    /// A light look: egui's light theme, dressed in these colours.
    light: bool,
    panel: Color32,
    window: Color32,
    /// Behind text boxes.
    deep: Color32,
    faint: Color32,
    link: Color32,
    select: Color32,
    /// Windows' edges and their glow.
    edge: Color32,
    /// Separators and frames.
    line: Color32,
    text: Color32,
    corner: u8,
    /// Buttons at rest, under the mouse, pressed, and open: fill, edge, text. (egui also writes
    /// bold text in the pressed text colour, so that must read on the panel too.)
    states: [(Color32, Color32, Color32); 4],
    /// Headings and your own name in the chat.
    accent: Color32,
    /// The name on an empty window: its body and its top.
    letters: (Color32, Color32),
    /// Small grey text (None: the text colour, fainter).
    weak: Option<Color32>,
    /// Waiting, failing, fine, and two more colours for agents' names in the chat.
    status: [Color32; 5],
    /// Layers over the flat fills (None: flat, as Technozen is).
    depth: Option<Depth>,
}

/// What a skin paints over egui's flat fills: lit panels, gel buttons, and the like.
struct Depth {
    /// A panel's background, top to bottom.
    top: Color32,
    bottom: Color32,
    /// The light line along a panel's top edge and the dark one along its bottom.
    shine: Color32,
    shade: Color32,
    /// Faint horizontal pinstripes on the panels (their colour; transparent: none).
    stripe: Color32,
    /// The gloss on a button's upper half, and the fine rim inside its edge.
    gloss: Color32,
    rim: Color32,
    /// The soft line under a button.
    drop: Color32,
    /// Aero: soft light discs behind the panes (glass over a lit room), a glow low in each
    /// button, and a highlight band across the lettering.
    aero: bool,
    /// Graphite: text boxes look set into the panel.
    inset: bool,
}

const fn c(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// A colour with some transparency (`a`: 0 to 255), for the tables of looks.
const fn ca(v: u32, a: u8) -> Color32 {
    let (r, g, b, k) = ((v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff, a as u32);
    Color32::from_rgba_premultiplied((r * k / 255) as u8, (g * k / 255) as u8, (b * k / 255) as u8, a)
}

const SKINS: [Skin; 3] = [
    // calm and technical: charcoal and sage, one orange, nearly square corners
    Skin {
        theme: "Technozen",
        light: false,
        panel: c(0x1c1f19),
        window: c(0x242820),
        deep: c(0x131510),
        faint: c(0x272b22),
        link: c(0xffa05c),
        select: c(0x8a4416),
        edge: c(0x8c967a),
        line: c(0x3a4033),
        text: c(0xd8dccb),
        corner: 2,
        states: [(c(0x2b3026), c(0x5c6650), c(0xd8dccb)), (c(0x363c2f), c(0xd8dccb), c(0xffffff)), (c(0xd9601a), c(0xffc79c), c(0xffffff)), (c(0x30362a), c(0xff7a2a), c(0xffffff))],
        accent: c(0xff8c42),
        letters: (c(0xff7a2a), c(0xf0f2e6)),
        weak: None,
        status: [c(0xffd76a), c(0xff5c8a), c(0x7dffb0), c(0xc678dd), c(0x56b6c2)],
        depth: None,
    },
    // Mac OS X Aqua and Vista-era Helvetica, kept soft: near-white and pale blue-grey panels,
    // dark slate text, aqua only where something can be pressed or is chosen
    Skin {
        theme: "Aqua Aero",
        light: true,
        panel: c(0xe9eef4),
        window: c(0xf6f8fb),
        deep: c(0xffffff),
        faint: c(0xdfe6ee),
        link: c(0x0a5bb5),
        select: c(0xb9dcf7),
        edge: c(0x9db9d6),
        line: c(0xc9d3de),
        text: c(0x1f2a36),
        corner: 10,
        states: [(c(0xf7fafd), c(0xa9bfd5), c(0x1f2a36)), (c(0xe3f1fd), c(0x4a9be0), c(0x10202f)), (c(0x9fcdf3), c(0x1f6fbf), c(0x0e1a26)), (c(0xd3e8fa), c(0x3d8fd8), c(0x10202f))],
        accent: c(0x145fa8),
        letters: (c(0x9fd0f5), c(0x1d6fbf)),
        weak: Some(c(0x4e5d6c)),
        status: [c(0x8a5300), c(0xb0213a), c(0x1d6b37), c(0x7a3a9e), c(0x0b6470)],
        depth: Some(Depth {
            top: c(0xf6f9fd),
            bottom: c(0xd9e4ef),
            shine: ca(0xffffff, 230),
            shade: ca(0x708aa6, 90),
            stripe: Color32::TRANSPARENT,
            gloss: ca(0xffffff, 150),
            rim: ca(0xffffff, 140),
            drop: ca(0x305070, 45),
            aero: true,
            inset: false,
        }),
    },
    // for long sessions: neutral graphite, text that isn't pure white, one soft blue
    Skin {
        theme: "Graphite",
        light: false,
        panel: c(0x1f2124),
        window: c(0x26292d),
        deep: c(0x17181b),
        faint: c(0x2a2d31),
        link: c(0x9cc3ff),
        select: c(0x34506e),
        edge: c(0x5d646d),
        line: c(0x33373c),
        text: c(0xd5d8dc),
        corner: 6,
        states: [(c(0x2c3035), c(0x474d55), c(0xd5d8dc)), (c(0x363b41), c(0x8a939e), c(0xeef0f2)), (c(0x4c6f99), c(0x9cc3ff), c(0xffffff)), (c(0x30353b), c(0x8ab4f8), c(0xffffff))],
        accent: c(0x8ab4f8),
        letters: (c(0x4c6f99), c(0xe6e8eb)),
        weak: Some(c(0xa0a5ac)),
        status: [c(0xe5c07b), c(0xf28b9b), c(0x8fd3a6), c(0xc9a3e6), c(0x7cc7cf)],
        depth: Some(Depth {
            top: c(0x24272b),
            bottom: c(0x1c1e21),
            shine: ca(0xffffff, 14),
            shade: ca(0x000000, 110),
            stripe: ca(0xffffff, 5),
            gloss: ca(0xffffff, 22),
            rim: ca(0xffffff, 16),
            drop: ca(0x000000, 90),
            aero: false,
            inset: true,
        }),
    },
];

/// Which of SKINS the window wears (set from the settings; read wherever something is painted).
static SKIN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Whether the window is light (a light skin, or the plain light look of a light terminal theme).
static LIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn skin() -> &'static Skin {
    &SKINS[SKIN.load(std::sync::atomic::Ordering::Relaxed) % SKINS.len()]
}

fn accent() -> Color32 {
    skin().accent
}

fn skin_visuals(k: &Skin) -> egui::Visuals {
    let glow = |a| Color32::from_rgba_unmultiplied(k.edge.r(), k.edge.g(), k.edge.b(), a);
    let mut v = if k.light { egui::Visuals::light() } else { egui::Visuals::dark() };
    v.panel_fill = k.panel;
    v.window_fill = k.window;
    v.extreme_bg_color = k.deep;
    v.faint_bg_color = k.faint;
    v.code_bg_color = k.deep;
    v.hyperlink_color = k.link;
    v.selection.bg_fill = k.select;
    v.selection.stroke = egui::Stroke::new(1.0, if k.light { k.text } else { Color32::WHITE });
    v.weak_text_color = k.weak;
    v.window_stroke = egui::Stroke::new(1.0, k.edge);
    v.window_corner_radius = egui::CornerRadius::same(k.corner + k.corner / 3);
    v.menu_corner_radius = egui::CornerRadius::same(k.corner);
    v.window_shadow.color = if k.light { Color32::from_black_alpha(28) } else { glow(60) };
    v.popup_shadow.color = if k.light { Color32::from_black_alpha(24) } else { glow(50) };
    if k.depth.is_some() {
        // soft shadows that lift windows and menus off the panes
        let tint = if k.light { Color32::from_rgba_unmultiplied(0x1a, 0x30, 0x48, 60) } else { Color32::from_black_alpha(120) };
        v.window_shadow = egui::Shadow { offset: [0, 10], blur: 30, spread: 2, color: tint };
        v.popup_shadow = egui::Shadow { offset: [0, 6], blur: 18, spread: 1, color: tint };
    }
    let pill = egui::CornerRadius::same(k.corner);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = k.panel;
    w.noninteractive.bg_stroke = egui::Stroke::new(1.0, k.line);
    w.noninteractive.fg_stroke = egui::Stroke::new(1.0, k.text);
    w.noninteractive.corner_radius = pill;
    for (state, (fill, edge, text)) in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open].into_iter().zip(k.states) {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = egui::Stroke::new(1.0, edge);
        state.fg_stroke = egui::Stroke::new(1.0, text);
        state.corner_radius = pill;
    }
    v
}

fn sheer(colour: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(colour.r(), colour.g(), colour.b(), alpha)
}

/// Rings of colour around a point, out to an ellipse: each with how far out (0 to 1) it sits.
fn radial(painter: &egui::Painter, centre: egui::Pos2, radius: egui::Vec2, stops: &[(f32, Color32)]) {
    const SIDES: u32 = 40;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(centre, stops[0].1);
    for (t, colour) in stops.iter().skip(if stops[0].0 == 0.0 { 1 } else { 0 }) {
        for i in 0..SIDES {
            let a = i as f32 / SIDES as f32 * std::f32::consts::TAU;
            mesh.colored_vertex(centre + egui::vec2(a.cos() * radius.x, a.sin() * radius.y) * *t, *colour);
        }
    }
    let rings = (mesh.vertices.len() as u32 - 1) / SIDES;
    for i in 0..SIDES {
        let j = (i + 1) % SIDES;
        mesh.add_triangle(0, 1 + i, 1 + j);
        for r in 1..rings {
            let (a, b) = (1 + (r - 1) * SIDES, 1 + r * SIDES);
            mesh.add_triangle(a + i, a + j, b + i);
            mesh.add_triangle(a + j, b + j, b + i);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// A panel's own background, in a skin with depth: lit from above (a gradient, a light line
/// along the top and a dark one along the bottom), pinstriped in Graphite, and in Aero with
/// soft discs of light behind the glass, placed by the window so they run on across panels.
/// Called first thing inside a panel, so it lies under everything the panel shows.
fn backdrop(ui: &egui::Ui) {
    let Some(d) = &skin().depth else { return };
    let r = ui.clip_rect();
    if r.width() < 2.0 || r.height() < 2.0 {
        return;
    }
    let painter = ui.painter().with_clip_rect(r);
    gradient(&painter, r, &[(0.0, d.top), (1.0, d.bottom)]);
    if d.stripe != Color32::TRANSPARENT {
        // one mesh of one-pixel lines, every four pixels
        let mut mesh = egui::Mesh::default();
        let mut y = r.top().floor();
        while y < r.bottom() {
            mesh.add_colored_rect(egui::Rect::from_min_max(egui::pos2(r.left(), y), egui::pos2(r.right(), y + 1.0)), d.stripe);
            y += 4.0;
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    if d.aero {
        let screen = ui.ctx().content_rect();
        let at = |x: f32, y: f32| egui::pos2(screen.left() + screen.width() * x, screen.top() + screen.height() * y);
        for (x, y, size, alpha) in [(0.08, 0.3, 0.22, 46), (0.3, 0.8, 0.3, 34), (0.62, 0.22, 0.26, 40), (0.86, 0.7, 0.32, 38), (0.5, 1.0, 0.4, 30)] {
            let rad = screen.height() * size;
            let o = at(x, y);
            if r.intersects(egui::Rect::from_center_size(o, egui::vec2(rad, rad) * 2.0)) {
                radial(&painter, o, egui::vec2(rad, rad), &[(0.0, sheer(c(0x8fcaf5), alpha)), (1.0, Color32::TRANSPARENT)]);
            }
        }
        // the glass catches the light along its top
        let band = egui::Rect::from_min_size(r.left_top(), egui::vec2(r.width(), r.height().min(34.0)));
        gradient(&painter, band, &[(0.0, Color32::from_white_alpha(220)), (0.55, Color32::from_white_alpha(90)), (0.56, Color32::from_white_alpha(30)), (1.0, Color32::TRANSPARENT)]);
    }
    painter.line_segment([r.left_top() + egui::vec2(0.0, 0.5), r.right_top() + egui::vec2(0.0, 0.5)], egui::Stroke::new(1.0, d.shine));
    painter.line_segment([r.left_bottom() - egui::vec2(0.0, 0.5), r.right_bottom() - egui::vec2(0.0, 0.5)], egui::Stroke::new(1.0, d.shade));
}

/// A gel button's body: its fill and edge, a gloss over the upper half, a fine light rim
/// inside the edge, a soft line under it, and (Aero) a glow low inside it.
fn gel(rect: egui::Rect, fill: Color32, edge: Color32, corner: u8, pressed: bool, d: &Depth) -> Vec<egui::Shape> {
    use egui::{CornerRadius, Shape, Stroke, StrokeKind};
    let round = CornerRadius::same(corner);
    let mut out = Vec::with_capacity(6);
    let rr = corner as f32;
    out.push(Shape::line_segment([egui::pos2(rect.left() + rr * 0.6, rect.bottom() + 1.0), egui::pos2(rect.right() - rr * 0.6, rect.bottom() + 1.0)], Stroke::new(1.0, d.drop)));
    out.push(Shape::rect_filled(rect, round, fill));
    if d.aero && !pressed {
        let glow = egui::Rect::from_center_size(egui::pos2(rect.center().x, rect.bottom() - rect.height() * 0.18), egui::vec2(rect.width() * 0.7, rect.height() * 0.4));
        out.push(Shape::rect_filled(glow, CornerRadius::same((glow.height() / 2.0) as u8), Color32::from_white_alpha(60)));
    }
    let top = egui::Rect::from_min_max(rect.left_top() + egui::vec2(1.5, 1.5), egui::pos2(rect.right() - 1.5, rect.center().y));
    let upper = corner.saturating_sub(1);
    let gloss = if pressed { sheer(d.gloss, d.gloss.a() / 3) } else { d.gloss };
    out.push(Shape::rect_filled(top, CornerRadius { nw: upper, ne: upper, sw: 2.min(upper), se: 2.min(upper) }, gloss));
    out.push(Shape::rect_stroke(rect.shrink(1.0), CornerRadius::same(upper), Stroke::new(1.0, d.rim), StrokeKind::Inside));
    out.push(Shape::rect_stroke(rect, round, Stroke::new(1.0, edge), StrokeKind::Inside));
    out
}

/// A button, in gel when the skin has depth (`toggle` for one that stays pressed in while
/// it's on). egui's own button draws the text; the gel goes under it.
fn gel_button(ui: &mut egui::Ui, button: egui::Button, selectable: bool, selected: bool) -> egui::Response {
    let k = skin();
    let Some(d) = &k.depth else { return ui.add(button) };
    let slot = ui.painter().add(egui::Shape::Noop);
    let r = ui.add(button.fill(Color32::TRANSPARENT).stroke(egui::Stroke::NONE));
    if !ui.is_rect_visible(r.rect) || (selectable && !selected && !r.hovered()) {
        return r;
    }
    let pressed = r.is_pointer_button_down_on();
    let (fill, edge, _) = k.states[if pressed { 2 } else if r.hovered() { 1 } else if selected { 3 } else { 0 }];
    let (fill, edge) = if ui.is_enabled() { (fill, edge) } else { (fill.gamma_multiply(0.55), edge.gamma_multiply(0.55)) };
    ui.painter().set(slot, egui::Shape::Vec(gel(r.rect, fill, edge, k.corner, pressed || selected, d)));
    r
}

fn btn<'a>(ui: &mut egui::Ui, text: impl egui::IntoAtoms<'a>) -> egui::Response {
    gel_button(ui, egui::Button::new(text), false, false)
}

/// A toggle button for a flag, in gel like the others (egui's toggle_value, flipping it when clicked).
fn toggle_flag<'a>(ui: &mut egui::Ui, on: &mut bool, text: impl egui::IntoAtoms<'a>) -> egui::Response {
    let mut r = toggle(ui, *on, text);
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    r
}

/// A small button (in a row of text, or a tool beside an item), in gel like the others.
fn small_btn<'a>(ui: &mut egui::Ui, text: impl egui::IntoAtoms<'a>) -> egui::Response {
    gel_button(ui, egui::Button::new(text).small(), false, false)
}

fn toggle<'a>(ui: &mut egui::Ui, on: bool, text: impl egui::IntoAtoms<'a>) -> egui::Response {
    gel_button(ui, egui::Button::selectable(on, text), true, on)
}

/// A text box, set into the panel in a skin that wants it: a dark line along its top edge
/// and a light one along its bottom.
fn inset(ui: &egui::Ui, r: egui::Response) -> egui::Response {
    if let Some(d) = &skin().depth
        && d.inset
        && ui.is_rect_visible(r.rect)
    {
        let b = r.rect;
        ui.painter().line_segment([b.left_top() + egui::vec2(2.0, 0.5), b.right_top() + egui::vec2(-2.0, 0.5)], egui::Stroke::new(1.0, Color32::from_black_alpha(160)));
        ui.painter().line_segment([b.left_bottom() + egui::vec2(2.0, 0.5), b.right_bottom() + egui::vec2(-2.0, 0.5)], egui::Stroke::new(1.0, Color32::from_white_alpha(18)));
    }
    r
}

/// Colours running down a rectangle: each with how far down (0 to 1) it sits.
fn gradient(painter: &egui::Painter, rect: egui::Rect, bands: &[(f32, Color32)]) {
    let at = |t: f32| rect.top() + rect.height() * t;
    let left: Vec<egui::Pos2> = bands.iter().map(|(t, _)| egui::pos2(rect.left(), at(*t))).collect();
    let right: Vec<egui::Pos2> = bands.iter().map(|(t, _)| egui::pos2(rect.right(), at(*t))).collect();
    let mut mesh = egui::Mesh::default();
    for (i, (_, colour)) in bands.iter().enumerate() {
        mesh.colored_vertex(left[i], *colour);
        mesh.colored_vertex(right[i], *colour);
        if i > 0 {
            let n = (i * 2) as u32;
            mesh.add_triangle(n - 2, n - 1, n);
            mesh.add_triangle(n - 1, n, n + 1);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// The picture behind an empty window and along the top of the connection list, in the look
/// the window wears.
fn scene(painter: &egui::Painter, rect: egui::Rect) {
    let painter = painter.with_clip_rect(rect);
    match skin().theme {
        "Aqua Aero" => aqua_scene(&painter, rect),
        "Graphite" => graphite_scene(&painter, rect),
        _ => zen_scene(&painter, rect),
    }
}

/// Gloss and water, kept quiet: a pale sky over a white horizon, one glossy aqua bead standing on
/// its reflection, a few clear drops, and two fine aqua lines sweeping across.
fn aqua_scene(painter: &egui::Painter, rect: egui::Rect) {
    use egui::{Shape, Stroke, pos2, vec2};
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + w * x, rect.top() + h * y);
    let white = Color32::WHITE;
    let aqua = c(0x3d9be9);
    gradient(painter, rect, &[(0.0, c(0xd2e6f7)), (0.55, c(0xeaf3fc)), (0.72, c(0xfbfdff)), (0.74, c(0xffffff)), (0.8, c(0xeef4fa)), (1.0, c(0xdde8f3))]);
    // light coming in from the upper left, in soft rays
    let source = at(-0.05, -0.2);
    for (a, b, alpha) in [(0.18, 0.3, 40u8), (0.42, 0.52, 28), (0.62, 0.68, 22)] {
        let ray = vec![source, at(a, 1.0), at(b, 1.0)];
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(ray[0], sheer(white, alpha));
        mesh.colored_vertex(ray[1], Color32::TRANSPARENT);
        mesh.colored_vertex(ray[2], Color32::TRANSPARENT);
        mesh.add_triangle(0, 1, 2);
        painter.add(Shape::mesh(mesh));
    }
    // a glow along the horizon
    radial(painter, at(0.5, 0.73), vec2(w * 0.7, h * 0.09), &[(0.0, sheer(white, 230)), (0.5, sheer(c(0xd8f0ff), 120)), (1.0, Color32::TRANSPARENT)]);
    // bokeh: far discs, large and faint
    for (x, y, size, alpha) in [(0.2, 0.22, 0.16, 50u8), (0.48, 0.12, 0.1, 45), (0.92, 0.5, 0.13, 40), (0.06, 0.9, 0.12, 35)] {
        radial(painter, at(x, y), vec2(h * size, h * size), &[(0.0, sheer(white, alpha)), (0.8, sheer(c(0xcfe8fb), alpha / 2)), (1.0, Color32::TRANSPARENT)]);
    }
    // the shine across the top, as on an Aqua button
    painter.add(Shape::ellipse_filled(at(0.5, -0.1), vec2(w * 0.8, h * 0.42), sheer(white, 90)));
    // two fine lines sweeping across
    for (lift, alpha) in [(0.0, 110), (0.035, 50)] {
        let line: Vec<egui::Pos2> = (0..=60).map(|i| i as f32 / 60.0).map(|t| at(t, 0.52 - lift - 0.2 * t + 0.04 * (t * 5.0).sin())).collect();
        painter.add(Shape::line(line, Stroke::new(1.2, sheer(aqua, alpha))));
    }
    // the bead, and what the glossy floor shows of it: a mirror image fading downwards
    let (o, r, floor) = (at(0.72, 0.55), h * 0.15, rect.top() + h * 0.73);
    let mirror = pos2(o.x, floor + (floor - o.y));
    for i in 0..14 {
        let t = i as f32 / 13.0;
        let (a, b) = (c(0x8cc8f2), c(0xeef8ff));
        let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.powf(0.8)) as u8;
        painter.circle_filled(mirror + vec2(0.0, -0.3) * (r * t * 0.8), r * (1.0 - 0.75 * t), Color32::from_rgba_unmultiplied(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()), 40));
    }
    // the floor fades the reflection out
    gradient(painter, egui::Rect::from_min_max(pos2(rect.left(), floor + r * 0.2), rect.right_bottom()), &[(0.0, sheer(c(0xf4f8fc), 0)), (0.45, sheer(c(0xeef4fa), 230)), (1.0, c(0xdde8f3))]);
    painter.line_segment([at(0.0, 0.735), at(1.0, 0.735)], Stroke::new(1.0, sheer(white, 220)));
    painter.add(Shape::ellipse_filled(pos2(o.x, floor + r * 0.06), vec2(r * 0.85, r * 0.08), sheer(c(0x1f4f7f), 30)));
    for i in 0..28 {
        let t = i as f32 / 27.0;
        let (a, b) = (c(0x5fb2ee), c(0xeaf6ff));
        let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.powf(0.8)) as u8;
        painter.circle_filled(o + vec2(0.0, 0.3) * (r * t * 0.8), r * (1.0 - 0.75 * t), Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b())));
    }
    painter.circle_stroke(o, r, Stroke::new(1.0, sheer(c(0x2f7fc8), 150)));
    painter.add(Shape::ellipse_filled(o + vec2(0.0, -r * 0.52), vec2(r * 0.6, r * 0.3), sheer(white, 200)));
    // drops
    for (x, y, size) in [(0.12, 0.62, 0.06), (0.27, 0.36, 0.03), (0.42, 0.64, 0.045), (0.9, 0.3, 0.035), (0.55, 0.87, 0.04), (0.88, 0.85, 0.028)] {
        let (p, d) = (at(x, y), h * size);
        painter.circle_filled(p, d, sheer(aqua, 22));
        painter.circle_stroke(p, d, Stroke::new(1.0, sheer(c(0x2f7fc8), 90)));
        painter.add(Shape::ellipse_filled(p + vec2(-d * 0.3, -d * 0.4), vec2(d * 0.34, d * 0.2), sheer(white, 230)));
    }
    // near bokeh: a few small bright discs, in front of everything
    for (x, y, size) in [(0.34, 0.18, 0.018), (0.8, 0.14, 0.012), (0.6, 0.4, 0.01), (0.15, 0.42, 0.014)] {
        radial(painter, at(x, y), vec2(h * size, h * size) * 2.0, &[(0.0, sheer(white, 200)), (0.5, sheer(white, 140)), (1.0, Color32::TRANSPARENT)]);
    }
}

/// Graphite: a survey map at night. Contour lines in grey around one rise, a faint grid of
/// dots, and a single soft-blue mark at the top.
fn graphite_scene(painter: &egui::Painter, rect: egui::Rect) {
    use egui::{Shape, Stroke, pos2, vec2};
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + w * x, rect.top() + h * y);
    let (grey, blue) = (c(0x8a919a), c(0x8ab4f8));
    gradient(painter, rect, &[(0.0, c(0x1c1e21)), (1.0, c(0x25282c))]);
    // a soft glow under the rise
    radial(painter, at(0.64, 0.46), vec2(h * 0.9, h * 0.55), &[(0.0, sheer(blue, 34)), (0.4, sheer(blue, 14)), (1.0, Color32::TRANSPARENT)]);
    // the grid of dots
    let step = (h * 0.07).max(14.0);
    let mut y = rect.top() + step * 0.5;
    while y < rect.bottom() {
        let mut x = rect.left() + step * 0.5;
        while x < rect.right() {
            painter.circle_filled(pos2(x, y), 0.8, sheer(grey, 50));
            x += step;
        }
        y += step;
    }
    // contours around the rise: loose rings, each a little out of round
    let top = at(0.64, 0.46);
    for k in 1..=9 {
        let k = k as f32;
        let ring: Vec<egui::Pos2> = (0..=96)
            .map(|i| i as f32 / 96.0 * std::f32::consts::TAU)
            .map(|a| {
                let r = h * 0.055 * k * (1.0 + 0.09 * (a * 3.0 + k * 0.7).sin() + 0.05 * (a * 5.0 - k).cos());
                top + vec2(a.cos() * r * 1.7, a.sin() * r)
            })
            .collect();
        let alpha = if k as u32 % 3 == 0 { 120 } else { 55 };
        painter.add(Shape::line(ring, Stroke::new(1.0, sheer(grey, alpha))));
    }
    // the mark at the top
    painter.circle_filled(top, (h * 0.02).max(2.5), blue);
    painter.circle_stroke(top, (h * 0.05).max(6.0), Stroke::new(1.0, sheer(blue, 140)));
    painter.line_segment([top + vec2(h * 0.07, 0.0), top + vec2(h * 0.24, -h * 0.12)], Stroke::new(1.0, sheer(grey, 140)));
    // a vignette: the corners fall away into shadow
    let half = vec2(w, h) * 0.5;
    radial(painter, rect.center(), half * 1.45, &[(0.0, Color32::TRANSPARENT), (0.55, Color32::TRANSPARENT), (1.0, Color32::from_black_alpha(130))]);
    // a scale bar in the corner
    let o = at(0.06, 0.88);
    painter.line_segment([o, o + vec2(h * 0.3, 0.0)], Stroke::new(1.0, sheer(grey, 150)));
    for i in 0..=3 {
        let x = h * 0.1 * i as f32;
        painter.line_segment([o + vec2(x, 0.0), o + vec2(x, -h * 0.02)], Stroke::new(1.0, sheer(grey, 150)));
    }
}

/// A rally drawn as a quiet diagram: the table as one ruled line, the ball an orange disc, its
/// path in dots, and raked sand below with rings where the ball would land.
fn zen_scene(painter: &egui::Painter, rect: egui::Rect) {
    use egui::{Shape, Stroke, pos2, vec2};
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + w * x, rect.top() + h * y);
    let (ground, sage, pale, orange) = (c(0x20241c), c(0x8c967a), c(0xd8dccb), c(0xff7a2a));
    let thin = |alpha: u8| Stroke::new(1.0, sheer(sage, alpha));
    gradient(painter, rect, &[(0.0, c(0x1a1e17)), (1.0, c(0x272c21))]);
    // raked sand, and the rings in it
    let mut y = 0.64;
    while y < 1.0 {
        painter.line_segment([at(0.0, y), at(1.0, y)], thin(60));
        y += (6.0 / h).max(0.017);
    }
    for (x, y, size) in [(0.33, 0.8, 0.2), (0.74, 0.86, 0.13)] {
        let wide = vec2(h * size * 1.9, h * size * 0.62);
        painter.add(Shape::ellipse_filled(at(x, y), wide * 1.08, ground));
        for k in 1..=4 {
            painter.add(Shape::ellipse_stroke(at(x, y), wide * (k as f32 / 4.0), thin(110)));
        }
        painter.circle_filled(at(x, y), (h * 0.012).max(1.5), pale);
    }
    // the table: a ruled line, and the net
    let table = 0.56;
    painter.line_segment([at(0.12, table), at(0.88, table)], Stroke::new(1.0, pale));
    for i in 0..=38 {
        let x = 0.12 + 0.02 * i as f32;
        painter.line_segment([at(x, table), at(x, table) + vec2(0.0, if i % 5 == 0 { h * 0.022 } else { h * 0.011 })], thin(170));
    }
    painter.line_segment([at(0.5, table), at(0.5, table - 0.075)], Stroke::new((h * 0.006).max(1.0), pale));
    // the ball's path: down onto this side, up over the net
    let (bounce, disc) = (at(0.33, table), at(0.69, 0.33));
    let path: Vec<egui::Pos2> = (0..=10).map(|i| i as f32 / 10.0).map(|t| at(0.15 + 0.18 * t, 0.37 + (table - 0.37) * t * t)).chain((1..=18).map(|i| i as f32 / 18.0).map(|t| bounce + (disc - bounce) * t - vec2(0.0, h * 0.07 * 4.0 * t * (1.0 - t)))).collect();
    for p in &path[..path.len() - 2] {
        painter.circle_filled(*p, (h * 0.005).max(0.8), pale);
    }
    painter.circle_filled(disc, h * 0.075, orange);
    painter.circle_stroke(disc, h * 0.17, thin(150));
    painter.line_segment([disc - vec2(h * 0.24, 0.0), disc + vec2(h * 0.24, 0.0)], thin(90));
    painter.line_segment([disc - vec2(0.0, h * 0.24), disc + vec2(0.0, h * 0.24)], thin(90));
    // the bat it came from, in outline
    let (p, r) = (at(0.13, 0.33), h * 0.065);
    painter.circle_stroke(p, r, Stroke::new(1.0, pale));
    painter.line_segment([p + vec2(-0.5, 0.87) * r, p + vec2(-0.5, 0.87) * (r * 2.2)], Stroke::new((r * 0.3).max(1.5), pale));
    // marks in the margins: a field of crosses, three squares, a bar code
    for i in 0..5 {
        for j in 0..2 {
            let o = at(0.06, 0.1) + vec2(i as f32, j as f32) * (h * 0.06);
            let arm = h * 0.012;
            painter.line_segment([o - vec2(arm, 0.0), o + vec2(arm, 0.0)], thin(130));
            painter.line_segment([o - vec2(0.0, arm), o + vec2(0.0, arm)], thin(130));
        }
    }
    for (i, colour) in [orange, sage, pale].into_iter().enumerate() {
        let o = at(0.94, 0.1) - vec2(i as f32 * h * 0.045, 0.0);
        painter.rect_filled(egui::Rect::from_min_size(o, vec2(h * 0.03, h * 0.03)), 0.0, colour);
    }
    let mut x = 0.0;
    for i in 0..18u32 {
        let bar = h * 0.004 * (1 + i * 7 % 3) as f32;
        painter.rect_filled(egui::Rect::from_min_size(at(0.9, 0.93) + vec2(x, 0.0), vec2(bar, h * 0.04)), 0.0, sheer(sage, 200));
        x += bar + h * 0.005;
    }
    if h > 240.0 {
        let small = egui::FontId::monospace(10.0);
        painter.text(p + vec2(-r, -r * 1.9), egui::Align2::LEFT_BOTTOM, "01 PING", small.clone(), sage);
        painter.text(disc + vec2(h * 0.19, -h * 0.16), egui::Align2::LEFT_BOTTOM, "02 PONG", small.clone(), sage);
        painter.text(at(0.12, table) + vec2(0.0, h * 0.03), egui::Align2::LEFT_TOP, "2740 MM", small, sheer(sage, 170));
    }
}

#[derive(PartialEq)]
enum State {
    Connecting,
    Connected,
    Closed(String),
}

fn chat_colour(l: &chat::Line, ui: &egui::Ui) -> Color32 {
    if l.human {
        accent()
    } else if l.from == "pingpong" {
        ui.visuals().weak_text_color()
    } else {
        status([2, 0, 3, 4][l.from.bytes().map(|b| b as usize).sum::<usize>() % 4])
    }
}
fn chat_clock(secs: u64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(secs as i64, 0).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

/// A question the connection is waiting on.
enum Ask {
    HostKey { host: String, key_type: String, fingerprint: String },
    Secret { prompt: String, echo: bool, text: String, focus: bool },
}

struct Transfer {
    id: u64,
    name: String,
    upload: bool,
    done: u64,
    total: u64,
    finished: bool,
    error: Option<String>,
}

enum FileDialog {
    NewFolder(String),
    Rename { from: String, text: String },
    Delete { name: String, is_dir: bool },
}

/// Whether a line handed over by the other machine (chat-sync, either way) may be taken in: not one of
/// this machine's own (its id) and not this machine's person speaking. Those are only ever made here, so
/// one that comes from outside is forged (anything running as the user can hand chat-sync lines).
fn from_elsewhere(l: &chat::Line, here: &str) -> bool {
    here.is_empty() || (!l.id.starts_with(&format!("{here}-")) && l.from != format!("you@{here}"))
}

/// What a tab knows of the log of the pingpong at the other end.
enum FarLog {
    /// Nothing yet: the first swap only asks.
    Unknown,
    /// An older pingpong: lines are swapped by their index.
    Index,
    /// Its id, how far it has ours, and how far its lines have come here (the model keeps that on disk
    /// once they're in the chat: some may still wait for a file).
    Known { log: String, has: u64, got: u64 },
    /// The same, met for the first time: the lines it has (see chat::Chat::meet).
    Met { log: String, list: String },
}

/// What an answer from the server (`Event::Reply`) is for.
enum Waiting {
    Rename(String),
    Stats,
    /// The screen view: the helper was asked for a picture; then the picture is fetched.
    Shot,
    ShotFile,
    /// Setting the helper up: its folder, its two files, its scheduled task.
    HelperDir,
    HelperFile(usize),
    HelperTask,
    /// "Deploy agent": the pingpong there was asked to start one; with its name.
    Deploy(String),
    /// The chat's lines were swapped with the pingpong there; with how many of ours went, and those
    /// that went ahead of their turn.
    Chat(usize, Vec<String>),
    /// A shared file was carried there, or fetched from there; with its stored name.
    FilePut(String),
    FileGet(String),
    /// `pingpong screen` of a Linux machine: its desktop's service was asked for a picture into a
    /// temporary file there (with the area asked for); then the file is fetched; then removed.
    LinuxShot(String, Option<shot::Area>),
    LinuxShotFile(String, Option<shot::Area>),
    /// `pingpong input` on this tab's machine: who asked, what (for the chat's record), and where the answer goes.
    Input(String, String, tokio::sync::oneshot::Sender<Result<String, String>>),
    Cleanup,
    /// `pingpong peek` of an agent on the machine at the far end: its answer goes straight back.
    Peek(tokio::sync::oneshot::Sender<Result<String, String>>),
}

/// The screen view of a Windows machine (pictures from pingpong's helper there).
struct Screen {
    show: bool,
    picture: Option<egui::TextureHandle>,
    /// What's going on, or went wrong.
    note: String,
    /// A picture has been asked for and hasn't come.
    busy: bool,
    /// The helper isn't on that machine yet.
    need_helper: bool,
    last: Option<Instant>,
    /// Seconds between pictures; 0: only when Refresh is pressed.
    every: u32,
    /// The newest picture's file, as it came (a jpg), the helper's word on the screen it shows, and
    /// how many have come (`pingpong screen` waits for the next).
    bytes: Vec<u8>,
    result: String,
    seq: u64,
    /// "To chat" was pressed; the view is in a window of its own.
    to_chat: bool,
    popped: bool,
    /// How many pictures were asked for and didn't come (`pingpong screen` stops waiting then); and
    /// the part of the screen the newest shows, when it's known otherwise than from the helper.
    failed: u64,
    covers: Option<(u32, u32, i32, i32)>,
}

impl Default for Screen {
    fn default() -> Self {
        Screen { show: false, picture: None, note: String::new(), busy: false, need_helper: false, last: None, every: 5, bytes: Vec::new(), result: String::new(), seq: 0, to_chat: false, popped: false, failed: 0, covers: None }
    }
}

const HELPER_DIR: &str = "pingpong-helper";
const HELPER_FILES: [(&str, &str); 2] = [("helper.ps1", include_str!("../assets/helper.ps1")), ("run.vbs", include_str!("../assets/run.vbs"))];
/// Asks the helper (through its scheduled task, which runs where the screen is) for a picture.
const SHOT_SCRIPT: &str = r#"$d = "$env:USERPROFILE\pingpong-helper"
if (-not (Test-Path "$d\helper.ps1")) { "PP-NOHELPER"; exit }
Set-Content "$d\request.txt" "shot"
Remove-Item "$d\result.txt" -ErrorAction SilentlyContinue
schtasks /run /tn PingpongHelper 2>&1 | Out-Null
if ($LASTEXITCODE -ne 0) { "PP-NOHELPER"; exit }
$t = 0; while (-not (Test-Path "$d\result.txt") -and $t -lt 80) { Start-Sleep -Milliseconds 100; $t++ }
if (Test-Path "$d\result.txt") { "PP-OK " + (Get-Content "$d\result.txt" -Raw) } else { "PP-NOSESSION" }"#;
const HELPER_TASK_SCRIPT: &str = r#"$a = New-ScheduledTaskAction -Execute "wscript.exe" -Argument ('"' + "$env:USERPROFILE\pingpong-helper\run.vbs" + '"')
$me = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
$p = New-ScheduledTaskPrincipal -UserId $me -LogonType Interactive
$s = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Minutes 5)
Register-ScheduledTask -TaskName PingpongHelper -Action $a -Principal $p -Settings $s -Force -ErrorVariable failed 2>&1 | Out-Null
if (Get-ScheduledTask -TaskName PingpongHelper -ErrorAction SilentlyContinue) { "PP-TASK-OK" } else { "The scheduled task couldn't be made: $failed" }"#;
const WINDOWS_STATS_SCRIPT: &str = r#"$o = Get-CimInstance Win32_OperatingSystem
$c = (Get-CimInstance Win32_Processor | Measure-Object LoadPercentage -Average).Average
$d = Get-PSDrive C
"PPWIN {0} {1} {2} {3} {4}" -f [int]$c, ($o.TotalVisibleMemorySize * 1KB), ($o.FreePhysicalMemory * 1KB), $d.Used, $d.Free"#;
const UNIX_STATS: &str = "sh -c 'cat /proc/loadavg; nproc; free -b | sed -n 2p; df -P -k / | sed -n 2p' 2>/dev/null";

fn gb(bytes: f64) -> String {
    format!("{:.1}", bytes / 1024.0 / 1024.0 / 1024.0)
}

/// "load 0.52 (4 cores) · mem 4.2 of 7.2 GB · disk 46%" from UNIX_STATS's four lines.
pub fn unix_stats(text: &str) -> Option<String> {
    let mut lines = text.lines();
    let load = lines.next()?.split_whitespace().next()?.parse::<f32>().ok()?;
    let cores = lines.next()?.trim().parse::<u32>().ok()?;
    let mut parts = vec![format!("load {load:.2} ({cores} core{})", if cores == 1 { "" } else { "s" })];
    if let Some(mem) = lines.next() {
        let n: Vec<f64> = mem.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
        if n.len() >= 2 {
            // "available" (the last column) when free has it, else total - used
            let used = if n.len() >= 6 { n[0] - n[5] } else { n[1] };
            parts.push(format!("mem {} of {} GB", gb(used), gb(n[0])));
        }
    }
    if let Some(pct) = lines.next().and_then(|d| d.split_whitespace().find(|w| w.ends_with('%'))) {
        parts.push(format!("disk {pct}"));
    }
    Some(parts.join(" · "))
}

/// The same from WINDOWS_STATS_SCRIPT's line: "PPWIN cpu total-memory free-memory disk-used disk-free".
pub fn windows_stats(text: &str) -> Option<String> {
    let line = text.lines().find(|l| l.starts_with("PPWIN "))?;
    let n: Vec<f64> = line.split_whitespace().skip(1).filter_map(|v| v.parse().ok()).collect();
    if n.len() < 5 || n[1] <= 0.0 || n[3] + n[4] <= 0.0 {
        return None;
    }
    Some(format!("cpu {:.0}% · mem {} of {} GB · disk {:.0}%", n[0], gb(n[1] - n[2]), gb(n[1]), n[3] / (n[3] + n[4]) * 100.0))
}

/// Whether a connection that ended this way should be tried again by itself: not when the person
/// ended it, and not when trying again can't help or needs them (a changed key, a refused sign-in).
pub fn worth_reconnecting(why: &str) -> bool {
    why != ssh::DISCONNECTED
        && why != ssh::SHELL_ENDED
        && !["CHANGED", "cancelled", "not accepted", "didn't accept the sign-in", "has no address", "has no user name", "jump host"].iter().any(|w| why.contains(w))
}

/// Seconds to wait before the nth try in a row: quick at first, then every half minute.
pub fn retry_delay(attempt: u32) -> u64 {
    (2 + 3 * attempt as u64).min(30)
}

/// After this many tries in a row (about half an hour) it stops trying.
const MAX_ATTEMPTS: u32 = 60;

/// A transfer with a tag that finished (see `Relay`).
struct Tagged {
    tag: u64,
    upload: bool,
    error: Option<String>,
}

/// A file or folder on its way from one tab's machine to another's, by way of this computer.
struct Relay {
    tag: u64,
    to_tab: u64,
    to_remote: String,
    tmp: PathBuf,
}

#[derive(Default)]
struct Files {
    available: bool,
    path: String,
    path_edit: String,
    entries: Vec<Entry>,
    selected: Option<String>,
    transfers: Vec<Transfer>,
    error: Option<String>,
    dialog: Option<FileDialog>,
    show_hidden: bool,
    /// Chosen from the menu: copy this (name, is a folder) to that tab's folder.
    copy_to: Option<(String, bool, u64)>,
    /// The folder to come back to after reconnecting.
    return_to: Option<String>,
}

struct Tab {
    id: u64,
    host: Host,
    conn: Conn,
    term: Terminal,
    state: State,
    status: String,
    ask: Option<Ask>,
    files: Files,
    show_files: bool,
    focus_terminal: bool,
    /// How each of the host's tunnels fared: None until it's been tried.
    tunnels: Vec<Option<(bool, String)>>,
    /// It has been connected (so if it drops, it's worth connecting again).
    was_connected: bool,
    /// Tries to reconnect in a row, and when the next is due. `stopped`: the person said not to.
    attempts: u32,
    retry_at: Option<Instant>,
    stopped: bool,
    /// "Linux", "Windows"...: known a moment after connecting.
    os: Option<String>,
    /// Load, memory and disk, as text; and when they were last asked for.
    stats: Option<String>,
    stats_at: Option<Instant>,
    next_req: u64,
    waiting: HashMap<u64, Waiting>,
    /// What's been printed, as plain text: the newest megabyte, and how many bytes came before it.
    plain: Plain,
    text: String,
    text_base: u64,
    log: Option<(PathBuf, std::fs::File)>,
    /// When Enter was last sent, and when output last came: a command that took long has finished
    /// when output that came well after the Enter goes quiet.
    enter_at: Option<Instant>,
    last_output: Instant,
    /// When the terminal last changed size: the shell draws itself again then, which isn't a command's output.
    resized_at: Option<Instant>,
    /// Something finished here while it wasn't being looked at.
    attention: bool,
    screen: Screen,
    /// The Commands menu's "Edit..." was picked.
    want_edit: bool,
    /// "Deploy agent" was asked for this machine (the window starts it).
    want_local_agent: bool,
    /// "Deploy agent" was asked for the machine this tab is on (once its permission checks are chosen).
    want_far_agent: bool,
    /// Only one connected tab to each machine asks for chat and stats.
    polling: bool,
    /// The chat, swapped with the pingpong on the other end: how many of our lines it has, how many
    /// of its lines we have, when that was last done, and lines that came (for the model to take).
    /// (With an older pingpong there. One that numbers its lines says so in its first answer: chat_far.)
    chat_sent: usize,
    chat_got: usize,
    chat_far: FarLog,
    /// Lines of ours that needn't be sent there: it has them, or they're old talk (see chat::Chat::meet).
    chat_skip: HashSet<String>,
    chat_at: Option<Instant>,
    chat_in: Vec<chat::Line>,
    /// The machine at the other end, by its name in the chat, and the agents running there.
    far: Option<(String, Vec<String>)>,
    /// Every name a new agent mustn't be given (the window's names_in_use), for Deploy agent.
    names_in_use: Vec<String>,
    /// This window's own machine name (set by housekeeping): to tell a tab that leads back here.
    here: String,
    far_busy: Vec<String>,
    /// The far machine's agents' figures, as its window last said (see usage::packed).
    far_usage: Vec<(String, crate::usage::Usage)>,
    /// The first line of its last answer, until the window has read the machine's load in it.
    far_first: Option<(String, String)>,
    /// This tab shows this agent's terminal (tmux attach, typed once connected: `attached`).
    agent: Option<String>,
    attached: bool,
    /// Shared files: those the other end has (carried there, or found to be ours from there), those
    /// being carried either way, and those that couldn't be fetched. A chat line that names a file
    /// goes there (or is taken in here) only once the file has: `chat_held` keeps them till then.
    files_there: HashSet<String>,
    files_moving: HashSet<String>,
    files_failed: HashSet<String>,
    chat_held: Vec<chat::Line>,
    /// A carry that failed: how many times, and when it may be tried again (the line naming the file
    /// waits meanwhile); and notes for the chat (a carry given up, with why), taken by the model.
    files_tries: HashMap<String, (u32, Instant)>,
    chat_notes: Vec<String>,
}

struct Editor {
    /// Which saved connection is being edited; None for a new one.
    index: Option<usize>,
    host: Host,
    port: String,
    error: Option<String>,
}

/// The window, as eframe sees it. Everything is in `Model`, behind a lock, so that it can be looked
/// after between frames too (a hidden window isn't drawn): see `Model::tick`.
/// A delete on the board that waits for a yes: a reply, or a whole thread.
#[derive(Clone, Debug, PartialEq)]
pub enum BoardDelete {
    Post(String),
    Thread(String),
}

pub struct App {
    model: Arc<Mutex<Model>>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // (before this window takes the command channel, and before its agents' watcher starts)
        chat::note_duplicate();
        let (control_tx, control_rx) = std::sync::mpsc::channel();
        let mut model = Model::new(cc, control_rx);
        // the phone's way in, when it's switched on (its requests join the pingpong command's)
        // (and the guest page, on the same port under a secret of its own)
        if model.cfg.settings.phone || model.cfg.settings.guest {
            let s = &mut model.cfg.settings;
            let mut made = false;
            for (on, token) in [(s.phone, &mut s.phone_token), (s.guest, &mut s.guest_token)] {
                if on && token.is_empty() {
                    *token = control::token();
                    made = true;
                }
            }
            if made {
                model.save();
            }
            let (ctx, s) = (cc.egui_ctx.clone(), &model.cfg.settings);
            let owner = if s.phone { s.phone_token.clone() } else { String::new() };
            let guest = if s.guest && s.guest_token != s.phone_token { s.guest_token.clone() } else { String::new() };
            if let Err(e) = crate::phone::serve(model.rt.handle(), control_tx.clone(), Arc::new(move || ctx.request_repaint()), s.phone_port, owner, guest, s.phone_pin.clone(), &s.phone_networks, &s.phone_owners) {
                eprintln!("pingpong: the phone's page isn't being served: {e}");
            }
        }
        if model.cfg.settings.control {
            let ctx = cc.egui_ctx.clone();
            if let Err(e) = control::serve(model.rt.handle(), control_tx, Arc::new(move || ctx.request_repaint())) {
                eprintln!("pingpong: the pingpong command won't work this time: {e}");
            }
        }
        let model = Arc::new(Mutex::new(model));
        // between frames: a few times a second, whether or not the window is being drawn
        let weak = Arc::downgrade(&model);
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(250));
                let Some(model) = weak.upgrade() else { return };
                if let Ok(mut m) = model.lock() {
                    m.tick();
                };
            }
        });
        App { model }
    }
}

impl eframe::App for App {
    /// While pingpong input is acting on this machine, its own window takes no clicks or keys: an
    /// agent driving the mouse can't press pingpong's buttons (an answer, Run, a setting).
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        let locked = crate::input::acting_now();
        if locked {
            crate::input::drop_input(&mut raw_input.events);
        }
        if let Ok(mut m) = self.model.lock() {
            m.input_locked = locked;
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Ok(mut m) = self.model.lock() {
            m.frame(ui);
        }
        // PINGPONG_FRAME_TIMES=1: draw continuously and print what a frame costs, every 3 s
        if std::env::var_os("PINGPONG_FRAME_TIMES").is_some() {
            ui.ctx().request_repaint();
            if let Some(cpu) = frame.info().cpu_usage {
                FRAME_TIMES.with(|t| {
                    let mut t = t.borrow_mut();
                    let start = *t.0.get_or_insert_with(Instant::now);
                    t.1.push(cpu);
                    if start.elapsed() >= Duration::from_secs(3) {
                        let n = t.1.len();
                        let mut v = std::mem::take(&mut t.1);
                        v.sort_by(|a, b| a.total_cmp(b));
                        eprintln!("frames: {:.1} fps, cpu {:.2} ms a frame (median {:.2}, slowest {:.2})", n as f32 / 3.0, v.iter().sum::<f32>() / n as f32 * 1000.0, v[n / 2] * 1000.0, v[n - 1] * 1000.0);
                        t.0 = Some(Instant::now());
                    }
                });
            }
        }
    }
}

thread_local! {
    /// PINGPONG_FRAME_TIMES: when the count began, and each frame's CPU time since.
    static FRAME_TIMES: std::cell::RefCell<(Option<Instant>, Vec<f32>)> = const { std::cell::RefCell::new((None, Vec::new())) };
}

/// How a chat line comes to be acted on: just come in; an order whose task to wait on is done; or an
/// order that waited its turn and has a slot now.
#[derive(Clone, Copy, PartialEq)]
enum Go {
    New,
    Freed,
    Slot,
}

/// Whether a saved connection's machine answers, as last checked.
#[derive(Clone, Copy, PartialEq)]
enum Reach {
    Up,
    Down,
}

pub struct Model {
    ctx: egui::Context,
    /// The window has the keyboard.
    focused: bool,
    /// The tab shown beside the current one (split view), by its id.
    split: Option<u64>,
    /// Whether each saved connection's address answers on its port (by "address:port"), and when
    /// that was last asked.
    reach: HashMap<String, Reach>,
    /// Agents whose model was switched, or what the chat is told instead (from threads: it can take minutes).
    model_tx: std::sync::mpsc::Sender<(String, Result<String, String>)>,
    model_rx: std::sync::mpsc::Receiver<(String, Result<String, String>)>,
    reach_tx: std::sync::mpsc::Sender<(String, bool)>,
    reach_rx: std::sync::mpsc::Receiver<(String, bool)>,
    reach_at: Option<Instant>,
    control_rx: std::sync::mpsc::Receiver<control::Request>,
    relays: Vec<Relay>,
    next_tag: u64,
    rt: tokio::runtime::Runtime,
    cfg: Config,
    tabs: Vec<Tab>,
    active: usize,
    next_id: u64,
    editor: Option<Editor>,
    delete_host: Option<usize>,
    notice: Option<String>,
    /// Deploy agent's one-time question (how agents treat permission checks), for this tab (by id),
    /// on the far machine or not.
    deploy_ask: Option<(u64, bool)>,
    /// A local Deploy agent that couldn't start: why.
    deploy_failed: (std::sync::mpsc::Sender<String>, std::sync::mpsc::Receiver<String>),
    /// An agent started from a role, and its brief: ordered to it from the person once it's started
    briefs: (std::sync::mpsc::Sender<(String, String)>, std::sync::mpsc::Receiver<(String, String)>),
    /// Root commands agents asked for here (`pingpong root`), by their ask's id: the exact words, kept
    /// only in this window (an ask from before a restart can't run: the agent asks again); the asks
    /// already acted on; and what came of each run (agent, ask id, the command as shown, the result).
    root_pending: HashMap<String, Vec<String>>,
    /// Whose yes a rule wants for one of those (by the ask's id); none: as Settings have it.
    root_who: HashMap<String, crate::rules::Who>,
    root_ran: HashSet<String>,
    /// Agents' steps waiting for the person's yes (approve.rs), by their ask's id; answered only by
    /// this window's own click or the phone page. None: a last run's asks haven't been closed yet.
    steps: Option<HashMap<String, crate::approve::Step>>,
    root_done: (std::sync::mpsc::Sender<(String, String, String, Result<(i32, String, bool), String>)>, std::sync::mpsc::Receiver<(String, String, String, Result<(i32, String, bool), String>)>),
    /// The terminal's font and colours, made from the settings.
    style: Style,
    /// The settings window is open; with the settings as they were, for Cancel.
    settings_before: Option<Settings>,
    /// The text size being chosen in Settings: it applies on Done (live, the slider moved under the pointer).
    size_draft: Option<f32>,
    /// Settings shows the phone page's address (it carries a secret: hidden until asked), with the
    /// https one through `tailscale serve` when there is one (asked of tailscale once, on Show).
    phone_shown: Option<Option<String>>,
    /// (staging, PINGPONG_SHOW_SETTINGS: whether the Settings window's fit has been said)
    settings_checked: bool,
    settings_zoomed_at: Option<Instant>,
    /// The ssh connections running on this computer, as a background thread finds them.
    running_rx: std::sync::mpsc::Receiver<running::Report>,
    running: running::Report,
    /// The conversation shared with the other machine (see chat.rs), and its box in the window.
    chat: chat::Chat,
    chat_open: bool,
    chat_input: String,
    chat_error: Option<String>,
    /// Which name is marked in the list that typing @ brings up.
    chat_pick: usize,
    /// The chat is in a window of its own.
    chat_popped: bool,
    /// An agent tagged @you: who, what it said, and when. Shown until dismissed or answered.
    attention: Option<(String, String, Instant)>,
    /// How many lines had been seen when the chat was last open.
    chat_read: usize,
    /// The board, under the connections: what's in its two boxes (the general rules, the current
    /// project), and the version (a line's id) that they were last filled from, with that
    /// version's text (to tell if they were edited).
    /// The chat panel shows the board (the forum) instead of the chat.
    board_shown: bool,
    /// The chat panel shows the Shared view (the shared files) in place of the chat.
    shared_shown: bool,
    /// The chat panel shows how the work went (see stats) in place of the chat: for which period, by what.
    stats_shown: bool,
    stats_of: (u64, crate::stats::By),
    /// What it shows, as last worked out: when, from how many lines and which read of the costs (again
    /// after a minute, ten seconds when there are new lines, or at once for new costs).
    stats_seen: Option<(Instant, usize, u64, crate::stats::Stats)>,
    costs: crate::stats::Costs,
    /// The Shared view folds its files by type (else: one list, newest first).
    shared_by_type: bool,
    /// The shared files as last read from the folder, and when (read again every two seconds).
    shared_seen: Option<(Instant, Vec<chat::SharedFile>)>,
    /// The search box (Ctrl+F) in the chat or on the board, and the list of questions asked.
    find: Option<Find>,
    /// The chat shows only this sender's lines ("from @NAME", or a click on a name).
    chat_by: Option<String>,
    asks_open: bool,
    /// The board's thread open (its id), the reply being typed, and a new thread being written.
    board_open: Option<String>,
    board_reply: HashMap<String, String>,
    board_new: Option<(String, String, String)>,
    board_new_category: String,
    /// A post being edited (its id, the text), a thread or category being renamed ((true: a thread,
    /// its id; false: a category, its name), the new name), and a delete waiting for a yes.
    board_edit: Option<(String, String)>,
    board_rename: Option<(bool, String, String)>,
    board_confirm: Option<(String, BoardDelete)>,
    /// /kill @name typed in the chat box: asked about first (it ends the agent's session).
    kill_confirm: Option<String>,
    /// The window's Stop all, waiting on its question
    stop_all_confirm: bool,
    /// The board's field for a new category is showing.
    board_category_open: bool,
    /// Which posts the person opened or folded, per thread (thread id -> post id -> open), while the
    /// window runs; a post not in here is open when it's the thread's first or newest (chat::post_open).
    board_folds: HashMap<String, HashMap<String, bool>>,
    /// The threads in the board's list whose children are shown (the rest fold them away), while the
    /// window runs.
    board_branches: HashSet<String>,
    /// What's been read on the board, by whom (kept in the file board-seen).
    board_seen: HashMap<(String, String), usize>,
    /// Questions put out of the way in the bar (Dismiss), by id: still open, in the Questions list.
    /// Kept in asks-dismissed (an id a line) so they stay dismissed after a restart.
    asks_dismissed: HashSet<String>,
    /// The agents running on this machine, as a background thread finds them.
    agents: Vec<String>,
    agents_rx: std::sync::mpsc::Receiver<AgentsSeen>,
    /// "Start an agent" was pressed (the chat's strip, the empty window, or Deploy agent > On this machine).
    want_start_agent: bool,
    /// pingpong input acted on this machine within LOCK_SECONDS: clicks and keys are dropped.
    input_locked: bool,
    /// The request bar in the top bar (see progress_now): what it shows, the log length it covers, and
    /// the request and parts last seen, with how many parts were added lately.
    progress: Option<chat::Progress>,
    progress_len: usize,
    progress_seen: Option<(String, usize, Option<(usize, Instant)>)>,
    /// The side panel's Stuck list shows all its tasks, not only the first STUCK_SHOWN.
    stuck_all: bool,
    /// Which of this machine's agents are in the middle of something; and the same as the machines
    /// connected here last said of theirs.
    busy: Vec<String>,
    /// Agents here given an order a moment ago (see schedule.rs), and when the queue was last looked at.
    starting: schedule::Starting,
    scheduled: Instant,
    /// This machine's agents waiting at a dialog, and the kind of each.
    at_dialog: Vec<String>,
    kinds: HashMap<String, &'static dyn Adapter>,
    /// The model each Claude Code agent last answered with, as its transcript had it when last looked at.
    models: HashMap<String, String>,
    /// Names taking part through `pingpong listen` (a session pingpong didn't start: no tmux session),
    /// and when each last asked: while one asks now and then, it counts as an agent here, and what's
    /// for it waits in its inbox.
    listeners: HashMap<String, Instant>,
    /// When due reminders were last looked for.
    reminded: Instant,
    /// The open tasks as the window last worked them out, and when (see `open_tasks_now`).
    open_seen: Option<(Instant, usize, Vec<chat::OpenTask>)>,
    /// What the chat panel works out from the conversation (see Derived).
    derived: Arc<Derived>,
    /// The watcher's own last report of the tmux agents and their kinds (agents and kinds are these
    /// plus the listeners).
    tmux_agents: Vec<(String, &'static dyn Adapter)>,
    /// When the health check last looked.
    health_checked: Instant,
    /// The agents with a task that aren't running anywhere this window can see, each since when (see
    /// chat::free_tasks); when that was last looked at, and when what's old was last expired.
    gone: HashMap<String, u64>,
    gone_checked: Instant,
    expiry_checked: Instant,
    /// When this window started.
    up_since: Instant,
    callers_busy: HashMap<String, Vec<String>>,
    /// This machine's Claude Code agents' figures (context, tokens out, time worked: see usage), and
    /// the same as the machines that call here last said of theirs.
    usage: crate::usage::Watch,
    callers_usage: HashMap<String, Vec<(String, crate::usage::Usage)>>,
    /// What each other machine last said of its load, and when that was seen there.
    loads: HashMap<String, (crate::load::Load, Instant)>,
    /// Machines whose pingpong swaps the chat with this one over a connection of theirs: their
    /// agents, and when they last said.
    callers: HashMap<String, (Vec<String>, Instant)>,
    /// Each other machine's agents as last seen, kept in the far-agents file; the machines out of
    /// sight long enough to be said offline; when the file was last written.
    far_seen: chat::FarSeen,
    far_offline: std::collections::BTreeSet<String>,
    far_saved: u64,
    /// An agent under Connections was clicked: its name, and its machine (None: this one).
    want_agent: Option<(String, Option<String>)>,
    /// A branch of the merge queue under review (its Review button), until its window is closed.
    review: Option<crate::winreview::ReviewWindow>,
    /// `pingpong screen` for the other machine: waiting on a tab's next picture.
    pending_shots: Vec<PendingShot>,
    /// The shared clipboard: the text last put on this machine's clipboard from it, or shared to it
    /// (so it isn't sent back and forth); this machine's clipboard as read by a thread (with whether
    /// a click asked for it), and whether that thread is to keep looking; the Open lines done here.
    clip_last: String,
    clip_rx: std::sync::mpsc::Receiver<(Result<String, String>, bool)>,
    clip_tx: std::sync::mpsc::Sender<(Result<String, String>, bool)>,
    clip_watch: Arc<std::sync::atomic::AtomicBool>,
    opened: HashSet<String>,
}

/// The search box: what's looked for, which match is the current one, on the board or in the chat,
/// whether to scroll to it on the next frame, and whether to take the keyboard.
/// What the chat panel works out from the whole conversation: rebuilt when a line comes in (the
/// count of lines changes), not on every frame.
#[derive(Default)]
struct Derived {
    /// How many lines it was worked out from.
    len: usize,
    // Task history depends only on the append-only log. The clock and which
    // agents are working still affect the open list on every refresh.
    tasks: std::sync::OnceLock<Vec<chat::Task>>,
    threads: Vec<chat::Thread>,
    /// The orders that reached their agent, by the order's id: who they reached.
    reached: HashMap<String, String>,
    /// The orders read from an inbox, by the order's id: who read them.
    read: HashMap<String, Vec<String>>,
    /// The questions still waiting for an answer.
    open_asks: usize,
    /// The newest order's id (the spinner goes on it only: an agent is busy with its latest one).
    last_order: String,
    /// The model each agent last said it runs on.
    models: HashMap<String, String>,
    /// The lead the person named (empty: none).
    lead: String,
}

impl Derived {
    fn of(lines: &[chat::Line]) -> Derived {
        let mut d = Derived { len: lines.len(), threads: chat::threads(lines), open_asks: chat::open_asks(lines).len(), ..Default::default() };
        for l in lines {
            match l.kind {
                chat::Kind::Got => {
                    d.reached.insert(l.text.clone(), l.to.clone());
                }
                chat::Kind::Read => {
                    for id in l.text.split_whitespace() {
                        let who = d.read.entry(id.to_string()).or_default();
                        if !who.contains(&l.from) {
                            who.push(l.from.clone());
                        }
                    }
                }
                chat::Kind::Order => d.last_order = l.id.clone(),
                chat::Kind::Model => {
                    d.models.insert(l.from.clone(), l.text.clone());
                }
                chat::Kind::Lead if l.human => d.lead = l.to.clone(),
                _ => {}
            }
        }
        d
    }
}

/// A line the person tagged an agent in, which the agent has answered since, an hour on: it
/// counts no more as open work (every tag is a task, and these were most of the 35 and 45 counted
/// open). It isn't closed: an agent can still close it by its id.
fn answered_long_ago(o: &chat::OpenTask, now: u64) -> bool {
    o.task.from.starts_with("you@") && o.last > o.task.time && now.saturating_sub(o.task.time) > chat::TASK_FOLD_SECS
}

/// A message tagging several agents is posted as one order each: the chat shows it once. Folds
/// each order that repeats the shown line before it (the same sender and words, within two seconds)
/// into that line; returns the lines to show, each with the ids of all its copies.
fn fold_copies(lines: &[chat::Line], shown: &[usize]) -> Vec<(usize, Vec<String>)> {
    let mut out: Vec<(usize, Vec<String>)> = Vec::new();
    for &i in shown {
        let l = &lines[i];
        if let Some((first, ids)) = out.last_mut() {
            let f = &lines[*first];
            if l.kind == chat::Kind::Order && f.kind == chat::Kind::Order && l.from == f.from && l.text == f.text && l.time.abs_diff(f.time) <= 2 {
                ids.push(l.id.clone());
                continue;
            }
        }
        out.push((i, vec![l.id.clone()]));
    }
    out
}

struct Find {
    query: String,
    at: usize,
    board: bool,
    scroll: bool,
    focus: bool,
}

/// A `pingpong screen` waiting for the other machine's picture: the tab, the picture count when
/// asked, who asked (an agent: WSL paths on Windows), a grid or not, the answer, and till when.
struct PendingShot {
    tab: u64,
    seq: u64,
    failed: u64,
    /// An area to cut from the whole screen when it comes.
    area: Option<shot::Area>,
    from: String,
    grid: bool,
    reply: tokio::sync::oneshot::Sender<Result<String, String>>,
    until: Instant,
}

/// Keeps a picture with the chat's files and says how its pixels map to the screen: the answer to
/// `pingpong screen` (its first line: the file, as this program opens it, for -o).
/// `pingpong notes --from NAME` as the machine NAME runs on reads it (as far_peek_command).
fn far_notes_command(name: &str, windows: bool) -> String {
    far_agent_command(&format!("notes --from {name}"), windows)
}

fn far_agent_command(args: &str, windows: bool) -> String {
    if windows {
        ssh::powershell(&format!("$p = (Get-Command pp -ErrorAction SilentlyContinue).Source; if (-not $p) {{ $p = \"$env:USERPROFILE\\pingpong\\pp.exe\" }}; & $p {args}; exit $LASTEXITCODE"))
    } else {
        format!("PATH=\"$HOME/.local/bin:$PATH\" pingpong {args}")
    }
}

fn shot_answer(shot: &shot::Shot, grid: bool, machine: &str, wsl: bool) -> Result<String, String> {
    let dir = chat::files_dir();
    let (stored, size) = shot::keep(&dir, shot, grid, machine)?;
    Ok(format!("{}\n{}", dir.join(&stored).display(), shot::describe(&chat::local_path(&dir, &stored, wsl), size, shot.screen, grid, &shot.note)))
}

/// Looks for this machine's agents (tmux sessions) now and every few seconds after.
/// The team's progress on the request it's on, for the top bar: a slim bar filled by the parts done out
/// of the parts known, with "N of M" and the request's first words beside it, and a tooltip listing
/// the parts. NN/g, progress indicators: a determinate bar with a count of steps and a label saying
/// what it is about; honest that the total is an estimate (it says so, and says when it grew); a part
/// in trouble turns the bar to the warning colour instead of leaving it to look merely slow.
fn progress_bar(ui: &mut egui::Ui, p: &chat::Progress, grew: Option<usize>) {
    let colour = if p.trouble { WARN() } else { accent() };
    let mut label = format!("{} of {}", p.done, p.total);
    if let Some(n) = grew {
        label += &format!(" (+{n} new)");
    }
    if p.others > 0 {
        label += &format!("  ·  {} more", p.others);
    }
    let words = chat::task_gist(&p.text, 34);
    let tip = {
        let mut t = format!("The team's request: {}\n(from {})\n\n{} of {} parts done. ", chat::task_gist(&p.text, 140), p.from, p.done, p.total);
        t += "An estimate from the parts known so far: more may be handed on, and the bar then steps back.";
        if let Some(n) = grew {
            t += &format!(" {n} part{} {} added a moment ago.", if n == 1 { "" } else { "s" }, if n == 1 { "was" } else { "were" });
        }
        t += "\n";
        for (d, agent, text, state, _) in &p.parts {
            t += &format!("\n{}{agent}: {text} ({state})", "    ".repeat(d.saturating_sub(1)));
        }
        if p.others > 0 {
            t += &format!("\n\n{} other request{} open: pingpong tasks lists them all.", p.others, if p.others == 1 { " is" } else { "s are" });
        }
        t
    };
    let resp = ui
        .scope(|ui| {
            ui.label(RichText::new(label).small().color(colour));
            let (rect, _) = ui.allocate_exact_size(egui::vec2(120.0, 6.0), egui::Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, 3.0, ui.visuals().extreme_bg_color);
            let share = if p.total == 0 { 0.0 } else { p.done as f32 / p.total as f32 };
            if share > 0.0 {
                painter.rect_filled(egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * share, rect.height())), 3.0, colour);
            }
            painter.rect_stroke(rect, 3.0, egui::Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color), egui::StrokeKind::Inside);
            ui.label(RichText::new(words).small().weak());
        })
        .response;
    resp.interact(egui::Sense::hover()).on_hover_text(tip);
}

/// The settings changed since `before` that only take effect when pingpong next starts, in words.
fn later_changes(s: &Settings, before: &Settings) -> Vec<&'static str> {
    [
        (s.control && !before.control, "the pingpong command"),
        (s.phone != before.phone, "the phone page"),
        (s.phone_networks != before.phone_networks, "the phone page's networks"),
        (s.guest != before.guest, "the guest page"),
        (s.wsl_agents != before.wsl_agents, "looking for agents in WSL"),
    ]
    .into_iter()
    .filter_map(|(changed, what)| changed.then_some(what))
    .collect()
}

/// A bold sans-serif for "Window font: Bold", the first of these this machine has.
const BOLD_FONTS: [&str; 7] = [
    "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
    "/usr/share/fonts/liberation/LiberationSans-Bold.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationSans-Bold.ttf",
    "/usr/share/fonts/noto/NotoSans-Bold.ttf",
    "C:\\Windows\\Fonts\\arialbd.ttf",
    "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
];

/// How many stuck tasks the side panel shows before "Show all".
const STUCK_SHOWN: usize = 5;

/// deploy_ask's tab for a Start an agent button: none.
const NO_TAB: u64 = u64::MAX;

/// What starting an agent here does, said where it's offered.
const START_AGENT_HOVER: &str = "Start an agent (Claude Code, or the program set in Settings) on this computer, in your home folder, which you give work to from the chat (@name). The first time, you're asked how its permission checks go. It needs tmux and the agent's program here (and WSL on Windows): what's missing is named.";

/// What the watcher reports: chat::agents_and_busy.
type AgentsSeen = (Vec<String>, Vec<String>, Vec<String>, Vec<(String, &'static dyn Adapter)>);

fn watch_agents(ctx: egui::Context, look: bool, said: std::sync::mpsc::Sender<(String, Result<String, String>)>) -> std::sync::mpsc::Receiver<AgentsSeen> {
    let (tx, rx) = std::sync::mpsc::channel();
    if look {
        #[cfg(windows)]
        crate::wsl_read::enable();
        // a window that's covered or minimised isn't asked to draw, and its timers stop with it:
        // this keeps the chat (and everything else that happens between frames) moving
        let wake = ctx.clone();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                wake.request_repaint();
            }
        });
        std::thread::spawn(move || {
            // first, the agents that were running before the machine restarted come back, each going on
            // with its own Claude Code session (chat::start resumes it)
            // (only then: one that's gone while the machine stayed up was ended on purpose, or will be missed and started by hand)
            let (boot, seen) = (chat::boot_id(), config::path().with_file_name("agents-boot"));
            let acts = chat::may_act_for_agents(config::staging(), chat::chat_isolated().is_some(), chat::duplicate_window());
            if acts && !boot.is_empty() && std::fs::read_to_string(&seen).unwrap_or_default().trim() != boot {
                for (name, why) in chat::bring_back() {
                    let _ = said.send((name, Err(why)));
                }
                let _ = std::fs::write(&seen, &boot);
            }
            // agents given an older version of the standing instructions are sent what changed (once:
            // each is then on the current version); the loop below types it when their prompt is ready
            for name in chat::agents() {
                chat::tell_changes(&chat::inbox_dir(), &name);
            }
            let mut last = None;
            loop {
                let found = chat::agents_and_busy();
                if !found.0.is_empty() {
                    chat::keep_wsl_awake(); // (nothing to do except on Windows; asked again each time: only one stays)
                }
                crate::load::look(!found.0.is_empty());
                // what waits in an inbox is typed (or a note of it) once that agent's prompt is ready
                let dir = chat::inbox_dir();
                for name in &found.0 {
                    chat::pump(&dir, name);
                }
                for (name, kind) in &found.3 {
                    if let Some(note) = kind.refused(name) {
                        let _ = said.send((name.clone(), Err(note)));
                    }
                }
                if last.as_ref() != Some(&found) {
                    if tx.send(found.clone()).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                    last = Some(found);
                }
                std::thread::sleep(Duration::from_secs(3));
            }
        });
    }
    rx
}

/// With the setting on, looks at this machine's clipboard every second and a half, and says when it
/// has changed (not what was there when it started looking).
fn watch_clipboard(ctx: egui::Context, tx: std::sync::mpsc::Sender<(Result<String, String>, bool)>, on: Arc<std::sync::atomic::AtomicBool>) {
    std::thread::spawn(move || {
        let mut seen: Option<String> = None;
        loop {
            std::thread::sleep(Duration::from_millis(1500));
            if !on.load(std::sync::atomic::Ordering::Relaxed) {
                seen = None;
                continue;
            }
            let Ok(text) = clip::read_system() else { continue };
            match &seen {
                None => seen = Some(text),
                Some(s) if *s == text => {}
                Some(_) => {
                    seen = Some(text.clone());
                    if tx.send((Ok(text), false)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            }
        }
    });
}

/// Looks for running ssh connections now and every few seconds after, on a thread of its own
/// (on Windows the question is slow to ask, so it's asked less often).
fn watch_running(ctx: egui::Context) -> std::sync::mpsc::Receiver<running::Report> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut last: Option<running::Report> = None;
        loop {
            let found = running::connections(&sshconfig::load());
            if last.as_ref() != Some(&found) {
                if tx.send(found.clone()).is_err() {
                    return; // the window has gone
                }
                ctx.request_repaint();
                last = Some(found);
            }
            std::thread::sleep(std::time::Duration::from_secs(if cfg!(windows) { 20 } else { 4 }));
        }
    });
    rx
}

/// A post's fold marker: a small triangle, drawn (the built-in fonts have no ▸ or ▾: they showed as
/// boxes), pointing down when the post is open and right when it's folded.
fn fold_marker(ui: &mut egui::Ui, open: bool) {
    fold_marker_with(ui, open, egui::Sense::hover());
}

/// The same marker, answering a click (a thread with others under it, in the board's list).
fn fold_toggle(ui: &mut egui::Ui, open: bool) -> egui::Response {
    fold_marker_with(ui, open, egui::Sense::click())
}

fn fold_marker_with(ui: &mut egui::Ui, open: bool, sense: egui::Sense) -> egui::Response {
    let size = ui.text_style_height(&egui::TextStyle::Body);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(size * 0.7, size), sense);
    let (c, r) = (rect.center(), size * 0.22);
    let points = if open {
        vec![c + egui::vec2(-r, -r * 0.6), c + egui::vec2(r, -r * 0.6), c + egui::vec2(0.0, r * 0.8)]
    } else {
        vec![c + egui::vec2(-r * 0.6, -r), c + egui::vec2(r * 0.8, 0.0), c + egui::vec2(-r * 0.6, r)]
    };
    let colour = if response.hovered() && sense.senses_click() { ui.visuals().strong_text_color() } else { ui.visuals().weak_text_color() };
    ui.painter().add(egui::Shape::convex_polygon(points, colour, egui::Stroke::NONE));
    response
}

/// How long a `pingpong listen` name counts as an agent after it last asked (a session that listens,
/// works for a while and listens again stays reachable in between).
const LISTENER_KEPT: Duration = Duration::from_secs(30 * 60);

/// Draws the eye to pingpong: the taskbar entry asks for attention, and where there's a
/// notification command (Linux desktops), a notification says why.
fn notify(ctx: &egui::Context, text: &str) {
    ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
    ctx.request_repaint();
    #[cfg(target_os = "linux")]
    {
        let child = std::process::Command::new("notify-send").args(["--app-name=pingpong", "pingpong", text]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn();
        if let Ok(mut child) = child {
            // (waited for, so it doesn't linger as a finished process)
            std::thread::spawn(move || {
                let _ = child.wait();
            });
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = text;
}

/// A font file's bytes, if it's a font the terminal can use: it must parse, and have the letters.
fn load_font(file: &str) -> Result<Vec<u8>, String> {
    let path = match file.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(file)),
        None => PathBuf::from(file),
    };
    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
    check_font(&bytes)?;
    Ok(bytes)
}

fn check_font(bytes: &[u8]) -> Result<(), String> {
    let face = ttf_parser::Face::parse(bytes, 0).map_err(|_| "it isn't a TrueType or OpenType font, or it's damaged".to_string())?;
    if "Mi0 ".chars().any(|c| face.glyph_index(c).is_none()) {
        return Err("it has no ordinary letters".into());
    }
    Ok(())
}

/// A small filled circle, for a state.
/// An agent's mark, by the kind of model it said it runs on: a four-pointed star (Fable, Mythos),
/// a diamond (Opus), a triangle (Sonnet), a disc (Haiku), a hexagon (Codex, GPT), a ring (DeepSeek), a small open square
/// (another one, or not said yet).
fn model_mark(ui: &mut egui::Ui, tier: Option<u8>, colour: Color32, model: &str) {
    use egui::{Shape, Stroke, pos2};
    let (rect, response) = ui.allocate_exact_size(egui::vec2(11.0, 11.0), egui::Sense::hover());
    let (c, r) = (rect.center(), 5.0);
    let at = |x: f32, y: f32| pos2(c.x + x * r, c.y + y * r);
    let painter = ui.painter();
    match tier {
        Some(4) => {
            painter.add(Shape::convex_polygon(vec![at(0.0, -1.0), at(0.28, 0.0), at(0.0, 1.0), at(-0.28, 0.0)], colour, Stroke::NONE));
            painter.add(Shape::convex_polygon(vec![at(-1.0, 0.0), at(0.0, -0.28), at(1.0, 0.0), at(0.0, 0.28)], colour, Stroke::NONE));
        }
        Some(3) => {
            painter.add(Shape::convex_polygon(vec![at(0.0, -1.0), at(0.8, 0.0), at(0.0, 1.0), at(-0.8, 0.0)], colour, Stroke::NONE));
        }
        Some(2) => {
            painter.add(Shape::convex_polygon(vec![at(0.0, -0.9), at(0.95, 0.8), at(-0.95, 0.8)], colour, Stroke::NONE));
        }
        Some(_) => {
            painter.circle_filled(c, r * 0.72, colour);
        }
        None if chat::maker(model) == Some(chat::Maker::OpenAi) => {
            painter.add(Shape::convex_polygon(vec![at(0.0, -1.0), at(0.87, -0.5), at(0.87, 0.5), at(0.0, 1.0), at(-0.87, 0.5), at(-0.87, -0.5)], colour, Stroke::NONE));
        }
        None if chat::maker(model) == Some(chat::Maker::DeepSeek) => {
            painter.circle_stroke(c, r * 0.7, Stroke::new(1.6, colour));
        }
        None => {
            painter.rect_stroke(egui::Rect::from_center_size(c, egui::vec2(r * 1.3, r * 1.3)), 0.0, Stroke::new(1.0, colour), egui::StrokeKind::Inside);
        }
    }
    response.on_hover_text(if model.is_empty() { "It hasn't said which model it runs on".to_string() } else { format!("Runs on {model}") });
}

fn state_dot(ui: &mut egui::Ui, colour: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, colour);
}

pub fn size_text(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{n} B") } else if v < 10.0 { format!("{v:.1} {}", UNITS[u]) } else { format!("{v:.0} {}", UNITS[u]) }
}

fn time_text(secs: u64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(secs as i64, 0).single() {
        Some(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

impl Model {
    fn new(cc: &eframe::CreationContext<'_>, control_rx: std::sync::mpsc::Receiver<control::Request>) -> Self {
        let (clip_tx, clip_rx) = std::sync::mpsc::channel();
        let clip_watch = Arc::new(std::sync::atomic::AtomicBool::new(false));
        watch_clipboard(cc.egui_ctx.clone(), clip_tx.clone(), clip_watch.clone());
        // (the text size is the zoom: egui's own Ctrl+=/- would change it behind the setting's back)
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut cfg = Config::load();
        // hosts already set up for ssh join the list (once each)
        if cfg.settings.import_ssh_config && cfg.import(sshconfig::load()) > 0 {
            let _ = cfg.save();
        }
        let (reach_tx, reach_rx) = std::sync::mpsc::channel();
        let (model_tx, model_rx) = std::sync::mpsc::channel();
        let refused_tx = model_tx.clone();
        let wsl_agents = cfg.settings.wsl_agents;
        let chat_open = cfg.settings.chat_open;
        // (the chat panel opens as it was left)
        let (chat_tab, shared_by_type) = (cfg.settings.chat_tab.clone(), cfg.settings.shared_by_type);
        let show_settings = (crate::config::staging() && std::env::var_os("PINGPONG_SHOW_SETTINGS").is_some()).then(|| cfg.settings.clone());
        let mut app = Model {
            ctx: cc.egui_ctx.clone(),
            focused: true,
            split: None,
            reach: HashMap::new(),
            model_tx,
            model_rx,
            reach_tx,
            reach_rx,
            reach_at: None,
            control_rx,
            relays: Vec::new(),
            next_tag: 1,
            rt: tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build().expect("the async runtime starts"),
            style: Style { font: egui::FontId::monospace(cfg.settings.font_size), colours: cfg.settings.colours() },
            cfg,
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            editor: None,
            delete_host: None,
            notice: None,
            deploy_ask: None,
            deploy_failed: std::sync::mpsc::channel(),
            briefs: std::sync::mpsc::channel(),
            root_pending: HashMap::new(),
            root_who: HashMap::new(),
            root_ran: HashSet::new(),
            steps: None,
            root_done: std::sync::mpsc::channel(),
            // (a staging window can open with Settings showing, for the smoke test's fit check)
            settings_before: show_settings,
            size_draft: None,
            phone_shown: None,
            settings_checked: false,
            settings_zoomed_at: None,
            running_rx: watch_running(cc.egui_ctx.clone()),
            running: running::Report::default(),
            chat: {
                let mut chat = chat::Chat::for_window(config::path().with_file_name("chat.log"), chat::now());
                chat::files_cleanup(&chat::files_dir(), chat::FILE_DAYS, &chat.lines);
                // the old board (two boxes) becomes the forum once, the first time there are no threads
                // (the same lines on both machines: they're taken once)
                if !chat.lines.iter().any(|l| l.kind == chat::Kind::Topic) {
                    for l in chat::carried_over(&chat.lines) {
                        chat.add(l);
                    }
                }
                chat
            },
            chat_open,
            chat_input: String::new(),
            chat_error: None,
            chat_pick: 0,
            chat_popped: false,
            attention: None,
            chat_read: usize::MAX,
            board_shown: chat_tab == "board",
            shared_shown: chat_tab == "shared",
            stats_shown: chat_tab == "stats",
            stats_of: (crate::stats::PERIOD, Default::default()),
            stats_seen: None,
            costs: Default::default(),
            shared_by_type,
            shared_seen: None,
            find: None,
            chat_by: None,
            asks_open: false,
            board_open: None,
            board_reply: HashMap::new(),
            board_new: None,
            board_new_category: String::new(),
            board_edit: None,
            board_rename: None,
            board_confirm: None,
            kill_confirm: None,
            stop_all_confirm: false,
            board_category_open: false,
            board_folds: HashMap::new(),
            board_branches: HashSet::new(),
            board_seen: chat::read_seen(&std::fs::read_to_string(config::path().with_file_name("board-seen")).unwrap_or_default()),
            asks_dismissed: std::fs::read_to_string(config::path().with_file_name("asks-dismissed")).unwrap_or_default().lines().map(str::to_string).collect(),
            agents: Vec::new(),
            callers: HashMap::new(),
            far_seen: chat::far_seen_read(&std::fs::read_to_string(config::path().with_file_name("far-agents")).unwrap_or_default()),
            far_offline: Default::default(),
            far_saved: 0,
            busy: Vec::new(),
            starting: Default::default(),
            scheduled: Instant::now(),
            at_dialog: Vec::new(),
            kinds: HashMap::new(),
            models: HashMap::new(),
            listeners: HashMap::new(),
            reminded: Instant::now(),
            open_seen: None,
            derived: Default::default(),
            tmux_agents: Vec::new(),
            health_checked: Instant::now(),
            gone: HashMap::new(),
            gone_checked: Instant::now(),
            expiry_checked: Instant::now(),
            up_since: Instant::now(),
            callers_busy: HashMap::new(),
            usage: Default::default(),
            callers_usage: HashMap::new(),
            loads: HashMap::new(),
            want_agent: None,
            review: None,
            pending_shots: Vec::new(),
            clip_last: String::new(),
            clip_rx,
            clip_tx,
            clip_watch,
            opened: HashSet::new(),
            // (never in a unit test: its thread restarts remembered agents and tells real ones of new instructions)
            agents_rx: watch_agents(cc.egui_ctx.clone(), (!cfg!(windows) || wsl_agents) && !cfg!(test), refused_tx),
            want_start_agent: false,
            input_locked: false,
            progress: None,
            progress_len: 0,
            progress_seen: None,
            stuck_all: false,
        };
        app.notice = app.cfg.unreadable.take();
        app.apply_settings(&cc.egui_ctx, true);
        // the tabs open last time connect again
        if app.cfg.settings.restore_tabs {
            let (titles, active) = (app.cfg.open_tabs.clone(), app.cfg.active_tab);
            for title in titles {
                if let Some(h) = app.cfg.hosts.iter().find(|h| h.title() == title).cloned() {
                    app.open(h, &cc.egui_ctx);
                }
            }
            app.active = active.min(app.tabs.len().saturating_sub(1));
        }
        app
    }

    /// Takes in what the watcher found: connections ssh has open that aren't in the list join it.
    fn take_running(&mut self) {
        let mut newest = None;
        while let Ok(found) = self.running_rx.try_recv() {
            newest = Some(found);
        }
        let Some(found) = newest else { return };
        if self.cfg.settings.import_running && self.cfg.import_running(&found.hosts) > 0 {
            self.save();
        }
        self.running = found;
    }

    /// Keeps the saved list of open tabs in step with the tabs, so they can come back next time.
    fn remember_tabs(&mut self) {
        let titles: Vec<String> = self.tabs.iter().filter(|t| t.agent.is_none()).map(|t| t.host.title()).collect();
        if titles != self.cfg.open_tabs || self.active != self.cfg.active_tab {
            self.cfg.open_tabs = titles;
            self.cfg.active_tab = self.active;
            self.save();
        }
    }

    /// Puts the settings to work: the terminal's colours and font size, the window's light or dark
    /// look to match, and (with `fonts`) the font file.
    fn apply_settings(&mut self, ctx: &egui::Context, fonts: bool) {
        let s = &self.cfg.settings;
        let colours = s.colours();
        let [r, g, b] = colours.background;
        let light = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32 > 140.0;
        // the window's look goes with the theme of its name (any other dark theme wears the first,
        // and any other light one egui's own light look)
        let worn = SKINS.iter().position(|k| k.theme == s.theme).unwrap_or(0);
        let light = if SKINS[worn].theme == s.theme { SKINS[worn].light } else { light };
        SKIN.store(worn, std::sync::atomic::Ordering::Relaxed);
        LIGHT.store(light, std::sync::atomic::Ordering::Relaxed);
        ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
        ctx.set_visuals_of(egui::Theme::Dark, skin_visuals(&SKINS[worn]));
        ctx.set_visuals_of(egui::Theme::Light, if SKINS[worn].light { skin_visuals(&SKINS[worn]) } else { egui::Visuals::light() });
        if fonts {
            let mut defs = egui::FontDefinitions::default();
            let mut family = egui::FontFamily::Monospace;
            let file = s.font_file.trim();
            if !file.is_empty() {
                match load_font(file) {
                    Ok(bytes) => {
                        defs.font_data.insert("user-terminal".into(), Arc::new(egui::FontData::from_owned(bytes)));
                        // the built-in fonts stay behind it, for symbols it lacks
                        let mut list = vec!["user-terminal".to_string()];
                        list.extend(defs.families.get(&egui::FontFamily::Monospace).cloned().unwrap_or_default());
                        family = egui::FontFamily::Name("terminal".into());
                        defs.families.insert(family.clone(), list);
                    }
                    Err(e) => self.notice = Some(format!("The font {file} can't be used ({e}). The built-in font is used instead.")),
                }
            }
            // the Aqua look is set in Helvetica, or the nearest thing this machine has
            if SKINS[worn].theme == "Aqua Aero" {
                const NEAR_HELVETICA: [&str; 8] = [
                    "/usr/share/fonts/TTF/Helvetica.ttf",
                    "/usr/share/fonts/gsfonts/NimbusSans-Regular.otf",
                    "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
                    "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
                    "/usr/share/fonts/TTF/Arimo-Regular.ttf",
                    "/usr/share/fonts/gnu-free/FreeSans.otf",
                    "C:\\Windows\\Fonts\\arial.ttf",
                    "/System/Library/Fonts/Helvetica.ttc",
                ];
                if let Some(bytes) = NEAR_HELVETICA.iter().find_map(|f| std::fs::read(f).ok()) {
                    defs.font_data.insert("helvetica".into(), Arc::new(egui::FontData::from_owned(bytes)));
                    defs.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "helvetica".to_string());
                }
            }
            // the window's own lettering, when one is chosen: first in line, before the look's
            let ui_font = s.ui_font.trim();
            if !ui_font.is_empty() && ui_font != "~/" {
                let bytes = if ui_font == "bold" { BOLD_FONTS.iter().find_map(|f| std::fs::read(f).ok()).ok_or_else(|| "no bold font was found on this machine".to_string()) } else { load_font(ui_font) };
                match bytes {
                    Ok(bytes) => {
                        defs.font_data.insert("user-window".into(), Arc::new(egui::FontData::from_owned(bytes)));
                        defs.families.entry(egui::FontFamily::Proportional).or_default().insert(0, "user-window".to_string());
                    }
                    Err(e) => self.notice = Some(format!("The window font {ui_font} can't be used ({e}). The look's own is used instead.")),
                }
            }
            ctx.set_fonts(defs);
            self.style.font = egui::FontId::new(s.font_size, family);
        }
        self.style.font.size = s.font_size / ctx.zoom_factor();
        self.style.colours = colours;
    }

    fn open(&mut self, host: Host, ctx: &egui::Context) {
        let ctx2 = ctx.clone();
        let term = Terminal::new(self.cfg.settings.scrollback);
        let (cols, rows) = term.size();
        let conn = ssh::connect(self.rt.handle(), host.clone(), self.cfg.hosts.clone(), cols, rows, Arc::new(move || ctx2.request_repaint()));
        self.tabs.push(Tab::new(self.next_id, host, conn, term));
        self.next_id += 1;
        self.active = self.tabs.len() - 1;
    }

    /// Looks after everything that goes on whether or not the window is being drawn: what the
    /// connections have sent, connecting again after a drop, each machine's load, a long command
    /// finishing, and the `pingpong` command's requests. Called every frame and a few times a
    /// second besides.
    fn tick(&mut self) {
        let now = Instant::now();
        let ctx = self.ctx.clone();
        let settings = self.cfg.settings.clone();
        // (for the chat's swap: who's asking, and the agents here)
        let me = format!("{} {} {} {}{}", self.machine(), chat::names(&self.agents), chat::names(&self.busy), crate::usage::packed(&self.usage.figures()), self.load_word());
        // (this machine's Claude Code agents' transcripts: what they gained, every half minute at most)
        if self.usage.due() {
            let known = chat::remembered();
            // (the model each last used is kept for its next start: a change made in its own terminal too.
            // One set just now has no reply yet, so what the transcript has is only news when it changes)
            for (name, model) in self.usage.models() {
                let kept = known.iter().find(|r| r.name == name).map_or("", |r| r.extra("model"));
                let before = self.models.insert(name.clone(), model.clone());
                if kept != model && before.map_or(kept.is_empty(), |b| b != model) {
                    chat::remember_extra(&name, "model", &model);
                }
            }
            let claude: Vec<(String, String)> = known.iter().filter_map(|r| Some((r.name.clone(), self.kinds.get(&r.name)?.transcript(r)?))).collect();
            self.usage.start(claude, self.cfg.settings.context_limit);
        }
        let mut finished = Vec::new();
        for t in &mut self.tabs {
            t.keep_log(settings.log_sessions);
            finished.extend(t.pump(&ctx).into_iter().map(|f| (t.id, f)));
        }
        Tab::choose_pollers(&mut self.tabs);
        for t in &mut self.tabs {
            t.housekeeping(now, &self.chat, &me);
        }
        self.callers.retain(|_, (_, at)| now.duration_since(*at) < Duration::from_secs(20));
        self.watch_far_machines();
        let firsts: Vec<(String, String)> = self.tabs.iter_mut().filter_map(|t| t.far_first.take()).collect();
        for (machine, first) in firsts {
            self.keep_load(&machine, &first);
        }
        let notes: Vec<String> = self.tabs.iter_mut().flat_map(|t| t.chat_notes.drain(..)).collect();
        for n in notes {
            self.chat_note(&n);
        }
        for i in 0..self.tabs.len() {
            let mut incoming = std::mem::take(&mut self.tabs[i].chat_in).into_iter();
            while let Some(line) = incoming.next() {
                if self.receive_line(&line).is_err() {
                    // Keep the unwritten suffix and withhold the whole batch acknowledgement.
                    self.tabs[i].chat_in = std::iter::once(line).chain(incoming).collect();
                    break;
                }
            }
        }
        for t in &self.tabs {
            if let FarLog::Known { log, got, .. } = &t.chat_far {
                if t.chat_held.is_empty() && t.chat_in.is_empty() {
                    self.chat.took(log, 0, *got);
                }
            }
        }
        while let Ok((_, busy, dialog, kinds)) = self.agents_rx.try_recv() {
            (self.busy, self.at_dialog) = (busy, dialog);
            self.tmux_agents = kinds;
            self.add_listeners();
            self.mark_programs();
        }
        while let Ok((name, switched)) = self.model_rx.try_recv() {
            match switched {
                Ok(model) => {
                    let m = self.machine();
                    let l = self.chat.line(&m, &name, false, chat::Kind::Model, &name, &model);
                    let _ = self.chat_post(l);
                }
                Err(said) => self.chat_note(&said),
            }
        }
        // a listener that hasn't asked for a long while has gone
        let before = self.listeners.len();
        self.listeners.retain(|_, at| now.duration_since(*at) < LISTENER_KEPT);
        if self.listeners.len() != before {
            self.add_listeners();
        }
        if now.duration_since(self.reminded) >= Duration::from_secs(5) {
            self.reminded = now;
            self.reminders_tick();
            self.every_tick();
        }
        if now.duration_since(self.scheduled) >= Duration::from_secs(1) {
            self.scheduled = now;
            self.schedule_tick();
        }
        if settings.health_watch && !config::staging() && now.duration_since(self.health_checked) >= Duration::from_secs(30) {
            self.health_checked = now;
            self.health_check();
        }
        // (a minute after the start, so the agents and what other machines have to say are in)
        if !config::staging() && now.duration_since(self.gone_checked) >= Duration::from_secs(60) {
            self.gone_checked = now;
            self.watch_gone(chat::now());
            self.write_caps();
        }
        // (then again once other machines' lines are this window's to expire too, and every ten minutes)
        let settling = now.duration_since(self.up_since).as_secs() < chat::OTHERS_WAIT_SECS + 60;
        if !config::staging() && now.duration_since(self.expiry_checked) >= Duration::from_secs(if settling { 60 } else { 600 }) {
            self.expiry_checked = now;
            self.expire(chat::now());
        }
        for (tab, f) in finished {
            self.relay_step(tab, f);
        }
        // a connection that dropped: again, by itself
        let hosts = self.cfg.hosts.clone();
        for t in &mut self.tabs {
            let State::Closed(why) = &t.state else { continue };
            if !settings.auto_reconnect || t.stopped || !t.was_connected || !worth_reconnecting(why) {
                continue;
            }
            match t.retry_at {
                None if t.attempts >= MAX_ATTEMPTS => {}
                None => {
                    t.retry_at = Some(now + Duration::from_secs(retry_delay(t.attempts)));
                    ctx.request_repaint_after(Duration::from_millis(500));
                }
                Some(at) if now >= at => {
                    t.attempts += 1;
                    t.reconnect(self.rt.handle(), hosts.clone(), &ctx);
                    ctx.request_repaint();
                }
                Some(_) => {}
            }
        }
        // a long command finished where nobody is looking
        let (active, focused) = (self.active, self.focused);
        let mut done = Vec::new();
        for (i, t) in self.tabs.iter_mut().enumerate() {
            let Some(enter) = t.enter_at else { continue };
            let quiet = now.duration_since(t.last_output) > Duration::from_secs(2);
            if t.state == State::Connected && quiet && t.last_output > enter && t.last_output.duration_since(enter) > Duration::from_secs(10) {
                t.enter_at = None;
                if settings.notify_done && (i != active || !focused) {
                    t.attention = true;
                    done.push(t.host.title());
                }
            }
        }
        for title in done {
            notify(&ctx, &format!("{title}: the command has finished"));
        }
        self.take_control();
        self.screens();
        self.clipboard_tick();
        self.check_reach(now);
    }

    /// Asks each saved connection's address whether it answers (every half minute; the ones with
    /// a tab open are known already, and one reached through another can't be asked from here).
    fn check_reach(&mut self, now: Instant) {
        while let Ok((key, up)) = self.reach_rx.try_recv() {
            self.reach.insert(key, if up { Reach::Up } else { Reach::Down });
            self.ctx.request_repaint();
        }
        if self.reach_at.is_some_and(|t| now.duration_since(t) < Duration::from_secs(30)) {
            return;
        }
        self.reach_at = Some(now);
        for h in &self.cfg.hosts {
            if !h.jump.trim().is_empty() || h.address.trim().is_empty() {
                continue;
            }
            let (address, port, tx) = (h.address.trim().to_string(), h.port, self.reach_tx.clone());
            self.rt.spawn(async move {
                let up = matches!(tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect((address.as_str(), port))).await, Ok(Ok(_)));
                let _ = tx.send((format!("{address}:{port}"), up));
            });
        }
    }

    /// Starts copying a file or folder from one tab's machine to another's. It comes down to this
    /// computer first, then goes up: the two machines needn't be able to reach each other.
    // shortcut: goes through a temporary copy on this disk; stream it straight across if big files matter
    fn relay(&mut self, from: usize, name: &str, to_tab: u64) {
        let Some(to) = self.tabs.iter().find(|t| t.id == to_tab) else { return };
        let to_remote = ssh::remote_join(&to.files.path, name);
        let tag = self.next_tag;
        self.next_tag += 1;
        let dir = std::env::temp_dir().join(format!("pingpong-copy-{}-{tag}", std::process::id()));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.tabs[from].files.error = Some(format!("Couldn't make a temporary folder: {e}"));
            return;
        }
        let tmp = dir.join(name);
        let remote = ssh::remote_join(&self.tabs[from].files.path, name);
        let _ = self.tabs[from].conn.cmd.send(Cmd::Download { remote, local: tmp.clone(), tag });
        self.relays.push(Relay { tag, to_tab, to_remote, tmp });
    }

    /// A tagged transfer finished on tab `tab`: a copy's first half (send it on) or its second (tidy up).
    fn relay_step(&mut self, tab: u64, f: Tagged) {
        let Some(i) = self.relays.iter().position(|r| r.tag == f.tag) else { return };
        let tidy = |r: &Relay| {
            if let Some(dir) = r.tmp.parent() {
                let _ = std::fs::remove_dir_all(dir);
            }
        };
        if f.upload || f.error.is_some() {
            let r = self.relays.remove(i);
            tidy(&r);
            return;
        }
        let r = &self.relays[i];
        match self.tabs.iter_mut().find(|t| t.id == r.to_tab && t.state == State::Connected) {
            Some(to) => {
                let _ = to.conn.cmd.send(Cmd::Upload { local: r.tmp.clone(), remote: r.to_remote.clone(), tag: r.tag });
            }
            None => {
                if let Some(from) = self.tabs.iter_mut().find(|t| t.id == tab) {
                    from.files.error = Some("The copy came down, but the tab it was going to has closed.".into());
                }
                let r = self.relays.remove(i);
                tidy(&r);
            }
        }
    }

    /// The tab a `pingpong` command means: its number in the list (from 1), or its name.
    fn find_tab(&self, name: &str) -> Result<usize, String> {
        let name = name.trim();
        if let Ok(n) = name.parse::<usize>() {
            if n >= 1 && n <= self.tabs.len() {
                return Ok(n - 1);
            }
        }
        let lower = name.to_lowercase();
        self.tabs
            .iter()
            .position(|t| t.host.title().to_lowercase() == lower)
            .or_else(|| self.tabs.iter().position(|t| t.host.address.to_lowercase() == lower))
            .ok_or_else(|| format!("there's no tab called \"{name}\" (pingpong list shows them; pingpong open NAME opens one)"))
    }

    /// The listeners join the agents here (the watcher only knows tmux sessions), as agents with no
    /// prompt to read: the health check leaves them alone.
    /// The agent that keeps the room (Settings: where untagged lines go), when it runs here as a
    /// program rather than Claude Code (the chatbot), is said to be one in the chat, once: a Model line
    /// in its name that both machines read (chat::programs). Back to Claude Code: said again.
    fn mark_programs(&mut self) {
        let keeper = self.cfg.settings.untagged_to.trim().to_lowercase();
        let Some((_, kind)) = self.tmux_agents.iter().find(|(name, _)| *name == keeper) else { return };
        let program = !kind.mid_job();
        if program != chat::is_program(&self.chat.lines, &keeper) && (program || self.chat.lines.iter().any(|l| l.kind == chat::Kind::Model && l.from == keeper)) {
            let m = self.machine();
            let l = self.chat.line(&m, &keeper, false, chat::Kind::Model, &keeper, if program { chat::PROGRAM_MODEL } else { "Claude Code" });
            let _ = self.chat_post(l);
        }
    }

    fn add_listeners(&mut self) {
        self.kinds = self.listeners.keys().map(|name| (name.clone(), &Listen as &dyn Adapter)).chain(self.tmux_agents.iter().cloned()).collect();
        let new: Vec<_> = self.kinds.keys().filter(|n| !self.agents.contains(n)).cloned().collect();
        for name in new { self.publish_watches(&name); }
        self.agents = self.kinds.keys().cloned().collect();
        self.agents.sort();
    }

    fn publish_watches(&mut self, name: &str) {
        if !chat::good_name(name) { return; }
        let ids = chat::watching(&chat::inbox_dir(), name);
        if ids != crate::board::watched(&self.chat.lines, name) {
            let machine = self.machine();
            let text = format!("watches\n{}", ids.join("\n"));
            let mark = self.chat.line(&machine, name, false, chat::Kind::Mark, "", &text);
            let _ = self.store_line(mark);
        }
    }

    /// The agents on the other machines, as (machine, agent): from the tabs connected there, and
    /// from the machines connected here.
    fn far_agents(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let here = self.machine();
        let tabs = self.tabs.iter().filter(|t| t.state == State::Connected).filter_map(|t| t.far.as_ref());
        for (m, list) in tabs.map(|(m, l)| (m, l)).chain(self.callers.iter().map(|(m, (l, _))| (m, l))) {
            for a in list {
                if *m != here && !out.iter().any(|(_, b)| b == a) {
                    out.push((m.clone(), a.clone()));
                }
            }
        }
        out.sort();
        out
    }

    /// A tab on an agent's terminal: a connection to its machine (this one: to itself), where
    /// `tmux attach` is typed.
    fn open_agent(&mut self, name: &str, machine: Option<String>) {
        if let Some(i) = self.tabs.iter().position(|t| t.agent.as_deref() == Some(name)) {
            self.active = i;
            return;
        }
        let host = match &machine {
            None => Some(Host { address: "127.0.0.1".into(), port: self.cfg.settings.local_ssh_port, user: std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default(), ..Host::default() }),
            Some(m) => self.tabs.iter().find(|t| t.far.as_ref().is_some_and(|(far, _)| far == m)).map(|t| t.host.clone()),
        };
        let Some(mut host) = host else {
            self.notice = Some(format!("{name} runs on {}, and there's no tab connected to it from here to open its terminal through. Open a connection to that machine first.", machine.unwrap_or_default()));
            return;
        };
        host.name = format!("@{name}");
        host.forwards.clear();
        let ctx = self.ctx.clone();
        self.open(host, &ctx);
        if let Some(t) = self.tabs.last_mut() {
            t.agent = Some(name.to_string());
        }
    }

    /// This machine's load as a word for the chat's swap (with a space before it), or nothing yet.
    fn load_word(&self) -> String {
        crate::load::here(&self.cfg.settings).map(|(l, age)| format!(" {}", crate::load::packed(&l, age))).unwrap_or_default()
    }

    /// Keeps the load another machine told of in a swap's first line.
    fn keep_load(&mut self, machine: &str, first: &str) {
        if let Some((l, age)) = crate::load::unpacked(first) {
            let now = Instant::now();
            self.loads.insert(machine.to_string(), (l, now.checked_sub(Duration::from_secs(age)).unwrap_or(now)));
        }
    }

    /// Every machine's load, a line each, for `pingpong load` (see load::read_machines).
    fn loads_said(&self) -> String {
        let here = self.machine();
        let mut out = format!("here {here}{}\n", self.load_word());
        let tabs = self.tabs.iter().filter(|t| t.state == State::Connected).filter_map(|t| t.far.as_ref().map(|(m, _)| m));
        let names: std::collections::BTreeSet<&String> = tabs.chain(self.callers.keys()).chain(self.loads.keys()).filter(|m| **m != here).collect();
        for m in names {
            let word = self.loads.get(m).map(|(l, at)| format!(" {}", crate::load::packed(l, at.elapsed().as_secs()))).unwrap_or_default();
            out += &format!("far {m}{word}\n");
        }
        out
    }

    /// Each Claude Code agent's figures, here and on the machines connected either way: (machine, name, figures).
    fn usage_by_machine(&self) -> Vec<(String, String, crate::usage::Usage)> {
        let here = self.machine();
        let mut all: Vec<(String, String, crate::usage::Usage)> = self.usage.figures().into_iter().map(|(n, u)| (here.clone(), n, u)).collect();
        for t in self.tabs.iter().filter(|t| t.state == State::Connected) {
            if let Some((m, _)) = &t.far {
                all.extend(t.far_usage.iter().map(|(n, u)| (m.clone(), n.clone(), u.clone())));
            }
        }
        for (m, list) in self.callers_usage.iter().filter(|(m, _)| self.callers.contains_key(*m)) {
            all.extend(list.iter().map(|(n, u)| (m.clone(), n.clone(), u.clone())));
        }
        all
    }

    /// Every agent on both machines as `pingpong status` reports it: working or not, its open task,
    /// and its unread messages (this machine's: its inbox; another's: what was handed to it since it
    /// last did anything in the chat).
    fn agent_status(&self) -> Vec<chat::AgentStatus> {
        let working = self.working();
        let dir = chat::inbox_dir();
        let here = self.machine();
        let mut all: Vec<(String, String)> = self.agents.iter().map(|a| (here.clone(), a.clone())).collect();
        all.extend(self.far_agents());
        // (every agent's current task from one pass over the chat, not one per agent)
        let mut current = chat::current_tasks(&self.chat.lines, chat::now());
        let figures = self.usage_by_machine();
        all.into_iter()
            .map(|(machine, name)| {
                let unread = if machine == here { chat::inbox_unread(&dir, &name).len() } else { chat::waiting_for(&self.chat.lines, &name) };
                let usage = figures.iter().find(|(m, n, _)| *m == machine && *n == name).map(|(_, _, u)| u.clone());
                chat::AgentStatus { working: working.contains(&name), task: current.remove(&name), unread, machine, name, offline: None, usage }
            })
            .collect::<Vec<_>>()
            .into_iter()
            .chain(self.offline_agents().into_iter().map(|(machine, name, since)| chat::AgentStatus { working: false, task: current.remove(&name), unread: 0, machine, name, offline: Some(since), usage: None }))
            .collect()
    }

    /// Every open task of a running agent, with when it last moved and whether it's stuck (see
    /// chat::open_tasks): what status, pingpong tasks, the Agents strip and the Stuck list show.
    fn open_tasks(&self) -> Vec<chat::OpenTask> {
        self.open_from(&chat::tasks(&self.chat.lines))
    }

    fn open_from(&self, tasks: &[chat::Task]) -> Vec<chat::OpenTask> {
        let running = self.all_agents();
        // (a program, like the chatbot, has no tasks to be stuck on: see chat::programs)
        let working = self.working();
        let mut open = chat::open_from(&self.chat.lines, tasks, chat::now(), &running, &working, self.cfg.settings.health_minutes.max(1) * 60);
        open.retain(|o| !answered_long_ago(o, chat::now()));
        open.extend(chat::free_from(&self.chat.lines, tasks, chat::now(), &self.gone, self.cfg.settings.health_minutes.max(1) * 60));
        open
    }

    /// Whether an agent runs nowhere: not here, nor on a machine in sight, nor (as far as this
    /// machine knows) on one out of sight.
    fn is_gone(&self, agent: &str) -> bool {
        !self.all_agents().iter().any(|(_, a)| a == agent) && !self.far_seen.iter().any(|(_, (agents, t))| agents.iter().any(|a| chat::current_name(&self.chat.lines, a, *t) == agent))
    }

    /// Keeps up `gone`, and tells whoever gave a task made here that it has become free.
    fn watch_gone(&mut self, now: u64) {
        let agents: HashSet<String> = chat::tasks(&self.chat.lines).into_iter().filter(|t| matches!(t.state, chat::TaskState::Taken | chat::TaskState::Blocked(..))).map(|t| t.agent).collect();
        let was = std::mem::take(&mut self.gone);
        self.gone = agents.into_iter().filter(|a| self.is_gone(a)).map(|a| { let since = was.get(&a).copied().unwrap_or(now); (a, since) }).collect();
        if !self.cfg.settings.health_watch {
            return;
        }
        let m = self.machine();
        for o in chat::free_tasks(&self.chat.lines, now, &self.gone, self.cfg.settings.health_minutes.max(1) * 60) {
            if let Some(text) = chat::free_note(&self.chat.lines, &o.task).filter(|_| o.task.id.starts_with(&format!("{m}-"))) {
                let l = self.chat.line(&m, "pingpong", false, chat::Kind::Blocked, &o.task.from, &chat::blocked_text(&o.task.id, &text));
                let _ = self.chat_post(l);
            }
        }
    }

    /// Writes into the chat what this machine knows of its agents (see caps::facts), where that has changed.
    fn write_caps(&mut self) {
        let (m, far) = (self.machine(), self.far_agents());
        let (known, figures) = (chat::remembered(), self.usage.figures());
        // (a name in use on both machines is left alone: each would undo what the other wrote)
        for name in self.agents.clone().into_iter().filter(|a| !far.iter().any(|(_, f)| f == a)) {
            let Some(kind) = self.kinds.get(&name).copied() else { continue };
            let window = figures.iter().find(|(n, _)| *n == name).map(|(_, u)| u.limit);
            let facts = crate::caps::facts(kind, known.iter().find(|r| r.name == name), window, &self.cfg.settings);
            if let Some(text) = crate::caps::facts_text(&self.chat.lines, &name, facts) {
                let l = self.chat.line(&m, "pingpong", false, chat::Kind::Got, &name, &text);
                let _ = self.chat_post(l);
            }
        }
    }

    /// Closes what has had nothing on it for days (see chat::due_to_expire), and says so.
    fn expire(&mut self, now: u64) {
        let (task_days, queue_days, m) = (self.cfg.settings.task_days, self.cfg.settings.queue_days, self.machine());
        let away: Vec<(String, u64)> = self.offline_agents().into_iter().map(|(_, a, since)| (a, since)).collect();
        let (tasks, queue) = chat::due_to_expire(&self.chat.lines, now, task_days, queue_days, &chat::Around { machine: &m, settled: self.up_since.elapsed().as_secs() >= chat::OTHERS_WAIT_SECS, working: &self.working(), away: &away });
        let ids: Vec<String> = tasks.iter().map(|t| t.id.clone()).chain(queue.iter().map(|r| r.id.clone())).collect();
        if ids.is_empty() {
            return;
        }
        for text in chat::expired_texts(&ids) {
            let l = self.chat.line(&m, "pingpong", false, chat::Kind::Got, "", &text);
            let _ = self.chat_post(l);
        }
        match chat::expired_words(&tasks, &queue, task_days, queue_days) {
            Err(all) => self.chat_note(&all),
            Ok(each) => {
                for (to, id, words) in each {
                    // (the person reads it in the chat: a task days old is no reason for the yellow bar)
                    if to.contains('@') {
                        self.chat_note(&words);
                    } else {
                        let l = self.chat.line(&m, "pingpong", false, chat::Kind::Blocked, &to, &chat::blocked_text(&id, &format!("[chat] {words}")));
                        let _ = self.chat_post(l);
                    }
                    self.after_closed(&id, true);
                }
            }
        }
    }

    /// The work chat or the lead has handed out and nobody has closed (see tools::in_hand), newest first.
    fn in_hand_now(&mut self) -> Vec<chat::OpenTask> {
        let (open, lead) = (self.open_tasks_now(), self.derived().lead.clone());
        crate::tools::in_hand(&open, &lead, self.cfg.settings.untagged_to.trim()).into_iter().cloned().collect()
    }

    /// What's worked out from the conversation, worked out again only when a line has come in.
    fn derived(&mut self) -> Arc<Derived> {
        if self.derived.len != self.chat.lines.len() {
            self.derived = Arc::new(Derived::of(&self.chat.lines));
        }
        self.derived.clone()
    }

    /// Only new lines change the request. Keep the explanation of a growing
    /// total for a minute, even if no more lines arrive.
    fn progress_now(&mut self) -> Option<(chat::Progress, Option<usize>)> {
        if self.progress_len != self.chat.lines.len() {
            let d = self.derived();
            self.progress_len = d.len;
            self.progress = chat::progress(d.tasks.get_or_init(|| chat::tasks(&self.chat.lines)));
            if let Some(p) = &self.progress {
                match &self.progress_seen {
                    Some((id, total, _)) if *id == p.id && p.total > *total => {
                        let grew = p.total - total;
                        self.progress_seen = Some((p.id.clone(), p.total, Some((grew, Instant::now()))));
                    }
                    Some((id, _, _)) if *id == p.id => {
                        if let Some((_, total, _)) = self.progress_seen.as_mut() {
                            *total = p.total;
                        }
                    }
                    _ => self.progress_seen = Some((p.id.clone(), p.total, None)),
                }
            }
        }
        let grew = self.progress_seen.as_ref().and_then(|(_, _, g)| g.filter(|(_, at)| at.elapsed() <= Duration::from_secs(60)).map(|(n, _)| n));
        self.progress.clone().map(|p| (p, grew))
    }

    fn open_tasks_now(&mut self) -> Vec<chat::OpenTask> {
        // (worked out again every two seconds, and at once when a line has come in: an order just given is in it)
        if let Some((at, len, list)) = &self.open_seen {
            if at.elapsed() < Duration::from_secs(2) && *len == self.chat.lines.len() {
                return list.clone();
            }
        }
        let d = self.derived();
        let list = self.open_from(d.tasks.get_or_init(|| chat::tasks(&self.chat.lines)));
        self.open_seen = Some((Instant::now(), self.chat.lines.len(), list.clone()));
        list
    }

    /// pingpong claim / unclaim / claims / ready / queue / merged / sendback / remind / drop, for
    /// `who` (an agent; empty: the person here). The lines go into the chat like any other.
    fn tools_verb(&mut self, verb: &str, who: &str, words: Vec<String>, repo: &str) -> Result<String, String> {
        let m = self.machine();
        let (who, human) = if who.is_empty() { (format!("you@{m}"), true) } else { (who.to_string(), false) };
        let now = chat::now();
        let rest = |from: usize| words.iter().skip(from).cloned().collect::<Vec<_>>().join(" ");
        let flag = |w: &str| words.iter().any(|x| x == w);
        match verb {
            "claim" => {
                let mut words: Vec<String> = words.iter().filter(|w| *w != "--anyway").cloned().collect();
                // (how many of the words are areas, and their repository: the pingpong command says)
                let (files, repo) = match words.first().and_then(|w| w.strip_prefix("@files=")).and_then(|w| w.split_once(':')) {
                    Some((n, repo)) => {
                        let found = (n.parse::<usize>().unwrap_or(1).max(1), Some(repo.to_string()));
                        words.remove(0);
                        found
                    }
                    None => (1, None),
                };
                let areas: Vec<String> = words.iter().take(files).map(|a| chat::claim_area(a)).filter(|a| !a.is_empty()).collect();
                if areas.is_empty() {
                    return Err("pingpong claim PATH-or-AREA... [NOTE] (--anyway: even though someone else holds it)".into());
                }
                let area = areas.join(", ");
                let held = chat::claims(&self.chat.lines, now);
                let mut others: Vec<&chat::Claim> = Vec::new();
                for c in areas.iter().flat_map(|a| chat::claimed_by_others(&held, &who, a)) {
                    if !others.contains(&c) {
                        others.push(c);
                    }
                }
                if !others.is_empty() && !flag("--anyway") {
                    return Err(format!("{area} is claimed already: {}. Nothing was claimed: ask them, or pingpong claim {area} --anyway", others.iter().map(|c| format!("{} by {}, {} ago{}", c.area, c.agent, chat::age(now.saturating_sub(c.time)), if c.note.is_empty() { String::new() } else { format!(" ({})", c.note) })).collect::<Vec<_>>().join("; ")));
                }
                let note = words.iter().skip(files).cloned().collect::<Vec<_>>().join(" ");
                for a in &areas {
                    if let Some(repo) = &repo {
                        let l = self.chat.line(&m, "pingpong", false, chat::Kind::Got, &who, &crate::claims_files::claimed_text(a, repo));
                        self.chat_post(l)?;
                    }
                    let l = self.chat.line(&m, &who, human, chat::Kind::Claim, "", &chat::claim_text(true, a, &note));
                    self.chat_post(l)?;
                }
                let shared = if others.is_empty() { String::new() } else { format!(" (shared with {})", others.iter().map(|c| c.agent.as_str()).collect::<Vec<_>>().join(", ")) };
                let undo = if areas.len() == 1 { format!("pingpong unclaim {area} lets it go") } else { "pingpong unclaim FILE lets one go".into() };
                Ok(format!("claimed {area} for {}{shared}, or until the task you're on closes; {undo}\n", chat::age(chat::CLAIM_SECS)))
            }
            "unclaim" => {
                let area = words.first().map(|a| chat::claim_area(a)).unwrap_or_default();
                let mine: Vec<chat::Claim> = chat::claims(&self.chat.lines, now).into_iter().filter(|c| c.agent == who && (area.is_empty() || c.area.to_lowercase() == area.to_lowercase())).collect();
                if mine.is_empty() {
                    return Err(if area.is_empty() { format!("{who} holds no claims") } else { format!("{who} holds no claim on {area} (pingpong claims lists them)") });
                }
                let l = self.chat.line(&m, &who, human, chat::Kind::Claim, "", &chat::claim_text(false, &area, ""));
                self.chat_post(l)?;
                Ok(format!("let go of {}\n", mine.iter().map(|c| c.area.as_str()).collect::<Vec<_>>().join(", ")))
            }
            // (and the work chat or the lead has handed out: a hand-off claims what it hands off)
            "claims" => {
                let held = self.in_hand_now();
                let work = if held.is_empty() { String::new() } else { format!("work in hand (handed out by chat or the lead, not closed): {}\n", crate::tools::in_hand_shown(&held.iter().collect::<Vec<_>>(), now, 20)) };
                Ok(chat::claims_shown(&chat::claims(&self.chat.lines, now), now) + &work + &crate::claims_files::overlaps_shown(&crate::claims_files::overlaps(&self.chat.lines)))
            }
            "ready" => {
                if words.len() < 3 {
                    return Err("pingpong ready BRANCH COMMIT TESTS... (how the tests went: \"102 pass, smoke 0 failed\"; in a repository with a .pingpong-checks file, TESTS isn't needed)".into());
                }
                let lead = self.chat.lines.iter().rev().find(|l| l.kind == chat::Kind::Lead && l.human).map(|l| l.to.clone()).unwrap_or_default();
                let q = chat::QueueLine::Ready { branch: words[0].clone(), commit: words[1].clone(), tests: rest(2), repo: repo.to_string() };
                let l = self.chat.line(&m, &who, human, chat::Kind::Queue, &lead, &chat::queue_text(&q));
                self.chat_post(l)?;
                let place = chat::merge_queue(&self.chat.lines).len();
                Ok(format!("{} at {} is in the merge queue ({place} waiting){}\n", words[0], words[1], if lead.is_empty() { "; no lead is named, so nobody was told: pingpong queue shows it" } else { "; the lead was told" }))
            }
            "queue" => {
                if words.first().map(String::as_str) == Some("show") {
                    let Some(word) = words.get(1) else {
                        return Err("pingpong queue show BRANCH-or-ID: which?".into());
                    };
                    let queue = chat::merge_queue(&self.chat.lines);
                    let Some(r) = chat::queued(&queue, word).cloned() else {
                        return Err(format!("pingpong queue show BRANCH-or-ID: which? {}", if queue.is_empty() { "the merge queue is empty".to_string() } else { format!("waiting: {}", queue.iter().map(|r| r.branch.as_str()).collect::<Vec<_>>().join(", ")) }));
                    };
                    let rev = crate::review::review(if r.repo.is_empty() { repo } else { &r.repo }, &r.branch, &r.commit)?;
                    if flag("--json") {
                        return Ok(crate::review::review_json(&r, &rev, now.saturating_sub(r.time)));
                    }
                    let mut out = format!("{}  {} at {}, from {}, {} ago\nChecks: {}\nAgainst {}:\n", r.id, r.branch, r.commit, r.agent, chat::age(now.saturating_sub(r.time)), r.tests, rev.base);
                    if rev.stat.is_empty() && rev.diff.is_empty() {
                        out += "(no changes)\n";
                    }
                    if !rev.stat.is_empty() {
                        out += &rev.stat;
                        out.push('\n');
                    }
                    if !rev.diff.is_empty() {
                        out.push('\n');
                        out += &rev.diff;
                        out.push('\n');
                    }
                    while out.ends_with("\n\n") {
                        out.pop();
                    }
                    return Ok(out);
                }
                Ok(chat::queue_shown(&chat::merge_queue(&self.chat.lines), now, flag("--json")))
            }
            "needs" => Ok(chat::needs_shown(&chat::needs(&self.chat.lines, &self.open_tasks()), now, flag("--json"))),
            "merged" | "sendback" => {
                let queue = chat::merge_queue(&self.chat.lines);
                let Some(r) = words.first().and_then(|w| chat::queued(&queue, w)).cloned() else {
                    return Err(format!("pingpong {verb} BRANCH-or-ID {}: which? {}", if verb == "merged" { "[NOTE]" } else { "WHY" }, if queue.is_empty() { "the merge queue is empty".to_string() } else { format!("waiting: {}", queue.iter().map(|r| r.branch.as_str()).collect::<Vec<_>>().join(", ")) }));
                };
                let said = rest(1);
                if verb == "sendback" && said.is_empty() {
                    return Err("say why it goes back: pingpong sendback BRANCH \"why\"".into());
                }
                let q = if verb == "merged" { chat::QueueLine::Merged { ready: r.id.clone(), note: format!("{} at {}{}", r.branch, r.commit, if said.is_empty() { String::new() } else { format!(": {said}") }) } } else { chat::QueueLine::Back { ready: r.id.clone(), why: format!("{} at {}: {said}", r.branch, r.commit) } };
                let l = self.chat.line(&m, &who, human, chat::Kind::Queue, &r.agent, &chat::queue_text(&q));
                self.chat_post(l)?;
                Ok(format!("{} {} ({} was told)\n", r.branch, if verb == "merged" { "is merged" } else { "went back" }, r.agent))
            }
            "remind" => {
                if human {
                    return Err("pingpong remind is for an agent (--from NAME)".into());
                }
                if words.is_empty() {
                    return Ok(chat::reminders_shown(&chat::reminders(&self.chat.lines), &who, now));
                }
                if words[0] == "--cancel" {
                    let id = words.get(1).cloned().unwrap_or_default();
                    if !chat::reminders(&self.chat.lines).iter().any(|r| r.id == id && r.agent == who) {
                        return Err(format!("{who} has no reminder {id} to come (pingpong remind lists them)"));
                    }
                    let l = self.chat.line(&m, &who, false, chat::Kind::Got, &who, &id);
                    self.store_line(l)?;
                    return Ok(format!("cancelled {id}\n"));
                }
                let Some(span) = chat::parse_span(&words[0]) else {
                    return Err(format!("pingpong remind WHEN TEXT: WHEN is like 90s, 20m, 2h or 1h30m, not {}", words[0]));
                };
                let what = rest(1);
                if what.is_empty() {
                    return Err("what should the reminder say? pingpong remind 20m \"check the build\"".into());
                }
                let l = self.chat.line(&m, &who, false, chat::Kind::Remind, &who, &chat::remind_text(now + span, &what));
                let id = l.id.clone();
                self.chat_post(l)?;
                Ok(format!("reminder {id}: in {}, \"{what}\" comes to {who}'s inbox (pingpong remind --cancel {id})\n", chat::age(span)))
            }
            // pingpong every WHEN order NAME TEXT: a standing job; alone: the list; --cancel ID ends one
            "every" => {
                let usage = "pingpong every WHEN order NAME TEXT (WHEN: 10m at least, like 30m, 2h or 1h30m)";
                if words.is_empty() {
                    return Ok(chat::jobs_shown(&chat::every_jobs(&self.chat.lines), now));
                }
                if words[0] == "--cancel" {
                    let id = words.get(1).cloned().unwrap_or_default();
                    let Some(job) = chat::every_jobs(&self.chat.lines).into_iter().find(|j| j.id == id) else {
                        return Err(format!("there's no standing job {id} (pingpong every lists them)"));
                    };
                    if !human && job.from != who {
                        return Err(format!("{id} is {}'s: only they, or you, can cancel it", job.from));
                    }
                    let l = self.chat.line(&m, &who, human, chat::Kind::Got, &job.agent, &id);
                    self.store_line(l)?;
                    return Ok(format!("cancelled {id}\n"));
                }
                let Some(span) = chat::parse_span(&words[0]) else {
                    return Err(format!("{usage}: {} isn't a WHEN", words[0]));
                };
                if span < chat::EVERY_MIN_SECS {
                    return Err(format!("a standing job comes 10 minutes apart at least ({} is shorter): nothing was made", chat::age(span)));
                }
                let name = words.get(2).map(|n| n.trim_start_matches('@').to_lowercase()).unwrap_or_default();
                let what = rest(3);
                if words.get(1).map(String::as_str) != Some("order") || name.is_empty() || what.is_empty() {
                    return Err(usage.into());
                }
                if !self.all_agents().iter().any(|(_, a)| *a == name) && !chat::remembered().iter().any(|r| r.name == name) {
                    return Err(format!("there's no agent called {name}: nothing was made"));
                }
                let l = self.chat.line(&m, &who, human, chat::Kind::Every, &name, &chat::every_text(span, &what));
                let id = l.id.clone();
                self.chat_post(l)?;
                Ok(format!("standing job {id}: every {}, {name} is ordered \"{what}\" (from this machine; pingpong every --cancel {id} ends it)\n", chat::age(span)))
            }
            "drop" => {
                let Some(id) = words.first() else {
                    return Err("pingpong drop TASK-ID [WHY]: takes back a task you gave".into());
                };
                let task = chat::task_to_drop(&self.chat.lines, &who, id)?;
                let l = self.chat.line(&m, &who, human, chat::Kind::Done, &task.agent, &chat::drop_text(&task.id, &rest(1)));
                self.chat_post(l)?;
                Ok(format!("dropped {} ({} was told): {}\n", task.id, task.agent, chat::task_gist(&task.text, 80)))
            }
            "dismiss" => {
                let Some(id) = words.first() else {
                    return Err("pingpong dismiss TASK-ID [WHY]: closes any open task (you, or the lead)".into());
                };
                let task = chat::task_to_dismiss(&self.chat.lines, &who, human, id)?;
                let l = self.chat.line(&m, &who, human, chat::Kind::Done, &task.agent, &chat::dismiss_text(&task.id, &rest(1)));
                self.chat_post(l)?;
                Ok(format!("dismissed {} ({} was told): {}\n", task.id, task.agent, chat::task_gist(&task.text, 80)))
            }
            "reassign" => {
                let (Some(id), Some(to)) = (words.first(), words.get(1).map(|n| n.trim_start_matches('@').to_lowercase())) else {
                    return Err("pingpong reassign TASK-ID NAME: gives the task of an agent that has gone to another".into());
                };
                let task = chat::task_to_reassign(&self.chat.lines, &who, human, id, &|a| self.is_gone(a))?;
                if !self.all_agents().iter().any(|(_, a)| *a == to) {
                    return Err(format!("there's no agent called {to} running: nothing was changed"));
                }
                // (ordered first: if that's refused, the task stays as it is. It's then taken back in the
                // words every version knows, so the agent that had it hears so if it comes back)
                let order = self.chat.line(&m, &who, human, chat::Kind::Order, &to, &task.text);
                let new = order.id.clone();
                self.chat_post(order)?;
                let why = format!("reassigned to {to}");
                let text = if task.from == who { chat::drop_text(&task.id, &why) } else { chat::dismiss_text(&task.id, &why) };
                let l = self.chat.line(&m, &who, human, chat::Kind::Done, &task.agent, &text);
                self.chat_post(l)?;
                Ok(format!("{to} has it now, as {new} ({} was {}'s): {}\n", task.id, task.agent, chat::task_gist(&task.text, 80)))
            }
            _ => Err(format!("no such command: {verb}")),
        }
    }

    /// `agent`, one of this machine's, wrote a file: that's kept, and whoever else is on it is told
    /// (see claims_files::met).
    fn file_written(&mut self, agent: &str, task: &str, at: crate::claims_files::Place) -> Result<(), String> {
        use crate::claims_files as files;
        let m = self.machine();
        let at = files::Place { copy: format!("{m}:{}", at.copy), ..at };
        let new = files::Change { agent: agent.into(), task: task.into(), at };
        let met = files::met(&self.chat.lines, chat::now(), &new);
        if new.task != "-" && !files::changes(&self.chat.lines).contains(&new) {
            let l = self.chat.line(&m, "pingpong", false, chat::Kind::Got, agent, &files::wrote_text(&new));
            self.chat_post(l)?;
        }
        for one in met {
            let l = self.chat.line(&m, "pingpong", false, chat::Kind::Got, "", &files::met_text(&one.key));
            self.chat_post(l)?;
            // (in the chat once, for the person; to each agent through its inbox, on another machine by a line of its own)
            self.chat_note(&one.words);
            for name in &one.to {
                self.tell_agent(name, "files", &one.words, &one.task)?;
            }
        }
        Ok(())
    }

    /// A note of pingpong's for one agent, mid-job, through its inbox; on another machine by a line of its own.
    fn tell_agent(&mut self, name: &str, about: &str, words: &str, task: &str) -> Result<(), String> {
        let m = self.machine();
        if !self.agents.iter().any(|a| a == name) {
            let l = self.chat.line(&m, "pingpong", false, chat::Kind::Blocked, name, &chat::blocked_text(task, words));
            return self.chat_post(l).map(|_| ());
        }
        let id = format!("{m}-{about}-{}-{name}", self.chat.lines.len());
        let held = chat::Line { id, time: chat::now(), from: "pingpong".into(), human: false, kind: chat::Kind::Say, to: name.into(), text: format!("[{about}] {words}") };
        if chat::inbox_add(&chat::inbox_dir(), name, &held).is_ok() {
            let name = name.to_string();
            std::thread::spawn(move || chat::pump(&chat::inbox_dir(), &name));
        }
        Ok(())
    }

    /// Something `asker` waits for that a rule leaves to the lead: the lead is told, if it's an agent
    /// that runs here (it's answered on this machine) and not the asker.
    fn tell_lead(&mut self, asker: &str, words: &str) {
        let lead = self.derived().lead.clone();
        if lead != asker && self.agents.contains(&lead) {
            let _ = self.tell_agent(&lead, "step", words, "-");
        }
    }

    /// Reminders due for this machine's agents: into each one's inbox, with a Got line so it's
    /// handed over once (on either machine).
    fn reminders_tick(&mut self) {
        let now = chat::now();
        let due: Vec<chat::Reminder> = chat::reminders(&self.chat.lines).into_iter().filter(|r| r.due <= now && self.agents.contains(&r.agent)).collect();
        let (m, dir) = (self.machine(), chat::inbox_dir());
        // A hook or another process may have recovered an inbox between ticks.
        for item in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let file = item.file_name();
            let Some(name) = file.to_str().and_then(|s| s.strip_prefix('.')?.strip_suffix(".recovered")) else { continue };
            if !chat::good_name(name) { continue; }
            let text = format!("Unreadable messages for {name} were saved in .{name}.unreadable in the inbox folder.");
            let note = self.chat.line(&m, "pingpong", false, chat::Kind::Say, "", &text);
            if self.store_line(note).is_ok() {
                let _ = std::fs::remove_file(item.path());
            }
        }
        for r in due {
            let held = chat::Line { id: format!("{}-due", r.id), time: now, from: "pingpong".into(), human: false, kind: chat::Kind::Say, to: r.agent.clone(), text: chat::reminder_delivered(&r, now) };
            if chat::inbox_add(&dir, &r.agent, &held).is_ok() {
                let got = self.chat.line(&m, "pingpong", false, chat::Kind::Got, &r.agent, &r.id);
                let _ = self.chat_post(got);
                let name = r.agent.clone();
                std::thread::spawn(move || chat::pump(&chat::inbox_dir(), &name));
            }
        }
    }

    /// Standing jobs made on this machine whose WHEN has come (pingpong every): their order, from
    /// whoever made them. (A job whose last order is still open skips that WHEN: see chat::job_due.)
    fn every_tick(&mut self) {
        let (now, m) = (chat::now(), self.machine());
        let due: Vec<chat::Job> = chat::every_jobs(&self.chat.lines).into_iter().filter(|j| j.machine() == m && chat::job_due(&self.chat.lines, j, now)).collect();
        for j in due {
            let l = self.chat.line(&m, &j.from, j.human, chat::Kind::Order, &j.agent, &j.text);
            let _ = self.chat_post(l);
        }
    }

    /// Starts an agent here from a saved role, named after it (or ROLE-2...), and orders it the brief.
    fn start_role(&mut self, role: chat::Role) {
        let taken = self.names_in_use();
        let name = std::iter::once(role.name.clone()).chain((2..).map(|n| format!("{}-{n}", role.name))).find(|n| !taken.contains(n)).unwrap_or_default();
        self.chat_note(&format!("starting {name} on this machine, as the role {}: it says hello here when it's ready", role.name));
        self.chat_open = true;
        let (failed, briefs, ctx) = (self.deploy_failed.0.clone(), self.briefs.0.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let (asked, command) = chat::role_launch(&role, &name);
            match chat::start_as(&name, &role.dir, asked.as_deref(), command.as_deref(), None, None, Default::default()) {
                Ok(()) if !role.brief.is_empty() => {
                    let _ = briefs.send((name, role.brief));
                }
                Ok(()) => {}
                Err(why) => {
                    let _ = failed.send(format!("{name} couldn't start: {why}"));
                }
            }
            ctx.request_repaint();
        });
    }

    /// The agent a message the person sends with no @ in it is handed to: the one that keeps the
    /// room (see chat::room_keeper). The chat box says so before Enter (see box_hint).
    fn untagged_target(&mut self) -> Option<String> {
        let lead = self.derived().lead.clone();
        chat::room_keeper(&self.cfg.settings.untagged_to, &self.running_names(), &lead)
    }

    /// Every running agent, on both machines, as (machine, agent): this machine's first.
    fn all_agents(&self) -> Vec<(String, String)> {
        let here = self.machine();
        let mut all: Vec<(String, String)> = self.agents.iter().map(|a| (here.clone(), a.clone())).collect();
        all.extend(self.far_agents().into_iter().filter(|(_, a)| !self.agents.contains(a)));
        all
    }

    /// Every running agent's name, on both machines.
    fn running_names(&self) -> Vec<String> {
        self.all_agents().into_iter().map(|(_, a)| a).collect()
    }

    /// The agents in the middle of something, on any machine.
    fn working(&self) -> Vec<String> {
        let tabs = self.tabs.iter().filter(|t| t.state == State::Connected).flat_map(|t| t.far_busy.iter());
        self.busy.iter().chain(tabs).chain(self.callers_busy.iter().filter(|(m, _)| self.callers.contains_key(*m)).flat_map(|(_, l)| l.iter())).cloned().collect()
    }

    /// The running agents that stand highest by the model they said they run on: they get a star.
    /// The model each agent last said it runs on.
    fn models(&mut self) -> HashMap<String, String> {
        self.derived().models.clone()
    }

    /// Who gets the star: the lead, when you've named one; else whoever runs on the highest model.
    fn starred(&mut self) -> Vec<String> {
        if let Some(lead) = self.chat.lines.iter().rev().find(|l| l.kind == chat::Kind::Lead && l.human) {
            if !lead.to.is_empty() {
                return vec![lead.to.clone()];
            }
        }
        let running = self.running_names();
        let said = self.derived();
        let models: Vec<(String, String)> = running.iter().filter_map(|a| said.models.get(a).map(|m| (a.clone(), m.clone()))).collect();
        chat::highest(&models)
    }

    /// This machine, then each machine a connected tab reaches (see "machines").
    fn deploy_machines(&self) -> Vec<String> {
        let mut out = vec![self.machine()];
        for t in self.tabs.iter().filter(|t| t.state == State::Connected && t.agent.is_none() && t.os.is_some()) {
            let m = t.far.as_ref().map(|(m, _)| m.clone()).unwrap_or_else(|| t.host.title().to_lowercase());
            if !out.contains(&m) {
                out.push(m);
            }
        }
        out
    }

    fn machine(&self) -> String {
        // (with no name set, the computer's own: looked up once, not on each of the many calls a frame)
        static OWN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        if self.cfg.settings.machine_name.trim().is_empty() { OWN.get_or_init(|| chat::machine("")).clone() } else { chat::machine(&self.cfg.settings.machine_name) }
    }

    /// The health check (see chat::health): every open task of this machine's agents. An agent
    /// silent on several gets one nudge, about its newest (the rest wait for the next check: what it
    /// says in answer counts for all of them).
    fn health_check(&mut self) {
        let (now, quiet, m) = (chat::now(), self.cfg.settings.health_minutes.max(1) * 60, self.machine());
        let all = chat::tasks(&self.chat.lines);
        let last = chat::last_words(&self.chat.lines);
        // (an agent that can't be told working from idle, like the chatbot, isn't watched)
        for agent in self.agents.iter().filter(|a| self.kinds.get(*a).is_some_and(|k| k.watched())).cloned().collect::<Vec<_>>() {
            // (told three times about messages it hasn't read: the person hears it once, not nobody)
            if let Some(n) = chat::unread_ignored(&agent) {
                self.chat_note(&format!("{agent} has {n} unread message{} and hasn't read them after {} notes: look at its terminal (it may be at a dialog), or tell it yourself", if n == 1 { "" } else { "s" }, chat::TELL_TRIES));
            }
            // (an abandoned task, open for over 12 hours without a word, is left to the Stuck list)
            let mine: Vec<&chat::Task> = all.iter().rev().filter(|t| t.agent == agent && t.state.open() && !chat::stale_by(&last, t, now)).collect();
            let mut nudged = false;
            for task in mine {
                let health = chat::health(&self.chat.lines, task, now, self.busy.contains(&agent), self.at_dialog.contains(&agent), quiet);
                if health == chat::Health::Nudge && std::mem::replace(&mut nudged, true) {
                    continue;
                }
                if let Some((to, text)) = chat::health_note(health, task, now) {
                    let l = self.chat.line(&m, "pingpong", false, chat::Kind::Blocked, &to, &chat::blocked_text(&task.id, &text));
                    let _ = self.chat_post(l);
                }
            }
        }
    }

    /// A line from pingpong itself, in the chat.
    /// Deploy agent's question, asked once: whether agents run Claude Code with its permission
    /// checks bypassed. The answer is kept in the settings (and can be changed there), then the
    /// agent that was asked for starts.
    fn deploy_question(&mut self, ctx: &egui::Context) {
        let Some((tab, far)) = self.deploy_ask else { return };
        let mut chosen = None;
        let mut cancel = false;
        egui::Window::new("Before the first agent").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.label("An agent is a coding-agent program (Claude Code unless Settings name another) in a terminal of its own, taking orders from the chat.");
            ui.add_space(4.0);
            ui.label(RichText::new("With permission checks bypassed, it edits files and runs commands on an order without asking anyone first. That's how pingpong's agents are meant to work, and it's only safe on your own machines, in folders you don't mind it changing, with orders from people you trust.").strong());
            ui.add_space(4.0);
            ui.label("With checks asked for, it stops at each one in its own terminal (click it under Agents) until someone answers there, so orders can sit waiting.");
            ui.add_space(4.0);
            ui.label(RichText::new("This is asked once. Settings > Chat and agents changes it.").weak());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if btn(ui, "Bypass the checks").clicked() {
                    chosen = Some("bypass");
                }
                if btn(ui, "Ask each time").clicked() {
                    chosen = Some("ask");
                }
                if btn(ui, "Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if let Some(choice) = chosen {
            self.cfg.settings.agent_permissions = choice.to_string();
            if let Err(e) = self.cfg.save() {
                self.notice = Some(format!("The choice couldn't be saved: {e}"));
            }
            if tab == NO_TAB {
                self.want_start_agent = true;
            } else if let Some(t) = self.tabs.iter_mut().find(|t| t.id == tab) {
                if far { t.want_far_agent = true } else { t.want_local_agent = true }
            }
        }
        if chosen.is_some() || cancel {
            self.deploy_ask = None;
        }
    }

    /// A root ask answered: on "run", its command runs through sudoplz (in the background), once, if it
    /// was asked here, since this window started, and root commands are still allowed.
    fn root_answered(&mut self, id: &str, choice: &str) {
        let Some(ask) = self.chat.lines.iter().find(|l| l.id == id && chat::is_root_ask(l)).cloned() else { return };
        if !ask.id.starts_with(&format!("{}-", self.machine())) || !self.root_ran.insert(id.to_string()) {
            return;
        }
        let words = self.root_pending.remove(id);
        if choice != chat::ROOT_RUN {
            return;
        }
        let Some(words) = words else {
            self.root_say(&ask.from, &format!("{}'s root command wasn't run: it was asked before pingpong started again, so ask again", ask.from));
            return;
        };
        if !self.cfg.settings.root_requests {
            self.root_say(&ask.from, &format!("{}'s root command wasn't run: root commands have been turned off in Settings since", ask.from));
            return;
        }
        let shown = chat::root_shown(&words);
        self.chat_note(&format!("running as root for {}: {shown}", ask.from));
        let (tx, ctx, agent, id) = (self.root_done.0.clone(), self.ctx.clone(), ask.from.clone(), id.to_string());
        std::thread::spawn(move || {
            let result = chat::root_run(&words);
            let _ = tx.send((agent, id, shown, result));
            ctx.request_repaint();
        });
    }

    /// The person's answer to a step, from this window's click or the phone page: kept for its hook.
    fn step_answered(&mut self, id: &str, choice: &str, by: &str) {
        match self.steps.as_mut().and_then(|s| s.get_mut(id)).filter(|s| s.verdict.is_none()) {
            Some(s) => s.verdict = Some(if choice == chat::ROOT_RUN { Ok(()) } else { Err(format!("{by} refused it")) }),
            None => self.chat_note("that step wasn't waiting any more: nothing was run"),
        }
    }

    /// Closes the steps that wait for nobody: out of time, their agent stopped, or left from before
    /// this window started. Each is refused, with a line in the chat for the first two.
    fn steps_over(&mut self) {
        let mut over: Vec<(String, String)> = Vec::new();
        if self.steps.is_none() {
            self.steps = Some(HashMap::new());
            let here = format!("{}-", self.machine());
            over.extend(chat::open_asks(&self.chat.lines).into_iter().filter(|l| chat::is_step_ask(l) && l.id.starts_with(&here)).map(|l| (l.id.clone(), l.from.clone())));
        }
        let now = Instant::now();
        let mut notes = Vec::new();
        let steps = self.steps.get_or_insert_default();
        // (an answer its hook never came for)
        steps.retain(|_, s| s.verdict.is_none() || now.duration_since(s.polled).as_secs() < crate::approve::GONE_SECS);
        for (id, s) in steps.iter_mut() {
            if let Some(why) = s.over(now) {
                notes.push(format!("{}'s step was refused, {why}: {}", s.agent, s.shown));
                over.push((id.clone(), s.agent.clone()));
                s.verdict = Some(Err(why));
            }
        }
        let m = self.machine();
        for (id, who) in over {
            let l = self.chat.line(&m, "pingpong", false, chat::Kind::Answer, &who, &chat::answer_text(&id, chat::ROOT_REFUSE));
            let _ = self.chat_post(l);
        }
        for n in notes {
            self.chat_note(&n);
        }
    }

    /// What came of a root command: said in the chat, and put in the asking agent's inbox. Long output
    /// goes in a shared file.
    fn root_finished(&mut self, agent: &str, _id: &str, shown: &str, result: Result<(i32, String, bool), String>) {
        let m = self.machine();
        let text = match result.map(|(code, out, taken)| (code, crate::redact::redact(&out), taken)) {
            Err(why) => format!("root on {m}, for {agent}: {shown}: not run: {why}"),
            Ok((code, out, taken)) => {
                let how = if !taken { " (sudoplz never asked for this command, so the yes wasn't used)" } else { "" };
                let head = format!("root on {m}, for {agent}: {shown}: exit {code}{how}");
                let out = out.trim();
                if out.is_empty() {
                    format!("{head}, nothing printed")
                } else if out.chars().count() <= 1000 {
                    format!("{head}. It printed:\n{out}")
                } else {
                    match chat::store_text(&chat::files_dir(), "root-output.txt", out) {
                        Ok((stored, _)) => chat::report_text(&format!("{head}. What it printed is in a file."), out, &stored),
                        Err(_) => format!("{head}. It printed (the start):\n{}", out.chars().take(1000).collect::<String>()),
                    }
                }
            }
        };
        self.root_say(agent, &text);
    }

    /// pingpong's word about a root command: a line in the chat, and the same in the agent's inbox.
    fn root_say(&mut self, agent: &str, text: &str) {
        let m = self.machine();
        let l = self.chat.line(&m, "pingpong", false, chat::Kind::Say, "", text);
        let _ = self.chat_post(l.clone());
        if let Err(e) = chat::inbox_add(&chat::inbox_dir(), agent, &l) {
            self.chat_note(&format!("{agent}'s inbox can't be written ({e}): it wasn't told"));
        }
    }

    /// The other machines in sight now, each with its agents (perhaps none): a connected tab's far
    /// end, or a machine swapping the chat with this one.
    fn far_in_sight(&self) -> Vec<(String, Vec<String>)> {
        let here = self.machine();
        let tabs = self.tabs.iter().filter(|t| t.state == State::Connected).filter_map(|t| t.far.as_ref()).map(|(m, l)| (m.clone(), l.clone()));
        let mut out: Vec<(String, Vec<String>)> = Vec::new();
        for (m, list) in tabs.chain(self.callers.iter().map(|(m, (l, _))| (m.clone(), l.clone()))) {
            if m != here && !out.iter().any(|(o, _)| *o == m) {
                out.push((m, list));
            }
        }
        out
    }

    /// A machine that drops out of sight stays listed with its agents, offline since it was last
    /// seen; a line in the chat when it goes and when it comes back. (Not in a staging or second
    /// window: they reach no other machine.)
    fn watch_far_machines(&mut self) {
        if config::staging() || chat::chat_isolated().is_some() {
            return;
        }
        let now = chat::now();
        // (on start: a machine already out of sight when the window last ran isn't said again)
        if self.far_saved == 0 {
            for (m, v) in chat::far_seen_from_chat(&self.chat.lines, &self.machine(), now) {
                self.far_seen.entry(m).or_insert(v);
            }
            self.far_offline = self.far_seen.iter().filter(|(_, (_, t))| now.saturating_sub(*t) >= chat::OFFLINE_SECS).map(|(m, _)| m.clone()).collect();
        }
        let in_sight = self.far_in_sight();
        let (gone, back) = chat::far_seen_update(&mut self.far_seen, &mut self.far_offline, &in_sight, now);
        for m in &gone {
            let (agents, since) = self.far_seen[m].clone();
            self.chat_note(&chat::far_seen_note(m, &agents, since, true));
        }
        for m in &back {
            let agents = self.far_seen[m].0.clone();
            self.chat_note(&chat::far_seen_note(m, &agents, now, false));
        }
        if !gone.is_empty() || !back.is_empty() || now.saturating_sub(self.far_saved) >= 60 {
            let _ = std::fs::write(config::path().with_file_name("far-agents"), chat::far_seen_text(&self.far_seen));
            self.far_saved = now;
        }
    }

    /// The agents of machines that are offline: machine, name, and since when.
    fn offline_agents(&self) -> Vec<(String, String, u64)> {
        let shown = self.running_names();
        // (each by its name now: one renamed since it was last seen is listed once)
        let mut out: Vec<(String, String, u64)> = Vec::new();
        for (m, (agents, t)) in self.far_offline.iter().filter_map(|m| self.far_seen.get(m).map(|s| (m, s))) {
            for a in agents.iter().map(|a| chat::current_name(&self.chat.lines, a, *t)) {
                if !shown.contains(&a) && !out.iter().any(|(_, b, _)| *b == a) {
                    out.push((m.clone(), a, *t));
                }
            }
        }
        out
    }

    /// The review window, and what its Merge and Send back ask for: pingpong merged / sendback as the
    /// person (a merged branch's workspace goes too, as the command line has it).
    fn review_window(&mut self, ctx: &egui::Context) {
        if self.review.is_none() {
            self.review = crate::winreview::check_open(&self.chat.lines, ctx);
        }
        let Some(w) = self.review.as_mut() else { return };
        let action = w.show(ctx, chat::now());
        let (branch, open) = (w.ready.branch.clone(), w.open);
        let said = match action {
            Some(crate::winreview::Action::Merge) => self.tools_verb("merged", "", vec![branch.clone()], "").map(|t| match crate::tools::workspaces_run("done-if-any", &[&branch], None) {
                Ok(gone) => t + &gone,
                Err(why) => format!("{t}Its workspace is kept: {why}"),
            }),
            Some(crate::winreview::Action::SendBack(why)) => self.tools_verb("sendback", "", vec![branch, why], ""),
            None => {
                if !open {
                    self.review = None;
                }
                return;
            }
        };
        match said {
            Ok(text) => {
                self.chat_note(text.trim());
                self.review = None;
            }
            Err(e) => self.chat_note(&e),
        }
    }

    fn chat_note(&mut self, text: &str) {
        let m = self.machine();
        let l = self.chat.line(&m, "pingpong", false, chat::Kind::Say, "", text);
        let _ = self.store_line(l);
    }

    /// Starts an agent on this computer under the next free name, with the chat open to talk to it;
    /// on Windows the agents live in WSL, so the window starts looking there (see Settings::wsl_agents).
    fn start_local_agent(&mut self) {
        if cfg!(windows) && !self.cfg.settings.wsl_agents {
            self.cfg.settings.wsl_agents = true;
            let _ = self.cfg.save();
            self.agents_rx = watch_agents(self.ctx.clone(), true, self.model_tx.clone());
        }
        let name = chat::free_name(&self.machine(), &self.names_in_use());
        self.chat_note(&format!("starting {name} on this machine: it says hello here when it's ready, then @{name} gives it work"));
        self.chat_open = true;
        // (what's missing for it, or anything else in the way, comes back as a notice)
        let (failed, ctx) = (self.deploy_failed.0.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
            if let Err(why) = chat::start(&name, if cfg!(windows) { "" } else { &home }) {
                let _ = failed.send(format!("{name} couldn't start: {why}"));
                ctx.request_repaint();
            }
        });
    }

    /// Takes a message into the conversation (from here, or from the other machine) and, when it's
    /// new and for an agent on this machine, acts on it. Err: why an order from here was refused.
    /// This machine's clipboard, as read by its thread: shared on a click, or (with the setting on)
    /// when it changed, unless it's what came from the other machine or looks like a password.
    fn clipboard_tick(&mut self) {
        self.clip_watch.store(self.cfg.settings.clipboard_sync, std::sync::atomic::Ordering::Relaxed);
        while let Ok((read, asked)) = self.clip_rx.try_recv() {
            let m = self.machine();
            match read {
                Ok(text) if asked && text.is_empty() => self.chat_error = Some("There's no text on this machine's clipboard.".into()),
                Ok(text) if asked => {
                    if let Err(e) = self.share_clip(&format!("you@{m}"), true, &text) {
                        self.chat_error = Some(e);
                    }
                }
                Ok(text) => {
                    if text != self.clip_last && !text.trim().is_empty() && !clip::looks_secret(&text) && text.len() <= clip::CLIP_MAX {
                        let _ = self.share_clip(&format!("you@{m}"), true, &text);
                    }
                }
                Err(e) if asked => self.chat_error = Some(e),
                Err(_) => {}
            }
        }
    }

    /// The text a Clip line holds (from its file, when it went as one).
    fn clip_content(&self, line: &chat::Line) -> Option<String> {
        match clip::read_clip(&line.text)? {
            clip::Body::Text(t) => Some(t),
            clip::Body::File(stored) => std::fs::read(chat::files_dir().join(stored)).ok().map(|b| String::from_utf8_lossy(&b).to_string()),
        }
    }

    /// The newest shared clipboard (only another machine's, when `theirs`): who shared it, and what.
    fn newest_clip(&self, theirs: bool) -> Option<(String, String)> {
        self.newest_clip_line(theirs).and_then(|l| Some((l.from.clone(), self.clip_content(l)?)))
    }

    /// The newest Clip line (only another machine's, when `theirs`), whether or not its text is here yet.
    fn newest_clip_line(&self, theirs: bool) -> Option<&chat::Line> {
        let here = format!("{}-", self.machine());
        self.chat.lines.iter().rev().find(|l| l.kind == chat::Kind::Clip && !(theirs && l.id.starts_with(&here)))
    }

    /// Puts text on the shared clipboard (as a shared file when it's too long for a line).
    fn share_clip(&mut self, who: &str, human: bool, text: &str) -> Result<(), String> {
        if text.len() > clip::CLIP_MAX {
            return Err(format!("that's {} bytes: the shared clipboard takes {} at most", text.len(), clip::CLIP_MAX));
        }
        let body = if text.len() > clip::INLINE_MAX {
            clip::Body::File(chat::store_bytes(&chat::files_dir(), "clipboard.txt", text.as_bytes())?.0)
        } else {
            clip::Body::Text(text.to_string())
        };
        self.clip_last = text.to_string();
        let m = self.machine();
        let l = self.chat.line(&m, who, human, chat::Kind::Clip, "", &clip::clip_text(&body));
        self.chat_post(l)
    }

    /// The other machines this one is talking to (by their names in the chat).
    /// The names a new agent mustn't be given: every agent running here or there, every machine,
    /// and everyone who has spoken in the chat (an old name would bring up an old agent's lines).
    fn names_in_use(&self) -> Vec<String> {
        let mut out = self.running_names();
        out.extend(self.other_machines());
        out.push(self.machine());
        let mut spoke: Vec<&str> = self.chat.lines.iter().filter(|l| !l.human).map(|l| l.from.as_str()).collect();
        spoke.sort_unstable();
        spoke.dedup();
        out.extend(spoke.into_iter().map(str::to_string));
        out.sort();
        out.dedup();
        out
    }

    fn other_machines(&self) -> Vec<String> {
        let here = self.machine();
        let mut out: Vec<String> = self.tabs.iter().filter(|t| t.state == State::Connected).filter_map(|t| t.far.as_ref().map(|(m, _)| m.clone())).chain(self.callers.keys().cloned()).filter(|m| *m != here).collect();
        out.sort();
        out.dedup();
        out
    }

    /// Opens what an Open line names, here (once).
    fn open_here(&mut self, line: &chat::Line) {
        if !self.opened.insert(line.id.clone()) {
            return;
        }
        match clip::read_open(&line.text) {
            Some(clip::Target::Url(u)) => clip::open_url(&u),
            Some(clip::Target::File(stored)) => chat::open_with_system(&chat::files_dir().join(stored)),
            None => {}
        }
    }

    /// The shared files, for drawing: the folder is read again at most every two seconds.
    fn shared_files_now(&mut self) -> Vec<chat::SharedFile> {
        if let Some((at, list)) = &self.shared_seen {
            if at.elapsed() < Duration::from_secs(2) {
                return list.clone();
            }
        }
        let list = chat::shared_files(&self.chat.lines, &chat::files_present(&chat::files_dir()));
        self.shared_seen = Some((Instant::now(), list.clone()));
        list
    }

    /// The Shared view: the files shared in the chat, and screenshots and downloads kept with them,
    /// newest first or by type (as the phone page's Files tab), each with what can be done with it.
    /// It needs no connection: the files are on this machine.
    fn shared_ui(&mut self, ui: &mut egui::Ui) {
        let list = self.shared_files_now();
        let now = chat::now();
        let others = self.other_machines();
        let dir = chat::files_dir();
        ui.horizontal(|ui| {
            if toggle(ui, !self.shared_by_type, "Newest first").clicked() {
                self.shared_by_type = false;
            }
            if toggle(ui, self.shared_by_type, "By type").clicked() {
                self.shared_by_type = true;
            }
            if ui.small_button("Open the folder").on_hover_text(dir.display().to_string()).clicked() {
                chat::open_with_system(&dir);
            }
        });
        ui.separator();
        if list.is_empty() {
            ui.label("No shared files yet.");
            ui.label(RichText::new("Files sent in the chat (pingpong send FILE, or a report), screenshots and downloads land here, on both machines. They're kept for two weeks.").small());
            return;
        }
        let mut open_there: Option<(String, String)> = None;
        egui::ScrollArea::vertical().id_salt("shared-scroll").auto_shrink([false, false]).show(ui, |ui| {
            let row = |ui: &mut egui::Ui, f: &chat::SharedFile, open_there: &mut Option<(String, String)>| {
                let path = dir.join(&f.stored);
                ui.horizontal_wrapped(|ui| {
                    if ui.add(egui::Label::new(RichText::new(&f.name).strong()).sense(egui::Sense::click())).on_hover_text(format!("{}\nClick: open it", path.display())).clicked() {
                        chat::open_with_system(&path);
                    }
                    let who = if f.from.is_empty() { "kept here".to_string() } else { format!("from {}", f.from) };
                    let caption = if f.caption.is_empty() || f.caption == "the full report" { String::new() } else { format!(" · {}", f.caption) };
                    // (when it was sent, date and time, and how long ago)
                    let when = {
                        use chrono::{Local, TimeZone};
                        Local.timestamp_opt(f.time as i64, 0).single().map(|t| t.format("%-d %b %H:%M").to_string()).unwrap_or_default()
                    };
                    ui.label(RichText::new(format!("{} · {who} · {when} ({} ago){caption}", chat::file_size(f.size), chat::age(now.saturating_sub(f.time)))).small());
                });
                ui.horizontal(|ui| {
                    if ui.small_button("Open").clicked() {
                        chat::open_with_system(&path);
                    }
                    if ui.small_button("Save a copy…").on_hover_text("Copy it somewhere of your choosing").clicked() {
                        if let Some(to) = rfd::FileDialog::new().set_title("Save a copy").set_file_name(&f.name).save_file() {
                            let _ = std::fs::copy(&path, to);
                        }
                    }
                    for m in &others {
                        if ui.small_button(format!("Open on {m}")).on_hover_text(format!("It opens on {m}'s screen (it's there too)")).clicked() {
                            *open_there = Some((m.clone(), f.stored.clone()));
                        }
                    }
                    if ui.small_button("Copy path").on_hover_text(path.display().to_string()).clicked() {
                        ui.ctx().copy_text(path.display().to_string());
                    }
                });
                ui.add_space(4.0);
            };
            if self.shared_by_type {
                for kind in chat::FileKind::ALL {
                    let of: Vec<&chat::SharedFile> = list.iter().filter(|f| chat::file_kind(&f.name) == kind).collect();
                    if of.is_empty() {
                        continue;
                    }
                    egui::CollapsingHeader::new(format!("{} ({})", kind.title(), of.len())).id_salt(("shared-kind", kind.title())).default_open(true).show(ui, |ui| {
                        for f in of {
                            row(ui, f, &mut open_there);
                        }
                    });
                }
            } else {
                for f in &list {
                    row(ui, f, &mut open_there);
                }
            }
        });
        if let Some((m, stored)) = open_there {
            self.open_on(&m, clip::Target::File(stored));
        }
    }

    /// The person asks for a link or a shared file to be opened on another machine.
    fn open_on(&mut self, machine: &str, target: clip::Target) {
        let m = self.machine();
        let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::Open, machine, &clip::open_text(&target));
        let _ = self.chat_post(l);
    }

    /// A task closed: the orders waiting on it are handed over here (it's done) or their givers told
    /// (it isn't); and if it was the last open part of a request, the request's giver is told. (What's
    /// told is said once, where the close was written.)
    fn after_done(&mut self, line: &chat::Line) {
        if let Some((id, _, _)) = chat::read_done(&line.text) {
            self.after_closed(&id, line.id.starts_with(&format!("{}-", self.machine())));
        }
    }

    /// `after_done`, for task `id`; `here`: the close was written on this machine.
    fn after_closed(&mut self, id: &str, here: bool) {
        let all = chat::tasks(&self.chat.lines);
        let (free, held) = chat::after_close(&all, id);
        // (an agent of this machine's that's down just now gets it in its inbox, as any order)
        let remembered = chat::remembered();
        let orders: Vec<chat::Line> = free.iter().filter(|t| self.agents.contains(&t.agent) || remembered.iter().any(|r| r.name == t.agent)).filter_map(|t| self.chat.lines.iter().find(|l| l.id == t.id).cloned()).collect();
        let mut told: Vec<(String, String)> = Vec::new();
        if here {
            told.extend(held.iter().map(|t| (t.from.clone(), chat::held_words(&all, id, t))));
            told.extend(chat::request_finished(&all, id).map(|(top, words)| (top.from.clone(), words)));
            // what was claimed for it is let go
            if let Some((agent, areas)) = crate::claims_files::let_go(&self.chat.lines, &all, id, chat::now()) {
                for area in if areas.is_empty() { vec![String::new()] } else { areas } {
                    let l = self.chat.line(&self.machine(), &agent, false, chat::Kind::Claim, "", &chat::claim_text(false, &area, ""));
                    let _ = self.chat_post(l);
                }
            }
        }
        for order in orders {
            let _ = self.chat_act(order, Go::Freed);
        }
        let m = self.machine();
        for (to, words) in told {
            // (a note on the closed task, as the health check's are: it reaches an agent giver's inbox;
            // said already, when the close comes in a second time)
            let note = chat::blocked_text(id, &words);
            if self.chat.lines.iter().any(|l| l.kind == chat::Kind::Blocked && l.to == to && l.text == note) {
                continue;
            }
            let l = self.chat.line(&m, "pingpong", false, chat::Kind::Blocked, &to, &note);
            let _ = self.chat_post(l);
        }
    }

    /// A line as it waits in an inbox: an answer with its question looked up
    /// ("[chat: answer from you@desk] QUESTION -> CHOICE"), anything else as it is.
    /// An agent takes what's in its inbox (`step`: only what may reach it mid-job): they're read now,
    /// marked with a Read line (pingpong's own notes, like a rename's, aren't in the chat: no tick).
    fn take_inbox(&mut self, name: &str, step: bool) -> Result<Vec<chat::Line>, String> {
        let dir = chat::inbox_dir();
        let lines = if step { chat::inbox_take_step(&dir, name) } else { chat::inbox_take(&dir, name) }.map_err(|e| format!("the inbox can't be read ({e})"))?;
        let ids: Vec<&str> = lines.iter().filter(|l| l.from != "pingpong").map(|l| l.id.as_str()).collect();
        if !ids.is_empty() {
            let m = self.machine();
            let l = self.chat.line(&m, name, false, chat::Kind::Read, "", &ids.join(" "));
            let _ = self.chat_post(l);
        }
        Ok(lines)
    }

    // Orders and addressed questions, including those forwarded by a
    // peer, meet here before the prompt, turns and program adapters split.
    fn queue_for_agent(&mut self, name: &str, original: &chat::Line, held: &chat::Line) -> std::io::Result<()> {
        let dir = chat::inbox_dir();
        if original.kind != chat::Kind::Order {
            return chat::inbox_add(&dir, name, held);
        }
        let all = chat::threads(&self.chat.lines);
        let watches = chat::watching(&dir, name);
        let (mut message, added) = crate::board::with_cards(held, &all, &watches, &chat::files_dir());
        let mut relevant = watches;
        relevant.extend(added.iter().cloned());
        message.text += &crate::board::reminder(&self.chat.lines, &all, &self.board_seen, name, &relevant);
        chat::inbox_add(&dir, name, &message)?;
        if added.is_empty() { return Ok(()); }
        for id in added {
            if let Err(e) = chat::watch(&dir, name, &id, true) {
                self.chat_note(&format!("Could not save {name}'s board watch ({e})"));
            }
        }
        self.publish_watches(name);
        Ok(())
    }

    fn as_held(&self, line: &chat::Line) -> chat::Line {
        let mut held = line.clone();
        // (what isn't a task, a report or an aside, is kept as a plain line: it waits until the agent is idle)
        held.kind = chat::held_kind(&self.chat.lines, line);
        if line.kind == chat::Kind::Answer {
            let (id, choice) = chat::read_answer(&line.text).unwrap_or_default();
            let question = self.chat.lines.iter().find(|l| l.kind == chat::Kind::Ask && l.id == id).map(|l| chat::read_ask(&l.text).0).unwrap_or_default();
            held.text = chat::answer_delivered(&line.from, &question, &choice);
        }
        held
    }

    fn store_line(&mut self, line: chat::Line) -> Result<bool, String> {
        self.chat.try_add(line).inspect_err(|e| self.chat_error = Some(e.clone()))
    }

    // A refusal after storage is local. Only failed storage should hold up a peer.
    fn receive_line(&mut self, line: &chat::Line) -> Result<(), String> {
        // A 0.17 peer can still send the request as a rename line.
        if line.kind == chat::Kind::Rename && self.agents.contains(&line.to)
            && chat::now().saturating_sub(line.time) <= chat::FRESH_SECS
            && !self.chat.lines.iter().any(|l| l.id == line.id) {
            if let Err(why) = self.chat_post(line.clone()) {
                self.chat_note(&format!("Couldn't rename {}: {why}", line.to));
                if self.chat_error.is_some() { return Err(why); }
            }
            return Ok(());
        }
        if self.store_line(line.clone())? {
            let _ = self.chat_act(line.clone(), Go::New);
        }
        Ok(())
    }

    fn chat_post(&mut self, line: chat::Line) -> Result<(), String> {
        if line.kind == chat::Kind::Rename {
            if !line.human { return Err("only you can rename an agent".into()); }
            let old = &line.to;
            let new = line.text.to_lowercase();
            if !chat::good_name(old) || !chat::good_name(&new) { return Err("invalid agent name".into()); }
            if self.chat.lines.iter().any(|l| l.id == line.id) { return Ok(()); }
            if !self.agents.contains(old) {
                // The window that owns the session logs the successful rename.
                let machine = self.far_agents().into_iter().find(|(_, a)| a == old).map(|(m, _)| m)
                    .ok_or_else(|| format!("no agent called {old} is running"))?;
                let t = self.tabs.iter_mut().find(|t| t.state == State::Connected && t.far.as_ref().is_some_and(|(m, _)| *m == machine))
                    .ok_or_else(|| format!("connect a tab to {machine} to rename {old}"))?;
                let command = far_agent_command(&format!("agent rename {old} {new} --here"), t.is_windows());
                t.ask_server(Waiting::Rename(old.clone()), |id| Cmd::Exec { id, command });
                return Ok(());
            }
            for warning in chat::rename(old, &new)? { self.chat_note(&warning); }
            std::thread::spawn(move || chat::pump(&chat::inbox_dir(), &new));
        }
        if !self.store_line(line.clone())? {
            return Ok(());
        }
        self.chat_act(line, Go::New)
    }

    /// What a line new in the chat does here. `go`: an order that waited on another task
    /// (pingpong order --after), handed over now that it's done, however long ago it was given.
    fn chat_act(&mut self, line: chat::Line, go: Go) -> Result<(), String> {
        use chat::Kind;
        let released = go != Go::New;
        self.ctx.request_repaint();
        // an agent that tags @you needs the user: a sound, and a bar across the window until it's seen
        let fresh = chat::now().saturating_sub(line.time) <= chat::FRESH_SECS;
        if fresh && !line.human && line.from != "pingpong" && matches!(line.kind, Kind::Say | Kind::Order) && chat::mentions(&line.text).iter().any(|n| n == "you") {
            self.attention = Some((line.from.clone(), line.text.clone(), Instant::now()));
            if self.cfg.settings.attention_sound {
                chat::chime();
            }
            self.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        // a new post on the board: the agents here that watch its thread hear of it at their next step
        if fresh && line.kind == Kind::Post {
            let dir = chat::inbox_dir();
            let threads = chat::threads(&self.chat.lines);
            if let Some(t) = threads.iter().find(|t| t.id == line.to) {
                let first: String = line.text.chars().take(200).collect();
                for name in chat::agents().into_iter().filter(|n| *n != line.from && chat::watching(&dir, n).contains(&t.id)) {
                    let note = chat::Line { id: format!("board-{}-{name}", line.id), time: line.time, from: "pingpong".into(), human: false, kind: Kind::Say, to: name.clone(), text: format!("[board] {} posted on #{} {}: {first}{} (the whole thread: pingpong board read {})", line.from, t.short(), t.title, if line.text.chars().count() > 200 { "..." } else { "" }, t.short()) };
                    let _ = chat::inbox_add(&dir, &name, &note);
                }
            }
        }
        // a task the person gave is blocked, or its agent has gone quiet: the same bar, with what was said
        if fresh && line.kind == Kind::Blocked && line.to.contains('@') {
            let what = chat::read_blocked(&line.text).map(|(_, why)| why).unwrap_or_default();
            let who = if line.from == "pingpong" { "pingpong".to_string() } else { format!("{} (blocked)", line.from) };
            self.attention = Some((who, what, Instant::now()));
            if self.cfg.settings.attention_sound {
                chat::chime();
            }
            self.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        // an agent asking the person: the same sound (the bar with its buttons comes from the asks still
        // open, see asks_bar, so it goes on both machines once either answers)
        if fresh && !line.human && line.kind == Kind::Ask {
            if self.cfg.settings.attention_sound {
                chat::chime();
            }
            self.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
        // (a root command never starts from a line in the chat, however it's marked: anything running as
        // the user can put lines in, through chat-sync or the other machine. Only this window's own Run
        // click (answer_ask) and the phone's root-answer, past its passphrase, call root_answered.)
        // the shared clipboard: with the setting on, the other machine's goes onto this one's own
        if line.kind == Kind::Clip {
            let ours = line.id.starts_with(&format!("{}-", self.machine()));
            if fresh && !ours && self.cfg.settings.clipboard_sync {
                if let Some(text) = self.clip_content(&line) {
                    self.clip_last = text.clone();
                    self.ctx.copy_text(text);
                }
            }
            return Ok(());
        }
        // something to open here: at once when the person wrote it on this machine; a button when an
        // agent did, or when it came from another machine (a synced line's "person" is only its word)
        if line.kind == Kind::Open {
            if fresh && line.to == self.machine() && line.human && line.id.rsplitn(3, '-').nth(2) == Some(self.machine().as_str()) {
                self.open_here(&line);
            }
            return Ok(());
        }
        // an order waits longer than the rest for a window that wasn't looking (it's handed over
        // once: the tick it gets says so); a late stop or rename is history
        // (an answer is handed over the same way)
        // (and a task's close, to whoever gave it: they learn it's finished without watching the chat)
        // (and the merge queue's lines: to the lead, and back to whoever said it was ready)
        let handed_over = matches!(line.kind, Kind::Order | Kind::Answer | Kind::Done | Kind::Blocked | Kind::Queue);
        let limit = if handed_over { chat::ORDER_FRESH_SECS } else { chat::FRESH_SECS };
        // (its agent here has had it, whatever this chat's log still knows: a replay)
        let had = handed_over && chat::good_name(&line.to) && chat::inbox_had(&chat::inbox_dir(), &line.to, &line.id);
        let handed = had || (handed_over && self.chat.lines.iter().any(|l| l.kind == Kind::Got && l.text == line.id));
        // (an order for an agent here that comes in late, its machine out of reach for hours: still
        // handed over, marked late, and its giver told; see chat::late_order)
        let late = !released && !handed && self.agents.contains(&line.to) && chat::late_order(&self.chat.lines, &line, chat::now());
        if line.kind == Kind::Done && !had && chat::now().saturating_sub(line.time) <= limit {
            self.after_done(&line);
        }
        // (a step's answer goes to the hook that waits for it, not to the agent's inbox)
        let step_answer = line.kind == Kind::Answer && chat::read_answer(&line.text).is_some_and(|(id, _)| self.chat.lines.iter().any(|l| l.id == id && chat::is_step_ask(l)));
        if (line.kind == Kind::Model && !line.human) || matches!(line.kind, Kind::Say | Kind::Board | Kind::Got | Kind::Read | Kind::Lead | Kind::Ask | Kind::Category | Kind::Topic | Kind::Post | Kind::Mark | Kind::Edit | Kind::File | Kind::Claim | Kind::Remind | Kind::Every) || handed || step_answer || (chat::now().saturating_sub(line.time) > limit && !late && !released) {
            return Ok(());
        }
        let from_here = line.id.starts_with(&format!("{}-", self.machine()));
        // agents' limits: worked out the same on both machines, said once (where it was written)
        let why = if line.human || self.chat.may_stop_all(&line) {
            None
        } else if !matches!(line.kind, Kind::Order | Kind::Done | Kind::Blocked | Kind::Queue) {
            Some(format!("only you can stop, end or rename an agent (and the lead stop all): {}'s {} did nothing", line.from, line.shown()))
        } else if matches!(line.kind, Kind::Done | Kind::Blocked | Kind::Queue) {
            None // (closing a task, saying it's stuck or ready to merge, isn't an order: it goes through even with agents' orders turned off)
        } else if !self.cfg.settings.agent_orders {
            Some(format!("orders between agents are turned off in Settings: {}'s wasn't passed on", line.from))
        } else {
            self.chat.refused(&line)
        };
        if let Some(why) = why {
            if from_here {
                self.chat_note(&why);
            }
            return Err(why);
        }
        // an order that waits on another task (order --after) is listed, and handed over once that one is done
        if line.kind == Kind::Order && !released && chat::after_of(&line.text).is_some() && chat::tasks(&self.chat.lines).iter().any(|t| t.id == line.id && matches!(t.state, chat::TaskState::Waiting(..))) {
            return Ok(());
        }
        // (a task given by the person is closed to the person: no agent to tell, and nothing to say)
        let to_person = (matches!(line.kind, Kind::Done | Kind::Blocked | Kind::Queue) && line.to.contains('@')) || (line.kind == Kind::Queue && line.to.is_empty());
        // an agent this machine started, whose session is down just now (it died, or was ended by
        // hand): what's for it waits in its inbox, and reaches it when it's started again
        let asleep = handed_over && line.to != "all" && !self.agents.contains(&line.to) && !self.far_agents().iter().any(|(_, a)| *a == line.to) && chat::remembered().iter().any(|r| r.name == line.to);
        if asleep {
            let held = self.as_held(&line);
            match self.queue_for_agent(&line.to, &line, &held) {
                Ok(()) => {
                    if from_here {
                        self.chat_note(&format!("{} isn't running just now: this waits in its inbox, and reaches it when it's started again", line.to));
                    }
                }
                Err(e) => self.chat_note(&format!("{}'s inbox can't be written ({e}): nothing was kept for it", line.to)),
            }
            return Ok(());
        }
        if from_here && !to_person && line.from != "pingpong" && line.to != "all" && !self.agents.contains(&line.to) && !self.far_agents().iter().any(|(_, a)| *a == line.to) {
            let all: Vec<String> = self.agents.iter().cloned().chain(self.far_agents().into_iter().map(|(m, a)| format!("{a} (on {m})"))).collect();
            self.chat_note(&format!("there's no agent called {}: nothing was done. {}", line.to, if all.is_empty() { "No agents are running.".to_string() } else { format!("Running: {}", all.join(", ")) }));
        }
        // (one that a message to all also names has a line of its own from it: see chat_say)
        let named = if line.kind == Kind::Order && line.to == "all" { chat::mentions(&line.text) } else { Vec::new() };
        let targets: Vec<String> = self.agents.iter().filter(|a| (line.to == "all" || **a == line.to) && **a != line.from && !named.contains(a)).cloned().collect();
        // a stop to all: each machine stops its own; the one it was written on says who, once
        if line.kind == Kind::Stop && line.to == "all" && from_here {
            let far = self.far_agents().into_iter().filter(|(_, a)| *a != line.from).map(|(m, a)| format!("{a} (on {m})"));
            self.chat_note(&chat::stopped_all(&line.from, &targets.iter().cloned().chain(far).collect::<Vec<_>>()));
        }
        // over what this machine may run at once, or short of memory: it waits (see schedule_tick)
        if line.kind == Kind::Order && line.to != "all" && !targets.is_empty() {
            if go != Go::Slot && !chat::is_urgent(&line) && self.held_back(&line) {
                return Ok(());
            }
            self.starting.handed(&line.to, chat::now());
        }
        // the one who gave the order sees that it arrived
        if handed_over && !targets.is_empty() {
            let m = self.machine();
            let got = self.chat.line(&m, "pingpong", false, Kind::Got, &targets.join(", "), &line.id);
            let _ = self.store_line(got);
        }
        // an order (or an answer) goes into each agent's inbox first, so it can't be lost or typed into
        // a dialog; what's due is typed once the agent's prompt is ready (see chat::pump)
        if handed_over {
            let mut held = self.as_held(&line);
            if late {
                let (typed, told) = chat::late_words(&line, chat::now());
                held.text = format!("{typed} {}", held.text);
                if line.from.contains('@') {
                    self.chat_note(&told);
                } else {
                    let m = self.machine();
                    // (posted like the health check's notes: it reaches the giver on whichever machine it runs)
                    let note = self.chat.line(&m, "pingpong", false, Kind::Blocked, &line.from, &chat::blocked_text(&line.id, &told));
                    let _ = self.chat_post(note);
                }
            }
            for name in &targets {
                // (a program, like the chatbot, isn't told that tasks closed or merged: it would only answer, and loop)
                if matches!(line.kind, Kind::Done | Kind::Blocked | Kind::Queue) && chat::is_program(&self.chat.lines, name) {
                    continue;
                }
                if let Err(e) = self.queue_for_agent(name, &line, &held) {
                    self.chat_note(&format!("{name}'s inbox can't be written ({e}): the {} wasn't handed over", match line.kind { Kind::Answer => "answer", Kind::Done => "news that a task was closed", Kind::Blocked => "news that a task is stuck", Kind::Queue => "merge queue's news", _ => "order" }));
                }
            }
        }
        // a renamed agent keeps the model it said it runs on
        if line.kind == Kind::Rename {
            let model = self.chat.lines.iter().rev().find(|l| l.kind == Kind::Model && l.from == line.to).map(|l| l.text.clone());
            if let (Some(model), false) = (model, targets.is_empty()) {
                let m = self.machine();
                let new = line.text.to_lowercase();
                let l = self.chat.line(&m, &new, false, Kind::Model, &new, &model);
                let _ = self.store_line(l);
            }
        }
        if line.kind == Kind::Rename {
            if let Some(name) = self.agents.iter_mut().find(|n| **n == line.to) { *name = line.text.to_lowercase(); }
            return Ok(());
        }
        for name in targets {
            let (kind, model, switched) = (line.kind, line.text.clone(), self.model_tx.clone());
            // (tmux is asked on a thread of its own: the window doesn't wait for it)
            std::thread::spawn(move || {
                let _ = match kind {
                    Kind::Order | Kind::Answer | Kind::Done | Kind::Blocked | Kind::Queue => {
                        chat::pump(&chat::inbox_dir(), &name);
                        Ok(())
                    }
                    Kind::Stop => adapter::of(&name).stop(&name),
                    Kind::Kill => adapter::of(&name).kill(&name).map(|_| chat::forget(&name)),
                    Kind::Rename => Ok(()),
                    Kind::Model => {
                        let _ = switched.send((name.clone(), adapter::of(&name).set_model(&name, &model).map_err(|why| format!("{name}'s model wasn't switched: {why}"))));
                        Ok(())
                    }
                    Kind::Clip | Kind::Open | Kind::Say | Kind::Board | Kind::Got | Kind::Read | Kind::Lead | Kind::Ask | Kind::Category | Kind::Topic | Kind::Post | Kind::Mark | Kind::Edit | Kind::File | Kind::Claim | Kind::Remind | Kind::Every => Ok(()),
                };
            });
        }
        Ok(())
    }

    /// An order as schedule.rs weighs it.
    fn want(&self, line: &chat::Line) -> schedule::Want {
        schedule::Want { id: line.id.clone(), to: line.to.clone(), provider: self.provider_of(&line.to), priority: schedule::Priority::of(&line.text), time: line.time }
    }

    /// Whose model an agent runs on, where that's known (looked up only when a limit counts it).
    fn provider_of(&self, name: &str) -> Option<String> {
        if self.cfg.settings.provider_most == 0 { None } else { crate::caps::of(&self.chat.lines, name).provider.value }
    }

    /// What this machine has room for now.
    fn room(&mut self) -> schedule::Room {
        let mut names = self.working();
        let starting = self.starting.still(&self.busy, chat::now());
        names.extend(starting.into_iter().filter(|n| !self.busy.contains(n)));
        let s = &self.cfg.settings;
        let working = names.into_iter().map(|name| schedule::AtWork { provider: self.provider_of(&name), here: self.agents.contains(&name), name }).collect();
        schedule::Room { working, per_machine: s.working_most, per_provider: s.provider_most, free_mb: if s.headroom_mb > 0 { schedule::free_mb() } else { None }, headroom_mb: s.headroom_mb }
    }

    /// The orders waiting for a slot here, to the names their agents go by now, and what was said of why.
    fn queued_here(&self) -> Vec<(chat::Line, String)> {
        let queued = schedule::queued(&self.chat.lines);
        if queued.is_empty() {
            return Vec::new();
        }
        queued.into_iter().map(|(l, why)| (chat::Line { to: chat::current_name(&self.chat.lines, &l.to, l.time), ..l.clone() }, why.to_string())).filter(|(l, _)| self.agents.contains(&l.to)).collect()
    }

    /// Whether an order just come must wait, behind those that wait already; marked so when it must.
    fn held_back(&mut self, line: &chat::Line) -> bool {
        let mut wants: Vec<schedule::Want> = self.queued_here().iter().filter(|(l, _)| l.id != line.id).map(|(l, _)| self.want(l)).collect();
        wants.push(self.want(line));
        let room = self.room();
        let free = room.free_mb;
        let why = schedule::decide(wants, room).into_iter().find(|(id, _)| *id == line.id).and_then(|(_, why)| why);
        if let Some(why) = &why {
            self.mark_queued(line, why, free);
        }
        why.is_some()
    }

    /// Notes in the chat's log that an order waits and why; the first time it's for memory, the chat says so.
    fn mark_queued(&mut self, line: &chat::Line, why: &schedule::Why, free: Option<u64>) {
        let m = self.machine();
        if let (schedule::Why::Memory(keep), false) = (why, schedule::told_of_memory(&self.chat.lines, &line.id)) {
            self.chat_note(&format!("{}'s order for {} waits: {m} has {} MB of memory free, and {keep} MB is to stay free (Settings > Chat and agents). It's handed over once there's room; an urgent one (!@{} TEXT) doesn't wait", line.from, line.to, free.unwrap_or(0), line.to));
        }
        let mark = self.chat.line(&m, "pingpong", false, chat::Kind::Got, "", &schedule::mark_text(&line.id, why));
        let _ = self.store_line(mark);
    }

    /// Hands over the orders there's a slot for now, and keeps up why the others wait.
    fn schedule_tick(&mut self) {
        let queued = self.queued_here();
        if queued.is_empty() {
            return;
        }
        let wants = queued.iter().map(|(l, _)| self.want(l)).collect();
        let room = self.room();
        let free = room.free_mb;
        for (id, why) in schedule::decide(wants, room) {
            let Some((line, said)) = queued.iter().find(|(l, _)| l.id == id) else { continue };
            match why {
                None => {
                    let _ = self.chat_act(line.clone(), Go::Slot);
                }
                Some(why) if why.words() != *said => self.mark_queued(line, &why, free),
                Some(_) => {}
            }
        }
    }

    /// `pingpong order any --needs ...`: the least busy running agent that can, but for the one asking.
    fn pick_agent(&mut self, needs: &str, from: &str) -> Result<String, String> {
        let needs = schedule::read_needs(needs)?;
        let working = self.room().working;
        let tasks = chat::tasks(&self.chat.lines);
        let all: Vec<schedule::Candidate> = self.running_names().into_iter().filter(|n| n != from).map(|name| schedule::Candidate {
            caps: crate::caps::of(&self.chat.lines, &name),
            working: working.iter().any(|a| a.name == name),
            open: tasks.iter().filter(|t| t.agent == name && t.state.open()).count(),
            name,
        }).collect();
        schedule::pick(&all, &needs).map(str::to_string).ok_or_else(|| format!("no running agent is known to have all of {}: nothing was sent. pingpong caps says what's known of each", needs.join(", ")))
    }

    /// What's been read on the board, saved.
    fn board_seen_save(&mut self) {
        let _ = std::fs::write(config::path().with_file_name("board-seen"), chat::write_seen(&self.board_seen));
    }

    /// A post on the board from here: a reply (to: the thread's id), or a new thread (to: its category,
    /// title given). A long one goes in a shared file, the board keeping its first sentence.
    fn board_write(&mut self, who: &str, human: bool, kind: chat::Kind, to: &str, title: &str, text: &str) -> Result<String, String> {
        let m = self.machine();
        let mut body = text.trim().to_string();
        if body.is_empty() && kind == chat::Kind::Post {
            return Err("there's no text".into());
        }
        if title.chars().count() > chat::TITLE_MAX {
            return Err(format!("a thread's title is {} characters at most", chat::TITLE_MAX));
        }
        if body.chars().count() > chat::POST_MAX {
            let (stored, _) = chat::store_text(&chat::files_dir(), "post.md", &body)?;
            body = chat::report_text("", &body, &stored);
        }
        let text = if kind == chat::Kind::Topic { chat::topic_text(title, &body) } else { body };
        let l = self.chat.line(&m, who, human, kind, to, &text);
        let id = l.id.clone();
        self.chat_post(l)?;
        Ok(id)
    }

    /// The box to reply in a thread (under its card), or a note that it's closed.
    fn reply_box(ui: &mut egui::Ui, t: &chat::Thread, reply: &mut String, send: &mut bool) {
        ui.add_space(4.0);
        if t.closed {
            ui.label(RichText::new("Closed: no more replies (Open lets them in again)").small().weak());
        } else {
            { let r = ui.add(egui::TextEdit::multiline(reply).id_salt(("reply", &t.id)).desired_width(f32::INFINITY).desired_rows(2).hint_text("A reply")); inset(ui, r) };
            *send |= btn(ui, "Reply").clicked();
        }
        ui.separator();
        ui.add_space(4.0);
    }

    /// The board: categories holding threads (pinned first, then the newest activity), a thread's posts
    /// when it's open, a box to reply and one to start a thread. Shown as the chat panel's second tab.
    fn board_ui(&mut self, ui: &mut egui::Ui) {
        let m = self.machine();
        let me = format!("you@{m}");
        let reader = "you".to_string();
        let all = chat::threads(&self.chat.lines);
        let now = chat::now();
        // a delete asks once
        if let Some((question, what)) = self.board_confirm.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(question).color(WARN()));
                if btn(ui, "Delete").clicked() {
                    let (to, text) = match &what {
                        BoardDelete::Post(id) | BoardDelete::Thread(id) => (id.clone(), "delete"),
                    };
                    let l = self.chat.line(&m, &me, true, chat::Kind::Mark, &to, text);
                    let _ = self.chat_post(l);
                    if matches!(what, BoardDelete::Thread(ref id) if self.board_open.as_ref() == Some(id)) {
                        self.board_open = None;
                    }
                    self.board_confirm = None;
                }
                if btn(ui, "Keep it").clicked() {
                    self.board_confirm = None;
                }
            });
            ui.separator();
        }
        // a thread or category being renamed
        if let Some((thread, key, mut name)) = self.board_rename.take() {
            let mut keep = true;
            ui.horizontal(|ui| {
                ui.label(if thread { "Rename the thread:" } else { "Rename the category:" });
                let r = { let r = ui.add(egui::TextEdit::singleline(&mut name).desired_width(200.0)); inset(ui, r) };
                if btn(ui, "Rename").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    let name = chat::category_name(&name);
                    if !name.is_empty() {
                        let l = if thread { self.chat.line(&m, &me, true, chat::Kind::Mark, &key, &format!("rename\n{name}")) } else { self.chat.line(&m, &me, true, chat::Kind::Category, "rename", &chat::category_rename_text(&key, &name)) };
                        let _ = self.chat_post(l);
                    }
                    keep = false;
                }
                if btn(ui, "Cancel").clicked() {
                    keep = false;
                }
            });
            if keep {
                self.board_rename = Some((thread, key, name));
            }
        }
        // a thread, open
        if let Some(id) = self.board_open.clone() {
            let Some(t) = all.iter().find(|t| t.id == id).cloned() else {
                self.board_open = None;
                return;
            };
            if self.board_seen.get(&(reader.clone(), t.id.clone())) != Some(&t.posts.len()) {
                self.board_seen.insert((reader.clone(), t.id.clone()), t.posts.len());
                self.board_seen_save();
            }
            let mut mark = None;
            ui.horizontal_wrapped(|ui| {
                if btn(ui, "< Board").clicked() {
                    self.board_open = None;
                }
                ui.label(RichText::new(&t.title).strong());
                ui.label(RichText::new(format!("in {}  #{}", t.category, t.short())).small().weak()).on_hover_text("Agents name a thread by its #name: pingpong board read #name");
                if small_btn(ui, if t.pinned { "Unpin" } else { "Pin" }).on_hover_text("Pinned threads come first in their category").clicked() {
                    mark = Some(if t.pinned { "unpin" } else { "pin" });
                }
                if small_btn(ui, if t.closed { "Open" } else { "Close" }).on_hover_text("A closed thread takes no more replies").clicked() {
                    mark = Some(if t.closed { "open" } else { "close" });
                }
                // replies newest first (the default) or oldest first, remembered
                let newest = self.cfg.settings.board_newest_first;
                if small_btn(ui, if newest { "Newest first" } else { "Oldest first" }).on_hover_text("The order of the replies under the card (and of the threads in the list): click to turn it round").clicked() {
                    self.cfg.settings.board_newest_first = !newest;
                    self.save();
                }
                // every post open, or every post folded to its one line
                for (label, open) in [("Expand all", true), ("Collapse all", false)] {
                    if small_btn(ui, label).clicked() {
                        let folds = self.board_folds.entry(t.id.clone()).or_default();
                        for p in &t.posts {
                            folds.insert(p.id.clone(), open);
                        }
                    }
                }
            });
            if let Some(what) = mark {
                let l = self.chat.line(&m, &me, true, chat::Kind::Mark, &t.id, what);
                let _ = self.chat_post(l);
            }
            // the thread it's under, and the threads under it: a click opens one
            let refs: Vec<&chat::Thread> = all.iter().collect();
            let kids = chat::children(&refs, &t.id);
            let parent = t.parent.as_ref().and_then(|p| all.iter().find(|o| &o.id == p));
            let mut go = None;
            if parent.is_some() || !kids.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    if let Some(p) = parent {
                        ui.label(RichText::new("under").small().weak());
                        if ui.add(egui::Label::new(RichText::new(&p.title).small().color(accent())).sense(egui::Sense::click())).on_hover_text(format!("#{}: open it", p.short())).clicked() {
                            go = Some(p.id.clone());
                        }
                    }
                    if !kids.is_empty() {
                        ui.label(RichText::new(format!("{}{} under it:", if parent.is_some() { "  ·  " } else { "" }, kids.len())).small().weak());
                        for k in &kids {
                            if ui.add(egui::Label::new(RichText::new(&k.title).small().color(accent())).sense(egui::Sense::click())).on_hover_text(format!("#{}: open it", k.short())).clicked() {
                                go = Some(k.id.clone());
                            }
                        }
                    }
                });
            }
            if go.is_some() {
                self.board_open = go;
                return;
            }
            ui.separator();
            let mut send = false;
            let newest = self.cfg.settings.board_newest_first;
            let mut save = None;
            egui::ScrollArea::vertical().id_salt("thread-scroll").auto_shrink([false, false]).stick_to_bottom(!newest).show(ui, |ui| {
                let ordered = chat::posts_in_order(&t, newest);
                let count = ordered.len();
                for (i, p) in ordered.into_iter().enumerate() {
                    // the reply box sits under the card (with replies newest first, a new one appears
                    // right below it)
                    if i == 1 {
                        Self::reply_box(ui, &t, self.board_reply.entry(t.id.clone()).or_default(), &mut send);
                    }
                    // a post folds to one line (author, time, the start of its text); a click on that line
                    // opens or folds it (one being edited stays open)
                    let editing = self.board_edit.as_ref().is_some_and(|(id, _)| *id == p.id);
                    let open = editing || chat::post_open(&t, &p.id, self.board_folds.get(&t.id).unwrap_or(&HashMap::new()));
                    let head = ui.horizontal(|ui| {
                        fold_marker(ui, open);
                        ui.label(RichText::new(&p.from).strong());
                        ui.label(RichText::new(format!("{} ago", chat::age(now.saturating_sub(p.time)))).small().weak());
                        if let Some(at) = p.edited {
                            ui.label(RichText::new(format!("edited {} ago", chat::age(now.saturating_sub(at)))).small().italics().weak());
                        }
                        if !open {
                            ui.add(egui::Label::new(RichText::new(chat::post_preview(&p.text, 90)).weak()).truncate());
                        }
                    });
                    if !editing && head.response.interact(egui::Sense::click()).on_hover_text(if open { "Fold it to one line" } else { "Open it" }).clicked() {
                        self.board_folds.entry(t.id.clone()).or_default().insert(p.id.clone(), !open);
                    }
                    if !open {
                        ui.add_space(2.0);
                        continue;
                    }
                    // being edited: a box in its place
                    if let Some((id, text)) = self.board_edit.as_mut().filter(|(id, _)| *id == p.id) {
                        { let r = ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY).desired_rows(3)); inset(ui, r) };
                        ui.horizontal(|ui| {
                            if btn(ui, "Save").clicked() {
                                save = Some((id.clone(), text.clone()));
                            }
                            if btn(ui, "Cancel").clicked() {
                                save = Some((String::new(), String::new()));
                            }
                        });
                        ui.add_space(6.0);
                        continue;
                    }
                    let r = ui.add(egui::Label::new(chat::with_paths(&p.text, &chat::files_dir(), false)).wrap().sense(egui::Sense::click()));
                    r.context_menu(|ui| {
                        if btn(ui, "Copy text").clicked() {
                            ui.ctx().copy_text(p.text.clone());
                            ui.close();
                        }
                        if ui.add_enabled_ui(!t.closed, |ui| gel_button(ui, egui::Button::new("Quote in reply"), false, false)).inner.clicked() {
                            self.board_reply.entry(t.id.clone()).or_default().push_str(&chat::quoted(&p.from, &p.text));
                            ui.close();
                        }
                        if btn(ui, "Edit").clicked() {
                            self.board_edit = Some((p.id.clone(), p.text.clone()));
                            ui.close();
                        }
                        if btn(ui, "Delete").clicked() {
                            self.board_confirm = Some(if p.id == t.id { (format!("Delete the whole thread \"{}\"?", t.title), BoardDelete::Thread(t.id.clone())) } else { (format!("Delete this post by {}?", p.from), BoardDelete::Post(p.id.clone())) });
                            ui.close();
                        }
                    });
                    ui.add_space(6.0);
                }
                if count == 1 {
                    Self::reply_box(ui, &t, self.board_reply.entry(t.id.clone()).or_default(), &mut send);
                }
            });
            if let Some((id, text)) = save {
                if !id.is_empty() && !text.trim().is_empty() {
                    let l = self.chat.line(&m, &me, true, chat::Kind::Edit, &id, text.trim());
                    let _ = self.chat_post(l);
                }
                self.board_edit = None;
            }
            if send && self.board_reply.get(&t.id).is_some_and(|draft| !draft.trim().is_empty()) {
                let text = self.board_reply.remove(&t.id).unwrap();
                if let Err(e) = self.board_write(&me, true, chat::Kind::Post, &t.id, "", &text) {
                    self.chat_error = Some(e);
                    self.board_reply.insert(t.id.clone(), text);
                }
            }
            return;
        }
        // a search (Ctrl+F): the threads with a match in their title or a post, in every category
        if let Some(f) = self.find.as_mut().filter(|f| f.board && !f.query.trim().is_empty()) {
            let found = chat::search_threads(&all, &f.query);
            let (at, scroll) = (f.at % found.len().max(1), std::mem::take(&mut f.scroll));
            let mut open = None;
            egui::ScrollArea::vertical().id_salt("board-search").auto_shrink([false, false]).show(ui, |ui| {
                for (k, (i, posts)) in found.iter().enumerate() {
                    let t = &all[*i];
                    let r = ui.add(egui::Label::new(format!("{}  ({}, {} matching post{})", t.title, t.category, posts, if *posts == 1 { "" } else { "s" })).sense(egui::Sense::click())).on_hover_text(format!("#{}: open it", t.short()));
                    if k == at {
                        ui.painter().rect_stroke(r.rect.expand(2.0), 3.0, egui::Stroke::new(1.5, WARN()), egui::StrokeKind::Outside);
                        if scroll {
                            r.scroll_to_me(Some(egui::Align::Center));
                        }
                    }
                    if r.clicked() {
                        open = Some(t.id.clone());
                    }
                }
            });
            if let Some(id) = open {
                self.board_open = Some(id);
                self.find = None;
            }
            return;
        }
        // the categories and their threads
        ui.horizontal(|ui| {
            if btn(ui, "New thread").clicked() && self.board_new.is_none() {
                self.board_new = Some(("General".into(), String::new(), String::new()));
            }
            // (a new category is rare: its field shows only when asked for)
            if self.board_category_open {
                let r = { let r = ui.add(egui::TextEdit::singleline(&mut self.board_new_category).desired_width(120.0).hint_text("the category's name")); inset(ui, r) };
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (small_btn(ui, "Add").clicked() || enter) && !chat::category_name(&self.board_new_category).is_empty() {
                    let name = chat::category_name(&std::mem::take(&mut self.board_new_category));
                    let l = self.chat.line(&m, &me, true, chat::Kind::Category, "", &name);
                    let _ = self.chat_post(l);
                    self.board_category_open = false;
                }
                if small_btn(ui, "Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    self.board_new_category.clear();
                    self.board_category_open = false;
                }
            } else if small_btn(ui, "+ Category").on_hover_text("Add a category to the board").clicked() {
                self.board_category_open = true;
            }
        });
        let cats = chat::categories(&self.chat.lines);
        if let Some((mut cat, mut title, mut text)) = self.board_new.take() {
            let mut keep = true;
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("new-thread-category").selected_text(&cat).show_ui(ui, |ui| {
                        for c in &cats {
                            ui.selectable_value(&mut cat, c.clone(), c);
                        }
                    });
                    { let r = ui.add(egui::TextEdit::singleline(&mut title).desired_width(f32::INFINITY).hint_text("Title")); inset(ui, r) };
                });
                { let r = ui.add(egui::TextEdit::multiline(&mut text).desired_width(f32::INFINITY).desired_rows(4).hint_text("The first post")); inset(ui, r) };
                ui.horizontal(|ui| {
                    if ui.add_enabled_ui(!title.trim().is_empty(), |ui| gel_button(ui, egui::Button::new("Start it"), false, false)).inner.clicked() {
                        match self.board_write(&me, true, chat::Kind::Topic, &cat, &title, &text) {
                            Ok(id) => {
                                keep = false;
                                self.board_open = Some(id);
                            }
                            Err(e) => self.chat_error = Some(e),
                        }
                    }
                    if btn(ui, "Cancel").clicked() {
                        keep = false;
                    }
                });
            });
            if keep {
                self.board_new = Some((cat, title, text));
            }
        }
        let mut open = None;
        // what a right-click menu asked for: a Mark (to, text), or a Category line (to, text)
        let mut mark: Option<(String, String)> = None;
        let mut category: Option<(String, String)> = None;
        egui::ScrollArea::vertical().id_salt("board-scroll").auto_shrink([false, false]).show(ui, |ui| {
            for cat in &cats {
                // (the categories stay in their fixed order; within each, the threads by activity, as switched)
                let mine: Vec<&chat::Thread> = chat::threads_in_order(&all, self.cfg.settings.board_newest_first).into_iter().filter(|t| &t.category == cat).collect();
                let unread: usize = mine.iter().map(|t| chat::unread_posts(t, self.board_seen.get(&(reader.clone(), t.id.clone())).copied().unwrap_or(0), &me)).sum();
                let head = if unread > 0 { format!("{cat}  ({unread} new)") } else { cat.clone() };
                let shown = egui::CollapsingHeader::new(RichText::new(head).color(accent())).id_salt(("cat", cat.as_str())).default_open(true).show(ui, |ui| {
                    // Tasks: the list drawn from the chat (each order to an agent), then any threads
                    if cat == "Tasks" {
                        let running = self.running_names();
                        let (list, old) = chat::board_tasks(&self.chat.lines, now, Some(&running));
                        if list.is_empty() && old.is_empty() && mine.is_empty() {
                            ui.label(RichText::new("no open tasks").small().weak());
                        }
                        // (each agent's newest open task and what's recent; older open ones fold under a count)
                        let (list, older) = chat::tasks_folded(&list, now);
                        let task_line = |ui: &mut egui::Ui, t: &chat::Task| {
                            let rich = RichText::new(format!("{}  from {}, {} ago, {}", t.agent, t.from, chat::age(now.saturating_sub(t.time)), if matches!(t.state, chat::TaskState::Given) { "given" } else { "taken" })).small().weak();
                            if ui.add(egui::Label::new(rich).sense(egui::Sense::click()).truncate()).on_hover_text(format!("{}\n\n{}\n\nClick: its whole story", t.text, t.id)).clicked() {
                                ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("task-story"), t.id.clone()));
                            }
                        };
                        // (a part an agent handed on sits under the task it was on)
                        let all = chat::tasks(&self.chat.lines);
                        for (depth, t) in chat::as_trees(&list) {
                            let (word, colour) = match &t.state {
                                chat::TaskState::Given => ("given".to_string(), None),
                                chat::TaskState::Taken => ("taken".to_string(), None),
                                chat::TaskState::Blocked(why, _) => (format!("blocked: {why}"), Some(WARN())),
                                chat::TaskState::Done(summary, _) => (format!("done: {summary}"), Some(GOOD())),
                                chat::TaskState::Failed(why, _) => (format!("failed: {why}"), Some(WARN())),
                                chat::TaskState::Waiting(on) => (format!("waiting on {on}"), None),
                                chat::TaskState::Queued(why) => (format!("queued: {why}"), None),
                            };
                            let waiting = match chat::parts_open(&all, t) {
                                0 => String::new(),
                                n => format!(" ({n} part{} open)", if n == 1 { "" } else { "s" }),
                            };
                            let rich = RichText::new(format!("{}{}  from {}, {} ago, {word}{waiting}", if depth > 0 { "└ " } else { "" }, t.agent, t.from, chat::age(now.saturating_sub(t.time)))).small();
                            let part_of = chat::request_of(&all, &t.id).filter(|r| r.id != t.id).map(|r| format!("\n\npart of {}'s request {} (pingpong tasks --request {})", r.agent, r.id, r.id)).unwrap_or_default();
                            ui.horizontal(|ui| {
                                ui.add_space(14.0 * depth as f32);
                                if ui.add(egui::Label::new(match colour { Some(c) => rich.color(c), None => rich }).sense(egui::Sense::click()).truncate()).on_hover_text(format!("{}\n\n{}{part_of}\n\nClick: its whole story", t.text, t.id)).clicked() {
                                    ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique("task-story"), t.id.clone()));
                                }
                            });
                        }
                        // the story of the task clicked (pingpong task ID), until its window is closed
                        if let Some(id) = ui.ctx().data(|d| d.get_temp::<String>(egui::Id::unique("task-story"))) {
                            let mut shown = true;
                            let story = chat::task_story_shown(&self.chat.lines, &id, false).unwrap_or_else(|e| e);
                            egui::Window::new(format!("Task {id}")).id(egui::Id::unique("task-story-window")).open(&mut shown).default_size([640.0, 420.0]).show(ui.ctx(), |ui| {
                                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                                    ui.add(egui::Label::new(RichText::new(story).monospace().small()).wrap());
                                });
                            });
                            if !shown {
                                ui.ctx().data_mut(|d| d.remove::<String>(egui::Id::unique("task-story")));
                            }
                        }
                        if !older.is_empty() {
                            egui::CollapsingHeader::new(RichText::new(format!("{} older open task{}", older.len(), if older.len() == 1 { "" } else { "s" })).small().weak())
                                .id_salt("older-tasks")
                                .default_open(false)
                                .show(ui, |ui| {
                                    for t in older.iter().rev() {
                                        task_line(ui, t);
                                    }
                                })
                                .header_response
                                .on_hover_text("Open tasks over an hour old that aren't their agent's newest: often a tag that was answered but never closed with pingpong done");
                        }
                        // stale ones at the bottom: open for over 12 hours without a word from their agent
                        for (line, t) in chat::stale_shown(&old, now).into_iter().zip(old.iter().map(Some).chain(std::iter::repeat(None))) {
                            let label = ui.add(egui::Label::new(RichText::new(line).small().weak()).truncate());
                            if let Some(t) = t {
                                label.on_hover_text(format!("{}\n\n{}\n\nAbandoned: open for over 12 hours without a word from {}. Probably finished or dropped: close it (pingpong done ID) or hand it on.", t.text, t.id, t.agent));
                            }
                        }
                    } else if mine.is_empty() {
                        // (an empty category says what goes in it and offers the step: NN/g, empty states)
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("No threads yet.").small());
                            if small_btn(ui, "New thread here").clicked() && self.board_new.is_none() {
                                self.board_new = Some((cat.clone(), String::new(), String::new()));
                            }
                        });
                    }
                    // (a thread under another sits under it, folded until its parent's marker is clicked)
                    let tree = chat::as_tree(&mine);
                    let mut shown_at: Vec<bool> = Vec::new();
                    for (t, depth) in tree {
                        // shown when every thread above it is unfolded
                        shown_at.truncate(depth);
                        if shown_at.iter().any(|open| !open) {
                            shown_at.push(false);
                            continue;
                        }
                        let kids = chat::children(&mine, &t.id).len();
                        let unfolded = self.board_branches.contains(&t.id);
                        shown_at.push(unfolded);
                        let n = chat::unread_posts(t, self.board_seen.get(&(reader.clone(), t.id.clone())).copied().unwrap_or(0), &me);
                        ui.horizontal(|ui| {
                            ui.add_space(depth as f32 * 16.0);
                            if kids > 0 {
                                if fold_toggle(ui, unfolded).on_hover_text(if unfolded { "Fold away the threads under it" } else { "Show the threads under it" }).clicked() {
                                    if unfolded {
                                        self.board_branches.remove(&t.id);
                                    } else {
                                        self.board_branches.insert(t.id.clone());
                                    }
                                }
                            }
                            let title = format!("{}{}{}", if t.pinned { "📌 " } else { "" }, t.title, if t.closed { "  (closed)" } else { "" });
                            let rich = if n > 0 { RichText::new(title).strong() } else { RichText::new(title) };
                            let r = ui.add(egui::Label::new(rich).sense(egui::Sense::click()).truncate()).on_hover_text(format!("#{}: open it (right-click: more)", t.short()));
                            if r.clicked() {
                                open = Some(t.id.clone());
                            }
                            r.context_menu(|ui| {
                                if btn(ui, "Open").clicked() {
                                    open = Some(t.id.clone());
                                    ui.close();
                                }
                                if btn(ui, "Rename").clicked() {
                                    self.board_rename = Some((true, t.id.clone(), t.title.clone()));
                                    ui.close();
                                }
                                if btn(ui, if t.pinned { "Unpin" } else { "Pin" }).clicked() {
                                    mark = Some((t.id.clone(), if t.pinned { "unpin" } else { "pin" }.to_string()));
                                    ui.close();
                                }
                                if btn(ui, if t.closed { "Reopen" } else { "Close" }).clicked() {
                                    mark = Some((t.id.clone(), if t.closed { "open" } else { "close" }.to_string()));
                                    ui.close();
                                }
                                if t.parent.is_none() {
                                    ui.menu_button("Move to", |ui| {
                                        for c in cats.iter().filter(|c| **c != t.category) {
                                            if btn(ui, c).clicked() {
                                                mark = Some((t.id.clone(), format!("move\n{c}")));
                                                ui.close();
                                            }
                                        }
                                    });
                                }
                                // under another thread of its category (not itself, nor one under it), or back on top
                                let parents: Vec<&chat::Thread> = mine.iter().filter(|o| o.id != t.id && !chat::is_under(&all, &o.id, &t.id) && t.parent.as_deref() != Some(o.id.as_str())).copied().collect();
                                ui.add_enabled_ui(!parents.is_empty(), |ui| {
                                    ui.menu_button("Put under", |ui| {
                                        for o in parents {
                                            if btn(ui, &o.title).clicked() {
                                                mark = Some((t.id.clone(), format!("under\n{}", o.id)));
                                                ui.close();
                                            }
                                        }
                                    });
                                });
                                if t.parent.is_some() && btn(ui, "Back on top").clicked() {
                                    mark = Some((t.id.clone(), "under".to_string()));
                                    ui.close();
                                }
                                if btn(ui, "Delete").clicked() {
                                    self.board_confirm = Some((format!("Delete the whole thread \"{}\"?", t.title), BoardDelete::Thread(t.id.clone())));
                                    ui.close();
                                }
                            });
                            if n > 0 {
                                ui.label(RichText::new(format!("● {n}")).small().color(WARN())).on_hover_text("new posts");
                            }
                            let under = chat::under_count(&all, &t.id);
                            ui.label(RichText::new(format!("{}, {} post{}, {} ago{}", t.author, t.posts.len(), if t.posts.len() == 1 { "" } else { "s" }, chat::age(now.saturating_sub(t.last())), if under > 0 { format!(", {under} under it") } else { String::new() })).small().weak());
                        });
                    }
                });
                // a category's menu: a new thread there, a new name, or (empty) gone
                let empty = all.iter().all(|t| &t.category != cat) && cat != "Tasks";
                shown.header_response.context_menu(|ui| {
                    if btn(ui, "New thread here").clicked() {
                        self.board_new = Some((cat.clone(), String::new(), String::new()));
                        ui.close();
                    }
                    if btn(ui, "Rename").clicked() {
                        self.board_rename = Some((false, cat.clone(), cat.clone()));
                        ui.close();
                    }
                    if ui.add_enabled_ui(empty, |ui| gel_button(ui, egui::Button::new("Delete"), false, false)).inner.on_disabled_hover_text("Only an empty category can go (move or delete its threads first; Tasks stays)").clicked() {
                        category = Some(("delete".to_string(), cat.clone()));
                        ui.close();
                    }
                });
            }
        });
        if open.is_some() {
            self.board_open = open;
        }
        if let Some((to, text)) = mark {
            let l = self.chat.line(&m, &me, true, chat::Kind::Mark, &to, &text);
            let _ = self.chat_post(l);
        }
        if let Some((to, text)) = category {
            let l = self.chat.line(&m, &me, true, chat::Kind::Category, &to, &text);
            let _ = self.chat_post(l);
        }
    }

    /// Something said: to everyone, or (when it names agents, at its start or anywhere in it) as an
    /// order for each of them. Err: why an agent's order wasn't passed on.
    fn chat_say(&mut self, from: &str, human: bool, to: &str, text: &str) -> Result<(), String> {
        let m = self.machine();
        // (an agent's own name on the front of what it says is dropped: the chat shows who speaks)
        let unsigned = if human { text.to_string() } else { chat::unsigned(from, text) };
        let text = unsigned.as_str();
        let mut targets: Vec<String> = if to.is_empty() { Vec::new() } else { vec![to.to_string()] };
        for name in chat::mentions(text) {
            // (@you is the user: it makes their window chime, see chat_post)
            if !targets.contains(&name) && name != from && name != "you" {
                targets.push(name);
            }
        }
        // what the person says to nobody in particular goes to the agent that keeps the room (if
        // it's running), which passes it on to whoever should have it
        if targets.is_empty() && human {
            targets.extend(self.untagged_target());
        }
        if targets.is_empty() {
            let l = self.chat.line(&m, from, human, chat::Kind::Say, "", text);
            return self.chat_post(l);
        }
        let mut result = Ok(());
        for name in targets {
            // the person tagging an agent whose open question takes free text: that's the answer
            let free = human.then(|| chat::open_asks(&self.chat.lines).into_iter().find(|a| a.from == name && chat::read_ask(&a.text).1.is_empty()).map(|a| a.id.clone())).flatten();
            if let Some(ask) = free {
                let words: Vec<&str> = text.split_whitespace().filter(|w| w.trim_start_matches('@').trim_end_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).to_lowercase() != name).collect();
                let l = self.chat.line(&m, from, true, chat::Kind::Answer, &name, &chat::answer_text(&ask, &words.join(" ")));
                result = result.and(self.chat_post(l));
                continue;
            }
            // an agent that says the same thing to the same agent again within ten minutes is
            // repeating itself (a retry after a refusal, a loop): once it has been handed over, the
            // repeats are dropped, quietly, as done
            if !human {
                let now = chat::now();
                let before = self.chat.lines.iter().rev().take_while(|l| now.saturating_sub(l.time) < 600).find(|l| l.kind == chat::Kind::Order && l.from == from && l.to == name && l.text == text).map(|l| l.id.clone());
                if before.is_some_and(|id| self.chat.lines.iter().any(|l| l.kind == chat::Kind::Got && l.text == id)) {
                    continue;
                }
            }
            let l = self.chat.line(&m, from, human, chat::Kind::Order, &name, text);
            // an agent's order that won't be passed on isn't posted at all: only the refusal goes back
            // to the one who sent it (posted, it stood in the chat as said, and showed twice once the
            // sender corrected it)
            if !human {
                let refusal = if !self.cfg.settings.agent_orders {
                    Some((format!("orders between agents are turned off in Settings: {from}'s wasn't passed on"), false))
                } else {
                    self.chat.refusal(&l)
                };
                if let Some((why, limited)) = refusal {
                    let note = format!("{from}'s message to {name} wasn't passed on: {why}. It began: \"{}\"", chat::task_gist(text, 80));
                    if !limited || !self.chat.lines.iter().rev().any(|l| l.from == "pingpong" && l.text == note) {
                        self.chat_note(&note);
                    }
                    // A permanent refusal takes precedence over a temporary one for a multi-tag message.
                    if !limited || result.is_ok() {
                        let prefix = if limited { crate::control::LIMITED } else { crate::control::REFUSED };
                        result = Err(format!("{prefix}{why}"));
                    }
                    continue;
                }
            }
            result = result.and(self.chat_post(l));
        }
        result
    }

    /// What was typed in the chat box.
    fn chat_typed(&mut self) {
        let text = self.chat_input.trim().to_string();
        if text.is_empty() {
            return;
        }
        // "from @NAME": not a message, a view of what NAME wrote
        if let Some(name) = chat::from_view(&text) {
            self.chat_by = Some(name);
            self.chat_input.clear();
            self.chat_error = None;
            return;
        }
        // "!@NAME TEXT": urgent, to one agent: typed into it at once, while it works too
        if let Some(rest) = text.strip_prefix('!').map(str::trim_start).filter(|r| r.starts_with('@')) {
            let names = chat::mentions(rest);
            if names.len() != 1 || names[0] == "all" || names[0] == "you" {
                self.chat_error = Some("!@NAME TEXT is urgent to one agent: name just one".into());
                return;
            }
            let m = self.machine();
            if let Err(e) = self.chat_say(&format!("you@{m}"), true, &names[0], &chat::urgent_text(rest)) {
                self.chat_error = Some(e);
                return;
            }
            if chat::is_program(&self.chat.lines, &names[0]) {
                self.chat_note(&format!("{} is a program, not Claude Code: there's no way in mid-run, so it gets this when it next takes input", names[0]));
            }
            self.chat_input.clear();
            self.chat_error = None;
            return;
        }
        match chat::typed(&text) {
            // (ending a session can't be undone: asked first, beside the box)
            Ok((chat::Kind::Kill, to, _)) => {
                self.kill_confirm = Some(to);
                self.chat_input.clear();
                self.chat_error = None;
            }
            Ok((kind, to, text)) => {
                let m = self.machine();
                let me = format!("you@{m}");
                let posted = if matches!(kind, chat::Kind::Say | chat::Kind::Order) {
                    self.chat_say(&me, true, &to, &text)
                } else {
                    let l = self.chat.line(&m, &me, true, kind, &to, &text);
                    self.chat_post(l)
                };
                if let Err(e) = posted {
                    self.chat_error = Some(e);
                    return;
                }
                self.chat_input.clear();
                self.chat_error = None;
                self.attention = None;
            }
            Err(e) => self.chat_error = Some(e),
        }
    }

    /// The chat, to the right of the terminal: one line along the bottom when closed.
    fn chat_panel(&mut self, ui: &mut egui::Ui) {
        if self.chat_read == usize::MAX || self.chat_open || self.chat_popped {
            self.chat_read = self.chat.lines.len();
        }
        if !self.chat_open {
            egui::Panel::bottom("chat-closed").show(ui, |ui| {
                backdrop(ui);
                ui.horizontal(|ui| {
                    let unread = self.chat.lines.len().saturating_sub(self.chat_read);
                    let title = if unread > 0 { format!("Chat ({unread} new)") } else { "Chat".to_string() };
                    if btn(ui, title).on_hover_text("The conversation shared with your other machine, and with the agents on both").clicked() {
                        self.chat_open = true;
                    }
                    if self.cfg.settings.chat_open {
                        self.cfg.settings.chat_open = false;
                        self.save();
                    }
                    if let Some(l) = self.chat.lines.iter().rev().find(|l| !l.kind.hidden()) {
                        ui.label(RichText::new(&l.from).small().color(chat_colour(l, ui)));
                        ui.add(egui::Label::new(RichText::new(l.shown().replace('\n', " ")).small().weak()).truncate());
                    }
                });
            });
            return;
        }
        if self.chat_popped {
            // in a window of its own; a thin bar stays here to bring it back
            let mut close = false;
            let builder = egui::ViewportBuilder::default().with_title("pingpong chat").with_app_id("pingpong").with_inner_size([620.0, 460.0]).with_min_inner_size([320.0, 200.0]);
            ui.ctx().clone().show_viewport_immediate(egui::ViewportId::from_hash_of("pingpong-chat"), builder, |ui, _| {
                egui::CentralPanel::default().show(ui, |ui| { backdrop(ui); self.chat_body(ui) });
                close = ui.input(|i| i.viewport().close_requested());
            });
            if close {
                self.chat_popped = false;
            }
            egui::Panel::bottom("chat-closed").show(ui, |ui| {
                backdrop(ui);
                ui.horizontal(|ui| {
                    if btn(ui, "Dock chat").on_hover_text("Bring the chat back into this window").clicked() {
                        self.chat_popped = false;
                    }
                    ui.label(RichText::new("The chat is in its own window").small().weak());
                });
            });
            return;
        }
        // (the terminal beside it keeps 40 columns at least, each of two in split view, whatever width was saved or dragged: a
        // chat once grew to 1098 of a 1423-pixel window and left the terminal no room)
        let terminal_min = (40.0 * self.style.font.size * 0.6 + 24.0) * if self.split.is_some() { 2.0 } else { 1.0 };
        let widest = (ui.available_width() - terminal_min).max(260.0);
        let width = self.cfg.settings.chat_width.clamp(260.0, widest);
        let shown = egui::Panel::right("chat").default_size(width).min_size(260.0).max_size(widest).resizable(true).show(ui, |ui| { backdrop(ui); self.chat_body(ui) });
        // the panel is found next time as it was left (kept once the mouse lets go)
        let now = shown.response.rect.width();
        let s = &mut self.cfg.settings;
        if !ui.input(|i| i.pointer.any_down()) && !self.chat_popped && ((now - s.chat_width).abs() > 2.0 || !s.chat_open) {
            (s.chat_width, s.chat_open) = (now, true);
            self.save();
        }
    }

    /// The search box (Ctrl+F): Enter and Shift+Enter step through the `count` matches, Esc closes it.
    /// The bar over a "from @NAME" view: whose lines these are, and the way back (Esc too).
    fn by_bar(&mut self, ui: &mut egui::Ui) {
        let Some(name) = self.chat_by.clone() else { return };
        let mut back = ui.input(|i| i.key_pressed(egui::Key::Escape)) && self.find.is_none();
        egui::Frame::new().fill(ui.visuals().selection.bg_fill.gamma_multiply(0.35)).corner_radius(4.0).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let n = chat::lines_by(&self.chat.lines, &name).len();
                let names = chat::former_names(&self.chat.lines, &name);
                let also = if names.len() > 1 && name != "you" { format!(" (and as {})", names[1..].join(", ")) } else { String::new() };
                ui.label(RichText::new(format!("Showing messages from {name}{also}: {n}")).strong());
                if ui.small_button("Back to the whole chat").on_hover_text("Esc does the same").clicked() {
                    back = true;
                }
            });
        });
        if back {
            self.chat_by = None;
        }
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, count: usize) {
        let Some(f) = self.find.as_mut() else { return };
        let mut close = false;
        ui.horizontal(|ui| {
            let r = ui.add(egui::TextEdit::singleline(&mut f.query).desired_width(180.0).hint_text(if f.board { "search the board" } else { "search the chat" }));
            if std::mem::take(&mut f.focus) {
                r.request_focus();
            }
            if r.changed() {
                (f.at, f.scroll) = (0, true);
            }
            let (enter, shift, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.shift, i.key_pressed(egui::Key::Escape)));
            if r.lost_focus() && enter {
                if count > 0 {
                    f.at = if shift { (f.at + count - 1) % count } else { (f.at + 1) % count };
                    f.scroll = true;
                }
                r.request_focus();
            }
            if esc && (r.has_focus() || r.lost_focus()) {
                close = true;
            }
            let said = match (f.query.trim().is_empty(), count) {
                (true, _) => String::new(),
                (false, 0) => "no matches".to_string(),
                (false, n) => format!("{} of {n}", f.at % n + 1),
            };
            ui.label(RichText::new(said).small().weak());
            if ui.small_button("✕").on_hover_text("Close the search (Esc)").clicked() {
                close = true;
            }
        });
        if close {
            self.find = None;
        }
    }

    /// The person answers an agent's question (from the bar, or the Questions list). A root command's
    /// is answered only in the window of the machine it would run on, and runs from here (the click),
    /// never from the answer's line.
    fn answer_ask(&mut self, id: &str, who: &str, choice: &str) {
        let m = self.machine();
        let root = self.chat.lines.iter().find(|l| l.id == id).is_some_and(chat::is_root_ask);
        let step = self.chat.lines.iter().find(|l| l.id == id).is_some_and(chat::is_step_ask);
        if (root || step) && !id.starts_with(&format!("{m}-")) {
            let there = id.split('-').next().unwrap_or("its machine").to_string();
            self.chat_error = Some(format!("A {} is answered on the machine it would run on: in {there}'s pingpong window, or its phone page.", if root { "root command" } else { "step" }));
            return;
        }
        let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::Answer, who, &chat::answer_text(id, choice));
        if self.chat_post(l).is_ok() {
            if root {
                self.root_answered(id, choice);
            } else if step {
                self.step_answered(id, choice, "the user");
            }
        }
    }

    /// Every question agents have asked, newest first: who, when, the choices, the answer; an open one
    /// can be answered here with the same buttons as the bar.
    fn asks_list(&mut self, ui: &mut egui::Ui) {
        let mut answer = None;
        egui::ScrollArea::vertical().id_salt("asks-scroll").auto_shrink([false, false]).show(ui, |ui| {
            let all = chat::asks(&self.chat.lines);
            if all.is_empty() {
                ui.label(RichText::new("No agent has asked you anything yet").small().weak());
            }
            for (l, state) in all {
                let (question, choices) = chat::read_ask(&l.text);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(chat_clock(l.time)).small().weak());
                    ui.label(RichText::new(&l.from).strong().color(chat_colour(l, ui)));
                    ui.label(&question);
                });
                ui.horizontal_wrapped(|ui| {
                    match &state {
                        chat::AskState::Answered(c) => {
                            ui.label(RichText::new(format!("answered: {c}")).small().color(GOOD()));
                        }
                        chat::AskState::Open if choices.is_empty() => {
                            ui.label(RichText::new(format!("waiting: answer in the chat, @{} and your answer", l.from)).small().color(WARN()));
                        }
                        chat::AskState::Open => {
                            for c in &choices {
                                if ui.button(c).on_hover_text(format!("Answer {}: {c}", l.from)).clicked() {
                                    answer = Some((l.id.clone(), l.from.clone(), c.clone()));
                                }
                            }
                        }
                        chat::AskState::Unanswered => {
                            ui.label(RichText::new("unanswered: a newer question took its place").small().weak());
                        }
                    }
                    if !choices.is_empty() && !matches!(state, chat::AskState::Open) {
                        ui.label(RichText::new(format!("[{}]", choices.join(" / "))).small().weak());
                    }
                });
                ui.add_space(6.0);
            }
        });
        if let Some((id, who, choice)) = answer {
            self.answer_ask(&id, &who, &choice);
        }
    }

    /// How the work went (pingpong stats): the period, what the rows are, and the tables.
    fn stats_ui(&mut self, ui: &mut egui::Ui) {
        let mut asked = self.stats_of;
        ui.horizontal_wrapped(|ui| {
            for (since, text) in crate::stats::PERIODS {
                if toggle(ui, asked.0 == since, text).clicked() {
                    asked.0 = since;
                }
            }
            ui.separator();
            for (by, text) in crate::stats::By::ALL {
                if toggle(ui, asked.1 == by, format!("By {text}")).clicked() {
                    asked.1 = by;
                }
            }
        });
        let ctx = self.ctx.clone();
        let (cost, read) = self.costs.of(asked.0, move || ctx.request_repaint());
        let lines = self.chat.lines.len();
        if asked != self.stats_of || self.stats_seen.as_ref().is_none_or(|(at, len, of, _)| *of != read || at.elapsed().as_secs() >= if *len == lines { 60 } else { 10 }) {
            self.stats_of = asked;
            self.stats_seen = Some((Instant::now(), lines, read, crate::stats::of(&self.chat.lines, asked.0, asked.1, chat::now(), cost)));
        }
        let Some((.., stats)) = &self.stats_seen else { return };
        egui::ScrollArea::both().id_salt("stats-scroll").auto_shrink([false, false]).show(ui, |ui| {
            if stats.rows.is_empty() {
                ui.label(RichText::new("no tasks in this period").small().weak());
                return;
            }
            for table in stats.tables() {
                ui.add_space(8.0);
                ui.label(RichText::new(table.title).color(accent()));
                egui::Grid::new(("stats", table.title)).striped(true).spacing([14.0, 4.0]).show(ui, |ui| {
                    for c in &table.columns {
                        ui.label(RichText::new(*c).small().weak());
                    }
                    ui.end_row();
                    for row in &table.rows {
                        for cell in row {
                            ui.label(RichText::new(cell).small());
                        }
                        ui.end_row();
                    }
                });
            }
            ui.add_space(8.0);
            ui.label(RichText::new(&stats.note).small().weak());
        });
    }

    /// What's in the chat: who's here, the conversation, the box to type in.
    fn chat_body(&mut self, ui: &mut egui::Ui) {
        // two tabs: the chat, and the board (with its new posts counted)
        let derived = self.derived();
        let threads = &derived.threads;
        let me = format!("you@{}", self.machine());
        let new_posts: usize = threads.iter().map(|t| chat::unread_posts(t, self.board_seen.get(&("you".to_string(), t.id.clone())).copied().unwrap_or(0), &me)).sum();
        // (and a third: the files shared in the chat, apart from a tab's own file browser)
        let shared_count = self.shared_files_now().len();
        ui.horizontal(|ui| {
            if toggle(ui, !self.board_shown && !self.shared_shown && !self.stats_shown, "Chat").clicked() {
                self.board_shown = false;
                self.shared_shown = false;
                self.stats_shown = false;
            }
            let board = if new_posts > 0 { format!("Board ({new_posts} new)") } else { "Board".to_string() };
            if toggle(ui, self.board_shown && !self.shared_shown && !self.stats_shown, board).on_hover_text("A forum shared by you and every agent: categories, threads, posts").clicked() {
                self.board_shown = true;
                self.shared_shown = false;
                self.stats_shown = false;
            }
            let shared = if shared_count > 0 { format!("Shared ({shared_count})") } else { "Shared".to_string() };
            if toggle(ui, self.shared_shown && !self.stats_shown, shared).on_hover_text("The files shared in the chat (pingpong send), screenshots and downloads: open them, save a copy, open one on the other machine").clicked() {
                self.shared_shown = true;
                self.stats_shown = false;
            }
            if toggle(ui, self.stats_shown, "Stats").on_hover_text("How the work went: how tasks ended, how long they took, what waited, and what needed you").clicked() {
                self.stats_shown = true;
            }
        });
        // (kept, so the window opens as it was left)
        let tab = if self.stats_shown { "stats" } else if self.shared_shown { "shared" } else if self.board_shown { "board" } else { "chat" };
        if self.cfg.settings.chat_tab != tab || self.cfg.settings.shared_by_type != self.shared_by_type {
            (self.cfg.settings.chat_tab, self.cfg.settings.shared_by_type) = (tab.to_string(), self.shared_by_type);
            self.save();
        }
        if self.stats_shown {
            self.stats_ui(ui);
            return;
        }
        if self.shared_shown {
            self.shared_ui(ui);
            return;
        }
        // Ctrl+F with the pointer over the chat (or the board): the search box
        if ui.ui_contains_pointer() && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.find = Some(Find { query: self.find.take().map(|f| f.query).unwrap_or_default(), at: 0, board: self.board_shown, scroll: true, focus: true });
            if self.board_shown {
                self.board_open = None; // (the matching threads are listed in place of the open one)
            }
        }
        if self.find.as_ref().is_some_and(|f| f.board != self.board_shown) {
            self.find = None;
        }
        if self.board_shown {
            let count = self.find.as_ref().map(|f| chat::search_threads(&threads, &f.query).len()).unwrap_or(0);
            self.find_bar(ui, count);
            self.board_ui(ui);
            return;
        }
        let count = self.find.as_ref().map(|f| chat::search_lines(&self.chat.lines, &f.query).len()).unwrap_or(0);
        self.find_bar(ui, count);
        self.by_bar(ui);
        if self.asks_open {
            self.asks_list(ui);
            return;
        }
        let mut stop = None;
        let mut start_role: Option<chat::Role> = None;
        // (from an agent's menu in the strip: write to it, or open its terminal)
        let (mut write_to, mut open_term): (Option<String>, Option<(String, Option<String>)>) = (None, None);
        let mut end: Option<String> = None;
        let starred = self.starred();
        let working = self.working();
        let models = self.models();
        // the orders that reached their agent, and the ones read from an inbox: who, by the order's id
        let (reached, read) = (&derived.reached, &derived.read);
        // every machine's agents for the strip, each with its open tasks
        let open = self.open_tasks_now();
        let far = self.far_agents();
        let now = chat::now();
        // (wrapped: with many agents the strip is wider than the panel, and one long row pushed the
        // chat itself out of sight)
        // (and never more than a third of the panel's height: at large text sizes the row of agents took
        // all of it, and the message box sat on top of the chat)
        let strip_most = (ui.available_height() * 0.3).max(40.0);
        egui::ScrollArea::vertical().id_salt("chat-strip").max_height(strip_most).auto_shrink([false, true]).show(ui, |ui| ui.horizontal_wrapped(|ui| {
            if self.chat_popped {
                if btn(ui, "Dock").on_hover_text("Put the chat back in pingpong's main window").clicked() {
                    self.chat_popped = false;
                }
            } else {
                if btn(ui, "Hide chat").on_hover_text("Drag this panel's left edge to make it wider or narrower").clicked() {
                    self.chat_open = false;
                }
                if btn(ui, "Pop out").on_hover_text("Give the chat a window of its own").clicked() {
                    self.chat_popped = true;
                }
            }
            let waiting = derived.open_asks;
            let label = if waiting > 0 { format!("Questions ({waiting})") } else { "Questions".to_string() };
            if ui.selectable_label(self.asks_open, label).on_hover_text("The questions agents have asked you, newest first, and your answers").clicked() {
                self.asks_open = !self.asks_open;
            }
            if ui.selectable_label(self.find.is_some(), "Search").on_hover_text("Find words in the chat (on the Board tab: in the board). Ctrl+F does it too").clicked() {
                self.find = if self.find.is_some() { None } else { Some(Find { query: String::new(), at: 0, board: self.board_shown, scroll: true, focus: true }) };
            }
            ui.menu_button("Clipboard", |ui| {
                let theirs = self.newest_clip(true);
                match self.newest_clip(false) {
                    Some((who, text)) => ui.label(RichText::new(format!("Shared by {who}: {}", text.chars().take(60).collect::<String>().replace('\n', " "))).small().weak()),
                    None => ui.label(RichText::new("Nothing shared yet: copy something, then Share this clipboard").small().weak()),
                };
                if ui.add_enabled(theirs.is_some(), egui::Button::new("Copy from the other machine")).on_hover_text("Put what the other machine shared on this machine's clipboard").clicked() {
                    if let Some((_, text)) = theirs {
                        self.clip_last = text.clone();
                        ui.ctx().copy_text(text);
                    }
                    ui.close();
                }
                if btn(ui, "Share this clipboard").on_hover_text("Put the text on this machine's clipboard on the shared one, for the other machine").clicked() {
                    let tx = self.clip_tx.clone();
                    std::thread::spawn(move || {
                        let _ = tx.send((clip::read_system(), true));
                    });
                    ui.close();
                }
                if ui.checkbox(&mut self.cfg.settings.clipboard_sync, "Keep the two in step").on_hover_text("Each machine's clipboard goes to the other by itself, except what looks like a password (that only goes when you press Share). Off: only on a click.").changed() {
                    let _ = self.cfg.save();
                }
            });
            if self.agents.is_empty() {
                if small_btn(ui, "Start an agent").on_hover_text(START_AGENT_HOVER).clicked() {
                    self.want_start_agent = true;
                }
                if self.far_agents().is_empty() {
                    ui.label(RichText::new("then @name it below").small().weak());
                }
            }
            ui.menu_button("Roles", |ui| {
                let roles = chat::roles();
                if roles.is_empty() {
                    ui.label(RichText::new("No saved roles: pingpong role save ROLE --dir DIR makes one").small().weak());
                }
                for r in roles {
                    let tip = format!("Start an agent on this machine as {} (in {}){}", r.name, if r.dir.is_empty() { "the home folder" } else { &r.dir }, if r.brief.is_empty() { String::new() } else { format!(", and order it the brief: {}", chat::task_gist(&r.brief, 80)) });
                    if btn(ui, format!("Start {}", r.name)).on_hover_text(tip).clicked() {
                        start_role = Some(r);
                        ui.close();
                    }
                }
            })
            .response
            .on_hover_text("Start an agent from a saved role (pingpong role list)");
            let stuck = open.iter().filter(|o| o.stuck.is_some()).count();
            if stuck > 0 {
                ui.label(RichText::new(format!("{stuck} stuck")).small().strong().color(WARN())).on_hover_text(open.iter().filter_map(|o| o.stuck.as_ref().map(|why| format!("{}: {why} ({})", o.task.agent, chat::task_gist(&o.task.text, 50)))).collect::<Vec<_>>().join("\n") + "\n\nThe Stuck list, at the top of Agents in the side panel, has them all (pingpong tasks --stuck)");
            }
            let here = self.machine();
            let all: Vec<(String, String)> = self.agents.iter().map(|a| (here.clone(), a.clone())).chain(far.iter().cloned()).collect();
            for (m, a) in &all {
                if working.contains(a) {
                    ui.label(RichText::new("working").small().italics().color(WARN())).on_hover_text("Working on something now");
                }
                let model = models.get(a).cloned().unwrap_or_default();
                model_mark(ui, chat::rank(&model).map(|r| r.0), ui.visuals().text_color(), &model);
                let mine: Vec<&chat::OpenTask> = open.iter().filter(|o| &o.task.agent == a).collect();
                let on = if *m == here { String::new() } else { format!(" (on {m})") };
                let tip = match mine.as_slice() {
                    [] => format!("{a}{on}: no open task"),
                    list => format!("{a}{on}, {} open:\n{}", list.len(), list.iter().rev().map(|o| format!("- {} (from {}, {} ago, {}{})", chat::task_gist(&o.task.text, 70), o.task.from, chat::age(now.saturating_sub(o.task.time)), o.task.state.word(), o.stuck.as_deref().map(|s| format!("; stuck: {s}")).unwrap_or_default())).collect::<Vec<_>>().join("\n")),
                };
                let name = if starred.contains(a) { format!("★ @{a}") } else { format!("@{a}") };
                // the count says what it counts; Stop is in the name's menu, away from the next name
                // (NN/g: a consequential action isn't put where a slip of the pointer reaches it)
                let name = match mine.len() { 0 => name, 1 => format!("{name} · 1 task"), n => format!("{name} · {n} tasks") };
                let rich = RichText::new(name).small().strong();
                let rich = if mine.iter().any(|o| o.stuck.is_some()) { rich.color(WARN()) } else { rich };
                let far_m = (*m != here).then(|| m.clone());
                ui.menu_button(rich, |ui| {
                    ui.label(RichText::new(crate::caps::short(&crate::caps::of(&self.chat.lines, a))).small().weak()).on_hover_text(format!("What it can do, as far as that's known: pingpong caps {a} says how"));
                    if btn(ui, format!("Write to @{a}")).on_hover_text("Put @name in the message box below").clicked() {
                        write_to = Some(a.clone());
                        ui.close();
                    }
                    if btn(ui, "Open its terminal").on_hover_text("Its own terminal, in a tab").clicked() {
                        open_term = Some((a.clone(), far_m.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if btn(ui, "Stop what it's doing").on_hover_text("Interrupt it now (Esc in its session). It stays, and waits for what to do instead.").clicked() {
                        stop = Some(a.clone());
                        ui.close();
                    }
                    if btn(ui, "End it...").on_hover_text("End its session: asked about first, beside the message box (as /kill @name)").clicked() {
                        end = Some(a.clone());
                        ui.close();
                    }
                })
                .response
                .on_hover_text(format!("{tip}\n\nClick for its menu: write to it, open its terminal, stop it, end it"));
            }
            if !all.is_empty() && small_btn(ui, "Stop all").on_hover_text("Interrupt every agent on both machines (Esc in each session): asked about first, beside the message box (as /stop @all)").clicked() {
                self.stop_all_confirm = true;
            }
        }));
        let mut send = false;
        let no_agents = self.agents.is_empty() && self.far_agents().is_empty();
        egui::Panel::bottom("chat-input").show(ui, |ui| {
            backdrop(ui);
            ui.add_space(2.0);
            // typing @ brings up the agents to pick from: arrows move, Tab or Enter takes one, so does a click
            let box_id = egui::Id::unique("chat-input-box");
            let word = self.chat_input.rfind(char::is_whitespace).map(|i| i + 1).unwrap_or(0);
            let mut picked = None;
            if let Some(typed) = self.chat_input[word..].strip_prefix('@').map(str::to_lowercase) {
                // (in "from @NAME", the person too: "you", on any machine)
                let viewing = self.chat_input.trim_start().starts_with("from ") || self.chat_input.trim_start().starts_with("/from");
                let person = viewing.then(|| ("you".to_string(), "any machine".to_string()));
                let mut names: Vec<(String, String)> = self.all_agents().into_iter().map(|(m, a)| (a, m)).chain(person).filter(|(a, _)| a.starts_with(&typed)).collect();
                names.dedup_by(|a, b| a.0 == b.0);
                if !names.is_empty() && !(names.len() == 1 && names[0].0 == typed) {
                    self.chat_pick = self.chat_pick.min(names.len() - 1);
                    if ui.memory(|m| m.has_focus(box_id)) {
                        let key = |ui: &mut egui::Ui, k| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
                        if key(ui, egui::Key::ArrowDown) {
                            self.chat_pick = (self.chat_pick + 1) % names.len();
                        }
                        if key(ui, egui::Key::ArrowUp) {
                            self.chat_pick = (self.chat_pick + names.len() - 1) % names.len();
                        }
                        if key(ui, egui::Key::Tab) || key(ui, egui::Key::Enter) {
                            picked = Some(names[self.chat_pick].0.clone());
                        }
                    }
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        for (i, (name, machine)) in names.iter().enumerate() {
                            if toggle(ui, i == self.chat_pick, format!("@{name}   on {machine}")).clicked() {
                                picked = Some(name.clone());
                            }
                        }
                    });
                }
            }
            if let Some(name) = picked {
                self.chat_input.truncate(word);
                self.chat_input.push_str(&format!("@{name} "));
                self.chat_pick = 0;
                // (the cursor goes to the end, after the name)
                let mut state = egui::TextEdit::load_state(ui.ctx(), box_id).unwrap_or_default();
                let end = egui::text::CCursor::new(self.chat_input.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), box_id);
                ui.memory_mut(|m| m.request_focus(box_id));
            }
            // /kill asked about first: what it does, by name, the safe answer first
            if let Some(name) = self.kill_confirm.clone() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("End {name}'s session? What it's doing stops, and it's gone from the chat until it's started again.")).color(WARN()));
                    if btn(ui, "Keep it").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.kill_confirm = None;
                    }
                    ui.add_space(16.0);
                    if btn(ui, &format!("End {name}")).clicked() {
                        let m = self.machine();
                        let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::Kill, &name, "");
                        let _ = self.chat_post(l);
                        self.kill_confirm = None;
                    }
                });
            }
            if self.stop_all_confirm {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Stop every agent on both machines? Each stops what it's doing and waits for what to do instead.").color(WARN()));
                    if btn(ui, "Keep them going").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.stop_all_confirm = false;
                    }
                    ui.add_space(16.0);
                    if btn(ui, "Stop all").clicked() {
                        let m = self.machine();
                        let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::Stop, "all", "");
                        let _ = self.chat_post(l);
                        self.stop_all_confirm = false;
                    }
                });
            }
            let r = { let r = ui.add(egui::TextEdit::singleline(&mut self.chat_input).id(box_id).lock_focus(true).desired_width(ui.available_width() - 16.0).hint_text("a message, or @name and a task")); inset(ui, r) };
            // what Enter will do, outside the box where it stays in view (it was the placeholder,
            // gone at the first key and cut short in a narrow panel)
            let untagged = self.untagged_target();
            let mut hint = chat::box_hint(&self.chat_input, untagged.as_deref(), !no_agents);
            // (in a narrow panel, the first part only: the whole hint wrapped to four lines and the box grew over the chat)
            let narrow = ui.available_width() < 420.0;
            if narrow {
                hint = hint.split("  ·  ").next().unwrap_or(&hint).to_string();
            }
            // (giving a task: what chat or the lead has handed out already, so it isn't given twice; one of
            // them in a narrow panel, with how many more)
            if hint.starts_with("Enter gives") {
                let held = self.in_hand_now();
                if !held.is_empty() {
                    hint = format!("In hand: {}\n{hint}", crate::tools::in_hand_shown(&held.iter().collect::<Vec<_>>(), chat::now(), if narrow { 1 } else { 3 }));
                }
            }
            // (normal size: it's read before every Enter, and small text was hard to read)
            ui.add(egui::Label::new(RichText::new(hint)).wrap());
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                send = true;
                r.request_focus();
            }
            if let Some(e) = &self.chat_error {
                ui.label(RichText::new(e).small().color(BAD()));
            }
            ui.add_space(2.0);
        });
        // a search (Ctrl+F) shows only the matching lines, from the whole conversation
        let matches = self.find.as_ref().filter(|f| !f.board && !f.query.trim().is_empty()).map(|f| chat::search_lines(&self.chat.lines, &f.query));
        let (at, scroll) = self.find.as_ref().map(|f| (f.at, f.scroll)).unwrap_or((0, false));
        let others = self.other_machines();
        let here = self.machine();
        let mut open_there: Option<(String, clip::Target)> = None;
        let mut open_here: Option<chat::Line> = None;
        let mut by_click: Option<String> = None;
        // (no taller than the room left: at large text sizes it ran on under the message box)
        egui::ScrollArea::vertical().auto_shrink([false, false]).max_height(ui.available_height().max(0.0)).min_scrolled_height(0.0).stick_to_bottom(matches.is_none()).show(ui, |ui| {
            let from = self.chat.lines.len().saturating_sub(500);
            // (the spinner goes on the newest order only: an agent is busy with its latest one)
            let last_order = derived.last_order.clone();
            // each agent's newest order that it hasn't said anything since, once that's been a while
            let (mut spoke, mut unanswered) = (Vec::new(), Vec::new());
            for l in self.chat.lines.iter().rev() {
                if l.kind == chat::Kind::Order && !spoke.contains(&&l.to) {
                    spoke.push(&l.to);
                    if chat::now().saturating_sub(l.time) > 180 && !working.contains(&l.to) {
                        unanswered.push(l.id.clone());
                    }
                }
                if !spoke.contains(&&l.from) {
                    spoke.push(&l.from);
                }
            }
            let shown: Vec<usize> = match (&matches, &self.chat_by) {
                (Some(m), _) => m.clone(),
                // one sender's lines, from the whole conversation (its newest 500)
                (None, Some(name)) => {
                    let all = chat::lines_by(&self.chat.lines, name);
                    all[all.len().saturating_sub(500)..].to_vec()
                }
                (None, None) => (from..self.chat.lines.len()).filter(|&i| !self.chat.lines[i].kind.hidden()).collect(),
            };
            // an empty chat on the first run: what it's for, and the first step
            if matches.is_none() && self.chat_by.is_none() && shown.is_empty() {
                ui.add_space(12.0);
                ui.label(RichText::new("Nothing has been said yet.").weak());
                ui.label(RichText::new("This is where you hand out work: start an agent with the button above, wait for it to say hello here, then type @ and its name with a task. What agents say back, and the questions they ask you, show up here too.").weak());
            }
            // (a search counts its matches line by line: there, every copy stays, so the highlight lands right)
            let shown: Vec<(usize, Vec<String>)> = if matches.is_some() { shown.iter().map(|&i| (i, vec![self.chat.lines[i].id.clone()])).collect() } else { fold_copies(&self.chat.lines, &shown) };
            for (k, (i, ids)) in shown.iter().enumerate() {
                let l = &self.chat.lines[*i];
                let row = ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(chat_clock(l.time)).small().weak());
                    if !l.human && l.from != "pingpong" {
                        let model = models.get(&l.from).cloned().unwrap_or_default();
                        model_mark(ui, chat::rank(&model).map(|r| r.0), chat_colour(l, ui), &model);
                    }
                    let name = if starred.contains(&l.from) { format!("★ {}", l.from) } else { l.from.clone() };
                    if ui.add(egui::Label::new(RichText::new(name).strong().color(chat_colour(l, ui))).sense(egui::Sense::click())).on_hover_text(format!("Click: only what {} wrote (from @{} in the box does the same)\n★: the lead (or, with none named, the agent on the highest model)", l.from, l.from)).clicked() {
                        by_click = Some(l.from.clone());
                    }
                    let r = ui.add(egui::Label::new(chat::with_paths(&l.shown(), &chat::files_dir(), false)).sense(egui::Sense::click()));
                    r.context_menu(|ui| {
                        if btn(ui, "Copy text").clicked() {
                            ui.ctx().copy_text(l.shown());
                            ui.close();
                        }
                        if btn(ui, "Quote").clicked() {
                            let quote = chat::quoted(&l.from, &l.shown());
                            self.chat_input.push_str(&quote.replace('\n', " ").trim_end().to_string());
                            self.chat_input.push(' ');
                            ui.close();
                        }
                        // a link or a shared file in it: opened on the other machine
                        let mut targets: Vec<(String, clip::Target)> = clip::links(&l.text).into_iter().map(|u| (u.clone(), clip::Target::Url(u))).collect();
                        if l.kind != chat::Kind::Open {
                            targets.extend(chat::files_in(l).into_iter().filter(|f| chat::files_dir().join(f).is_file()).map(|f| (chat::original_name(&f), clip::Target::File(f))));
                        }
                        for (name, target) in targets {
                            for m in &others {
                                let shown: String = name.chars().take(40).collect();
                                if btn(ui, format!("Open on {m}: {shown}")).clicked() {
                                    open_there = Some((m.clone(), match &target {
                                        clip::Target::Url(u) => clip::Target::Url(u.clone()),
                                        clip::Target::File(f) => clip::Target::File(f.clone()),
                                    }));
                                    ui.close();
                                }
                            }
                        }
                    });
                    // an agent's request to open something on this machine: the person decides
                    if l.kind == chat::Kind::Open && l.to == here {
                        if self.opened.contains(&l.id) {
                            ui.label(RichText::new("opened").small().weak());
                        } else if (!l.human || l.id.rsplitn(3, '-').nth(2) != Some(here.as_str())) && btn(ui, "Open").on_hover_text("Asked for from the chat (an agent, or another machine): it opens only when you press here").clicked() {
                            open_here = Some(l.clone());
                        }
                    }
                    // a shared file (or a report): opened with the system's viewer, once it's here
                    for stored in chat::files_in(l) {
                        let path = chat::files_dir().join(&stored);
                        if path.is_file() {
                            if ui.link("Open").on_hover_text(path.display().to_string()).clicked() {
                                chat::open_with_system(&path);
                            }
                        } else {
                            ui.label(RichText::new("on its way").small().weak()).on_hover_text("The file is still being carried here from the other machine");
                        }
                    }
                    if l.kind == chat::Kind::Ask {
                        match chat::ask_state(&self.chat.lines, l) {
                            chat::AskState::Answered(c) => ui.label(RichText::new(format!("answered: {c}")).small().color(GOOD())),
                            chat::AskState::Open => ui.label(RichText::new("waiting for you").small().color(WARN())).on_hover_text("Answer with the buttons in the yellow bar at the top"),
                            chat::AskState::Unanswered => ui.label(RichText::new("unanswered").small().weak()).on_hover_text("The agent asked something newer since; this one wasn't answered"),
                        };
                    }
                    if l.human && l.kind == chat::Kind::Say {
                        ui.label(RichText::new("to no agent").small().weak()).on_hover_text("Nobody was tagged, so no agent was handed this: they only see it if they read the chat. Tag one (@name) to send it to them.");
                    }
                    // (a message to several agents: each copy's ticks, together)
                    let who: Vec<&str> = ids.iter().filter_map(|id| reached.get(id).map(String::as_str)).collect();
                    let readers: Vec<&str> = ids.iter().filter_map(|id| read.get(id)).flatten().map(String::as_str).collect();
                    if ids.iter().any(|id| reached.contains_key(id) && unanswered.contains(id)) {
                        ui.label(RichText::new("no answer yet").small().color(WARN())).on_hover_text(format!("{} got this more than three minutes ago, isn't working, and hasn't said anything since. Click its name under Agents to look at it.", l.to));
                    }
                    if !who.is_empty() {
                        let who = who.join(", ");
                        let busy = who.split(", ").any(|w| working.iter().any(|b| b == w));
                        ui.label(RichText::new("✔").small().color(GOOD())).on_hover_text(format!("Reached {who}"));
                        if !readers.is_empty() {
                            ui.label(RichText::new("✔").small().color(GOOD())).on_hover_text(format!("Read by {}", readers.join(", ")));
                        }
                        if busy && ids.contains(&last_order) {
                            ui.label(RichText::new("working").small().italics().color(WARN())).on_hover_text(format!("{who} is working"));
                        }
                    }
                });
                if matches.is_some() && k == at % shown.len().max(1) {
                    ui.painter().rect_stroke(row.response.rect.expand(2.0), 3.0, egui::Stroke::new(1.5, WARN()), egui::StrokeKind::Outside);
                    if scroll {
                        row.response.scroll_to_me(Some(egui::Align::Center));
                    }
                }
            }
        });
        if let Some(f) = self.find.as_mut() {
            f.scroll = false;
        }
        if let Some(name) = by_click {
            self.chat_by = Some(name);
            self.find = None;
        }
        if let Some((m, target)) = open_there {
            self.open_on(&m, target);
        }
        if let Some(l) = open_here {
            self.open_here(&l);
        }
        if send {
            self.chat_typed();
        }
        if end.is_some() {
            self.kill_confirm = end;
        }
        if let Some(a) = write_to {
            if !self.chat_input.split_whitespace().any(|w| w == format!("@{a}")) {
                self.chat_input = format!("@{a} {}", self.chat_input.trim_start());
            }
        }
        if let Some(t) = open_term {
            self.want_agent = Some(t);
        }
        if let Some(role) = start_role {
            self.start_role(role);
        }
        if let Some(name) = stop {
            let m = self.machine();
            let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::Stop, &name, "");
            let _ = self.chat_post(l);
        }
    }

    fn take_control(&mut self) {
        while let Ok(req) = self.control_rx.try_recv() {
            if req.verb == "screen" && self.cfg.settings.control {
                self.screen_request(req);
                continue;
            }
            if req.verb == "input" && self.cfg.settings.control {
                self.input_request(req);
                continue;
            }
            if (req.verb == "peek" || req.verb == "notes") && self.cfg.settings.control {
                self.peek_request(req);
                continue;
            }
            let answer = if self.cfg.settings.control { self.control(&req.verb, &req.tab, &req.arg) } else { Err("the pingpong command is turned off in this window's Settings".to_string()) };
            let _ = req.reply.send(answer);
            self.ctx.request_repaint();
        }
    }

    /// `pingpong peek NAME`: the agent's terminal, here (on a thread), or asked of the pingpong on the
    /// machine it runs on through the tab connected to it. tab: the name; arg: lines of history, or nothing.
    /// The verb "notes" (the page) is the same trip for the agent's notebook, kept on its machine.
    fn peek_request(&mut self, req: control::Request) {
        let name = req.tab.trim().trim_start_matches('@').to_lowercase();
        let lines = crate::tools::peek_lines(Some(&String::from_utf8_lossy(&req.arg))).ok().flatten();
        let notes = req.verb == "notes";
        if !chat::good_name(&name) {
            let _ = req.reply.send(Err(format!("pingpong {} NAME: an agent's name", req.verb)));
            return;
        }
        if notes && self.agents.contains(&name) {
            let _ = req.reply.send(Ok(chat::notes_shown(&chat::notes_dir(), &name, false)));
            return;
        }
        if self.agents.contains(&name) {
            std::thread::spawn(move || {
                let _ = req.reply.send(crate::tools::peek_local(&name, lines));
            });
            return;
        }
        let Some(machine) = self.far_agents().into_iter().find(|(_, a)| *a == name).map(|(m, _)| m) else {
            let _ = req.reply.send(Err(format!("there's no agent called {name} (pingpong agents lists them)")));
            return;
        };
        match self.tabs.iter_mut().find(|t| t.state == State::Connected && t.far.as_ref().is_some_and(|(m, _)| *m == machine)) {
            Some(t) => {
                let command = if notes { far_notes_command(&name, t.is_windows()) } else { crate::tools::far_peek_command(&name, lines, t.is_windows()) };
                t.ask_server(Waiting::Peek(req.reply), |id| Cmd::Exec { id, command });
            }
            None => {
                let _ = req.reply.send(Err(format!("{name} runs on {machine}, and no tab in this window is connected to {machine}: run pingpong {} {name} there", if notes { "notes --from" } else { "peek" })));
            }
        }
    }

    /// `pingpong screen`: this machine's screen (on a thread: it takes a moment), or the other's
    /// through the tab connected to it (answered when its next picture comes). arg: who asks, which
    /// machine (empty: this one), and "grid" or not; a line each.
    fn screen_request(&mut self, req: control::Request) {
        let text = String::from_utf8_lossy(&req.arg).to_string();
        let mut parts = text.split('\n');
        let (from, machine, grid) = (parts.next().unwrap_or("").trim().to_string(), parts.next().unwrap_or("").trim().to_lowercase(), parts.next().unwrap_or("").trim() == "grid");
        let area_text = parts.next().unwrap_or("").trim().to_string();
        let area = shot::read_area(&area_text);
        if !area_text.is_empty() && area.is_none() {
            let _ = req.reply.send(Err(format!("--area wants X,Y,WIDTH,HEIGHT (pixels of the screen), not {area_text}")));
            return;
        }
        let wsl = cfg!(windows) && !from.is_empty();
        let here = self.machine();
        if machine.is_empty() || machine == here {
            std::thread::spawn(move || {
                let _ = req.reply.send(shot::local(area).and_then(|s| shot_answer(&s, grid, &here, wsl)));
            });
            return;
        }
        // (by the machine's own name once the chat has learnt it, or by the connection's title)
        let tab = self.tabs.iter_mut().find(|t| t.state == State::Connected && (t.far.as_ref().is_some_and(|(m, _)| *m == machine) || t.host.title().to_lowercase() == machine.to_lowercase()));
        let answer = match tab {
            None => Err(format!("there's no connection to {machine} in this window (one is needed to fetch its screen; or run pingpong screen there)")),
            Some(t) if !t.is_windows() && t.os.as_deref() != Some("Linux") => Err(format!("{machine}'s screen can only be taken there: an agent on {machine} can run pingpong screen")),
            Some(t) if !t.is_windows() => {
                let (seq, failed) = (t.screen.seq, t.screen.failed);
                t.shoot_linux(area);
                self.pending_shots.push(PendingShot { tab: t.id, seq, failed, from, grid, area: None, reply: req.reply, until: Instant::now() + Duration::from_secs(25) });
                return;
            }
            Some(t) if t.screen.need_helper => Err(format!("{machine} hasn't got pingpong's screen helper yet: open the Screen view on its tab and press Set the helper up")),
            Some(t) => {
                let (seq, failed) = (t.screen.seq, t.screen.failed);
                t.shoot();
                // (the helper takes the whole screen: an area is cut from it here)
                self.pending_shots.push(PendingShot { tab: t.id, seq, failed, from, grid, area, reply: req.reply, until: Instant::now() + Duration::from_secs(25) });
                return;
            }
        };
        let _ = req.reply.send(answer);
    }

    /// `pingpong input`: the mouse and keyboard of this machine (when its Settings allow), or of the
    /// other through the tab connected to it (when that machine's Settings allow). arg: who asks,
    /// which machine (empty: this one), then the words, a line each.
    fn input_request(&mut self, req: control::Request) {
        let text = String::from_utf8_lossy(&req.arg).to_string();
        let mut parts = text.split('\n');
        let (from, machine) = (parts.next().unwrap_or("").trim().to_string(), parts.next().unwrap_or("").trim().to_lowercase());
        let words: Vec<String> = parts.map(str::to_string).collect();
        let actions = match crate::input::parse(&words) {
            Ok(a) => a,
            Err(e) => {
                let _ = req.reply.send(Err(e));
                return;
            }
        };
        let what = crate::input::summary(&actions);
        let here = self.machine();
        if machine.is_empty() || machine == here {
            let refused = if crate::config::staging() {
                Some("a staging window never moves the mouse or presses keys (it would be the real screen's)".to_string())
            } else if !self.cfg.settings.input_control {
                Some("the mouse and keyboard are off on this machine: Settings > This machine turns them on (they're off unless the person turns them on)".to_string())
            } else if cfg!(windows) || cfg!(target_os = "macos") {
                Some("pingpong input works on Linux desktops only, for now".to_string())
            } else {
                None
            };
            if let Some(why) = refused {
                let _ = req.reply.send(Err(why));
                return;
            }
            let who = if from.is_empty() { "you".to_string() } else { from };
            self.chat_note(&format!("{who} is using the mouse and keyboard on {here}: {what}"));
            std::thread::spawn(move || {
                let _ = req.reply.send(crate::input::local(&actions));
            });
            return;
        }
        let tab = self.tabs.iter_mut().find(|t| t.state == State::Connected && (t.far.as_ref().is_some_and(|(m, _)| *m == machine) || t.host.title().to_lowercase() == machine.to_lowercase()));
        match tab {
            None => {
                let _ = req.reply.send(Err(format!("there's no connection to {machine} in this window (one is needed to reach its mouse and keyboard)")));
            }
            Some(t) if t.os.as_deref() != Some("Linux") => {
                let _ = req.reply.send(Err(format!("pingpong input works on Linux desktops only, for now ({machine} isn't one)")));
            }
            Some(t) => {
                let command = crate::input::remote_command(&actions);
                let reply = req.reply;
                t.ask_server(Waiting::Input(from, what, reply), |id| Cmd::Exec { id, command });
            }
        }
    }

    /// The other machine's pictures that `pingpong screen` waits on, and the ones "To chat" sends.
    fn screens(&mut self) {
        let now = Instant::now();
        for p in std::mem::take(&mut self.pending_shots) {
            let tab = self.tabs.iter().find(|t| t.id == p.tab);
            let machine = tab.and_then(|t| t.far.as_ref().map(|(m, _)| m.clone())).unwrap_or_default();
            match tab {
                Some(t) if t.screen.seq > p.seq => {
                    let shot = if t.is_windows() {
                        shot::Shot { bytes: t.screen.bytes.clone(), ext: "jpg", screen: shot::read_shot_result(&t.screen.result), note: String::new() }
                    } else {
                        shot::Shot { bytes: t.screen.bytes.clone(), ext: "png", screen: t.screen.covers, note: String::new() }
                    };
                    let wsl = cfg!(windows) && !p.from.is_empty();
                    std::thread::spawn(move || {
                        let shot = match p.area {
                            Some(a) => shot::crop(&shot, a),
                            None => Ok(shot),
                        };
                        let _ = p.reply.send(shot.and_then(|s| shot_answer(&s, p.grid, &machine, wsl)));
                    });
                }
                Some(t) if t.screen.failed > p.failed => {
                    let _ = p.reply.send(Err(format!("no picture came from {machine}: {}", t.screen.note)));
                }
                Some(t) if now < p.until && t.state == State::Connected => self.pending_shots.push(p),
                Some(t) => {
                    let _ = p.reply.send(Err(format!("no picture came from {machine}: {}", if t.screen.note.is_empty() { "nobody may be signed in at its screen" } else { &t.screen.note })));
                }
                None => {
                    let _ = p.reply.send(Err("the connection to that machine was closed".into()));
                }
            }
        }
        let m = self.machine();
        let mut posts = Vec::new();
        for t in &mut self.tabs {
            if std::mem::take(&mut t.screen.to_chat) && !t.screen.bytes.is_empty() {
                let far = t.far.as_ref().map(|(n, _)| n.clone()).unwrap_or_else(|| t.host.name.clone());
                posts.push((far, t.screen.bytes.clone()));
            }
        }
        for (far, bytes) in posts {
            match chat::store_bytes(&chat::files_dir(), &format!("screen-{far}.jpg"), &bytes) {
                Ok((stored, size)) => {
                    let caption = format!("{far}'s screen at {}", chrono::Local::now().format("%H:%M"));
                    let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::File, "", &chat::file_text(&stored, size, &caption));
                    let _ = self.chat_post(l);
                }
                Err(e) => self.chat_error = Some(format!("The picture couldn't be kept: {e}")),
            }
        }
    }

    /// One request from the `pingpong` command.
    fn control(&mut self, verb: &str, tab: &str, arg: &[u8]) -> Result<String, String> {
        let state_word = |t: &Tab| match &t.state {
            State::Connecting => "connecting".to_string(),
            State::Connected => "connected".to_string(),
            State::Closed(why) if t.retry_at.is_some() => format!("reconnecting ({why})"),
            State::Closed(why) => format!("closed ({why})"),
        };
        match verb {
            "list" => {
                let mut out = String::from("tabs:\n");
                for (i, t) in self.tabs.iter().enumerate() {
                    out += &format!("  {}  {}  {}{}\n", i + 1, t.host.title(), state_word(t), t.os.as_ref().map(|o| format!("  {o}")).unwrap_or_default());
                }
                if self.tabs.is_empty() {
                    out += "  (none open)\n";
                }
                out += "connections:\n";
                for h in &self.cfg.hosts {
                    out += &format!("  {}  {}@{}:{}\n", h.title(), h.user, h.address, h.port);
                }
                Ok(out)
            }
            // `pingpong` with nothing after it while this window is open: this window, brought forward
            "show" => {
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                Ok(String::new())
            }
            "load" => Ok(self.loads_said()),
            "status" => {
                let rows = self.agent_status();
                let open = self.open_tasks();
                let json = arg == b"json";
                if json {
                    return Ok(chat::status_shown(&rows, &open, chat::now(), true));
                }
                let mut out = String::new();
                for h in &self.cfg.hosts {
                    let tab = self.tabs.iter().find(|t| t.host.title() == h.title());
                    let line = match tab {
                        Some(t) if t.state == State::Connected => format!("connected  {}", t.stats.clone().unwrap_or_default()),
                        Some(t) => state_word(t),
                        None => match self.reach.get(&format!("{}:{}", h.address.trim(), h.port)) {
                            Some(Reach::Up) => "up (not connected)".to_string(),
                            Some(Reach::Down) => "down (no answer)".to_string(),
                            None => "not checked".to_string(),
                        },
                    };
                    out += &format!("{}  {}\n", h.title(), line);
                }
                Ok(out + &chat::status_shown(&rows, &open, chat::now(), false) + &schedule::shown(&schedule::queued(&self.chat.lines), chat::now()))
            }
            // pingpong stats (tab: json, page or nothing, or cost: whether that has been read; arg: the period and what the rows are, a line each, as given)
            "stats" => {
                let arg = String::from_utf8_lossy(arg);
                let (since, by) = arg.split_once('\n').unwrap_or((&arg, ""));
                let (since, by) = crate::stats::asked(since, by)?;
                let (cost, _) = self.costs.of(since, || {});
                if tab == "cost" {
                    return Ok(if cost.is_some() { "read" } else { "reading" }.into());
                }
                let s = crate::stats::of(&self.chat.lines, since, by, chat::now(), cost);
                Ok(match tab {
                    "json" => s.json(),
                    "page" => s.page(),
                    _ => s.shown(),
                })
            }
            // pingpong tasks: arg is a word a line (json, stuck, agent NAME)
            "tasks" => {
                let words = String::from_utf8_lossy(arg).to_string();
                let agent = words.lines().find_map(|l| l.strip_prefix("agent ")).map(|a| a.trim().to_lowercase());
                let has = |w: &str| words.lines().any(|l| l == w);
                let all = chat::tasks(&self.chat.lines);
                if has("trees") {
                    return Ok(chat::requests_json(&all, chat::now()));
                }
                if has("times") {
                    return Ok(crate::cost::tasks_json(&all));
                }
                if let Some(id) = words.lines().find_map(|l| l.strip_prefix("request ")) {
                    return chat::request_shown(&all, id.trim(), chat::now());
                }
                Ok(chat::tasks_shown(&all, &self.open_tasks(), chat::now(), agent.as_deref(), has("stuck"), has("json")))
            }
            // pingpong task ID [--json]: arg is the id, then "json" on a line of its own
            "task" => {
                let words = String::from_utf8_lossy(arg).to_string();
                let id = words.lines().next().unwrap_or("").trim().to_string();
                chat::task_story_shown(&self.chat.lines, &id, words.lines().any(|l| l == "json"))
            }
            // an agent closes a task (tab: done or failed; arg: who, then [ID] SUMMARY)
            // claims, the merge queue, reminders and dropping a task (tab: which; arg: who, then the
            // words a line each)
            "tools" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let mut words: Vec<String> = text.split('\n').map(str::to_string).collect();
                let who = words.remove(0).trim().to_lowercase();
                words.retain(|w| !w.is_empty());
                let repo_is_last = words.last().is_some_and(|w| w.starts_with("@repo="));
                let repo = words.last().and_then(|w| w.strip_prefix("@repo=")).unwrap_or("").to_string();
                if repo_is_last {
                    words.pop();
                }
                self.tools_verb(tab, &who, words, &repo)
            }
            // which task that would close (arg: as close-task's): its id
            "task-to-close" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let (who, rest) = text.split_once('\n').unwrap_or((text.as_str(), ""));
                chat::task_to_close(&self.chat.lines, &who.trim().to_lowercase(), rest, chat::now()).map(|(task, _)| task.id)
            }
            // (done: the points of its report may follow, a line each)
            "close-task" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let (who, rest) = text.split_once('\n').unwrap_or((text.as_str(), ""));
                let who = who.trim().to_lowercase();
                if !chat::good_name(&who) {
                    return Err(format!("pingpong {tab} is for an agent: whose task? (--from NAME)"));
                }
                let (rest, points) = if tab == "done" { rest.split_once('\n').unwrap_or((rest, "")) } else { (rest, "") };
                let (task, summary) = chat::task_to_close(&self.chat.lines, &who, rest, chat::now())?;
                if summary.is_empty() {
                    return Err(format!("say what was done, or why it failed or is stuck: pingpong {tab} \"...\""));
                }
                let m = self.machine();
                if tab == "blocked" {
                    let l = self.chat.line(&m, &who, false, chat::Kind::Blocked, &task.from, &chat::blocked_text(&task.id, &summary));
                    return self.chat_post(l).map(|_| format!("marked {} blocked (it stays open; done, failed or anything you say clears it): {}\n", task.id, task.text.chars().take(80).collect::<String>()));
                }
                if let Some(report) = crate::report::kept_text(&task.id, points, &crate::report::others(&self.chat.lines, &task.id)) {
                    let l = self.chat.line(&m, &who, false, chat::Kind::Got, "", &report);
                    self.chat_post(l)?;
                }
                let l = self.chat.line(&m, &who, false, chat::Kind::Done, &task.from, &chat::done_text(&task.id, tab == "done", &summary));
                self.chat_post(l).map(|_| format!("{} {}: {}\n", if tab == "done" { "closed" } else { "closed as failed" }, task.id, task.text.chars().take(80).collect::<String>()))
            }
            // pingpong wait: with no arg, where the conversation stands now (a line count); with one,
            // the first line since then in which the agent (tab) says something or closes a task
            "wait" => {
                let name = tab.trim().to_lowercase();
                let from = String::from_utf8_lossy(arg).trim().parse::<usize>().ok();
                let len = self.chat.lines.len();
                let Some(from) = from else { return Ok(format!("{len}\n")) };
                Ok(match chat::heard_from(&self.chat.lines, from, &name) {
                    Some(l) => {
                        use chrono::{Local, TimeZone};
                        let at = Local.timestamp_opt(l.time as i64, 0).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default();
                        format!("{len}\n{at}  {}: {}\n", l.from, l.shown())
                    }
                    None => format!("{len}\n"),
                })
            }
            "open" => {
                let lower = tab.trim().to_lowercase();
                let Some(h) = self.cfg.hosts.iter().find(|h| h.title().to_lowercase() == lower).cloned() else {
                    return Err(format!("there's no saved connection called \"{}\"", tab.trim()));
                };
                let ctx = self.ctx.clone();
                self.open(h, &ctx);
                Ok(format!("opened tab {}\n", self.tabs.len()))
            }
            "close" => {
                let i = self.find_tab(tab)?;
                self.close_tab(i);
                Ok(String::new())
            }
            "send" => {
                let i = self.find_tab(tab)?;
                let t = &mut self.tabs[i];
                if t.state != State::Connected {
                    return Err(format!("{} isn't connected ({})", t.host.title(), state_word(t)));
                }
                t.send_input(arg.to_vec());
                Ok(String::new())
            }
            "read" => {
                let i = self.find_tab(tab)?;
                let t = &mut self.tabs[i];
                let lines = String::from_utf8_lossy(arg).trim().parse::<usize>().ok();
                Ok(match lines {
                    Some(n) => t.term.history(n.clamp(1, 100_000)),
                    None => {
                        let mut text = t.term.text().trim_end().to_string();
                        text.push('\n');
                        text
                    }
                })
            }
            // (the finished lines only: what's read back from a mark starts at a line's start)
            "mark" => {
                let t = &self.tabs[self.find_tab(tab)?];
                Ok(format!("{}\n", t.text_base + t.text.len() as u64))
            }
            "since" => {
                let t = &self.tabs[self.find_tab(tab)?];
                let from: u64 = String::from_utf8_lossy(arg).trim().parse().map_err(|_| "since wants a number".to_string())?;
                let mut at = (from.saturating_sub(t.text_base) as usize).min(t.text.len());
                while !t.text.is_char_boundary(at) {
                    at += 1;
                }
                Ok(format!("{}\n{}{}", t.text_total(), &t.text[at..], t.plain.pending()))
            }
            "log" => {
                let t = &self.tabs[self.find_tab(tab)?];
                match &t.log {
                    Some((path, _)) => Ok(format!("{}\n", path.display())),
                    None => Err("session logs are off (Settings > Keep a log of each session)".into()),
                }
            }
            // a message for the chat. tab: its kind; arg: who it's from (empty: the person), who it's
            // to, and its text, a line each
            "post" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let mut parts = text.splitn(3, '\n');
                let (from, to, text) = (parts.next().unwrap_or("").trim(), parts.next().unwrap_or("").trim().trim_start_matches('@').to_lowercase(), parts.next().unwrap_or("").trim());
                // the old board commands, on the forum: add replies to the current project's thread, rule to
                // the Rules thread, set (all of it, in the old two halves) replies to each with its half
                if matches!(tab, "board-add" | "board-rule" | "board") {
                    let who = if from.is_empty() { format!("you@{}", self.machine()) } else { from.to_string() };
                    let parts: Vec<(&str, String)> = match tab {
                        "board-add" => vec![("Projects", text.to_string())],
                        "board-rule" => vec![("Rules", text.to_string())],
                        _ => {
                            let (rules, project) = chat::board_parts(text);
                            vec![("Rules", rules), ("Projects", project)]
                        }
                    };
                    for (cat, part) in parts.into_iter().filter(|(_, p)| !p.trim().is_empty()) {
                        let all = chat::threads(&self.chat.lines);
                        let found = if cat == "Rules" { chat::rules_thread(&all) } else { chat::project_thread(&all) }.map(|t| t.id.clone());
                        match found {
                            Some(id) => self.board_write(&who, from.is_empty(), chat::Kind::Post, &id, "", &part)?,
                            None => self.board_write(&who, from.is_empty(), chat::Kind::Topic, cat, if cat == "Rules" { "General rules" } else { "Current project" }, &part)?,
                        };
                    }
                    return Ok(String::new());
                }
                let kind = match tab {
                    "say" => chat::Kind::Say,
                    "order" => chat::Kind::Order,
                    "stop" => chat::Kind::Stop,
                    "kill" => chat::Kind::Kill,
                    "model" => chat::Kind::Model,
                    "board" => chat::Kind::Board,
                    "rename-here" if !self.agents.contains(&to) => return Err(format!("no agent called {to} here")),
                    "rename" | "rename-here" if !chat::good_name(&text.to_lowercase()) => return Err("a name is lowercase letters, digits, - and _ (24 at most), and not \"all\"".into()),
                    "rename" | "rename-here" => chat::Kind::Rename,
                    "ask" => chat::Kind::Ask,
                    _ => return Err("a message is say, order, stop, kill, model, board or ask".into()),
                };
                if kind == chat::Kind::Ask {
                    // (to: the person; text: the question and its choices, already in an ask's form)
                    if from.is_empty() {
                        return Err("pingpong ask is for an agent to ask you something (--from NAME)".into());
                    }
                    if chat::read_ask(text).0.is_empty() {
                        return Err("there's no question".into());
                    }
                    let m = self.machine();
                    let l = self.chat.line(&m, from, false, kind, "you", text);
                    let id = l.id.clone();
                    return self.chat_post(l).map(|_| format!("{id}\n"));
                }
                // (order any --needs: the agent is picked here, and the answer says which)
                let picked = match to.strip_prefix("any ").filter(|_| kind == chat::Kind::Order) {
                    Some(needs) => Some(self.pick_agent(needs, from)?),
                    None => None,
                };
                let to = picked.clone().unwrap_or(to);
                // (an agent's message, not the person's: past the cap it's cut, and says so; secrets go first,
                // or half of one could be left at the cut)
                let capped;
                let text = if !from.is_empty() && matches!(kind, chat::Kind::Say | chat::Kind::Order) {
                    capped = crate::limits::cut(&crate::redact::redact(text), self.cfg.settings.message_kb as usize * 1024);
                    capped.as_str()
                } else {
                    text
                };
                if kind == chat::Kind::Board && text.len() > chat::BOARD_MAX {
                    return Err(format!("the board holds {} bytes at most, and that's {}: nothing was changed", chat::BOARD_MAX, text.len()));
                }
                if !matches!(kind, chat::Kind::Say | chat::Kind::Board) && to.is_empty() {
                    return Err("who is it for?".into());
                }
                if matches!(kind, chat::Kind::Say | chat::Kind::Order | chat::Kind::Model) && text.is_empty() {
                    return Err(format!("there's no text (pingpong {} {}TEXT)", match kind { chat::Kind::Order => "order", chat::Kind::Model => "model", _ => "say" }, if kind == chat::Kind::Order { "NAME " } else { "" }));
                }
                let m = self.machine();
                let who = if from.is_empty() { format!("you@{m}") } else { from.to_string() };
                // a long say goes as a report: its first sentence here, all of it in a shared file
                if kind == chat::Kind::Say && text.chars().count() > chat::SAY_MAX {
                    let (stored, _) = chat::store_text(&chat::files_dir(), "message.txt", text)?;
                    let short = chat::report_text("", &crate::redact::redact(text), &stored);
                    let l = self.chat.line(&m, &who, from.is_empty(), chat::Kind::File, "", &chat::file_text(&stored, text.len() as u64, "the whole message"));
                    self.chat_post(l)?;
                    return self.chat_say(&who, from.is_empty(), &to, &short).map(|_| format!("That was over {} characters: the chat has its first sentence, and the whole of it is in a file.\n", chat::SAY_MAX));
                }
                let known = |name: &str| matches!(name, "all" | "everyone" | "you") || self.agents.iter().any(|a| a == name) || self.far_agents().iter().any(|(_, a)| a == name) || chat::remembered().iter().any(|r| r.name == name) || self.offline_agents().iter().any(|(_, a, _)| a == name);
                let running = || {
                    let all: Vec<String> = self.agents.iter().cloned().chain(self.far_agents().into_iter().map(|(m, a)| format!("{a} (on {m})"))).collect();
                    if all.is_empty() { "No agents are running.".to_string() } else { format!("Running: {}", all.join(", ")) }
                };
                // (from the person, it's a switch: see Kind::Model)
                if kind == chat::Kind::Model && from.is_empty() && !chat::good_model(text) {
                    return Err("pingpong agent model NAME MODEL: the model's name as the agent's program knows it, in one word".into());
                }
                // (an order, a stop, an end or a switch for nobody: refused, and said so to whoever asked)
                if matches!(kind, chat::Kind::Order | chat::Kind::Stop | chat::Kind::Kill) || (kind == chat::Kind::Model && from.is_empty()) {
                    let name = to.trim().trim_start_matches('@').to_lowercase();
                    if !known(&name) {
                        return Err(format!("there's no agent called {name}: nothing was {}. {}", if kind == chat::Kind::Order { "sent" } else { "done" }, running()));
                    }
                }
                if let Some(on) = chat::after_of(text).filter(|_| kind == chat::Kind::Order) {
                    chat::after_allowed(&chat::tasks(&self.chat.lines), on)?;
                }
                if matches!(kind, chat::Kind::Say | chat::Kind::Order) {
                    // (said to everyone, but a tag that names no agent reaches nobody: the sayer is told)
                    let missing: Vec<String> = chat::mentions(text).into_iter().filter(|n| !known(n)).collect();
                    let warn = if kind == chat::Kind::Say && !missing.is_empty() {
                        format!("Said in the chat, but there's no agent called {}, so nobody was told directly. {}\n", missing.join(" or "), running())
                    } else {
                        String::new()
                    };
                    // handing work out: what's in hand already comes first, so the same piece isn't given twice
                    let giving = kind == chat::Kind::Order || chat::mentions(text).iter().any(|n| known(n));
                    let held = if giving { self.in_hand_now() } else { Vec::new() };
                    let first = if held.is_empty() { String::new() } else { format!("In hand already (if this is one of them, pingpong drop ID takes it back): {}\n", crate::tools::in_hand_shown(&held.iter().collect::<Vec<_>>(), chat::now(), 5)) };
                    // (urgent to a program agent: said, not pretended)
                    let name = to.trim().trim_start_matches('@').to_lowercase();
                    let urgent = if kind == chat::Kind::Order && text.starts_with(chat::URGENT) && chat::is_program(&self.chat.lines, &name) {
                        format!("{name} is a program, not Claude Code (--turns or --run): there's no way in mid-run, so this reaches it when it next takes input, like any order.\n")
                    } else {
                        String::new()
                    };
                    return self.chat_say(&who, from.is_empty(), &to, text).map(|_| picked.map(|name| format!("Given to {name}.\n")).unwrap_or_default() + &first + &warn + &urgent);
                }
                let l = self.chat.line(&m, &who, from.is_empty(), kind, &to, text);
                self.chat_post(l).map(|_| String::new())
            }
            // a file for the chat. arg: who it's from (empty: the person), its path, the caption; a line each
            "file" | "report" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let mut parts = text.splitn(3, '\n');
                let (from, path, words) = (parts.next().unwrap_or("").trim().to_string(), parts.next().unwrap_or("").trim().to_string(), parts.next().unwrap_or("").trim().to_string());
                let source = PathBuf::from(&path);
                // (a report's text goes without its secrets; a file is shared as it is)
                let body = if verb == "report" { std::fs::read_to_string(&source).ok().map(|t| crate::redact::redact(&t)) } else { None };
                let (stored, size) = match &body {
                    Some(t) => chat::store_text(&chat::files_dir(), &source.file_name().unwrap_or_default().to_string_lossy(), t)?,
                    None => chat::store_file(&chat::files_dir(), &source)?,
                };
                let m = self.machine();
                let who = if from.is_empty() { format!("you@{m}") } else { from };
                if verb == "file" {
                    let l = self.chat.line(&m, &who, who.starts_with("you@"), chat::Kind::File, "", &chat::file_text(&stored, size, &words));
                    self.chat_post(l)?;
                    return Ok(format!("Shared {} ({}): pingpong files shows where it is.\n", chat::original_name(&stored), chat::file_size(size)));
                }
                // a report: the file, then its summary (or its first line) as the message, naming the file
                let body = body.unwrap_or_else(|| String::from_utf8_lossy(&std::fs::read(&source).unwrap_or_default()).to_string());
                let l = self.chat.line(&m, &who, who.starts_with("you@"), chat::Kind::File, "", &chat::file_text(&stored, size, "the full report"));
                self.chat_post(l)?;
                let short = chat::report_text(&words, &body, &stored);
                self.chat_say(&who, who.starts_with("you@"), "", &short).map(|_| String::new())
            }
            // the shared files here, newest last, with their paths (tab: who asks; on Windows an agent's are WSL paths)
            "files" if tab == "web" => {
                // for the phone's page: stored name, name, size, who, caption, and when it was sent (seconds
                // since 1970); a tab between
                let dir = chat::files_dir();
                Ok(self.chat.lines.iter().rev().filter(|l| l.kind == chat::Kind::File).filter_map(|l| chat::read_file_text(&l.text).map(|f| (l, f))).filter(|(_, (stored, _, _))| dir.join(stored).is_file())
                    .map(|(l, (stored, size, caption))| format!("{stored}\t{}\t{}\t{}\t{}\t{}\n", chat::original_name(&stored), chat::file_size(size), l.from, caption.replace(['\t', '\n'], " "), l.time)).collect())
            }
            "files" => {
                let wsl = cfg!(windows) && !tab.trim().is_empty();
                let dir = chat::files_dir();
                let mut out = String::new();
                for l in self.chat.lines.iter().filter(|l| l.kind == chat::Kind::File) {
                    let Some((stored, size, caption)) = chat::read_file_text(&l.text) else { continue };
                    if !dir.join(&stored).is_file() {
                        continue;
                    }
                    let caption = if caption.is_empty() { String::new() } else { format!("  {caption}") };
                    out += &format!("{}  {} ({}){caption}\n    {}\n", l.from, chat::original_name(&stored), chat::file_size(size), chat::local_path(&dir, &stored, wsl));
                }
                Ok(if out.is_empty() { "No shared files here (they're kept for two weeks).\n".to_string() } else { out })
            }
            // the shared clipboard. tab: "get" (arg: who asks) or "set" (arg: who, then the text)
            "clip" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let (from, body) = text.split_once('\n').unwrap_or((&text, ""));
                if tab == "get" {
                    return match (self.newest_clip_line(false), self.newest_clip(false)) {
                        (_, Some((_, t))) => Ok(t),
                        (Some(l), None) => Err(format!("the newest clip (from {}) is still on its way: it went as a file, and the file isn't here yet", l.from)),
                        (None, None) => Err("nothing has been shared on the clipboard yet".into()),
                    };
                }
                if body.is_empty() {
                    return Err("there's no text to share".into());
                }
                let m = self.machine();
                let who = if from.trim().is_empty() { format!("you@{m}") } else { from.trim().to_string() };
                self.share_clip(&who, from.trim().is_empty(), body).map(|_| String::new())
            }
            // open a link or a file on the other machine. arg: who asks, the machine (empty: the other
            // one), and the link or the file's path; a line each
            "open-on" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let mut parts = text.splitn(3, '\n');
                let (from, asked, what) = (parts.next().unwrap_or("").trim().to_string(), parts.next().unwrap_or("").trim().to_string(), parts.next().unwrap_or("").trim().to_string());
                let machine = clip::other_machine(&self.other_machines(), &asked)?;
                let m = self.machine();
                let human = from.is_empty();
                let who = if human { format!("you@{m}") } else { from };
                let target = if clip::safe_url(&what) {
                    clip::Target::Url(what.clone())
                } else if what.contains("://") || what.starts_with("mailto:") {
                    return Err(format!("{what}: only web pages (http, https) and mail links are opened on another machine"));
                } else {
                    let (stored, size) = chat::store_file(&chat::files_dir(), &PathBuf::from(&what))?;
                    let l = self.chat.line(&m, &who, human, chat::Kind::File, "", &chat::file_text(&stored, size, &format!("to open on {machine}")));
                    self.chat_post(l)?;
                    clip::Target::File(stored)
                };
                let l = self.chat.line(&m, &who, human, chat::Kind::Open, &machine, &clip::open_text(&target));
                self.chat_post(l)?;
                Ok(if human { format!("Opening it on {machine}.\n") } else { format!("Asked {machine} to open it: it opens when the person there presses Open in the chat.\n") })
            }
            // pingpong caps (tab: empty; NAME or nothing, then "json" or nothing); pingpong caps set (tab: the agent, its words checked)
            "caps" if !tab.is_empty() => {
                let (name, text) = (tab.trim().to_lowercase(), String::from_utf8_lossy(arg).into_owned());
                if !chat::good_name(&name) {
                    return Err("pingpong caps set is for an agent (--from NAME)".into());
                }
                let words: Vec<String> = text.lines().skip(1).map(String::from).collect();
                let l = self.chat.line(&self.machine(), &name, false, chat::Kind::Got, "", &crate::caps::declared_text(&words)?);
                self.chat_post(l)?;
                if !config::staging() {
                    self.write_caps();
                }
                Ok(crate::caps::shown(&name, &self.machine(), &crate::caps::of(&self.chat.lines, &name)))
            }
            "caps" => {
                let arg = String::from_utf8_lossy(arg);
                let (name, json) = arg.split_once('\n').unwrap_or((&arg, ""));
                if !config::staging() {
                    self.write_caps();
                }
                let all: Vec<_> = self.all_agents().into_iter().filter(|(_, a)| name.is_empty() || a == name).map(|(m, a)| { let c = crate::caps::of(&self.chat.lines, &a); (a, m, c) }).collect();
                match all.as_slice() {
                    [] if !name.is_empty() => Err(format!("there's no agent called {name} running (pingpong status shows them)")),
                    _ if json == "json" => Ok(crate::caps::json(&all)),
                    [(a, m, c)] if !name.is_empty() => Ok(crate::caps::shown(a, m, c)),
                    [] => Ok("No agents are running.\n".into()),
                    _ => Ok(all.iter().map(|(a, m, c)| format!("{a} (on {m}): {}\n", crate::caps::short(c))).collect()),
                }
            }
            // pingpong listen NAME, asked every second and a half: NAME counts as an agent here while it
            // asks; what's waiting for it is taken (empty: nothing yet). First time on an older
            // version of the instructions: what changed is the first thing waiting.
            "listen" => {
                let name = tab.trim().to_lowercase();
                if !chat::good_name(&name) {
                    return Err("pingpong listen NAME: a name is lowercase letters, digits, - and _".into());
                }
                let dir = chat::inbox_dir();
                if !self.listeners.contains_key(&name) && !self.agents.contains(&name) {
                    chat::tell_changes(&dir, &name);
                }
                self.listeners.insert(name.clone(), Instant::now());
                self.add_listeners();
                let lines = self.take_inbox(&name, false)?;
                Ok(if lines.is_empty() { String::new() } else { chat::inbox_shown(&lines) })
            }
            // an agent's hook after each tool call (tab: its name): what may reach it mid-job, read now;
            // nothing when there's nothing, since it runs all the time
            "inbox-step" => {
                let name = tab.trim().to_lowercase();
                if !chat::good_name(&name) {
                    return Ok(String::new());
                }
                let lines = self.take_inbox(&name, true)?;
                Ok(if lines.is_empty() { String::new() } else { chat::inbox_shown(&lines) })
            }
            // an agent reads its inbox (tab: its name): the messages in full, and they're read now
            "inbox" => {
                let name = tab.trim().to_lowercase();
                if !chat::good_name(&name) {
                    return Err("whose inbox? (pingpong inbox --from NAME)".into());
                }
                let lines = self.take_inbox(&name, false)?;
                Ok(chat::inbox_shown(&lines))
            }
            "chat" => {
                use chrono::{Local, TimeZone};
                let arg = String::from_utf8_lossy(arg).to_string();
                let (n, by) = arg.split_once('\n').unwrap_or((arg.as_str(), ""));
                let n = n.trim().parse::<usize>().unwrap_or(30);
                let by = by.trim();
                // (--by NAME: that sender's last n lines, its older names too; else the last n of all)
                let picked: Vec<usize> = if by.is_empty() {
                    (self.chat.lines.len().saturating_sub(n)..self.chat.lines.len()).filter(|&i| !self.chat.lines[i].kind.hidden()).collect()
                } else {
                    let all = chat::lines_by(&self.chat.lines, by);
                    if all.is_empty() {
                        return Ok(format!("nothing from {by} in the chat\n"));
                    }
                    all[all.len().saturating_sub(n)..].to_vec()
                };
                // (tab: who asks; an agent on Windows runs in WSL, and gets its paths)
                let wsl = cfg!(windows) && !tab.trim().is_empty();
                let dir = chat::files_dir();
                let state = |l: &chat::Line| match (l.kind, chat::ask_state(&self.chat.lines, l)) {
                    (chat::Kind::Ask, chat::AskState::Answered(c)) => format!("  (answered: {c})"),
                    (chat::Kind::Ask, chat::AskState::Open) => "  (waiting for an answer)".to_string(),
                    (chat::Kind::Ask, chat::AskState::Unanswered) => "  (unanswered)".to_string(),
                    _ => String::new(),
                };
                Ok(picked.iter().map(|&i| &self.chat.lines[i]).map(|l| format!("{}  {}: {}{}\n", Local.timestamp_opt(l.time as i64, 0).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default(), l.from, chat::with_paths(&l.shown(), &dir, wsl), state(l))).collect())
            }
            "search" => Ok(chat::search_shown(&self.chat.lines, &String::from_utf8_lossy(arg), tab == "board")),
            "asks" => Ok(chat::asks_shown(&self.chat.lines)),
            "attach" => {
                let name = tab.trim().trim_start_matches('@').to_lowercase();
                let machine = if self.agents.contains(&name) { None } else { Some(self.far_agents().into_iter().find(|(_, a)| *a == name).map(|(m, _)| m).ok_or(format!("there's no agent called {name}"))?) };
                self.open_agent(&name, machine);
                Ok(String::new())
            }
            // the board as a forum (tab: who asks; its unread counts are theirs)
            "board" => {
                let reader = if tab.trim().is_empty() { "you".to_string() } else { tab.trim().to_lowercase() };
                if !tab.is_empty() && arg != b"--all" && chat::good_name(&reader) {
                    let watches = chat::watching(&chat::inbox_dir(), &reader);
                    Ok(crate::board::digest(&self.chat.lines, &self.board_seen, &reader, &watches, chat::now()))
                } else {
                    Ok(chat::board_shown(&self.chat.lines, &self.board_seen, &reader, chat::now(), Some(&self.running_names())))
                }
            }
            // the forum's other commands (tab: which; arg: who, then its words, a line each)
            "forum" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let mut parts = text.split('\n');
                let from = parts.next().unwrap_or("").trim().to_lowercase();
                let words: Vec<String> = parts.map(str::to_string).collect();
                let m = self.machine();
                let (who, human) = if from.is_empty() { (format!("you@{m}"), true) } else { (from.clone(), false) };
                let reader = if from.is_empty() { "you".to_string() } else { from.clone() };
                let all = chat::threads(&self.chat.lines);
                let thread = |what: Option<&String>| -> Result<chat::Thread, String> {
                    let what = what.map(String::as_str).unwrap_or("");
                    if what.trim().is_empty() {
                        return Err(format!("which thread? (pingpong board {tab} THREAD ...; pingpong board lists them, each with its #name)"));
                    }
                    chat::find_thread(&all, what).cloned().ok_or_else(|| format!("there's no thread \"{what}\" (pingpong board lists them, each with its #name)"))
                };
                match tab {
                    "read" => {
                        // (replies newest first; --oldest for the other way)
                        let oldest = words.iter().any(|w| w == "--oldest");
                        let words: Vec<String> = words.iter().filter(|w| *w != "--oldest").cloned().collect();
                        let t = thread(words.first())?;
                        if !human {
                            let mark = self.chat.line(&m, &who, false, chat::Kind::Mark, &t.id, &crate::board::receipt(&t));
                            self.store_line(mark)?;
                        }
                        self.board_seen.insert((reader, t.id.clone()), t.posts.len());
                        self.board_seen_save();
                        let dir = chat::files_dir();
                        Ok(crate::board::read(t, &all, !oldest, &dir, cfg!(windows) && !from.is_empty()))
                    }
                    "post" => {
                        // (--under PARENT first: the new thread sits under that one)
                        let (under, words) = if words.first().is_some_and(|w| w == "--under") { (Some(thread(words.get(1))?), words.get(2..).unwrap_or_default().to_vec()) } else { (None, words.clone()) };
                        let (cat, title, body) = (words.first().cloned().unwrap_or_default(), words.get(1).cloned().unwrap_or_default(), words.get(2..).map(|w| w.join("\n")).unwrap_or_default());
                        let cats = chat::categories(&self.chat.lines);
                        let Some(cat) = cats.iter().find(|c| c.eq_ignore_ascii_case(cat.trim())).cloned() else {
                            return Err(format!("there's no category \"{}\": {} (pingpong board category NAME adds one)", cat.trim(), cats.join(", ")));
                        };
                        if title.trim().is_empty() {
                            return Err("pingpong board post CATEGORY \"title\" \"text\"".into());
                        }
                        // (under another thread: in that one's category, whatever was asked)
                        let cat = under.as_ref().map(|p| p.category.clone()).unwrap_or(cat);
                        let id = self.board_write(&who, human, chat::Kind::Topic, &cat, &title, &body)?;
                        if let Some(p) = &under {
                            let l = self.chat.line(&m, &who, human, chat::Kind::Mark, &id, &format!("under\n{}", p.id));
                            self.chat_post(l)?;
                            return Ok(format!("started #{} in {cat}, under #{} {}\n", chat::short_ref(&id), p.short(), p.title));
                        }
                        Ok(format!("started #{} in {cat}\n", chat::short_ref(&id)))
                    }
                    "reply" => {
                        let t = thread(words.first())?;
                        if t.closed {
                            return Err(format!("\"{}\" is closed: no more replies", t.title));
                        }
                        self.board_write(&who, human, chat::Kind::Post, &t.id, "", &words.get(1..).map(|w| w.join("\n")).unwrap_or_default())?;
                        // Replying is not a read receipt for earlier posts.
                        if human {
                            self.board_seen.insert((reader, t.id.clone()), t.posts.len() + 1);
                            self.board_seen_save();
                        }
                        Ok(format!("replied in #{}\n", t.short()))
                    }
                    "category" => {
                        let name = chat::category_name(&words.join(" "));
                        if name.is_empty() {
                            return Err("pingpong board category NAME".into());
                        }
                        if chat::categories(&self.chat.lines).iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                            return Err(format!("there's a category called {name} already"));
                        }
                        let l = self.chat.line(&m, &who, human, chat::Kind::Category, "", &name);
                        self.chat_post(l).map(|_| format!("added the category {name}\n"))
                    }
                    // a post edited or deleted: the user's any, an agent's only its own (and an agent can't
                    // delete a whole thread, which is what deleting a thread's first post would be)
                    "edit" | "delete" => {
                        let what = words.first().cloned().unwrap_or_default();
                        let Some((t, p)) = chat::find_post(&all, &what) else {
                            return Err(format!("there's no post \"{what}\" (pingpong board read THREAD shows each post's #name)"));
                        };
                        if !human && p.from != who {
                            return Err(format!("that post is {}'s: an agent edits and deletes only its own", p.from));
                        }
                        if tab == "delete" && p.id == t.id && !human {
                            return Err("that's the thread's first post: deleting it would delete the thread, which only the user can do".into());
                        }
                        let text = if tab == "edit" { words.get(1..).map(|w| w.join("\n")).unwrap_or_default() } else { "delete".to_string() };
                        if text.trim().is_empty() {
                            return Err("pingpong board edit POST \"the new text\"".into());
                        }
                        let kind = if tab == "edit" { chat::Kind::Edit } else { chat::Kind::Mark };
                        let l = self.chat.line(&m, &who, human, kind, &p.id, text.trim());
                        self.chat_post(l).map(|_| format!("{} post #{} in #{}\n", if tab == "edit" { "edited" } else { "deleted" }, chat::short_ref(&p.id), t.short()))
                    }
                    // a thread put under another, or back on top: the person's, its author's or the lead's
                    "move" if words.get(1).is_some_and(|w| w.starts_with("--under") || w.trim() == "--top") => {
                        let t = thread(words.first())?;
                        let lead = self.chat.lines.iter().rev().find(|l| l.kind == chat::Kind::Lead && l.human).map(|l| l.to.clone()).unwrap_or_default();
                        if !human && who != t.author && (lead.is_empty() || who != lead) {
                            return Err(format!("\"{}\" is {}'s: only its author, the lead or the user moves it", t.title, t.author));
                        }
                        let arg = words[1].trim();
                        let parent = if arg == "--top" {
                            None
                        } else {
                            let p = arg.trim_start_matches("--under").trim().to_string();
                            if p.is_empty() {
                                return Err("pingpong board move THREAD --under PARENT".into());
                            }
                            Some(thread(Some(&p))?)
                        };
                        if let Some(p) = &parent {
                            if p.id == t.id || chat::find_thread(&all, &p.id).is_some_and(|_| chat::is_under(&all, &p.id, &t.id)) {
                                return Err(format!("#{} is {}: a thread can't go under itself or one of its own", p.short(), if p.id == t.id { "the same thread" } else { "under it" }));
                            }
                        }
                        let text = match &parent { Some(p) => format!("under\n{}", p.id), None => "under".to_string() };
                        let l = self.chat.line(&m, &who, human, chat::Kind::Mark, &t.id, &text);
                        self.chat_post(l).map(|_| match &parent { Some(p) => format!("moved #{} under #{} {}\n", t.short(), p.short(), p.title), None => format!("moved #{} back on top\n", t.short()) })
                    }
                    "rename" | "move" => {
                        if !human {
                            return Err(format!("only the user renames or moves a thread: pingpong board {tab} is theirs"));
                        }
                        let t = thread(words.first())?;
                        let to = chat::category_name(&words.get(1..).map(|w| w.join(" ")).unwrap_or_default());
                        if to.is_empty() {
                            return Err(format!("pingpong board {tab} THREAD {}", if tab == "rename" { "\"new title\"" } else { "CATEGORY" }));
                        }
                        let to = if tab == "move" {
                            let cats = chat::categories(&self.chat.lines);
                            cats.iter().find(|c| c.eq_ignore_ascii_case(&to)).cloned().ok_or_else(|| format!("there's no category \"{to}\": {}", cats.join(", ")))?
                        } else {
                            to
                        };
                        let l = self.chat.line(&m, &who, true, chat::Kind::Mark, &t.id, &format!("{tab}\n{to}"));
                        self.chat_post(l).map(|_| format!("{tab}d #{}: {to}\n", t.short()))
                    }
                    // an agent hears, at its next step, about new posts on the threads it watches
                    "watch" | "unwatch" => {
                        if human {
                            return Err(format!("pingpong board {tab} is for an agent (--from NAME): you see the board's new posts in the window"));
                        }
                        let t = thread(words.first())?;
                        chat::watch(&chat::inbox_dir(), &from, &t.id, tab == "watch").map_err(|e| e.to_string())?;
                        self.publish_watches(&from);
                        Ok(if tab == "watch" { format!("watching #{} {}: new posts there reach you at your next step\n", t.short(), t.title) } else { format!("no longer watching #{} {}\n", t.short(), t.title) })
                    }
                    "who" => {
                        let filter = words.join(" ");
                        let only = if filter.trim().is_empty() { None } else { Some(thread(Some(&filter))?) };
                        Ok(crate::board::who(&self.chat.lines, &all, &self.board_seen, &self.all_agents(), only.as_ref(), chat::now()))
                    }
                    "watching" => {
                        let ids = chat::watching(&chat::inbox_dir(), &from);
                        let mine: Vec<String> = all.iter().filter(|t| ids.contains(&t.id)).map(|t| format!("  #{}  {}\n", t.short(), t.title)).collect();
                        Ok(if mine.is_empty() { "You watch no thread (pingpong board watch THREAD).\n".to_string() } else { format!("You watch:\n{}", mine.concat()) })
                    }
                    "pin" | "unpin" | "close" | "open" => {
                        if !human {
                            return Err(format!("only the user pins or closes a thread: pingpong board {tab} is theirs"));
                        }
                        let t = thread(words.first())?;
                        let l = self.chat.line(&m, &who, true, chat::Kind::Mark, &t.id, tab);
                        self.chat_post(l).map(|_| format!("{tab}: #{} {}\n", t.short(), t.title))
                    }
                    _ => Err("pingpong board, board read THREAD, board post CATEGORY TITLE TEXT, board reply THREAD TEXT, board category NAME, board pin|unpin|close|open THREAD".into()),
                }
            }
            // for the phone's page: the questions waiting for the user, and an answer to one
            // an agent asks for one command as root (tab: who; arg: its words, a line each): a question
            // with the exact command, run through sudoplz only on the person's yes
            "root" => {
                let who = tab.trim().to_lowercase();
                if who.is_empty() {
                    return Err("pingpong root is for an agent, to ask you for one root command (--from NAME)".into());
                }
                if !cfg!(unix) {
                    return Err("pingpong root works on Linux only".into());
                }
                if !self.cfg.settings.root_requests {
                    return Err("root commands are turned off here (Settings > This machine > Let agents ask for root commands): nothing was asked".into());
                }
                let words: Vec<String> = String::from_utf8_lossy(arg).split('\n').map(str::to_string).collect();
                let mut words: Vec<String> = if words.len() == 1 && words[0].is_empty() { Vec::new() } else { words };
                // (whose yes the asker's rules want: see control.rs)
                let rule = match words.first().map(String::as_str) {
                    Some("--lead") => Some(crate::rules::Who::Lead),
                    Some("--person") => Some(crate::rules::Who::Person),
                    _ => None,
                };
                if rule.is_some() {
                    words.remove(0);
                }
                chat::root_words(&words)?;
                // (what's shown is what runs: a command that can't be shown whole isn't asked)
                let whole = words.join(" ");
                if crate::redact::redact(&whole) != whole {
                    return Err("that command holds what looks like a password or a key, which the chat doesn't show: put it in a file only you can read, and name the file".into());
                }
                if chat::root_program().is_none() {
                    return Err("sudoplz isn't on this machine's PATH or in ~/.local/bin: pingpong root runs commands through it".into());
                }
                let m = self.machine();
                let l = self.chat.line(&m, &who, false, chat::Kind::Ask, chat::ROOT_TO, &chat::root_ask_text(&m, &words));
                let id = l.id.clone();
                let shown = chat::root_shown(&words);
                self.root_pending.insert(id.clone(), words);
                self.chat_post(l)?;
                if let Some(rule) = rule {
                    self.root_who.insert(id.clone(), rule);
                }
                if rule == Some(crate::rules::Who::Lead) {
                    self.tell_lead(&who, &format!("{who} asks to run as root on {m}: {shown}. On {m}: pingpong root-answer {id} run|refuse \"why\""));
                }
                Ok(format!("{id}\nasked the user. Their answer comes to you like any answer; on a yes the command runs once, and what it printed follows.\n"))
            }
            // an agent's shell command is on the list (tab: who; arg: the rule, the folder, then the
            // command): the person is asked, and its hook comes back for the answer (approve-state)
            "approve" => {
                let who = tab.trim().to_lowercase();
                let text = String::from_utf8_lossy(arg).to_string();
                let mut parts = text.splitn(3, '\n');
                let (rule, cwd, command) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                if who.is_empty() || command.trim().is_empty() {
                    return Err("a step is an agent's command".into());
                }
                let m = self.machine();
                let (lead, rule) = rule.strip_prefix(crate::approve::LEAD).map_or((false, rule), |r| (true, r));
                let shown = crate::approve::question(&m, rule, cwd, command)?;
                let l = self.chat.line(&m, &who, false, chat::Kind::Ask, chat::STEP_TO, &chat::ask_text(&shown, &[chat::ROOT_RUN.to_string(), chat::ROOT_REFUSE.to_string()]));
                let id = l.id.clone();
                self.steps_over(); // (a last run's are closed first)
                self.steps.get_or_insert_default().insert(id.clone(), crate::approve::Step { lead, ..crate::approve::Step::new(&who, &shown) });
                self.chat_post(l)?;
                if lead {
                    self.tell_lead(&who, &format!("{who} asks: {shown}. A rule leaves it to you, or the user: pingpong approve {id} run|refuse \"why\""));
                }
                Ok(id)
            }
            // the lead answers a step a rule leaves to it (tab: the step; arg: who, the choice, why)
            "step-lead" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let mut parts = text.splitn(3, '\n').map(str::trim);
                let (from, choice, why) = (parts.next().unwrap_or("").to_lowercase(), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let (id, m) = (tab.trim().to_string(), self.machine());
                let Some(ask) = chat::open_asks(&self.chat.lines).into_iter().find(|l| l.id == id && chat::is_step_ask(l)).map(|l| l.from.clone()) else {
                    return Err(format!("no step {id} is waiting for an answer"));
                };
                if !id.starts_with(&format!("{m}-")) {
                    let there = id.split('-').next().unwrap_or_default().to_string();
                    return Err(format!("a step is answered on the machine it would run on: {there}"));
                }
                self.steps_over();
                let lead = self.derived().lead.clone();
                if !self.agents.contains(&from) {
                    return Err(format!("{from} isn't running on {m}"));
                }
                let step = self.steps.get_or_insert_default().get(&id).ok_or("that step isn't waiting any more")?;
                let may = crate::approve::lead_may(step, &lead, &from, choice, why);
                crate::phone::record(&from, &format!("approve {id}"), &may.as_ref().map_or_else(|e| format!("refused: {e}"), |_| format!("{choice}: {why}")));
                may?;
                let l = self.chat.line(&m, &from, false, chat::Kind::Answer, &ask, &chat::answer_text(&id, choice));
                self.store_line(l)?;
                self.chat_note(&format!("the lead, {from}, answered {ask}'s step, as the rules let it: {choice}. Why: {why}"));
                self.step_answered(&id, choice, &format!("the lead, {from},"));
                Ok(format!("answered {id}: {choice}\n"))
            }
            // whether another agent is on a file (tab: who asks; arg: the repository, the copy, the path)
            "others-on" => {
                let text = String::from_utf8_lossy(arg).into_owned();
                let p: Vec<&str> = text.splitn(3, '\n').collect();
                let [repo, copy, path] = p[..] else { return Err("a file is: repository, copy, path".into()) };
                let at = crate::claims_files::Place { repo: repo.into(), copy: format!("{}:{copy}", self.machine()), path: crate::redact::redact(path) };
                Ok(crate::claims_files::others(&self.chat.lines, chat::now(), &tab.trim().to_lowercase(), &at).unwrap_or_default())
            }
            // an agent's tool wrote a file (tab: who; arg: its task or "-", the repository, the copy, the path)
            "wrote" => {
                let (who, text) = (tab.trim().to_lowercase(), String::from_utf8_lossy(arg).into_owned());
                let p: Vec<&str> = text.splitn(4, '\n').collect();
                let [task, repo, copy, path] = p[..] else { return Err("a file written is: task, repository, copy, path".into()) };
                if !chat::good_name(&who) || path.is_empty() || path.contains('\n') {
                    return Err("whose file, and which?".into());
                }
                self.file_written(&who, task, crate::claims_files::Place { repo: repo.into(), copy: copy.into(), path: crate::redact::redact(path) }).map(|_| String::new())
            }
            "lead-name" => Ok(self.derived().lead.clone()),
            "approve-state" => {
                self.steps_over();
                let steps = self.steps.get_or_insert_default();
                let Some(s) = steps.get_mut(tab.trim()) else { return Ok("pingpong was started again before the user answered: run it again to ask again".into()) };
                s.polled = Instant::now();
                Ok(match &s.verdict {
                    None => "wait".to_string(),
                    Some(v) => {
                        let v = v.clone().map(|_| "run".to_string()).unwrap_or_else(|why| why);
                        steps.remove(tab.trim());
                        v
                    }
                })
            }
            // the phone app's background check (phone.rs, GET news): arg: since (the chat's length it last saw)
            "news" => {
                let since = String::from_utf8_lossy(arg).trim().parse::<usize>().unwrap_or(0);
                Ok(chat::news_text(env!("CARGO_PKG_VERSION"), &self.chat.lines, since, &self.open_tasks()))
            }
            "asks-open" => Ok(chat::open_asks(&self.chat.lines).iter().map(|l| {
                let (question, choices) = chat::read_ask(&l.text);
                // (a fifth field, "root", marks a root command's question: the phone answers those with
                // root-answer, at its acting level)
                format!("{}\t{}\t{}\t{}\t{}\n", l.id, l.from, question.replace(['\t', '\n'], " "), choices.join("|"), if chat::is_root_ask(l) { "root" } else { "" })
            }).collect()),
            // (answer: any question but a root command's; root-answer: the phone's, at its acting level,
            // the only way in besides a click in this window: the command channel refuses it)
            // the lead answers a root command for the person, once they've had root_lead_minutes to (tab: the
            // ask's id; arg: who, the choice and why, a line each): only the agent /lead names, never the one
            // that asked, and said plainly in the chat and in phone.log
            // (a staging window only: the lead, as /lead @NAME would make it, from the command line; the
            // real window takes a lead only from the person in the chat box)
            "lead" => {
                if !crate::config::staging() {
                    return Err("pingpong lead works in a staging window only: in the real one, type /lead @NAME in the chat box".into());
                }
                let name = tab.trim().trim_start_matches('@').to_lowercase();
                let m = self.machine();
                let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::Lead, &name, "");
                self.chat_post(l).map(|_| if name.is_empty() { "no agent is the lead now (staging)\n".to_string() } else { format!("{name} is the lead (staging)\n") })
            }
            "root-lead" => {
                let text = String::from_utf8_lossy(arg).to_string();
                let mut parts = text.splitn(3, '\n');
                let (from, choice, why) = (parts.next().unwrap_or("").trim().to_lowercase(), parts.next().unwrap_or("").trim().to_string(), parts.next().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" "));
                if from.is_empty() {
                    return Err("pingpong root-answer is for the lead (--from NAME): you answer in the window or on the phone".into());
                }
                let ask = chat::open_asks(&self.chat.lines).into_iter().find(|l| l.id == tab.trim()).cloned();
                let Some(ask) = ask.filter(chat::is_root_ask) else { return Err(format!("there's no root command {} waiting for an answer", tab.trim())) };
                let lead = self.chat.lines.iter().rev().find(|l| l.kind == chat::Kind::Lead && l.human).map(|l| l.to.clone()).unwrap_or_default();
                // (the lead must be an agent running here or on the other machine, not just a name)
                if !lead.is_empty() && from == lead && !self.agents.contains(&lead) && !self.far_agents().iter().any(|(_, a)| *a == lead) {
                    let e = format!("{lead} is the lead but isn't running: a root command waits for the user");
                    crate::phone::record(&from, &format!("root-answer {}", tab.trim()), &format!("refused: {e}"));
                    return Err(e);
                }
                let now = chat::now();
                let wait = match self.root_who.get(&ask.id) {
                    Some(crate::rules::Who::Lead) => 0,
                    Some(_) => return Err("the rules leave that root command to the user alone".into()),
                    None => self.cfg.settings.root_lead_minutes.max(1) * 60,
                };
                let check = chat::root_lead_may(&ask, &lead, &from, &choice, &why, now, wait, &self.machine());
                if let Err(e) = check {
                    crate::phone::record(&from, &format!("root-answer {}", ask.id), &format!("refused: {e}"));
                    return Err(e);
                }
                let m = self.machine();
                // (the answer is the lead's line, not the person's: it closes the question, and the agent
                // that asked has it in its inbox; what runs, runs from here, never from the line)
                let l = self.chat.line(&m, &from, false, chat::Kind::Answer, &ask.from, &chat::answer_text(&ask.id, &choice));
                self.store_line(l.clone())?;
                let held = self.as_held(&l);
                let _ = chat::inbox_add(&chat::inbox_dir(), &ask.from, &held);
                self.root_say(&ask.from, &format!("the lead, {from}, answered {}'s root command{}: {choice}. Why: {why}", ask.from, if wait == 0 { ", as the rules let it".to_string() } else { format!(" for the user (no answer from them in {} min)", wait / 60) }));
                crate::phone::record(&from, &format!("root-answer {}", ask.id), &format!("{choice} for the user: {why}"));
                self.root_answered(&ask.id, &choice);
                Ok(format!("answered {} for the user: {choice}\n", ask.id))
            }
            // (phone-answer: the phone page's, likewise refused by the command channel)
            "answer" | "root-answer" | "phone-answer" => {
                let choice = String::from_utf8_lossy(arg).trim().to_string();
                if verb == "root-answer" && !tab.trim().starts_with(&format!("{}-", self.machine())) {
                    let there = tab.trim().split('-').next().unwrap_or("its machine").to_string();
                    return Err(format!("a root command is answered on the machine it would run on: {there}'s window or phone page"));
                }
                if verb != "root-answer" && chat::open_asks(&self.chat.lines).into_iter().any(|l| l.id == tab.trim() && chat::is_root_ask(l)) {
                    return Err("a root command is approved only in the pingpong window itself, or on its phone page (or by the lead after the wait: pingpong root-answer)".into());
                }
                let step = chat::open_asks(&self.chat.lines).into_iter().any(|l| l.id == tab.trim() && chat::is_step_ask(l));
                if step && verb == "answer" {
                    return Err("a step is approved only in the pingpong window itself, or on its phone page".into());
                }
                if step && !tab.trim().starts_with(&format!("{}-", self.machine())) {
                    let there = tab.trim().split('-').next().unwrap_or("its machine").to_string();
                    return Err(format!("a step is answered on the machine it would run on: {there}'s window or phone page"));
                }
                let ask = chat::open_asks(&self.chat.lines).into_iter().find(|l| l.id == tab.trim()).map(|l| (l.id.clone(), l.from.clone(), chat::read_ask(&l.text).1));
                match ask {
                    Some((id, who, choices)) if choices.contains(&choice) => {
                        let m = self.machine();
                        let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::Answer, &who, &chat::answer_text(&id, &choice));
                        self.chat_post(l)?;
                        // (root-answer: the phone page, by its signed-in owner; the command channel refuses it)
                        if verb == "root-answer" {
                            self.root_answered(&id, &choice);
                        }
                        if step {
                            self.step_answered(&id, &choice, "the user");
                        }
                        Ok(String::new())
                    }
                    Some(_) => Err("that isn't one of its choices".into()),
                    None => Err("that question isn't waiting any more".into()),
                }
            }
            // a new secret for the page's address (every session ends)
            "phone" if tab == "--new-token" => {
                if !self.cfg.settings.phone {
                    return Err("the phone's page is off".into());
                }
                self.cfg.settings.phone_token = control::token();
                self.cfg.save().map_err(|e| format!("couldn't save it: {e}"))?;
                crate::phone::new_token(&self.cfg.settings.phone_token);
                self.chat_note("the phone's page has a new secret: every browser signed in with the old one is signed out");
                Ok(format!("a new secret: every session has ended. The address now: http://THIS-MACHINE:{}/{}/\n", self.cfg.settings.phone_port, self.cfg.settings.phone_token))
            }
            // the PIN for acting from the page: here only the first time (after that, the window's Settings)
            "phone" if tab == "--pin" => {
                if !self.cfg.settings.phone_pin.is_empty() {
                    return Err("a PIN is set already: change it in the window's Settings (This machine)".into());
                }
                let pin = String::from_utf8_lossy(arg).trim().to_string();
                if pin.chars().count() < 4 {
                    return Err("a PIN is 4 characters at least".into());
                }
                self.cfg.settings.phone_pin = crate::phone::pin_hash(&pin);
                self.cfg.save().map_err(|e| format!("couldn't save it: {e}"))?;
                crate::phone::set_pin(&self.cfg.settings.phone_pin);
                Ok("the PIN is set: starting, stopping and ending agents from the page will ask for it\n".into())
            }
            "phone" if tab == "--log" => Ok(crate::phone::record_tail(60)),
            // a wrong secret or PIN at the page's door: a line in the chat
            "phone-alarm" => {
                self.chat_note(&String::from_utf8_lossy(arg));
                Ok(String::new())
            }
            "phone" => {
                let s = &self.cfg.settings;
                let phone = (s.phone && !s.phone_token.is_empty()).then(|| format!("http://THIS-MACHINE:{}/{}/\n{}", s.phone_port, s.phone_token, crate::phone::serve_address().map(|a| format!("or through tailscale serve (HTTPS): {a}{}/\n", s.phone_token)).unwrap_or_default()));
                let guest = (s.guest && !s.guest_token.is_empty()).then(|| format!("the guest page (read-only, for showing others): http://THIS-MACHINE:{}/{}/\n", s.phone_port, s.guest_token));
                if phone.is_none() && guest.is_none() {
                    Err("the phone's page is off: turn it on in Settings, then start pingpong again".into())
                } else {
                    Ok(format!("{}{}(put this machine's address on your private network in place of THIS-MACHINE: with Tailscale, the one `tailscale ip -4` prints)\n", phone.unwrap_or_default(), guest.unwrap_or_default()))
                }
            }
            "agents" => Ok(self.agents.iter().map(|a| format!("{a}\n")).collect()),
            // the guest page's data (see chat::guest_shown)
            "guest" => {
                let rows = self.agent_status();
                let models: Vec<(String, String)> = rows.iter().filter_map(|a| self.chat.lines.iter().rev().find(|l| l.kind == chat::Kind::Model && l.from == a.name).map(|l| (a.name.clone(), l.text.clone()))).collect();
                Ok(chat::guest_shown(&self.cfg.settings.theme, &rows, &models, &self.chat.lines, chat::today_began()))
            }
            // the machines an agent can be started on, or a screen fetched from: this one, then each a
            // connected tab reaches (by its own name once the chat has learnt it)
            "machines" => Ok(self.deploy_machines().into_iter().map(|m| m + "\n").collect()),
            // start an agent (the phone's page). tab: the machine (empty: this one); arg: a name or nothing
            "deploy" => {
                if let Some(why) = chat::chat_isolated() {
                    return Err(format!("this pingpong starts no agents: {why}"));
                }
                let here = self.machine();
                let machine = if tab.trim().is_empty() { here.clone() } else { tab.trim().to_lowercase() };
                // arg: a name (or nothing: the next free one), then "bypass" or "ask" when the person was asked
                let text = String::from_utf8_lossy(arg).to_string();
                let mut words = text.lines().map(|w| w.trim().to_lowercase());
                let (name, choice) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
                if !name.is_empty() && (!chat::good_name(&name) || self.agents.contains(&name)) {
                    return Err(format!("\"{name}\" can't be used: a name is lowercase letters, digits, - and _, and not one already running"));
                }
                // (the first time, as with Deploy agent in the window: how agents treat the permission checks is asked once)
                if self.cfg.settings.agent_permissions.is_empty() && self.cfg.settings.agent_command.trim().is_empty() {
                    if !matches!(choice.as_str(), "bypass" | "ask") {
                        return Err("CHOOSE: before the first agent starts: should agents act without asking (Claude Code's permission checks bypassed: an order is carried out, whatever it touches), or ask you each time?".into());
                    }
                    self.cfg.settings.agent_permissions = choice;
                    self.cfg.save().map_err(|e| format!("the choice couldn't be saved: {e}"))?;
                }
                let permissions = self.cfg.settings.agent_permissions.clone();
                if machine == here {
                    let name = if name.is_empty() { chat::free_name(&here, &self.agents) } else { name };
                    // (quick: a tmux session; what's missing for it comes back to the page)
                    let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
                    chat::start(&name, if cfg!(windows) { "" } else { &home }).map_err(|why| format!("{name} couldn't start: {why}"))?;
                    self.chat_note(&format!("starting {name} on this machine"));
                    return Ok(format!("{name} is starting on {here}\n"));
                }
                let tab = self.tabs.iter_mut().find(|t| t.state == State::Connected && t.agent.is_none() && t.os.is_some() && (t.far.as_ref().is_some_and(|(m, _)| *m == machine) || t.host.title().to_lowercase() == machine));
                match tab {
                    Some(t) => {
                        let name = t.deploy_far((!name.is_empty()).then_some(name), &permissions);
                        Ok(format!("{name} is starting on {machine}\n"))
                    }
                    None => Err(format!("there's no connection to {machine} in this window to start one through")),
                }
            }
            // the other machine's pingpong: its new lines come in, ours from the one it names go back
            "chatsync" => {
                // (a staging or second window takes no other machine into its chat, nor goes into theirs)
                if let Some(why) = chat::chat_isolated() {
                    return Err(format!("this pingpong shares no chat: {why}"));
                }
                let text = String::from_utf8_lossy(arg).to_string();
                let (first, lines) = text.split_once('\n').unwrap_or((&text, ""));
                let mut words = first.split_whitespace();
                let from: usize = words.next().unwrap_or("").parse().map_err(|_| "chat-sync wants a number".to_string())?;
                if let Some(machine) = words.next() {
                    self.callers.insert(machine.to_string(), (chat::unnames(words.next().unwrap_or("")), Instant::now()));
                    self.callers_busy.insert(machine.to_string(), chat::unnames(words.next().unwrap_or("")));
                    self.callers_usage.insert(machine.to_string(), crate::usage::unpacked(words.next().unwrap_or("")));
                    self.keep_load(machine, first);
                }
                let here = self.machine();
                for l in lines.lines().filter_map(chat::Line::read).filter(|l| from_elsewhere(l, &here)) {
                    self.receive_line(&l)?;
                }
                let total = self.chat.lines.len();
                let asked = chat::Swap::find(first);
                let machine = first.split_whitespace().nth(1).unwrap_or("");
                let (numbers, lines) = match asked.and_then(|a| self.chat.answer(&a, machine)) {
                    Some((swap, lines)) => (format!(" {}", swap.write()), lines),
                    None => (String::new(), chat::pack(&self.chat.lines[from.min(total)..])),
                };
                Ok(format!("{total} {} {} {} {}{}{numbers}\n{lines}", self.machine(), chat::names(&self.agents), chat::names(&self.busy), crate::usage::packed(&self.usage.figures()), self.load_word()))
            }
            other => Err(format!("there's no '{other}' command")),
        }
    }

    fn close_tab(&mut self, i: usize) {
        let _ = self.tabs[i].conn.cmd.send(Cmd::Disconnect);
        if self.split == Some(self.tabs[i].id) {
            self.split = None;
        }
        self.tabs.remove(i);
        if self.active >= i && self.active > 0 {
            self.active -= 1;
        }
        if let Some(t) = self.tabs.get_mut(self.active) {
            t.focus_terminal = true;
        }
    }

    fn save(&mut self) {
        if let Err(e) = self.cfg.save() {
            self.notice = Some(format!("Couldn't save your connections: {e}"));
        }
    }

    fn hosts_panel(&mut self, ui: &mut egui::Ui) {
        // (the board is the chat panel's second tab: it needs the room)
        // a strip of the landscape along the top (in any look but the plain light one)
        if ui.visuals().dark_mode || skin().light {
            let (strip, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.0), egui::Sense::hover());
            scene(ui.painter(), strip);
            ui.painter().rect_stroke(strip, 6.0, egui::Stroke::new(1.0, skin().states[0].1), egui::StrokeKind::Inside);
        }
        ui.add_space(6.0);
        // what waits for the person, in one list (pingpong needs): first, so it's seen before anything else
        let open = self.open_tasks_now();
        let needs = chat::needs(&self.chat.lines, &open);
        if needs.is_empty() {
            ui.label(RichText::new("Nothing needs you").small().weak()).on_hover_text("No unanswered questions, branches waiting to merge or stuck tasks (pingpong needs)");
        } else {
            let now = chat::now();
            egui::CollapsingHeader::new(RichText::new(format!("Needs you ({})", needs.len())).strong().color(WARN())).id_salt("needs-you").default_open(false).show(ui, |ui| {
                for n in &needs {
                    let line = format!("{} ago  {} from {}: {}", chat::age(now.saturating_sub(n.time)), n.kind, n.from, n.text);
                    ui.add(egui::Label::new(RichText::new(line).small()).truncate()).on_hover_text(format!("{}\n\n{}\nTo settle it: {}", n.text, n.id, n.settle));
                }
            })
            .header_response
            .on_hover_text("Unanswered questions, branches waiting to merge and stuck tasks, oldest first (pingpong needs)");
        }
        ui.horizontal(|ui| {
            ui.heading("Connections");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if btn(ui, "+ New").on_hover_text("Save a new connection").clicked() {
                    self.editor = Some(Editor { index: None, host: Host::default(), port: "22".into(), error: None });
                }
                if btn(ui, "⚙").on_hover_text("Settings: the terminal's font and colours").clicked() && self.settings_before.is_none() {
                    self.settings_before = Some(self.cfg.settings.clone());
                }
                // (the user guide, as the phone page has it: written beside the settings and opened in the browser)
                if btn(ui, "?").on_hover_text("Guide: the user guide, in your browser (getting started, the chat and agents, the board, the phone page, troubleshooting)").clicked() {
                    let path = config::path().with_file_name("guide.html");
                    match std::fs::write(&path, crate::phone::GUIDE) {
                        Ok(()) => chat::open_with_system(&path),
                        Err(e) => self.notice = Some(format!("The guide couldn't be written to {}: {e}", path.display())),
                    }
                }
            });
        });
        ui.separator();
        // the agents, here and on the other machine: a click opens the agent's own terminal in a tab
        let here = self.machine();
        let agents: Vec<(String, Option<String>)> = self.agents.iter().map(|a| (a.clone(), None)).chain(self.far_agents().into_iter().map(|(m, a)| (a, Some(m)))).collect();
        let offline = self.offline_agents();
        if !agents.is_empty() || !offline.is_empty() {
            ui.label(RichText::new("Agents").small().color(accent())).on_hover_text("The agents you can talk to in the chat below (@name), whatever program each runs. Click one to see its terminal.");
            let starred = self.starred();
            let working = self.working();
            let models = self.models();
            let open = self.open_tasks_now();
            let now = chat::now();
            // what's stuck, every machine's, gathered on top (see chat::stuck_reason)
            let mut stuck: Vec<&chat::OpenTask> = open.iter().filter(|o| o.stuck.is_some()).collect();
            // (what shows before "Show all" reads as what matters most: the most urgent first, the
            // longest waiting first among those; NN/g, progressive disclosure)
            let urgency = |o: &chat::OpenTask| match o.stuck.as_deref().unwrap_or("") {
                r if r.starts_with("blocked") => 0,
                r if r.starts_with("given") => 1,
                r if r.starts_with("silent") => 2,
                _ => 3,
            };
            stuck.sort_by_key(|o| (urgency(o), o.task.time));
            if !stuck.is_empty() {
                let mut dismiss: Option<String> = None;
                egui::CollapsingHeader::new(RichText::new(format!("Stuck ({})", stuck.len())).small().color(WARN())).id_salt("stuck-list").default_open(true).show(ui, |ui| {
                    let shown = if self.stuck_all { stuck.len() } else { stuck.len().min(STUCK_SHOWN) };
                    for o in &stuck[..shown] {
                        let t = &o.task;
                        let line = format!("{}: {}  ({} from {}, {} ago)", t.agent, o.stuck.as_deref().unwrap_or(""), chat::task_gist(&t.text, 40), t.from, chat::age(now.saturating_sub(t.time)));
                        ui.horizontal(|ui| {
                            if small_btn(ui, "Dismiss").on_hover_text(format!("Close this task as dismissed, whoever gave it: {} is told to stop work on it (pingpong dismiss {})", t.agent, t.id)).clicked() {
                                dismiss = Some(t.id.clone());
                            }
                            let r = ui.add(egui::Label::new(RichText::new(line).small().color(WARN())).truncate().sense(egui::Sense::click()));
                            if r.on_hover_text(format!("{}\n\n{}\nlast moved {} ago\n\nClick: open {}'s terminal", t.text, t.id, chat::age(now.saturating_sub(o.last)), t.agent)).clicked() {
                                self.want_agent = Some((t.agent.clone(), (o.machine != here).then(|| o.machine.clone())));
                            }
                        });
                    }
                    if stuck.len() > STUCK_SHOWN {
                        let label = if self.stuck_all { "Show fewer".to_string() } else { format!("Show all {}", stuck.len()) };
                        if small_btn(ui, label).on_hover_text("pingpong tasks --stuck lists them all in a terminal").clicked() {
                            self.stuck_all = !self.stuck_all;
                        }
                    }
                });
                // (as the person: the same as pingpong dismiss ID, and said in the chat)
                if let Some(id) = dismiss {
                    if let Err(e) = self.tools_verb("dismiss", "", vec![id], "") {
                        self.chat_note(&e);
                    }
                }
            }
            // the merge queue (for the lead) and who has claimed what
            let queue = chat::merge_queue(&self.chat.lines);
            if !queue.is_empty() {
                egui::CollapsingHeader::new(RichText::new(format!("Ready to merge ({})", queue.len())).small().color(GOOD())).id_salt("merge-queue").default_open(true).show(ui, |ui| {
                    for r in &queue {
                        ui.horizontal(|ui| {
                            if small_btn(ui, "Review").on_hover_text("Its checks, what it changes and the diff, with Merge and Send back (comment on a line of the diff: it goes back as the why)").clicked() {
                                self.review = Some(crate::winreview::ReviewWindow::new(r.clone(), ui.ctx()));
                            }
                            ui.add(egui::Label::new(RichText::new(format!("{} at {}  ({}, {} ago)", r.branch, r.commit, r.agent, chat::age(now.saturating_sub(r.time)))).small()).truncate()).on_hover_text(format!("Tests: {}\n\n{}\n\nThe lead takes it out with pingpong merged {} or pingpong sendback {} \"why\"", r.tests, r.id, r.branch, r.branch));
                        });
                    }
                });
            }
            let held = chat::claims(&self.chat.lines, now);
            if !held.is_empty() {
                egui::CollapsingHeader::new(RichText::new(format!("Claims ({})", held.len())).small().color(accent())).id_salt("claims").default_open(false).show(ui, |ui| {
                    for c in &held {
                        ui.add(egui::Label::new(RichText::new(format!("{}  {}, {} ago", c.area, c.agent, chat::age(now.saturating_sub(c.time)))).small().weak()).truncate()).on_hover_text(if c.note.is_empty() { format!("{} is working on {}: others are told before they claim it", c.agent, c.area) } else { format!("{}: {}", c.agent, c.note) });
                    }
                });
            }
            let figures = self.usage_by_machine();
            for (name, machine) in agents {
                let mine: Vec<&chat::OpenTask> = open.iter().filter(|o| o.task.agent == name).collect();
                ui.horizontal(|ui| {
                    let model = models.get(&name).cloned().unwrap_or_default();
                    model_mark(ui, chat::rank(&model).map(|r| r.0), GOOD(), &model);
                    let model_word = model.trim().trim_start_matches("Claude ").to_string();
                    if working.contains(&name) {
                        ui.label(RichText::new("working").small().italics().color(WARN())).on_hover_text("Working on something now");
                    }
                    if starred.contains(&name) {
                        ui.label(RichText::new("★").color(WARN())).on_hover_text("The lead (or, with no lead named, the agent on the highest model)");
                    }
                    if ui.link(&name).on_hover_text("Open its terminal in a tab: watch it work, type to it directly. Closing the tab leaves it running.").clicked() {
                        self.want_agent = Some((name.clone(), machine.clone()));
                    }
                    // (the model in words: the mark before the name meant it only on hover)
                    let on = format!("on {}", machine.as_deref().unwrap_or(&here));
                    ui.label(RichText::new(if model_word.is_empty() { on } else { format!("{on} · {model_word}") }).small().weak());
                    // (a Claude Code agent's figures, from its transcript: how full, written, worked today)
                    let m = machine.as_deref().unwrap_or(&here);
                    if let Some((_, _, u)) = figures.iter().find(|(fm, n, _)| fm == m && *n == name) {
                        let full = RichText::new(format!("{}% full · {} out · {} today", u.percent(), crate::usage::tokens(u.out), chat::age(u.working))).small();
                        ui.label(if u.percent() >= 80 { full.color(WARN()) } else { full.weak() })
                            .on_hover_text(format!("{} of a {}-token context window used{}\n{} tokens written since its session began\n{} working today\n\nFrom its Claude Code transcript, read every half minute. The window is assumed (a transcript names its model, not its window): Settings, Agents' context window.", u.context, crate::usage::tokens(u.limit), if u.limit == 1_000_000 { " (a 1M session, or one that has gone past 200k)" } else { "" }, crate::usage::tokens(u.out), chat::age(u.working)));
                    }
                    if mine.len() > 1 {
                        ui.label(RichText::new(format!("{} open", mine.len())).small().weak()).on_hover_text(mine.iter().map(|o| format!("{}  from {}, {} ago: {}", o.task.state.word(), o.task.from, chat::age(now.saturating_sub(o.task.time)), chat::task_gist(&o.task.text, 60))).collect::<Vec<_>>().join("\n"));
                    }
                });
                // what it's on: its newest open task, who gave it and how long ago
                if let Some(o) = mine.last() {
                    let t = &o.task;
                    let rich = RichText::new(format!("   {}  ({}, {} ago)", chat::task_gist(&t.text, 60), t.from, chat::age(now.saturating_sub(t.time)))).small();
                    // (readable: it's what the agent is on; faint text was hard to read)
                    let rich = if o.stuck.is_some() { rich.color(WARN()) } else { rich };
                    ui.add(egui::Label::new(rich).truncate()).on_hover_text(format!("{}\n\n{}, {}{}", t.text, t.id, t.state.word(), o.stuck.as_deref().map(|s| format!("\nstuck: {s}")).unwrap_or_default()));
                }
            }
            // the agents of a machine out of sight: still listed, greyed, with since when
            for (m, name, since) in &offline {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(name).weak()).on_hover_text(format!("{m} can't be reached (no connection to it since {}): {name} can't be told anything until it's back", chat_clock(*since)));
                    ui.label(RichText::new(format!("{m} offline since {}", chat_clock(*since))).small().weak());
                });
            }
            ui.separator();
        }
        // sessions running on this computer that aren't in the list (one whose entry was deleted,
        // or with adding turned off): shown for as long as they run
        let unsaved: Vec<Host> = self.running.hosts.iter().filter(|r| !self.cfg.hosts.iter().any(|h| running::same_place(h, r))).cloned().collect();
        let mut connect = None;
        if !unsaved.is_empty() {
            ui.label(RichText::new("Open SSH sessions (not saved)").small().color(accent())).on_hover_text("SSH sessions open on this computer that aren't in your Connections list: Save keeps one there");
            for r in &unsaved {
                ui.horizontal(|ui| {
                    state_dot(ui, accent());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if small_btn(ui, "Save").on_hover_text("Keep this in your connections").clicked() {
                            let mut h = r.clone();
                            if self.cfg.hosts.iter().any(|x| x.title() == h.title()) {
                                h.name.clear();
                            }
                            if !self.cfg.hosts.iter().any(|x| x.title() == h.jump) {
                                h.jump.clear();
                            }
                            self.cfg.hosts.push(h);
                            if let Err(e) = self.cfg.save() {
                                self.notice = Some(format!("Couldn't save your connections: {e}"));
                            }
                        }
                        ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                            let a = ui.add(egui::Label::new(RichText::new(r.title()).strong()).selectable(false).truncate().sense(egui::Sense::click()));
                            let sub = if r.port == 22 { format!("{}@{}", r.user, r.address) } else { format!("{}@{}:{}", r.user, r.address, r.port) };
                            let b = ui.add(egui::Label::new(RichText::new(sub).weak().small()).selectable(false).truncate().sense(egui::Sense::click()));
                            if a.union(b).on_hover_text("Click to open a connection of pingpong's own to the same place").clicked() {
                                connect = Some(r.clone());
                            }
                        });
                    });
                });
                ui.add_space(4.0);
            }
            ui.separator();
        }
        if self.cfg.hosts.is_empty() && unsaved.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new("No saved connections yet.\nPress + New to add one.").weak());
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for (i, h) in self.cfg.hosts.iter().enumerate() {
                // its tab, if one is open: a connected one before any other
                let title = h.title();
                let tab = self.tabs.iter().filter(|t| t.host.title() == title).max_by_key(|t| t.state == State::Connected);
                let (dot, what) = match tab {
                    Some(t) if t.state == State::Connected => (GOOD(), "Connected, in a tab"),
                    Some(t) if t.state == State::Connecting || t.retry_at.is_some() => (WARN(), "Connecting (it dropped, or is starting)"),
                    _ => match self.reach.get(&format!("{}:{}", h.address.trim(), h.port)) {
                        Some(Reach::Up) => (accent(), "It answers: click to connect"),
                        Some(Reach::Down) => (BAD(), "No answer from it just now (off, asleep, or not reachable from here)"),
                        None => (ui.visuals().weak_text_color(), if h.jump.trim().is_empty() { "Not checked yet" } else { "Reached through another connection: not checked from here" }),
                    },
                };
                let stats = tab.filter(|t| t.state == State::Connected).and_then(|t| t.stats.clone());
                let resp = ui
                    .horizontal(|ui| {
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(rect.center(), 3.5, dot);
                        r.on_hover_text(what);
                        // the buttons first, from the right, so a long name is cut short before them
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if small_btn(ui, "🗑").on_hover_text("Delete this connection").clicked() {
                                self.delete_host = Some(i);
                            }
                            if small_btn(ui, "✏").on_hover_text("Edit this connection").clicked() {
                                self.editor = Some(Editor { index: Some(i), host: h.clone(), port: h.port.to_string(), error: None });
                            }
                            if self.running.hosts.iter().any(|r| running::same_place(r, h)) {
                                ui.label(RichText::new("ssh").small().color(accent())).on_hover_text("An ssh session to this machine is running on this computer right now");
                            }
                            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                let r = ui.add(egui::Label::new(RichText::new(h.title()).strong()).selectable(false).truncate().sense(egui::Sense::click()));
                                let sub = if h.port == 22 { format!("{}@{}", h.user, h.address) } else { format!("{}@{}:{}", h.user, h.address, h.port) };
                                let mut r2 = ui.add(egui::Label::new(RichText::new(sub).weak().small()).selectable(false).truncate().sense(egui::Sense::click()));
                                if let Some(st) = &stats {
                                    r2 = r2.union(ui.add(egui::Label::new(RichText::new(st).weak().small()).selectable(false).truncate().sense(egui::Sense::click())));
                                }
                                r.union(r2)
                            })
                            .inner
                        })
                        .inner
                    })
                    .inner;
                if resp.on_hover_text("Click to connect").clicked() {
                    connect = Some(h.clone());
                }
                ui.add_space(4.0);
            }
        });
        if let Some(h) = connect {
            let ctx = ui.ctx().clone();
            self.open(h, &ctx);
        }
    }

    fn editor_window(&mut self, ctx: &egui::Context) {
        let editing = self.editor.as_ref().and_then(|e| e.index);
        let others: Vec<String> = self.cfg.hosts.iter().enumerate().filter(|(i, _)| Some(*i) != editing).map(|(_, h)| h.title()).collect();
        let Some(ed) = &mut self.editor else { return };
        let mut save = false;
        let mut cancel = false;
        let title = if ed.index.is_some() { "Edit connection" } else { "New connection" };
        egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            egui::Grid::new("host-editor").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label("Name");
                { let r = ui.add(egui::TextEdit::singleline(&mut ed.host.name).hint_text("Home server").desired_width(280.0)); inset(ui, r) };
                ui.end_row();
                ui.label("Address");
                { let r = ui.add(egui::TextEdit::singleline(&mut ed.host.address).hint_text("example.com or 192.168.1.20").desired_width(280.0)); inset(ui, r) };
                ui.end_row();
                ui.label("Port");
                { let r = ui.add(egui::TextEdit::singleline(&mut ed.port).desired_width(70.0)); inset(ui, r) };
                ui.end_row();
                ui.label("User");
                { let r = ui.add(egui::TextEdit::singleline(&mut ed.host.user).hint_text("the account on that machine").desired_width(280.0)); inset(ui, r) };
                ui.end_row();
                ui.label("Key file");
                ui.horizontal(|ui| {
                    { let r = ui.add(egui::TextEdit::singleline(&mut ed.host.key_file).hint_text("optional: ~/.ssh/id_ed25519").desired_width(205.0)); inset(ui, r) };
                    if btn(ui, "Browse...").clicked() {
                        let mut d = rfd::FileDialog::new().set_title("Choose a private key");
                        if let Some(home) = dirs::home_dir() {
                            d = d.set_directory(home.join(".ssh"));
                        }
                        if let Some(p) = d.pick_file() {
                            ed.host.key_file = p.display().to_string();
                        }
                    }
                });
                ui.end_row();
                ui.label("Through").on_hover_text("A jump host: connect to another saved connection first, and reach this one from there");
                egui::ComboBox::from_id_salt("jump")
                    .width(200.0)
                    .selected_text(if ed.host.jump.is_empty() { "Nothing: connect directly".to_string() } else { ed.host.jump.clone() })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut ed.host.jump, String::new(), "Nothing: connect directly");
                        for o in &others {
                            ui.selectable_value(&mut ed.host.jump, o.clone(), o);
                        }
                    });
                ui.end_row();
            });
            ui.add_space(4.0);
            ui.label(RichText::new("With no key file, your SSH agent and the usual keys in ~/.ssh are tried,\nthen you're asked for a password. Passwords are never saved.").weak().small());
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Tunnels").strong());
                ui.label(RichText::new("open with the connection and close with it").weak().small());
            });
            let mut remove = None;
            for (i, f) in ed.host.forwards.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt(("tunnel-kind", i))
                        .width(118.0)
                        .selected_text(match f.kind {
                            ForwardKind::Local => "Local port",
                            ForwardKind::Remote => "Server's port",
                            ForwardKind::Dynamic => "SOCKS proxy",
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut f.kind, ForwardKind::Local, "Local port").on_hover_text("A port on this computer leads to somewhere the server can reach (ssh -L)");
                            ui.selectable_value(&mut f.kind, ForwardKind::Remote, "Server's port").on_hover_text("A port on the server leads to somewhere this computer can reach (ssh -R)");
                            ui.selectable_value(&mut f.kind, ForwardKind::Dynamic, "SOCKS proxy").on_hover_text("A proxy on this computer: programs set to use it reach the network as the server does (ssh -D)");
                        });
                    ui.add(egui::DragValue::new(&mut f.listen_port).range(0..=65535).speed(1.0)).on_hover_text(if f.kind == ForwardKind::Remote { "The port the server listens on" } else { "The port this computer listens on" });
                    if f.kind != ForwardKind::Dynamic {
                        ui.label("to");
                        { let r = ui.add(egui::TextEdit::singleline(&mut f.target_host).hint_text("localhost").desired_width(130.0)); inset(ui, r) }.on_hover_text(if f.kind == ForwardKind::Remote {
                            "Where it leads, as this computer sees it"
                        } else {
                            "Where it leads, as the server sees it (localhost is the server itself)"
                        });
                        ui.label(":");
                        ui.add(egui::DragValue::new(&mut f.target_port).range(0..=65535).speed(1.0));
                    }
                    if small_btn(ui, "×").on_hover_text("Remove this tunnel").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                ed.host.forwards.remove(i);
            }
            if btn(ui, "+ Add a tunnel").clicked() {
                ed.host.forwards.push(Forward { kind: ForwardKind::Local, listen_port: 8080, target_host: "localhost".into(), target_port: 80 });
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Commands").strong());
                ui.label(RichText::new("sent with one click, from the Commands menu under the terminal").weak().small());
            });
            let mut remove = None;
            for (i, c) in ed.host.commands.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    { let r = ui.add(egui::TextEdit::singleline(&mut c.name).hint_text("its name").desired_width(110.0)); inset(ui, r) };
                    { let r = ui.add(egui::TextEdit::singleline(&mut c.command).hint_text("the command, as you'd type it").desired_width(240.0).font(egui::TextStyle::Monospace)); inset(ui, r) };
                    if small_btn(ui, "×").on_hover_text("Remove this command").clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                ed.host.commands.remove(i);
            }
            if btn(ui, "+ Add a command").clicked() {
                ed.host.commands.push(SavedCommand::default());
            }
            if let Some(e) = &ed.error {
                ui.colored_label(BAD(), e);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if btn(ui, "Save").clicked() {
                    save = true;
                }
                if btn(ui, "Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        if save {
            let port = ed.port.trim().parse::<u16>().ok().filter(|p| *p > 0);
            ed.host.address = ed.host.address.trim().to_string();
            ed.host.user = ed.host.user.trim().to_string();
            ed.host.name = ed.host.name.trim().to_string();
            ed.host.key_file = ed.host.key_file.trim().to_string();
            for f in &mut ed.host.forwards {
                f.target_host = f.target_host.trim().to_string();
                if f.kind == ForwardKind::Dynamic {
                    f.target_host.clear();
                    f.target_port = 0;
                } else if f.target_host.is_empty() {
                    f.target_host = "localhost".into();
                }
            }
            ed.host.commands.retain(|c| !c.command.trim().is_empty());
            for c in &mut ed.host.commands {
                c.command = c.command.trim().to_string();
                c.name = if c.name.trim().is_empty() { c.command.chars().take(24).collect() } else { c.name.trim().to_string() };
            }
            let bad_tunnel = ed.host.forwards.iter().any(|f| f.listen_port == 0 || (f.kind != ForwardKind::Dynamic && f.target_port == 0));
            if bad_tunnel {
                ed.error = Some("Every tunnel needs its port numbers (1 to 65535).".into());
            } else if ed.host.address.is_empty() {
                ed.error = Some("Give the address of the machine to connect to.".into());
            } else if ed.host.user.is_empty() {
                ed.error = Some("Give the user name to sign in as.".into());
            } else if let Some(port) = port {
                ed.host.port = port;
                let ed = self.editor.take().unwrap();
                match ed.index {
                    Some(i) if i < self.cfg.hosts.len() => {
                        // connections that go through this one follow it to its new name
                        let (old, new) = (self.cfg.hosts[i].title(), ed.host.title());
                        if old != new {
                            for h in &mut self.cfg.hosts {
                                if h.jump == old {
                                    h.jump = new.clone();
                                }
                            }
                        }
                        // its open tabs get the new commands at once
                        for t in &mut self.tabs {
                            if t.host.title() == old {
                                t.host.commands = ed.host.commands.clone();
                            }
                        }
                        self.cfg.hosts[i] = ed.host;
                    }
                    _ => self.cfg.hosts.push(ed.host),
                }
                self.save();
            } else {
                ed.error = Some("The port is a number from 1 to 65535 (22 unless you were told otherwise).".into());
            }
        } else if cancel {
            self.editor = None;
        }
    }

    /// Font and colours. Changes show at once behind the window; Cancel puts back what was there.
    fn settings_window(&mut self, ctx: &egui::Context) {
        let Some(before) = self.settings_before.clone() else { return };
        let was = self.cfg.settings.clone();
        let (mut done, mut cancel, mut font_changed, mut import_again) = (false, false, false, false);
        // (never taller than the window: the settings scroll, Done and Cancel stay below them in view)
        let room = ctx.content_rect().height() - 40.0;
        let shown = egui::Window::new("Settings").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).max_height(room).show(ctx, |ui| {
            let s = &mut self.cfg.settings;
            let phone_shown = &mut self.phone_shown;
            let draft = self.size_draft.get_or_insert(s.font_size);
            egui::ScrollArea::vertical().max_height((room - 90.0).max(120.0)).show(ui, |ui| {
            egui::Grid::new("settings").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                ui.label("Text size").on_hover_text("The terminal's text, in points. The rest of the window grows and shrinks with it. It changes when you press Done. Ctrl+= and Ctrl+- step it, and Ctrl+0 puts it back, at any time.");
                ui.horizontal(|ui| {
                    ui.add(egui::Slider::new(draft, 8.0..=40.0).step_by(1.0));
                    // (a sample at the size chosen, in the window's own points)
                    ui.label(RichText::new("Aa").size(*draft / ctx.zoom_factor()));
                });
                ui.end_row();
                ui.label("Window font").on_hover_text("The lettering of everything but the terminal: the chat, the panels, the bars, the buttons. Bold is easier to read from across a room.");
                ui.horizontal(|ui| {
                    let mut pick = |ui: &mut egui::Ui, value: &str, word: &str| {
                        let on = if value == "file" { !matches!(s.ui_font.as_str(), "" | "bold") } else { s.ui_font == value };
                        if toggle(ui, on, word).clicked() && !on {
                            s.ui_font = if value == "file" { "~/".to_string() } else { value.to_string() };
                            font_changed = true;
                        }
                    };
                    pick(ui, "", "The look's own");
                    pick(ui, "bold", "Bold");
                    pick(ui, "file", "A file...");
                });
                ui.end_row();
                if !matches!(s.ui_font.as_str(), "" | "bold") {
                    ui.label("");
                    let r = { let r = ui.add(egui::TextEdit::singleline(&mut s.ui_font).hint_text("a .ttf or .otf file").desired_width(260.0)); inset(ui, r) };
                    if r.lost_focus() {
                        font_changed = true;
                    }
                    ui.end_row();
                }
                ui.label("Font file").on_hover_text("A .ttf or .otf file. Pick a monospace font: every letter must be the same width for the terminal's grid to line up.");
                ui.horizontal(|ui| {
                    let r = { let r = ui.add(egui::TextEdit::singleline(&mut s.font_file).hint_text("the built-in font").desired_width(210.0)); inset(ui, r) };
                    font_changed |= r.lost_focus();
                    if btn(ui, "Browse...").clicked() {
                        if let Some(p) = rfd::FileDialog::new().set_title("Choose a font").add_filter("Fonts", &["ttf", "otf", "ttc"]).pick_file() {
                            s.font_file = p.display().to_string();
                            font_changed = true;
                        }
                    }
                    if ui.add_enabled_ui(!s.font_file.is_empty(), |ui| gel_button(ui, egui::Button::new("Built-in"), false, false)).inner.clicked() {
                        s.font_file.clear();
                        font_changed = true;
                    }
                });
                ui.end_row();
                ui.label("Colours");
                egui::ComboBox::from_id_salt("theme").width(180.0).selected_text(s.theme.clone()).show_ui(ui, |ui| {
                    for (name, _) in &THEMES {
                        ui.selectable_value(&mut s.theme, name.to_string(), *name);
                    }
                    // Custom starts from whatever was showing
                    let current = s.colours();
                    if toggle(ui, s.theme == CUSTOM_THEME, CUSTOM_THEME).clicked() && s.theme != CUSTOM_THEME {
                        s.custom = current;
                        s.theme = CUSTOM_THEME.to_string();
                    }
                });
                ui.end_row();
                if s.theme == CUSTOM_THEME {
                    ui.label("");
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            for (label, c) in [("Background", &mut s.custom.background), ("Text", &mut s.custom.text), ("Cursor", &mut s.custom.cursor), ("Selection", &mut s.custom.selection)] {
                                ui.color_edit_button_srgb(c);
                                ui.label(label);
                            }
                        });
                        const NAMES: [&str; 8] = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];
                        for (row, title) in [(0, "Normal"), (8, "Bright")] {
                            ui.horizontal(|ui| {
                                ui.add_sized([50.0, 18.0], egui::Label::new(RichText::new(title).weak()));
                                for i in 0..8 {
                                    ui.color_edit_button_srgb(&mut s.custom.palette[row + i]).on_hover_text(format!("{} {}", title, NAMES[i]));
                                }
                            });
                        }
                    });
                    ui.end_row();
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| ui.add(egui::Label::new(RichText::new("Connections").strong().color(accent())).wrap_mode(egui::TextWrapMode::Extend)));
                ui.vertical(|ui| {
                    ui.checkbox(&mut s.restore_tabs, "Reconnect the tabs that were open last time");
                    ui.checkbox(&mut s.import_running, "Add ssh connections running on this computer").on_hover_text("An ssh or PuTTY session open on this computer joins the Connections list, now and whenever one starts while pingpong is open. One you delete from the list still shows under Open SSH sessions while it runs.");
                    let found = match &self.running.error {
                        Some(e) => RichText::new(format!("Can't look for them: {e}")).color(BAD()),
                        None if self.running.hosts.is_empty() && self.running.programs == 0 => RichText::new("None are running right now (no ssh or PuTTY program was found)").weak(),
                        None if self.running.hosts.is_empty() => RichText::new(format!("{} ssh program(s) running, none a session to a server", self.running.programs)).weak(),
                        None => RichText::new(format!("Running right now: {}", self.running.hosts.iter().map(|h| format!("{}@{}", h.user, h.address)).collect::<Vec<_>>().join(", "))).color(GOOD()),
                    };
                    ui.indent("found", |ui| ui.label(found.small()));
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.import_ssh_config, "Add hosts from ~/.ssh/config").on_hover_text("Hosts you've set up for ssh join the Connections list, once each: one you delete or change here stays that way");
                        import_again = small_btn(ui, "Import now").on_hover_text("Bring in every host from ~/.ssh/config that isn't in the list, including ones you deleted").clicked();
                    });
                    ui.checkbox(&mut s.auto_reconnect, "Connect again when a connection drops").on_hover_text("When the machine restarts or the network goes, the tab keeps trying (quickly at first, then every half minute, for about half an hour). Not when you end the session yourself.");
                    ui.checkbox(&mut s.notify_done, "Say when a long command finishes out of sight").on_hover_text("A command that ran for more than ten seconds in a tab you aren't looking at: the tab is marked, the taskbar entry asks for attention, and on Linux a notification appears.");
                    ui.checkbox(&mut s.log_sessions, "Keep a log of each session").on_hover_text("Everything each tab prints, as plain text, in a file of its own. It can hold anything shown on screen: don't turn it on where that shouldn't be written down.");
                    if s.log_sessions {
                        ui.indent("logs", |ui| ui.label(RichText::new(config::logs_dir().display().to_string()).weak().small()));
                    }
                });
                ui.end_row();
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| ui.add(egui::Label::new(RichText::new("Chat and agents").strong().color(accent())).wrap_mode(egui::TextWrapMode::Extend)));
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label("This machine's name in the chat").on_hover_text("What this machine is called in the chat (you@name). Empty: the computer's own name. Agents started from now on see the new name.");
                        { let r = ui.add(egui::TextEdit::singleline(&mut s.machine_name).desired_width(140.0).hint_text("the computer's own name")); inset(ui, r) };
                    });
                    ui.horizontal(|ui| {
                        ui.label("Untagged messages go to");
                        { let r = ui.add(egui::TextEdit::singleline(&mut s.untagged_to).desired_width(90.0).hint_text("nobody")); inset(ui, r) }.on_hover_text("What you say in the chat without tagging anyone is handed to this agent, when it's running, so it can pass it to the right one. When it isn't, the lead has it, or the only agent there is. Empty: untagged messages are only shown.");
                    });
                    ui.checkbox(&mut s.attention_sound, "Play a sound when an agent needs you").on_hover_text("An agent that tags @you in the chat gets a bar across the top of this window, and this sound with it.");
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.health_watch, "Watch agents that go quiet on a task, after").on_hover_text("An agent here holding a task, not working, that has said nothing for this long is nudged once; as long again, and whoever gave the task is told. One waiting at a dialog is reported at once.");
                        ui.add(egui::DragValue::new(&mut s.health_minutes).range(1..=240).suffix(" min"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Close open tasks with nothing on them after").on_hover_text("An open task nobody has said a word about for this long closes as expired, and whoever gave it is told. 0: never.");
                        ui.add(egui::DragValue::new(&mut s.task_days).range(0..=365).suffix(" days"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Drop branches waiting to be merged after").on_hover_text("A branch in the merge queue for longer than this leaves it, and the agent that said it was ready is told. 0: never.");
                        ui.add(egui::DragValue::new(&mut s.queue_days).range(0..=365).suffix(" days"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Agents' context window").on_hover_text("How full an agent is (pingpong status, and Agents in the side panel) is measured against this. A session's transcript names its model but not its window, so 0 works it out: a million for a 1M session, or once one has gone past 200k; else 200k. Each figure says the window it assumed.");
                        ui.add(egui::DragValue::new(&mut s.context_limit).range(0..=10_000_000).speed(1000.0).suffix(" tokens"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Agents' permission checks").on_hover_text("For Claude Code agents (other programs follow their own command line): Claude Code asks before it edits a file or runs a command. Bypassed: an agent acts on an order without asking (only for your own machines and folders). Asked: it stops at each one in its own terminal until someone answers there. Not chosen: Deploy agent asks first. Agents started from now on.");
                        egui::ComboBox::from_id_salt("agent_permissions").selected_text(match s.agent_permissions.as_str() { "bypass" => "bypassed", "ask" => "asked each time", _ => "not chosen yet" }).show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.agent_permissions, "bypass".to_string(), "bypassed");
                            ui.selectable_value(&mut s.agent_permissions, "ask".to_string(), "asked each time");
                        });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Agents run").on_hover_text("Empty: Claude Code (a Remote Control session that goes on with its conversation after a restart). Or another program's command, e.g. aider or codex: it's started in the agent's terminal and told who it is through its inbox. pingpong can't see its prompt, so a message is typed in once its screen has been still for a couple of seconds. It needs pingpong on its PATH to answer.");
                        { let r = ui.add(egui::TextEdit::singleline(&mut s.agent_command).desired_width(180.0).hint_text("Claude Code")); inset(ui, r) };
                    });
                    ui.collapsing("Agents' steps that wait for your yes", |ui| {
                        ui.label(RichText::new("One a line; empty: none. NAME WORD... is a command, -x an option it must have, !-x one it must not, OUTSIDE a path outside the agent's folder, A | B a pipe.").small().weak());
                        { let r = ui.add(egui::TextEdit::multiline(&mut s.approve_steps).code_editor().desired_width(260.0).desired_rows(8)); inset(ui, r) };
                        if small_btn(ui, "Back to the usual list").clicked() {
                            s.approve_steps = crate::approve::DEFAULT_LIST.to_string();
                        }
                        ui.label(RichText::new("Who says yes, in every project. One a line: ACTION WHO, e.g. push lead. WHO: anyone, lead, person, nobody. pingpong rules lists the actions.").small().weak());
                        { let r = ui.add(egui::TextEdit::multiline(&mut s.rules).code_editor().desired_width(260.0).desired_rows(3)); inset(ui, r) };
                    }).header_response.on_hover_text("Before a Claude Code agent runs one of these, you're asked: run or refuse, in the yellow bar and on the phone page. No answer in 10 minutes refuses it. pingpong agent start NAME --approve off turns it off for an agent.");
                    ui.horizontal(|ui| {
                        ui.label("Each agent may use").on_hover_text("The most memory, and processes and threads, one agent and everything it starts may use. An agent over a cap is stopped, alone, and the chat says why. 0: no cap. Linux and WSL; agents started from now on. For one agent: pingpong agent start NAME --mem 4G --procs 512.");
                        ui.add(egui::DragValue::new(&mut s.agent_memory_mb).range(0..=1_048_576).speed(64.0).custom_formatter(|n, _| if n == 0.0 { "any memory".into() } else { format!("{n:.0} MB") }));
                        ui.add(egui::DragValue::new(&mut s.agent_procs).range(0..=100_000).custom_formatter(|n, _| if n == 0.0 { "any processes".into() } else { format!("{n:.0} processes") }));
                    });
                    ui.horizontal(|ui| {
                        ui.label("One --turns run may take").on_hover_text("For an agent that is a program run once per message (--turns): a run still going after this long is stopped, and the chat says so (0: no limit). What it prints past the second figure is cut, and marked. Agents started from now on.");
                        ui.add(egui::DragValue::new(&mut s.turn_minutes).range(0..=10_080).custom_formatter(|n, _| if n == 0.0 { "any time".into() } else { format!("{n:.0} min") }));
                        ui.label("and print");
                        ui.add(egui::DragValue::new(&mut s.turn_output_kb).range(1..=100).suffix(" KB"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("At work at once").on_hover_text("How many of this machine's agents may be working at the same time, and how many on one provider's models (on any machine). An order past that waits as queued, the highest priority first, then the oldest, and is handed over when one is done. 0: no limit. An urgent order doesn't wait, nor what's said to all.");
                        ui.add(egui::DragValue::new(&mut s.working_most).range(0..=1000).custom_formatter(|n, _| if n == 0.0 { "any here".into() } else { format!("{n:.0} here") }));
                        ui.add(egui::DragValue::new(&mut s.provider_most).range(0..=1000).custom_formatter(|n, _| if n == 0.0 { "any a provider".into() } else { format!("{n:.0} a provider") }));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Keep free on this machine").on_hover_text("An order to an idle agent here waits while less memory than this is free, and the chat says so. 0: never.");
                        ui.add(egui::DragValue::new(&mut s.headroom_mb).range(0..=1_048_576).speed(16.0).custom_formatter(|n, _| if n == 0.0 { "nothing".into() } else { format!("{n:.0} MB") }));
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.protect_machine, "Protect this machine").on_hover_text("Builds and tests go to another machine first (pingpong load tells the agents). They run here only when no other has room and this much memory stays free after what they need; pingpong build is refused below that.");
                        ui.add_enabled(s.protect_machine, egui::DragValue::new(&mut s.protect_mb).range(0..=1_048_576).speed(16.0).suffix(" MB stay free"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("An agent's message is at most").on_hover_text("A message or order from an agent that's longer is cut there, and ends with how much went. Yours are never cut. (A long message is still a shared file, with its first sentence in the chat.)");
                        ui.add(egui::DragValue::new(&mut s.message_kb).range(2..=1024).suffix(" KB"));
                    });
                    ui.checkbox(&mut s.agent_orders, "Let agents give each other orders in the chat").on_hover_text("pingpong order NAME \"a task\", run by an agent, is typed into the other agent's prompt. Off: only what you write reaches an agent. Either way, an agent working on another's order can't hand work on, and there's a limit of a few a minute.");
                });
                ui.end_row();
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| ui.add(egui::Label::new(RichText::new("This machine").strong().color(accent())).wrap_mode(egui::TextWrapMode::Extend)));
                ui.vertical(|ui| {
                    ui.checkbox(&mut s.control, "Let the pingpong command drive this window").on_hover_text("In a terminal on this computer: pingpong send TAB \"a command\", pingpong read TAB, pingpong run TAB \"a command\"... (pingpong help lists them). Only programs running as you on this computer can. Takes effect from the next start when turned on.");
                    ui.checkbox(&mut s.input_control, "Let agents use this machine's mouse and keyboard").on_hover_text("pingpong input clicks, types and presses keys here (on a Linux desktop: ydotool on Wayland, xdotool on X11), to go with pingpong screen. Never while someone is using the machine: it waits until it has been left alone for a minute. Each use is a line in the chat. Off unless you turn it on.");
                    if cfg!(unix) {
                        ui.checkbox(&mut s.root_requests, "Let agents ask for root commands (pingpong root)").on_hover_text("An agent may ask to run one command as root. It shows as a question with the exact command, here and on the phone page. Your Run click here, or Run it on the phone page, runs it, once, through sudoplz; if you haven't answered after the minutes below, the lead may answer in your place (never the agent that asked). Every request and answer is a line in the chat. Off by default.");
                        if s.root_requests {
                            ui.indent("root-warning", |ui| {
                                ui.label(RichText::new("Agents run as you, so they can do what you can: this rule binds honest agents. It can't stop one that means harm.").small().color(WARN()));
                                ui.horizontal(|ui| {
                                    ui.label("The lead may answer in your place after").on_hover_text("When you haven't answered a root command in this long, the agent /lead names may run or refuse it for you, with a reason (pingpong root-answer ID run|refuse \"why\"). Never the agent that asked: a lead's own request always waits for you. Each such answer is a line in the chat and in phone.log.");
                                    ui.add(egui::DragValue::new(&mut s.root_lead_minutes).range(1..=1440).suffix(" min"));
                                });
                            });
                        }
                    }
                    ui.checkbox(&mut s.phone, "Serve a page for your phone").on_hover_text("A small web page with the chat, the agents and their questions, for your own devices on your private network (the networks below only, and the address carries a secret). `pingpong phone` prints the address. Takes effect when pingpong next starts.");
                    if s.phone {
                        // the address to open on the phone (or paste into the app), shown on request: it carries the page's secret
                        ui.indent("phone-address", |ui| {
                            if s.phone_token.is_empty() {
                                ui.label(RichText::new("Its address appears here once pingpong has started with the page on.").small().weak());
                            } else if phone_shown.is_none() {
                                if small_btn(ui, "Show the address").on_hover_text("The address carries the page's secret: keep it to your own devices").clicked() {
                                    *phone_shown = Some(crate::phone::serve_address());
                                }
                            } else {
                                let plain = format!("http://THIS-MACHINE:{}/{}/", s.phone_port, s.phone_token);
                                let served = phone_shown.clone().flatten().map(|a| format!("{a}{}/", s.phone_token));
                                for address in served.iter().chain(std::iter::once(&plain)) {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(address.as_str()).monospace().small());
                                        if small_btn(ui, "Copy").clicked() {
                                            ui.ctx().copy_text(address.clone());
                                        }
                                    });
                                }
                                ui.label(RichText::new("Open it in the phone's browser, or paste it into the Android app. THIS-MACHINE is this computer's address on your private network (with Tailscale: what `tailscale ip -4` prints). The https one works through `tailscale serve`, with no address to fill in.").small().weak());
                                if small_btn(ui, "Hide it").clicked() {
                                    *phone_shown = None;
                                }
                            }
                        });
                        ui.indent("phone-nets", |ui| {
                            ui.horizontal(|ui| {
                                ui.label("Networks it answers");
                                ui.add(egui::TextEdit::singleline(&mut s.phone_networks).desired_width(220.0)).on_hover_text("Besides this computer itself: address/bits, separated by commas. 100.64.0.0/10 is Tailscale's range; add your home network (for example 192.168.1.0/24) to reach it over Wi-Fi. The page is plain HTTP: on a Wi-Fi network its address, sign-in and PIN can be read by others there, so keep it to networks you trust. Empty (the default): this computer only (enough behind `tailscale serve`). Takes effect when pingpong next starts.");
                            });
                            let bad: Vec<&str> = s.phone_networks.split([',', ' ']).filter(|n| !n.trim().is_empty() && crate::phone::networks(n).is_empty()).collect();
                            if !bad.is_empty() {
                                ui.label(RichText::new(format!("Not understood (left out): {}", bad.join(", "))).small().color(WARN()));
                            }
                            // (outside Tailscale's range, the page and its secret cross that network unencrypted)
                            let tailnet = crate::phone::networks("100.64.0.0/10");
                            let open: Vec<String> = crate::phone::networks(&s.phone_networks).iter().filter(|(a, bits)| !(*bits >= 10 && crate::phone::allowed(*a, &tailnet))).map(|(a, b)| format!("{a}/{b}")).collect();
                            if !open.is_empty() {
                                ui.label(RichText::new(format!("{} isn't Tailscale's: there the page, its secret and everything said travel unencrypted. Only a network you trust.", open.join(", "))).small().color(WARN()));
                            }
                            ui.horizontal(|ui| {
                                ui.label("Tailnet logins it lets in");
                                ui.add(egui::TextEdit::singleline(&mut s.phone_owners).desired_width(220.0).hint_text("this machine's own login")).on_hover_text("Through `tailscale serve` (HTTPS on your tailnet), every request seems to come from this computer; Tailscale names the person instead. List the logins (for example you@example.com) the page lets in; empty: this machine's own Tailscale login. Funnel's visitors from the internet are always refused. Takes effect when pingpong next starts.");
                            });
                            // the PIN for acting from the page: typed here, kept only as its hash
                            ui.horizontal(|ui| {
                                ui.label(if s.phone_pin.is_empty() { "PIN for acting: none (the signed-in page acts without one)" } else { "PIN for acting: set" });
                                let id = egui::Id::unique("phone-pin-entry");
                                let mut entry: String = ui.data_mut(|d| d.get_temp(id)).unwrap_or_default();
                                ui.add(egui::TextEdit::singleline(&mut entry).password(true).desired_width(90.0).hint_text("new PIN"));
                                let ready = entry.chars().count() >= 4;
                                if ui.add_enabled(ready, egui::Button::new(if s.phone_pin.is_empty() { "Set" } else { "Change" })).on_hover_text("Optional. When set, starting, stopping and ending agents (and answering root commands) from the page asks for this PIN each time. 4 characters at least. Takes effect at once. Agents run as you, so a PIN keeps out someone holding your phone, not a program on this machine.").clicked() {
                                    s.phone_pin = crate::phone::pin_hash(&entry);
                                    crate::phone::set_pin(&s.phone_pin);
                                    entry.clear();
                                }
                                if !s.phone_pin.is_empty() && ui.button("Remove").on_hover_text("No PIN: the signed-in page acts without one. Takes effect at once.").clicked() {
                                    s.phone_pin.clear();
                                    crate::phone::set_pin("");
                                }
                                ui.data_mut(|d| d.insert_temp(id, entry));
                            });
                        });
                    }
                    ui.checkbox(&mut s.guest, "Serve a guest page").on_hover_text("A read-only page for a shared screen or a visitor: the agents, what each is working on (one line, without file names or paths), the tasks done today and the projects' names. Nothing on it acts, and it shows no chat. It has its own address (`pingpong phone` prints it) and answers the same networks. Takes effect when pingpong next starts.");
                    if s.phone && !s.control {
                        ui.indent("phone-needs", |ui| ui.label(RichText::new("The phone page works through the pingpong command: turn on \"Let the pingpong command drive this window\" just above.").small().color(WARN())));
                    }
                    if cfg!(windows) {
                        ui.checkbox(&mut s.wsl_agents, "Look for agents in WSL").on_hover_text("Agents run in WSL on Windows: with this off, the window doesn't see them (it's off until you start one, because looking keeps WSL awake). Starting an agent here turns it on. Takes effect when pingpong next starts.");
                    }
                    ui.checkbox(&mut s.clipboard_sync, "Keep this machine's clipboard and the other's in step").on_hover_text("What you copy on one machine is on the other's clipboard too, except what looks like a password: that only goes when you press Share in the chat's Clipboard menu. Off: only on a click there.");
                });
                ui.end_row();
                ui.label("Scrollback").on_hover_text("How many lines of earlier output a tab keeps. Applies to tabs opened from now on.");
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(&mut s.scrollback).range(100..=200_000).speed(100.0));
                    ui.label(RichText::new("lines (for new tabs)").weak());
                });
                ui.end_row();
            });
            // a sample in the font and colours chosen
            let c = s.colours();
            egui::Frame::NONE.fill(terminal::rgb(c.background)).corner_radius(4.0).inner_margin(8.0).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let font = self.style.font.clone();
                    ui.label(RichText::new("user@host").font(font.clone()).color(terminal::rgb(c.palette[10])));
                    ui.label(RichText::new(":~$ ls  ").font(font.clone()).color(terminal::rgb(c.text)));
                    for (i, word) in [(4, "folder  "), (2, "script.sh  "), (1, "error.log  "), (3, "notes  "), (5, "link  "), (6, "pipe")] {
                        ui.label(RichText::new(word).font(font.clone()).color(terminal::rgb(c.palette[i])));
                    }
                });
            });
            });
            // what waits for the next start, said where the person is about to press Done
            let later = later_changes(s, &before);
            if !later.is_empty() {
                ui.label(RichText::new(format!("These take effect when pingpong next starts: {}.", later.join(", "))).color(WARN()));
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                done = btn(ui, "Done").clicked();
                cancel = btn(ui, "Cancel").clicked();
                if btn(ui, "Default look").on_hover_text("Back to the font, size and colours pingpong starts with (no other setting changes)").clicked() {
                    // (only those: every other setting, the phone's secret and PIN included, stays as it is)
                    let d = Settings::default();
                    s.font_size = d.font_size;
                    *draft = d.font_size;
                    s.font_file = d.font_file;
                    s.ui_font = d.ui_font;
                    s.theme = d.theme;
                    s.custom = d.custom;
                    font_changed = true;
                }
            });
        });
        if import_again {
            self.cfg.imported.clear();
            let added = self.cfg.import(sshconfig::load());
            self.save();
            self.notice = Some(match added {
                0 => "Nothing new in ~/.ssh/config: every host there is already in the list.".to_string(),
                1 => "Added 1 connection from ~/.ssh/config.".to_string(),
                n => format!("Added {n} connections from ~/.ssh/config."),
            });
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            cancel = true;
        }
        // (staging, PINGPONG_SHOW_SETTINGS: says once whether the whole window, Done included, fits the screen)
        // (once the text size's zoom has taken: before that the window is measured at the wrong size; the
        // answer goes in a file beside the settings, which a Windows window can write where it has no console)
        let zoomed = (ctx.zoom_factor() - (self.cfg.settings.font_size / 14.0).clamp(0.7, 2.5)).abs() < 0.01;
        // (and a moment more: the window settles into place over a few frames after the zoom changes)
        let settled = zoomed && self.settings_zoomed_at.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(1500);
        if !zoomed {
            self.settings_zoomed_at = None;
        }
        if crate::config::staging() && std::env::var_os("PINGPONG_SHOW_SETTINGS").is_some() && !self.settings_checked && settled {
            if let Some(r) = shown.as_ref().map(|s| s.response.rect) {
                self.settings_checked = true;
                let screen = ctx.content_rect();
                let said = format!("settings window: {} (its rect {:?}, the window {:?}, text size {})\n", if screen.contains_rect(r) { "fits" } else { "DOES NOT FIT" }, r, screen, self.cfg.settings.font_size);
                let _ = std::fs::write(config::path().with_file_name("layout-check"), said);
            }
        }
        if cancel {
            self.size_draft = None;
            self.phone_shown = None;
            font_changed = self.cfg.settings.font_file != before.font_file || self.cfg.settings.ui_font != before.ui_font;
            self.cfg.settings = before;
            self.settings_before = None;
            self.apply_settings(ctx, font_changed);
            return;
        }
        if self.cfg.settings != was || font_changed {
            self.cfg.settings.tidy();
            // (a look can bring its own lettering)
            let font_changed = font_changed || self.cfg.settings.theme != was.theme;
            self.apply_settings(ctx, font_changed);
        }
        if done {
            if let Some(size) = self.size_draft.take() {
                self.cfg.settings.font_size = size;
                self.cfg.settings.tidy();
                self.apply_settings(ctx, false);
            }
            // a font that couldn't be read was already reported; don't keep its name
            if !self.cfg.settings.font_file.trim().is_empty() && load_font(self.cfg.settings.font_file.trim()).is_err() {
                self.cfg.settings.font_file.clear();
            }
            let later = later_changes(&self.cfg.settings, &before);
            if !later.is_empty() {
                self.notice = Some(format!("Saved. Start pingpong again for these to take effect: {}.", later.join(", ")));
            }
            self.phone_shown = None;
            self.settings_before = None;
            self.save();
        }
    }

    fn delete_host_window(&mut self, ctx: &egui::Context) {
        let Some(i) = self.delete_host else { return };
        let Some(h) = self.cfg.hosts.get(i) else {
            self.delete_host = None;
            return;
        };
        let mut choice = None;
        egui::Window::new("Delete connection").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
            ui.label(format!("Delete the saved connection \"{}\"?", h.title()));
            ui.label(RichText::new("Nothing on the remote machine is touched.").weak().small());
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if btn(ui, "Delete").clicked() {
                    choice = Some(true);
                }
                if btn(ui, "Cancel").clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => {
                self.cfg.hosts.remove(i);
                self.delete_host = None;
                self.save();
            }
            Some(false) => self.delete_host = None,
            None => {}
        }
    }

    fn tab_bar(&mut self, ui: &mut egui::Ui) {
        let mut close = None;
        let mut split_changed = false;
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        ui.horizontal_wrapped(|ui| {
            for (i, t) in self.tabs.iter().enumerate() {
                let dot = match t.state {
                    State::Connecting => WARN(),
                    State::Closed(_) if t.retry_at.is_some() => WARN(),
                    State::Connected => GOOD(),
                    State::Closed(_) => BAD(),
                };
                let beside = self.split == Some(t.id) && Some(t.id) != active_id;
                let fill = if i == self.active {
                    ui.visuals().selection.bg_fill.gamma_multiply(0.5)
                } else if beside {
                    ui.visuals().selection.bg_fill.gamma_multiply(0.2)
                } else {
                    Color32::TRANSPARENT
                };
                egui::Frame::NONE.fill(fill).corner_radius(4.0).inner_margin(egui::Margin::symmetric(6, 3)).show(ui, |ui| {
                    state_dot(ui, dot);
                    let mut title = RichText::new(t.host.title());
                    if t.attention {
                        title = title.color(accent()).strong();
                    }
                    let label = ui.add(egui::Label::new(title).selectable(false).sense(egui::Sense::click()));
                    if label.clicked() {
                        self.active = i;
                    }
                    label.context_menu(|ui| {
                        if beside {
                            if btn(ui, "Stop showing it beside").clicked() {
                                self.split = None;
                                ui.close();
                            }
                        } else if i != self.active && btn(ui, "Show beside the current tab").clicked() {
                            self.split = Some(t.id);
                            split_changed = true;
                            ui.close();
                        }
                    });
                    if t.attention {
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
                        ui.painter().circle_filled(rect.center(), 3.0, accent());
                        r.on_hover_text("A long command finished here");
                    }
                    if small_btn(ui, "×").on_hover_text("Close this tab (and its connection)").clicked() {
                        close = Some(i);
                    }
                });
            }
            if self.tabs.len() > 1 {
                let on = self.split.is_some_and(|id| Some(id) != active_id && self.tabs.iter().any(|t| t.id == id));
                if toggle(ui, on, "Split").on_hover_text("Two tabs side by side (right-click a tab to choose which goes beside)").clicked() {
                    // the next tab along goes beside the current one
                    self.split = if on { None } else { Some(self.tabs[(self.active + 1) % self.tabs.len()].id) };
                    split_changed = !on;
                }
            }
        });
        if split_changed {
            // two terminals want the width: the file panels step aside (Files brings one back)
            for t in &mut self.tabs {
                t.show_files = false;
            }
        }
        if let Some(i) = close {
            self.close_tab(i);
        }
    }
}

impl Tab {
    fn new(id: u64, host: Host, conn: Conn, term: Terminal) -> Tab {
        let tunnels = vec![None; host.forwards.len()];
        Tab {
            id,
            host,
            conn,
            term,
            state: State::Connecting,
            status: "Connecting...".into(),
            ask: None,
            files: Files::default(),
            show_files: true,
            focus_terminal: true,
            tunnels,
            was_connected: false,
            attempts: 0,
            retry_at: None,
            stopped: false,
            os: None,
            stats: None,
            stats_at: None,
            polling: false,
            chat_sent: 0,
            chat_got: 0,
            chat_far: FarLog::Unknown,
            chat_skip: HashSet::new(),
            chat_at: None,
            chat_in: Vec::new(),
            far: None,
            here: String::new(),
            far_busy: Vec::new(),
            far_usage: Vec::new(),
            far_first: None,
            agent: None,
            attached: false,
            files_there: HashSet::new(),
            files_moving: HashSet::new(),
            files_failed: HashSet::new(),
            chat_held: Vec::new(),
            files_tries: HashMap::new(),
            chat_notes: Vec::new(),
            next_req: 1,
            waiting: HashMap::new(),
            plain: Plain::default(),
            text: String::new(),
            text_base: 0,
            log: None,
            enter_at: None,
            last_output: Instant::now(),
            resized_at: None,
            attention: false,
            screen: Screen::default(),
            want_edit: false,
            want_local_agent: false,
            names_in_use: Vec::new(),
            want_far_agent: false,
        }
    }

    /// Connects again in the same tab: what the terminal showed stays, with a line to mark the gap.
    fn reconnect(&mut self, rt: &tokio::runtime::Handle, all: Vec<Host>, ctx: &egui::Context) {
        let ctx2 = ctx.clone();
        let (cols, rows) = self.term.size();
        self.conn = ssh::connect(rt, self.host.clone(), all, cols, rows, Arc::new(move || ctx2.request_repaint()));
        self.state = State::Connecting;
        self.status = "Connecting again...".into();
        self.ask = None;
        self.retry_at = None;
        self.tunnels = vec![None; self.host.forwards.len()];
        self.waiting.clear();
        self.polling = false;
        self.stats_at = None;
        self.chat_at = None;
        self.far = None;
        self.attached = false;
        self.screen.busy = false;
        if !self.files.path.is_empty() {
            self.files.return_to = Some(self.files.path.clone());
        }
        self.print(b"\r\n\x1b[2m-- connecting again --\x1b[0m\r\n");
    }

    /// Bytes typed, by the person or by the `pingpong` command.
    fn send_input(&mut self, bytes: Vec<u8>) {
        if bytes.contains(&b'\r') {
            self.enter_at = Some(Instant::now());
        }
        let _ = self.conn.cmd.send(Cmd::Input(bytes));
    }

    /// Asks the server something whose answer comes back as an `Event::Reply`.
    fn ask_server(&mut self, what: Waiting, cmd: impl FnOnce(u64) -> Cmd) {
        let id = self.next_req;
        self.next_req += 1;
        self.waiting.insert(id, what);
        let _ = self.conn.cmd.send(cmd(id));
    }

    /// How much has been printed so far, in bytes of plain text (the line being written counts,
    /// so this can go down a little when a line is drawn over: it's for telling "changed").
    fn text_total(&self) -> u64 {
        self.text_base + self.text.len() as u64 + self.plain.pending().len() as u64
    }

    /// Output: onto the terminal, into the plain-text record, and into the log when one is kept.
    fn print(&mut self, bytes: &[u8]) {
        self.term.feed(bytes);
        let from = self.text.len();
        self.plain.feed(bytes, &mut self.text);
        if let Some((_, f)) = &mut self.log {
            let _ = f.write_all(self.text[from..].as_bytes());
        }
        // the newest megabyte is kept (cut at a letter's start)
        const KEEP: usize = 1 << 20;
        if self.text.len() > KEEP + KEEP / 4 {
            let mut cut = self.text.len() - KEEP;
            while !self.text.is_char_boundary(cut) {
                cut += 1;
            }
            self.text.drain(..cut);
            self.text_base += cut as u64;
        }
    }

    /// Opens (or closes) the session log to match the setting.
    fn keep_log(&mut self, on: bool) {
        if !on {
            self.log = None;
        } else if self.log.is_none() {
            let dir = config::logs_dir();
            let safe: String = self.host.title().chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' || c == '@' { c } else { '_' }).collect();
            let path = dir.join(format!("{safe}-{}.log", chrono::Local::now().format("%Y%m%d-%H%M%S")));
            if std::fs::create_dir_all(&dir).is_ok() {
                if let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                    self.log = Some((path, f));
                }
            }
        }
    }

    /// Takes in what the connection has sent since the last look. Returns the tagged transfers
    /// that finished (see `Relay`).
    fn pump(&mut self, ctx: &egui::Context) -> Vec<Tagged> {
        let mut finished = Vec::new();
        while let Ok(ev) = self.conn.events.try_recv() {
            match ev {
                Event::Status(s) => self.status = s,
                Event::AskHostKey { host, key_type, fingerprint } => self.ask = Some(Ask::HostKey { host, key_type, fingerprint }),
                Event::AskSecret { prompt, echo } => self.ask = Some(Ask::Secret { prompt, echo, text: String::new(), focus: true }),
                Event::Connected => {
                    self.state = State::Connected;
                    self.was_connected = true;
                    self.attempts = 0;
                    self.focus_terminal = true;
                    let (c, r) = self.term.size();
                    let _ = self.conn.cmd.send(Cmd::Resize(c, r));
                }
                Event::Output(bytes) => {
                    if !self.resized_at.is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) {
                        self.last_output = Instant::now();
                    }
                    self.print(&bytes);
                }
                Event::Sftp { ok } => {
                    self.files.available = ok;
                    if let (true, Some(path)) = (ok, self.files.return_to.take()) {
                        let _ = self.conn.cmd.send(Cmd::List(path));
                    }
                }
                Event::Listing { path, entries } => {
                    self.files.path_edit = path.clone();
                    self.files.path = path;
                    self.files.entries = entries;
                    self.files.selected = None;
                    self.files.error = None;
                }
                Event::Transfer { id, name, upload, done, total, finished: over, error, tag } => {
                    if over && tag != 0 {
                        finished.push(Tagged { tag, upload, error: error.clone() });
                    }
                    let t = Transfer { id, name, upload, done, total, finished: over, error };
                    match self.files.transfers.iter_mut().find(|x| x.id == id) {
                        Some(x) => *x = t,
                        None => self.files.transfers.push(t),
                    }
                }
                Event::Tunnel { index, ok, message } => {
                    if let Some(t) = self.tunnels.get_mut(index) {
                        *t = Some((ok, message));
                    }
                }
                Event::Os(os) => self.os = Some(os),
                Event::Reply { id, ok, text, bytes } => {
                    if let Some(what) = self.waiting.remove(&id) {
                        self.answered(what, ok, text, bytes, ctx);
                    }
                }
                Event::Error(e) => self.files.error = Some(e),
                Event::Closed(why) => {
                    self.status = why.clone();
                    self.state = State::Closed(why);
                    self.ask = None;
                    self.stats = None;
                    self.enter_at = None;
                    self.waiting.clear();
                    self.screen.busy = false;
                    self.files_moving.clear();
                }
            }
        }
        finished
    }

    /// Deploy agent on the machine this tab is on: `pingpong agent start` there, under the next free
    /// name, with the permission checks as chosen here ("bypass", "ask", or "": as chosen there).
    /// Under NAME, or the next free name there. Returns the name.
    fn deploy_far(&mut self, name: Option<String>, permissions: &str) -> String {
        let (machine, taken) = self.far.clone().unwrap_or_else(|| (self.host.title(), Vec::new()));
        let in_use: Vec<String> = taken.into_iter().chain(self.names_in_use.iter().cloned()).collect();
        let name = name.unwrap_or_else(|| chat::free_name(&machine, &in_use));
        let choice = if matches!(permissions, "bypass" | "ask") { permissions } else { "" };
        // (by the environment, which a pingpong from before the choice existed passes over)
        let command = if self.is_windows() {
            let env = if choice.is_empty() { String::new() } else { format!("$env:{} = '{choice}'; ", chat::PERMISSIONS_ENV) };
            ssh::powershell(&format!("{env}$p = (Get-Command pp -ErrorAction SilentlyContinue).Source; if (-not $p) {{ $p = \"$env:USERPROFILE\\pingpong\\pp.exe\" }}; & $p agent start {name}; exit $LASTEXITCODE"))
        } else {
            let env = if choice.is_empty() { String::new() } else { format!("{}={choice} ", chat::PERMISSIONS_ENV) };
            format!("{env}PATH=\"$HOME/.local/bin:$PATH\" pingpong agent start {name} \"$HOME\"")
        };
        self.status = format!("Starting {name}...");
        self.ask_server(Waiting::Deploy(name.clone()), |id| Cmd::Exec { id, command });
        name
    }

    fn is_windows(&self) -> bool {
        self.os.as_deref() == Some("Windows")
    }

    /// The server's answer to something `ask_server` asked.
    fn answered(&mut self, what: Waiting, ok: bool, text: String, bytes: Vec<u8>, ctx: &egui::Context) {
        match what {
            Waiting::Peek(reply) => {
                // (PowerShell can put a progress record of its own around the answer)
                let clean: String = text.lines().filter(|l| !l.starts_with("#< CLIXML") && !l.starts_with("<Objs")).map(|l| format!("{l}\n")).collect();
                let _ = reply.send(if ok { Ok(clean) } else { Err(clean.trim().to_string()) });
            }
            Waiting::Rename(name) => {
                if !ok {
                    self.chat_notes.push(format!("Couldn't rename {name} on {}: {}", self.host.title(), text.trim()));
                }
            }
            Waiting::Deploy(name) => {
                self.status = if ok { format!("{name} is starting there: it will say so in the chat, and appear under Agents") } else { format!("Couldn't start an agent there: {}", text.trim()) };
                // (what's missing there can be long: the chat has room for all of it)
                if !ok {
                    self.chat_notes.push(format!("{name} couldn't start on {}: {}", self.host.title(), text.trim()));
                }
            }
            Waiting::Chat(sent, ahead) => {
                // the answer: how many lines they have, then the ones we hadn't seen (as hex)
                // (PowerShell can print lines of its own around it, and even into it: see sync_answer)
                let answer = chat::sync_answer(&text);
                let parsed = answer.as_deref().and_then(|a| a.split_once('\n')).and_then(|(first, lines)| {
                    let mut w = first.split_whitespace();
                    Some((w.next()?.parse::<usize>().ok()?, w.next().unwrap_or("").to_string(), chat::unnames(w.next().unwrap_or("")), chat::unnames(w.next().unwrap_or("")), crate::usage::unpacked(w.next().unwrap_or("")), chat::Swap::find(first), lines, first.to_string()))
                });
                match (ok, parsed) {
                    (true, Some((total, machine, agents, busy, usage, swap, lines, first))) => {
                        self.far_first = Some((machine.clone(), first));
                        self.far_busy = busy;
                        self.far_usage = usage;
                        self.far = (!machine.is_empty()).then_some((machine, agents));
                        // (an older pingpong with fewer lines than it had: its log was cut short and it
                        // started again, so its lines are asked for from the first)
                        // Follow the initial receipt probe with the actual exchange.
                        if matches!(self.chat_far, FarLog::Unknown) { self.chat_at = None }
                        self.chat_got = if swap.is_none() && total >= self.chat_got { total } else { 0 };
                        self.chat_sent = if swap.is_none() { sent } else { 0 };
                        self.chat_skip.extend(ahead);
                        self.chat_far = match swap {
                            Some(s) if matches!(self.chat_far, FarLog::Unknown | FarLog::Index) && s.had == 0 => FarLog::Met { log: s.log, list: lines.to_string() },
                            // (another log there, or an older copy of it: what's known of it here no longer holds)
                            Some(s) if matches!(&self.chat_far, FarLog::Known { log, has, .. } if *log != s.log || s.had < *has) => FarLog::Unknown,
                            Some(s) => {
                                let before = match &self.chat_far {
                                    FarLog::Known { got, .. } => *got,
                                    _ => {
                                        self.chat_skip.clear();
                                        0
                                    }
                                };
                                FarLog::Known { log: s.log, has: s.had, got: before.max(s.to) }
                            }
                            None => FarLog::Index,
                        };
                        // (a line naming a file waits for the file: see take_held)
                        let here = self.here.clone();
                        self.chat_held.extend(lines.lines().filter_map(chat::Line::read).filter(|l| from_elsewhere(l, &here)));
                        self.take_held();
                    }
                    // no pingpong window there just now: asked again in half a minute
                    _ => {
                        self.far = None;
                        self.chat_at = Some(Instant::now() + Duration::from_secs(27));
                    }
                }
            }
            Waiting::Input(from, what, reply) => {
                let answer = if ok { crate::input::answer(&text) } else { Err(format!("the command didn't run there: {}", text.trim())) };
                if answer.is_ok() {
                    self.chat_notes.push(format!("{} used the mouse and keyboard on {}: {what}", if from.is_empty() { "you" } else { &from }, self.far.as_ref().map(|(m, _)| m.clone()).unwrap_or_else(|| self.host.title())));
                }
                let _ = reply.send(answer);
            }
            Waiting::LinuxShot(path, area) => {
                if ok && text.contains("PP-SHOT") {
                    let far = path.clone();
                    self.ask_server(Waiting::LinuxShotFile(path, area), |id| Cmd::ReadFile { id, path: far });
                } else {
                    self.screen.busy = false;
                    self.screen.failed += 1;
                    self.screen.note = format!("the screen couldn't be taken there: {}", text.trim().trim_start_matches("PP-NOSHOT").trim());
                    self.remove_far_file(&path);
                }
            }
            Waiting::LinuxShotFile(path, area) => {
                self.screen.busy = false;
                if ok && !bytes.is_empty() {
                    // (the Screen view's picture; an area asked by pingpong screen leaves it as it was)
                    if let (None, Ok(img)) = (area, image::load_from_memory(&bytes)) {
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let picture = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                        self.screen.picture = Some(ctx.load_texture(format!("screen-{}", self.id), picture, egui::TextureOptions::LINEAR));
                        self.screen.note = format!("{}×{}, {}", size[0], size[1], chrono::Local::now().format("%H:%M:%S"));
                    }
                    self.screen.bytes = bytes;
                    self.screen.result.clear();
                    self.screen.covers = area.map(|(x, y, w, h)| (w, h, x, y));
                    self.screen.seq += 1;
                } else {
                    self.screen.failed += 1;
                    self.screen.note = format!("the picture couldn't be fetched: {}", text.trim());
                }
                self.remove_far_file(&path);
            }
            Waiting::Cleanup => {}
            Waiting::FilePut(stored) => {
                self.files_moving.remove(&stored);
                if ok {
                    self.files_tries.remove(&stored);
                    self.files_there.insert(stored);
                } else if self.carry_failed(&stored, "carry", text.trim()) {
                    // (given up: the line goes on, and the other end shows the file as missing)
                    self.files_there.insert(stored);
                }
            }
            Waiting::FileGet(stored) => {
                self.files_moving.remove(&stored);
                let got = if !ok { Err(text.trim().to_string()) } else if bytes.len() as u64 > chat::FILE_MAX { Err("too big".into()) } else { chat::receive_file(&chat::files_dir(), &stored, &bytes) };
                match got {
                    Ok(()) => {
                        self.files_tries.remove(&stored);
                    }
                    Err(e) => {
                        if self.carry_failed(&stored, "fetch", &e) {
                            self.files_failed.insert(stored);
                        }
                    }
                }
                self.take_held();
            }
            Waiting::Stats => {
                let parsed = if self.is_windows() { windows_stats(&text) } else { unix_stats(&text) };
                if ok && parsed.is_some() {
                    self.stats = parsed;
                }
            }
            Waiting::Shot => {
                if !ok {
                    self.screen.busy = false;
                    self.screen.failed += 1;
                    self.screen.note = format!("Couldn't ask for a picture: {text}");
                } else if text.contains("PP-NOHELPER") {
                    self.screen.busy = false;
                    self.screen.failed += 1;
                    self.screen.need_helper = true;
                    self.screen.note = "pingpong's screen helper isn't on that machine yet.".into();
                } else if text.contains("PP-OK") {
                    self.screen.need_helper = false;
                    self.screen.result = text.clone();
                    self.ask_server(Waiting::ShotFile, |id| Cmd::ReadFile { id, path: format!("{HELPER_DIR}/screen.jpg") });
                } else {
                    self.screen.busy = false;
                    self.screen.failed += 1;
                    self.screen.note = "No picture came: nobody is signed in at that machine's screen (the helper runs in their session).".into();
                }
            }
            Waiting::ShotFile => {
                self.screen.busy = false;
                match image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg) {
                    Ok(img) if ok => {
                        self.screen.covers = None;
                        self.screen.bytes = bytes.clone();
                        self.screen.seq += 1;
                        let rgba = img.to_rgba8();
                        let size = [rgba.width() as usize, rgba.height() as usize];
                        let picture = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                        self.screen.picture = Some(ctx.load_texture(format!("screen-{}", self.id), picture, egui::TextureOptions::LINEAR));
                        self.screen.note = format!("{}×{}, {}", size[0], size[1], chrono::Local::now().format("%H:%M:%S"));
                    }
                    Ok(_) => {
                        self.screen.failed += 1;
                        self.screen.note = format!("Couldn't fetch the picture: {text}");
                    }
                    Err(e) => {
                        self.screen.failed += 1;
                        self.screen.note = format!("The picture couldn't be read: {e}");
                    }
                }
            }
            Waiting::HelperDir if ok => self.write_helper_file(0),
            Waiting::HelperFile(i) if ok => {
                if i + 1 < HELPER_FILES.len() {
                    self.write_helper_file(i + 1);
                } else {
                    self.ask_server(Waiting::HelperTask, |id| Cmd::Exec { id, command: ssh::powershell(HELPER_TASK_SCRIPT) });
                }
            }
            Waiting::HelperTask if ok && text.contains("PP-TASK-OK") => {
                self.screen.need_helper = false;
                self.screen.note = "The helper is set up.".into();
                self.screen.busy = false;
                self.shoot();
            }
            Waiting::HelperDir | Waiting::HelperFile(_) | Waiting::HelperTask => {
                self.screen.busy = false;
                self.screen.note = format!("Setting the helper up didn't work: {}", text.trim());
            }
        }
    }

    fn write_helper_file(&mut self, i: usize) {
        let (name, body) = HELPER_FILES[i];
        // (Windows' own tools want these with its line ends)
        let bytes = body.replace("\r\n", "\n").replace('\n', "\r\n").into_bytes();
        self.ask_server(Waiting::HelperFile(i), |id| Cmd::WriteFile { id, path: format!("{HELPER_DIR}/{name}"), bytes });
    }

    /// Puts pingpong's helper on the (Windows) machine: a folder in the user's own, two small
    /// files, and a scheduled task that runs them only when asked, as the signed-in user.
    fn install_helper(&mut self) {
        self.screen.busy = true;
        self.screen.note = "Setting the helper up...".into();
        let script = format!("New-Item -ItemType Directory -Force \"$env:USERPROFILE\\{HELPER_DIR}\" | Out-Null; 'ok'");
        self.ask_server(Waiting::HelperDir, |id| Cmd::Exec { id, command: ssh::powershell(&script) });
    }

    /// Asks for a new picture of the screen.
    fn shoot(&mut self) {
        if self.screen.busy || self.state != State::Connected {
            return;
        }
        self.screen.busy = true;
        self.screen.last = Some(Instant::now());
        if !self.is_windows() {
            return self.shoot_linux(None);
        }
        self.ask_server(Waiting::Shot, |id| Cmd::Exec { id, command: ssh::powershell(SHOT_SCRIPT) });
    }

    /// Whether the Screen view can show that machine: Windows (through the helper) or Linux.
    fn has_screen(&self) -> bool {
        self.is_windows() || self.os.as_deref() == Some("Linux")
    }

    /// `pingpong screen` of this (Linux) machine: its desktop's own screenshot service, run there.
    fn shoot_linux(&mut self, area: Option<shot::Area>) {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = format!("/tmp/{}", shot::temp_name(nanos));
        let command = shot::remote_linux_command(&path, area);
        self.ask_server(Waiting::LinuxShot(path, area), |id| Cmd::Exec { id, command });
    }

    /// Removes a temporary file of ours on the other machine (a name we made: no quoting needed).
    fn remove_far_file(&mut self, path: &str) {
        if path.starts_with("/tmp/pingpong-shot-") && path.chars().all(|c| c.is_ascii_alphanumeric() || "/.-_".contains(c)) {
            let command = format!("rm -f {path}");
            self.ask_server(Waiting::Cleanup, |id| Cmd::Exec { id, command });
        }
    }

    /// Carries a shared file of ours to the other end's `files` folder (over SFTP, beside the shell).
    fn carry(&mut self, stored: String) {
        let Some(os) = self.os.clone() else { return };
        if self.files_moving.contains(&stored) || !self.carry_due(&stored) {
            return;
        }
        match std::fs::read(chat::files_dir().join(&stored)) {
            Ok(bytes) if bytes.len() as u64 <= chat::FILE_MAX => {
                self.files_moving.insert(stored.clone());
                let path = format!("{}/{stored}", chat::far_files_dir(&os));
                self.ask_server(Waiting::FilePut(stored), |id| Cmd::PutFile { id, path, bytes });
            }
            _ => {
                self.files_there.insert(stored);
            }
        }
    }

    /// Whether a file whose carry failed may be tried again now.
    fn carry_due(&self, stored: &str) -> bool {
        self.files_tries.get(stored).is_none_or(|(_, at)| Instant::now() >= *at)
    }

    /// A carry (or a fetch) failed: tried again later, after 10 s, 20 s, 40 s... (two minutes at most
    /// between); after CARRY_TRIES it's given up, with a note in the chat saying why. True: given up.
    fn carry_failed(&mut self, stored: &str, what: &str, why: &str) -> bool {
        let n = self.files_tries.get(stored).map(|(n, _)| n + 1).unwrap_or(1);
        let name = chat::original_name(stored);
        self.status = format!("Couldn't {what} {name} (try {n} of {CARRY_TRIES}): {why}");
        let Some(wait) = carry_wait(n) else {
            self.files_tries.remove(stored);
            let far = self.far.as_ref().map(|(m, _)| m.clone()).unwrap_or_else(|| self.host.name.clone());
            self.chat_notes.push(format!("{name} couldn't be {} {far} after {CARRY_TRIES} tries: {why}", if what == "carry" { "carried to" } else { "fetched from" }));
            return true;
        };
        self.files_tries.insert(stored.to_string(), (n, Instant::now() + wait));
        false
    }

    /// Takes in the lines that came from the other end, in order, as far as the files they name are
    /// here (or couldn't be fetched); fetches the missing ones.
    fn take_held(&mut self) {
        let dir = chat::files_dir();
        while let Some(first) = self.chat_held.first() {
            let missing: Vec<String> = chat::files_to_sync(first).into_iter().filter(|f| !dir.join(f).is_file() && !self.files_failed.contains(f)).collect();
            if missing.is_empty() {
                let l = self.chat_held.remove(0);
                self.chat_in.push(l);
                continue;
            }
            let Some(os) = self.os.clone() else { return };
            for stored in missing {
                if self.carry_due(&stored) && self.files_moving.insert(stored.clone()) {
                    let path = format!("{}/{stored}", chat::far_files_dir(&os));
                    self.ask_server(Waiting::FileGet(stored), |id| Cmd::GetFile { id, path });
                }
            }
            return;
        }
    }

    /// Keep the incumbent across tab moves and reconnects. An alias can only be
    /// recognised once the first exchange has named the machine.
    fn choose_pollers(tabs: &mut [Tab]) {
        let mut leaders: Vec<usize> = Vec::new();
        let mut order: Vec<_> = (0..tabs.len()).collect();
        order.sort_by_key(|&i| !tabs[i].polling);
        for i in order {
            let t = &tabs[i];
            if t.state != State::Connected || t.os.is_none() {
                tabs[i].polling = false;
                continue;
            }
            if let Some(&j) = leaders.iter().find(|&&j| {
                let other = &tabs[j];
                (t.host.port == other.host.port && t.host.jump == other.host.jump && t.host.address.eq_ignore_ascii_case(&other.host.address))
                    || matches!((&t.far, &other.far), (Some((a, _)), Some((b, _))) if a == b)
            }) {
                tabs[i].polling = false;
                tabs[i].stats = tabs[j].stats.clone();
                tabs[i].far = tabs[j].far.clone();
                tabs[i].far_busy.clear();
                tabs[i].far_usage.clear();
            } else {
                leaders.push(i);
                if !t.polling {
                    let t = &mut tabs[i];
                    // Probe again. Only the peer knows if the last in-flight
                    // batch reached it. Local receipts live in Chat, not here.
                    t.polling = true;
                    t.chat_far = FarLog::Unknown;
                    t.chat_skip.clear();
                    t.chat_sent = 0;
                    t.chat_got = 0;
                    t.chat_at = None;
                    t.stats_at = None;
                }
            }
        }
    }

    /// The regular look-in while connected: the machine's load, and the screen view's next picture.
    fn housekeeping(&mut self, now: Instant, all: &chat::Chat, me: &str) {
        if let FarLog::Met { log, list } = &self.chat_far {
            let (skip, left, got) = all.meet(list, me.split_whitespace().next().unwrap_or(""), chat::now());
            if left > 0 {
                let there = self.far.as_ref().map_or("the other machine", |(m, _)| m.as_str());
                self.chat_notes.push(format!("{there} is new to this chat: {left} older lines weren't sent there (the board and what still holds were)"));
            }
            (self.chat_skip, self.chat_far) = (skip, FarLog::Known { log: log.clone(), has: 0, got });
        }
        if self.state != State::Connected {
            return;
        }
        // a tab on an agent: its terminal, as soon as there's a shell to ask
        if let (Some(name), false, true) = (self.agent.clone(), self.attached, self.os.is_some()) {
            self.attached = true;
            self.send_input(format!("{}\r", chat::attach_command(&name, self.is_windows())).into_bytes());
        }
        // lines waiting on a file to be fetched: tried again as their back-off allows
        if !self.chat_held.is_empty() {
            self.take_held();
        }
        let s = &self.screen;
        if s.show && !s.busy && !s.need_helper && (s.last.is_none() || (s.every > 0 && s.last.is_some_and(|t| now.duration_since(t) >= Duration::from_secs(s.every as u64)))) {
            self.shoot();
        }
        self.here = me.to_string();
        if self.polling {
            self.poll(now, all, me, chat::chat_isolated().is_none());
        }
    }

    fn poll(&mut self, now: Instant, all: &chat::Chat, me: &str, share: bool) {
        let chat = &all.lines[..];
        // A new line goes straight out, even when the other side is being asked less often.
        // (lines that came from the machine at the other end needn't go back to it)
        let theirs = self.far.as_ref().map(|(m, _)| format!("{m}-"));
        let mut from = match &self.chat_far {
            FarLog::Unknown | FarLog::Met { .. } => chat.len(),
            FarLog::Index => self.chat_sent.min(chat.len()),
            FarLog::Known { has, .. } => all.after(*has),
        };
        while from < chat.len() && (self.chat_skip.contains(&chat[from].id) || theirs.as_ref().is_some_and(|p| chat[from].id.starts_with(p))) {
            from += 1;
        }
        if matches!(self.chat_far, FarLog::Index) {
            self.chat_sent = from;
        }
        // (after a failure chat_at is in the future, which makes `since` zero: nothing is hurried then)
        let since = self.chat_at.map(|t| now.saturating_duration_since(t));
        let active = chat.iter().rev().find(|l| !l.kind.hidden()).is_some_and(|l| chat::now().abs_diff(l.time) < 60);
        let due = since.is_none_or(|d| d >= Duration::from_secs(if active { 2 } else { 6 }) || (from < chat.len() && d >= Duration::from_millis(150)));
        // (a staging window's, or a second window's on this computer, stays its own: see chat::isolation)
        if self.chat_in.is_empty() && self.chat_held.is_empty() && self.os.is_some() && due && share && !self.waiting.values().any(|w| matches!(w, Waiting::Chat(..))) {
            self.chat_at = Some(now);
            // (a few at a time: it all has to fit on a command line)
            let mut end = from;
            let mut text = String::new();
            let ours = format!("{}-", me.split_whitespace().next().unwrap_or(""));
            // (to Windows the lines go as hex inside an encoded PowerShell command, and Windows caps a
            // command line: a swap carries what fits, and a line that can't fit alone is passed over
            // rather than tried, and failed, every half minute for ever)
            let limits = chat::sync_limits(self.is_windows());
            // (what was just said goes ahead of a long backlog. Only talk: of what holds until it's changed,
            // the last to come is what counts, so that keeps its place)
            let mut ahead: Vec<String> = Vec::new();
            if matches!(self.chat_far, FarLog::Known { .. }) && chat[from..].iter().map(|l| l.text.len()).sum::<usize>() > limits.0 {
                let now = chat::now();
                for l in chat[from..].iter().filter(|l| l.time + chat::FRESH_SECS > now && l.id.starts_with(&ours)) {
                    let talk = matches!(l.kind, chat::Kind::Say | chat::Kind::Order | chat::Kind::Stop | chat::Kind::Kill) && chat::files_in(l).is_empty();
                    let line = l.write() + "\n";
                    if talk && !self.chat_skip.contains(&l.id) && chat::fit(text.len(), line.len(), limits) == chat::Fit::Add {
                        text += &line;
                        ahead.push(l.id.clone());
                    }
                }
            }
            while end < chat.len() {
                if self.chat_skip.contains(&chat[end].id) || ahead.contains(&chat[end].id) {
                    end += 1;
                    continue;
                }
                // a line of ours that names a shared file goes once the file is there
                if chat[end].id.starts_with(&ours) {
                    let dir = chat::files_dir();
                    let missing: Vec<String> = chat::files_to_sync(&chat[end]).into_iter().filter(|f| !self.files_there.contains(f) && dir.join(f).is_file()).collect();
                    if !missing.is_empty() {
                        for f in missing {
                            self.carry(f);
                        }
                        break;
                    }
                }
                let line = chat[end].write() + "\n";
                match chat::fit(text.len(), line.len(), limits) {
                    chat::Fit::Add => {
                        text += &line;
                        end += 1;
                    }
                    chat::Fit::Stop => break,
                    chat::Fit::Skip => {
                        self.status = format!("A chat line too long to send to that machine ({} bytes, from {}) was passed over", line.len(), chat[end].from);
                        end += 1;
                    }
                }
            }
            let hex = if text.is_empty() { "-".to_string() } else { chat::hex(text.as_bytes()) };
            let got = self.chat_got;
            // (sent to an older pingpong too, which passes over the word: once it's updated, it answers it)
            let numbers = match &self.chat_far {
                FarLog::Known { log, has, got } => all.swap(*has, end, Some((log, all.had(log).max(*got)))),
                _ => all.swap(0, 0, None),
            };
            if matches!(self.chat_far, FarLog::Unknown) {
                end = 0;
            }
            let me = format!("{me} {}", numbers.write());
            let command = if self.is_windows() {
                ssh::powershell(&format!("$p = (Get-Command pp -ErrorAction SilentlyContinue).Source; if (-not $p) {{ $p = \"$env:USERPROFILE\\pingpong\\pp.exe\" }}; & $p chat-sync {got} {hex} {me}; exit $LASTEXITCODE"))
            } else {
                format!("PATH=\"$HOME/.local/bin:$PATH\" pingpong chat-sync {got} {hex} {me}")
            };
            self.ask_server(Waiting::Chat(end, ahead), |id| Cmd::Exec { id, command });
        }
        if let Some(os) = &self.os {
            let due = self.stats_at.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(if os == "Windows" { 60 } else { 10 }));
            if due && !self.waiting.values().any(|w| matches!(w, Waiting::Stats)) {
                self.stats_at = Some(now);
                let command = if os == "Windows" { ssh::powershell(WINDOWS_STATS_SCRIPT) } else { UNIX_STATS.to_string() };
                self.ask_server(Waiting::Stats, |id| Cmd::Exec { id, command });
            }
        }
    }

    fn ask_window(&mut self, ctx: &egui::Context) {
        let Some(ask) = &mut self.ask else { return };
        let mut answer = None;
        match ask {
            Ask::HostKey { host, key_type, fingerprint } => {
                egui::Window::new("New host").id(egui::Id::unique(("ask", self.id))).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                    ui.label(format!("You haven't connected to {host} from this computer before."));
                    ui.add_space(4.0);
                    ui.label(format!("Its {key_type} key fingerprint is:"));
                    ui.add(egui::Label::new(RichText::new(fingerprint.as_str()).monospace().color(accent())).selectable(true));
                    ui.add_space(4.0);
                    ui.label(RichText::new("If you have the fingerprint from the server's owner, check that it matches.\nTrusting it saves the key, and you won't be asked again unless it changes.").weak().small());
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if btn(ui, "Trust and connect").clicked() {
                            answer = Some(Answer::HostKey(true));
                        }
                        if btn(ui, "Cancel").clicked() {
                            answer = Some(Answer::HostKey(false));
                        }
                    });
                });
            }
            Ask::Secret { prompt, echo, text, focus } => {
                egui::Window::new("Sign in").id(egui::Id::unique(("ask", self.id))).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(ctx, |ui| {
                    ui.label(prompt.as_str());
                    let r = { let r = ui.add(egui::TextEdit::singleline(text).password(!*echo).desired_width(300.0)); inset(ui, r) };
                    if *focus {
                        r.request_focus();
                        *focus = false;
                    }
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if btn(ui, "OK").clicked() || enter {
                            answer = Some(Answer::Secret(Some(std::mem::take(text))));
                        }
                        if btn(ui, "Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                            answer = Some(Answer::Secret(None));
                        }
                    });
                });
            }
        }
        if let Some(a) = answer {
            let _ = self.conn.answer.send(a);
            self.ask = None;
            self.focus_terminal = true;
        }
    }

    fn upload(&mut self, paths: Vec<PathBuf>) {
        for p in paths {
            let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
            let _ = self.conn.cmd.send(Cmd::Upload { local: p, remote: ssh::remote_join(&self.files.path, &name), tag: 0 });
        }
    }

    /// Asks where to put it, then fetches it: a file is saved under a name, a folder goes inside
    /// the folder chosen.
    fn download(&mut self, name: &str, is_dir: bool) {
        let remote = ssh::remote_join(&self.files.path, name);
        if is_dir {
            if let Some(into) = rfd::FileDialog::new().set_title(format!("Download the folder \"{name}\" into...")).pick_folder() {
                let _ = self.conn.cmd.send(Cmd::Download { remote, local: into.join(name), tag: 0 });
            }
        } else if let Some(local) = rfd::FileDialog::new().set_title("Save as").set_file_name(name).save_file() {
            let _ = self.conn.cmd.send(Cmd::Download { remote, local, tag: 0 });
        }
    }

    /// `others`: the other tabs a file could be copied to, as (id, name, folder).
    fn files_panel(&mut self, ui: &mut egui::Ui, others: &[(u64, String, String)]) {
        let live = self.state == State::Connected;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.heading("Files");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.checkbox(&mut self.files.show_hidden, "Hidden").on_hover_text("Show files whose names start with a dot");
            });
        });
        if !self.files.available {
            ui.separator();
            ui.label(RichText::new(if live { "This server doesn't offer file transfer (SFTP)." } else { "Not connected." }).weak());
            return;
        }
        ui.add_enabled_ui(live, |ui| {
            ui.horizontal(|ui| {
                if btn(ui, "⬆").on_hover_text("Up to the folder above").clicked() {
                    let _ = self.conn.cmd.send(Cmd::List(ssh::remote_parent(&self.files.path)));
                }
                if btn(ui, "⟳").on_hover_text("Reload this folder").clicked() {
                    let _ = self.conn.cmd.send(Cmd::List(self.files.path.clone()));
                }
                let r = { let r = ui.add(egui::TextEdit::singleline(&mut self.files.path_edit).desired_width(f32::INFINITY)); inset(ui, r) };
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    let _ = self.conn.cmd.send(Cmd::List(self.files.path_edit.clone()));
                }
            });
            // (wraps onto a second line in a narrow panel rather than running off its edge)
            ui.horizontal_wrapped(|ui| {
                if btn(ui, "Upload files...").on_hover_text("Send files from this computer into this folder (or drop files and folders on the window)").clicked() {
                    if let Some(paths) = rfd::FileDialog::new().set_title("Upload files").pick_files() {
                        self.upload(paths);
                    }
                }
                if btn(ui, "Upload folder...").on_hover_text("Send a folder and everything in it into this folder").clicked() {
                    if let Some(paths) = rfd::FileDialog::new().set_title("Upload a folder").pick_folders() {
                        self.upload(paths);
                    }
                }
                if btn(ui, "New folder").clicked() {
                    self.files.dialog = Some(FileDialog::NewFolder(String::new()));
                }
                let sel = self.files.selected.clone().and_then(|n| self.files.entries.iter().find(|e| e.name == n).cloned());
                if ui.add_enabled_ui(sel.is_some(), |ui| gel_button(ui, egui::Button::new("Download"), false, false)).inner.on_hover_text("Fetch the selected file, or folder with everything in it").clicked() {
                    if let Some(e) = &sel {
                        self.download(&e.name, e.is_dir);
                    }
                }
            });
        });
        if let Some(e) = &self.files.error {
            let mut dismiss = false;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(BAD(), e);
                dismiss = small_btn(ui, "×").clicked();
            });
            if dismiss {
                self.files.error = None;
            }
        }
        ui.separator();

        // transfers sit at the bottom, the listing takes the rest
        let transfers_h = if self.files.transfers.is_empty() { 0.0 } else { (self.files.transfers.len().min(4) as f32) * 38.0 + 30.0 };
        let list_h = (ui.available_height() - transfers_h).max(60.0);
        let mut enter = None;
        let mut fetch = None;
        egui::ScrollArea::vertical().id_salt("listing").max_height(list_h).auto_shrink([false, false]).show(ui, |ui| {
            let mut shown = 0;
            for e in &self.files.entries {
                if !self.files.show_hidden && e.name.starts_with('.') {
                    continue;
                }
                shown += 1;
                let selected = self.files.selected.as_deref() == Some(e.name.as_str());
                let icon = if e.is_dir { "📁" } else if e.is_link { "🔗" } else { "📄" };
                let mut text = RichText::new(format!("{icon} {}", e.name));
                if e.is_dir {
                    text = text.color(accent());
                }
                // a full-width row: the name on the left (cut short with … when long), size and date on the right
                let (rect, r) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), egui::Sense::click());
                if selected {
                    ui.painter().rect_filled(rect, 3.0, ui.visuals().selection.bg_fill.gamma_multiply(0.6));
                } else if r.hovered() {
                    ui.painter().rect_filled(rect, 3.0, ui.visuals().widgets.hovered.weak_bg_fill);
                }
                let weak = ui.visuals().weak_text_color();
                let small = egui::FontId::proportional(11.5);
                let mid = rect.center().y;
                let date = e.modified.map(time_text).unwrap_or_default();
                ui.painter().text(egui::pos2(rect.right() - 6.0, mid), egui::Align2::RIGHT_CENTER, date, small.clone(), weak);
                if !e.is_dir {
                    ui.painter().text(egui::pos2(rect.right() - 116.0, mid), egui::Align2::RIGHT_CENTER, size_text(e.size), small, weak);
                }
                let name_w = (rect.width() - 176.0).max(40.0);
                let galley = egui::WidgetText::from(text).into_galley(ui, Some(egui::TextWrapMode::Truncate), name_w, egui::TextStyle::Body);
                let pos = egui::pos2(rect.left() + 6.0, mid - galley.size().y / 2.0);
                ui.painter().galley(pos, galley, ui.visuals().text_color());
                if r.clicked() {
                    self.files.selected = Some(e.name.clone());
                }
                if r.double_clicked() {
                    if e.is_dir { enter = Some(e.name.clone()) } else { fetch = Some((e.name.clone(), false)) }
                }
                r.context_menu(|ui| {
                    if e.is_dir && btn(ui, "Open").clicked() {
                        enter = Some(e.name.clone());
                        ui.close();
                    }
                    if btn(ui, if e.is_dir { "Download the folder..." } else { "Download..." }).clicked() {
                        fetch = Some((e.name.clone(), e.is_dir));
                        ui.close();
                    }
                    if !others.is_empty() {
                        ui.menu_button("Copy to", |ui| {
                            for (id, title, folder) in others {
                                if btn(ui, format!("{title}: {folder}")).on_hover_text("Copies it into the folder that tab's file panel is showing (through this computer)").clicked() {
                                    self.files.copy_to = Some((e.name.clone(), e.is_dir, *id));
                                    ui.close();
                                }
                            }
                        });
                    }
                    if btn(ui, "Rename...").clicked() {
                        self.files.dialog = Some(FileDialog::Rename { from: e.name.clone(), text: e.name.clone() });
                        ui.close();
                    }
                    if btn(ui, "Delete...").clicked() {
                        self.files.dialog = Some(FileDialog::Delete { name: e.name.clone(), is_dir: e.is_dir });
                        ui.close();
                    }
                    if btn(ui, "Copy path").clicked() {
                        ui.ctx().copy_text(ssh::remote_join(&self.files.path, &e.name));
                        ui.close();
                    }
                });
            }
            if shown == 0 && !self.files.entries.is_empty() {
                ui.label(RichText::new("Only hidden files here. Tick Hidden to see them.").weak());
            }
            if self.files.entries.is_empty() {
                ui.label(RichText::new("This folder is empty.").weak());
            }
        });
        if let Some(name) = enter {
            let _ = self.conn.cmd.send(Cmd::List(ssh::remote_join(&self.files.path, &name)));
        }
        if let Some((name, is_dir)) = fetch {
            self.download(&name, is_dir);
        }

        if !self.files.transfers.is_empty() {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(RichText::new("Transfers").strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if small_btn(ui, "Clear finished").clicked() {
                        self.files.transfers.retain(|t| !t.finished);
                    }
                });
            });
            egui::ScrollArea::vertical().id_salt("transfers").auto_shrink([false, false]).show(ui, |ui| {
                for t in self.files.transfers.iter().rev() {
                    let arrow = if t.upload { "⬆" } else { "⬇" };
                    if let Some(e) = &t.error {
                        ui.colored_label(BAD(), format!("{arrow} {}: {e}", t.name));
                    } else if t.finished {
                        ui.label(format!("{arrow} {}  ·  {}  ·  done", t.name, size_text(t.total)));
                    } else {
                        ui.label(format!("{arrow} {}", t.name));
                        let frac = if t.total > 0 { t.done as f32 / t.total as f32 } else { 0.0 };
                        ui.add(egui::ProgressBar::new(frac).text(format!("{} of {}", size_text(t.done), size_text(t.total))));
                    }
                }
            });
        }
    }

    fn file_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.files.dialog else { return };
        let mut done = false;
        let mut cmd = None;
        let dir = self.files.path.clone();
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        let window = |title: &str| egui::Window::new(title.to_string()).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]);
        match d {
            FileDialog::NewFolder(name) => {
                window("New folder").show(ctx, |ui| {
                    ui.label(format!("A new folder in {dir}"));
                    let r = { let r = ui.add(egui::TextEdit::singleline(name).hint_text("its name").desired_width(260.0)); inset(ui, r) };
                    r.request_focus();
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        if (btn(ui, "Create").clicked() || enter) && !name.trim().is_empty() {
                            cmd = Some(Cmd::Mkdir(ssh::remote_join(&dir, name.trim())));
                            done = true;
                        }
                        if btn(ui, "Cancel").clicked() {
                            done = true;
                        }
                    });
                });
            }
            FileDialog::Rename { from, text } => {
                window("Rename").show(ctx, |ui| {
                    ui.label(format!("A new name for {from}"));
                    let r = { let r = ui.add(egui::TextEdit::singleline(text).desired_width(260.0)); inset(ui, r) };
                    r.request_focus();
                    let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.horizontal(|ui| {
                        if (btn(ui, "Rename").clicked() || enter) && !text.trim().is_empty() && text.trim() != from.as_str() {
                            cmd = Some(Cmd::Rename { from: ssh::remote_join(&dir, from), to: ssh::remote_join(&dir, text.trim()) });
                            done = true;
                        }
                        if btn(ui, "Cancel").clicked() {
                            done = true;
                        }
                    });
                });
            }
            FileDialog::Delete { name, is_dir } => {
                window("Delete").show(ctx, |ui| {
                    if *is_dir {
                        ui.label(format!("Delete the folder \"{name}\" and everything in it?"));
                    } else {
                        ui.label(format!("Delete \"{name}\"?"));
                    }
                    ui.colored_label(WARN(), "This is on the remote machine and can't be undone.");
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if btn(ui, "Delete").clicked() {
                            cmd = Some(Cmd::Delete { path: ssh::remote_join(&dir, name), is_dir: *is_dir });
                            done = true;
                        }
                        if btn(ui, "Cancel").clicked() {
                            done = true;
                        }
                    });
                });
            }
        }
        if let Some(c) = cmd {
            let _ = self.conn.cmd.send(c);
        }
        if done || esc {
            self.files.dialog = None;
        }
    }

    /// The screen view: the latest picture of a Windows machine's screen.
    fn screen_panel(&mut self, ui: &mut egui::Ui) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.heading("Screen");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                egui::ComboBox::from_id_salt(("screen-every", self.id))
                    .width(96.0)
                    .selected_text(match self.screen.every {
                        0 => "On Refresh".to_string(),
                        n => format!("Every {n} s"),
                    })
                    .show_ui(ui, |ui| {
                        for n in [0, 2, 5, 15, 60] {
                            ui.selectable_value(&mut self.screen.every, n, if n == 0 { "On Refresh".to_string() } else { format!("Every {n} s") });
                        }
                    });
                if ui.add_enabled_ui(!self.screen.busy, |ui| gel_button(ui, egui::Button::new("⟳"), false, false)).inner.on_hover_text("A new picture now").clicked() {
                    self.shoot();
                }
                if ui.add_enabled_ui(!self.screen.bytes.is_empty(), |ui| gel_button(ui, egui::Button::new("To chat"), false, false)).inner.on_hover_text("Share this picture in the chat (as a file both machines keep)").clicked() {
                    self.screen.to_chat = true;
                }
                let (word, tip) = if self.screen.popped { ("Dock", "Put the screen back beside the terminal") } else { ("Pop out", "Give the screen a window of its own") };
                if btn(ui, word).on_hover_text(tip).clicked() {
                    self.screen.popped = !self.screen.popped;
                }
                if self.screen.busy {
                    ui.spinner();
                }
            });
        });
        if !self.screen.note.is_empty() {
            ui.label(RichText::new(self.screen.note.as_str()).weak().small());
        }
        if self.screen.need_helper {
            ui.add_space(4.0);
            ui.label("To show the screen, pingpong puts a small helper on that machine: two files in a pingpong-helper folder in your user folder there, and a scheduled task that runs them only when pingpong asks, as you, while you're signed in.");
            if ui.add_enabled_ui(!self.screen.busy, |ui| gel_button(ui, egui::Button::new("Set the helper up"), false, false)).inner.clicked() {
                self.install_helper();
            }
        }
        ui.separator();
        if let Some(tex) = &self.screen.picture {
            let size = tex.size_vec2();
            let scale = (ui.available_width() / size.x).min(ui.available_height() / size.y).min(1.0);
            ui.add(egui::Image::new((tex.id(), size * scale)));
        }
    }

    /// The terminal itself, filling `ui`, with what it wants done.
    fn terminal(&mut self, ui: &mut egui::Ui, modal_open: bool, style: &Style) {
        let blocked = modal_open || self.ask.is_some() || self.files.dialog.is_some();
        let out = self.term.ui(ui, !blocked && self.state == State::Connected, style);
        if self.focus_terminal && !blocked {
            if let Some(id) = self.term.id() {
                ui.memory_mut(|m| m.request_focus(id));
                self.focus_terminal = false;
            }
        }
        if let Some((c, r)) = out.resize {
            self.resized_at = Some(Instant::now());
            let _ = self.conn.cmd.send(Cmd::Resize(c, r));
        }
        if !out.input.is_empty() && self.state == State::Connected {
            self.send_input(out.input);
        }
    }

    /// Over the terminal when the connection has ended: why, and what happens next. Returns true
    /// when Reconnect was pressed.
    fn closed_notice(&mut self, ui: &mut egui::Ui) -> bool {
        let State::Closed(why) = &self.state else { return false };
        let mut reconnect = false;
        let rect = ui.max_rect();
        let area = egui::Rect::from_center_size(rect.center(), egui::vec2((rect.width() - 20.0).clamp(120.0, 520.0), 150.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Connection closed").strong().size(16.0));
                    ui.label(why.as_str());
                    if let Some(at) = self.retry_at {
                        let secs = at.saturating_duration_since(Instant::now()).as_secs() + 1;
                        ui.label(RichText::new(format!("Connecting again in {secs} s (try {})", self.attempts + 1)).color(WARN()));
                        ui.ctx().request_repaint_after(Duration::from_millis(500));
                    } else if self.attempts >= MAX_ATTEMPTS {
                        ui.label(RichText::new("It has stopped trying by itself.").weak());
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        // (centred by eye: two buttons)
                        ui.add_space((ui.available_width() - 190.0).max(0.0) / 2.0);
                        if btn(ui, if self.retry_at.is_some() { "Reconnect now" } else { "Reconnect" }).clicked() {
                            reconnect = true;
                        }
                        if self.retry_at.is_some() && btn(ui, "Stop trying").clicked() {
                            self.stopped = true;
                            self.retry_at = None;
                        }
                    });
                });
            });
        });
        reconnect
    }

    /// The tab's body. Returns true when Reconnect was pressed.
    fn ui(&mut self, ui: &mut egui::Ui, modal_open: bool, style: &Style, others: &[(u64, String, String)]) -> bool {
        let mut reconnect = false;
        let ctx = ui.ctx().clone();
        egui::Panel::bottom(("status", self.id)).show(ui, |ui| {
            backdrop(ui);
            ui.horizontal(|ui| {
                let (col, word) = match &self.state {
                    State::Connecting => (WARN(), "Connecting"),
                    State::Connected => (GOOD(), "Connected"),
                    State::Closed(_) if self.retry_at.is_some() => (WARN(), "Reconnecting"),
                    State::Closed(_) => (BAD(), "Closed"),
                };
                // the right-hand items take their room first; the status text gets what's left, cut short
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    toggle_flag(ui, &mut self.show_files, "Files").on_hover_text("Show or hide the file panel");
                    if self.has_screen() {
                        toggle_flag(ui, &mut self.screen.show, "Screen").on_hover_text("Show that machine's screen (a picture every few seconds)");
                    }
                    let live = self.state == State::Connected;
                    if live && self.agent.is_none() && self.os.is_some() && !crate::config::staging() {
                        let choices = chat::deploy_choices(self.far.as_ref().map(|(m, _)| m.as_str()), &self.host.title(), &self.host.address, &self.here);
                        let mut far = false;
                        ui.menu_button("Deploy agent", |ui| {
                            for (label, there) in &choices {
                                let hover = if *there { "The machine this tab is connected to" } else { "The computer this window is on" };
                                if btn(ui, label.as_str()).on_hover_text(hover).clicked() {
                                    if *there {
                                        far = true;
                                    } else {
                                        self.want_local_agent = true;
                                    }
                                    ui.close();
                                }
                            }
                        })
                        .response
                        .on_hover_text("Start an agent (Claude Code, or the program set in Settings) that you can order from the chat (@name). The first time, you're asked how its permission checks go. It needs pingpong, tmux and the agent's program there (and WSL on Windows): what's missing is named.");
                        if far {
                            self.want_far_agent = true;
                        }
                    }
                    ui.add_enabled_ui(live, |ui| {
                        ui.menu_button("Commands", |ui| {
                            let mut send = None;
                            for c in &self.host.commands {
                                if btn(ui, c.name.as_str()).on_hover_text(c.command.as_str()).clicked() {
                                    send = Some(c.command.clone());
                                    ui.close();
                                }
                            }
                            if self.host.commands.is_empty() {
                                ui.label(RichText::new("None saved for this connection yet: Edit... adds one.").weak());
                            }
                            ui.separator();
                            if btn(ui, "Edit...").on_hover_text("Add, change or remove this connection's commands").clicked() {
                                self.want_edit = true;
                                ui.close();
                            }
                            if let Some(c) = send {
                                self.send_input(format!("{c}\r").into_bytes());
                                self.focus_terminal = true;
                            }
                        })
                        .response
                        .on_hover_text("Commands saved with this connection, sent with one click");
                    });
                    if !self.host.forwards.is_empty() {
                        let open = self.tunnels.iter().filter(|t| matches!(t, Some((true, _)))).count();
                        let failed = self.tunnels.iter().any(|t| matches!(t, Some((false, _))));
                        let colour = if !live { ui.visuals().weak_text_color() } else if failed { BAD() } else { GOOD() };
                        let text = format!("Tunnels {}/{}", if live { open } else { 0 }, self.host.forwards.len());
                        ui.label(RichText::new(text).color(colour)).on_hover_ui(|ui| {
                            for (f, t) in self.host.forwards.iter().zip(&self.tunnels) {
                                let state = match t {
                                    _ if !live => "closed".to_string(),
                                    None => "opening...".to_string(),
                                    Some((true, _)) => "open".to_string(),
                                    Some((false, why)) => why.clone(),
                                };
                                ui.label(format!("{}: {state}", f.describe()));
                            }
                        });
                    }
                    // (in a narrow tab the buttons and the state come first: the figures go)
                    let (c, r) = self.term.size();
                    if ui.available_width() > 190.0 {
                        ui.label(RichText::new(format!("{c}×{r}")).weak().small());
                    }
                    if let (true, Some(st), true) = (live, &self.stats, ui.available_width() > 420.0) {
                        ui.label(RichText::new(st).weak().small()).on_hover_text("That machine, a few seconds ago");
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        state_dot(ui, col);
                        ui.label(RichText::new(word).strong());
                        // (cut short when long: the whole of it under the mouse)
                        let shown = ui.add(egui::Label::new(RichText::new(self.status.as_str()).weak()).truncate());
                        if !self.status.is_empty() {
                            shown.on_hover_text(self.status.as_str());
                        }
                    });
                });
            });
        });
        if self.screen.show && self.has_screen() && self.screen.popped {
            // in a window of its own, as the chat can be
            let mut close = false;
            let title = format!("pingpong screen: {}", self.far.as_ref().map(|(m, _)| m.clone()).unwrap_or_else(|| self.host.name.clone()));
            let builder = egui::ViewportBuilder::default().with_title(title).with_app_id("pingpong").with_inner_size([900.0, 560.0]).with_min_inner_size([320.0, 200.0]);
            ui.ctx().clone().show_viewport_immediate(egui::ViewportId::from_hash_of(("pingpong-screen", self.id)), builder, |ui, _| {
                egui::CentralPanel::default().show(ui, |ui| { backdrop(ui); self.screen_panel(ui) });
                close = ui.input(|i| i.viewport().close_requested());
            });
            if close {
                self.screen.popped = false;
            }
        }
        if self.screen.show && self.has_screen() && !self.screen.popped {
            egui::Panel::right(("screen", self.id)).default_size(520.0).min_size(240.0).resizable(true).show(ui, |ui| { backdrop(ui); self.screen_panel(ui) });
        } else if self.show_files {
            egui::Panel::bottom(("files", self.id)).default_size(260.0).min_size(140.0).resizable(true).show(ui, |ui| { backdrop(ui); self.files_panel(ui, others) });
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE.fill(terminal::rgb(style.colours.background))).show(ui, |ui| {
            self.terminal(ui, modal_open, style);
            reconnect = self.closed_notice(ui);
        });
        self.ask_window(&ctx);
        self.file_dialog(&ctx);
        reconnect
    }

    /// The tab shown beside the current one: a line saying which it is, and its terminal. Returns
    /// (Reconnect was pressed, its × was pressed).
    fn side_ui(&mut self, ui: &mut egui::Ui, modal_open: bool, style: &Style) -> (bool, bool) {
        let ctx = ui.ctx().clone();
        let mut unsplit = false;
        ui.horizontal(|ui| {
            let col = match &self.state {
                State::Connected => GOOD(),
                State::Closed(_) if self.retry_at.is_none() => BAD(),
                _ => WARN(),
            };
            state_dot(ui, col);
            ui.label(RichText::new(self.host.title()).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                unsplit = small_btn(ui, "×").on_hover_text("Stop showing this tab beside (it stays open)").clicked();
                if let Some(st) = &self.stats {
                    ui.add(egui::Label::new(RichText::new(st).weak().small()).truncate());
                }
            });
        });
        let mut reconnect = false;
        egui::Frame::NONE.fill(terminal::rgb(style.colours.background)).show(ui, |ui| {
            self.terminal(ui, modal_open, style);
            reconnect = self.closed_notice(ui);
        });
        self.ask_window(&ctx);
        (reconnect, unsplit)
    }
}

impl Model {
    fn frame(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.focused = ctx.input(|i| i.focused);
        self.take_running();
        self.tick();
        // the window's size is kept for next time (once the mouse lets go of its edge)
        // (on Wayland a window can't learn where it is, so egui gives it no inner_rect: the size of the
        // area it draws in is the same thing and is always there)
        let (inner, full) = ctx.input(|i| (i.viewport().inner_rect.map(|r| r.size()).unwrap_or_else(|| i.content_rect().size()), i.viewport().maximized.unwrap_or(false)));
        if !ctx.input(|i| i.pointer.any_down()) && inner.x > 1.0 && inner.y > 1.0 {
            let s = &mut self.cfg.settings;
            // (a maximised window keeps the size it had before, to go back to)
            let size = if full { s.window } else { [inner.x * ctx.zoom_factor(), inner.y * ctx.zoom_factor()] };
            if s.maximised != full || (size[0] - s.window[0]).abs() > 4.0 || (size[1] - s.window[1]).abs() > 4.0 {
                (s.maximised, s.window) = (full, size);
                self.save();
            }
        }
        // Ctrl+= and Ctrl+- step the text size, Ctrl+0 puts it back: a way out of a size too big to
        // reach Settings at (egui's own zoom keys are off, so the two don't fight)
        let step = ctx.input_mut(|i| {
            let key = |i: &mut egui::InputState, k| i.consume_shortcut(&egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, k));
            if key(i, egui::Key::Num0) {
                Some(0.0)
            } else if key(i, egui::Key::Equals) || key(i, egui::Key::Plus) {
                Some(1.0)
            } else if key(i, egui::Key::Minus) {
                Some(-1.0)
            } else {
                None
            }
        });
        if let Some(step) = step {
            let size = if step == 0.0 { Settings::default().font_size } else { self.cfg.settings.font_size + step };
            self.cfg.settings.font_size = size.clamp(8.0, 40.0);
            if let Some(d) = self.size_draft.as_mut() {
                *d = self.cfg.settings.font_size;
            }
            self.cfg.settings.tidy();
            self.apply_settings(&ctx, false);
            self.save();
        }
        // the text size is the terminal's, and everything else in the window grows with it (once
        // the mouse lets go: the slider would slide out from under it otherwise)
        let zoom = (self.cfg.settings.font_size / 14.0).clamp(0.7, 2.5);
        if (ctx.zoom_factor() - zoom).abs() > 0.01 && !ctx.input(|i| i.pointer.any_down()) {
            ctx.set_zoom_factor(zoom);
            self.style.font.size = self.cfg.settings.font_size / zoom;
        }
        // files dropped on the window go to the open tab's folder
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        if !dropped.is_empty() {
            if let Some(t) = self.tabs.get_mut(self.active) {
                if t.state == State::Connected && t.files.available {
                    t.upload(dropped);
                }
            }
        }

        // a staging run says so across the top, always (see config::staging)
        if config::staging() {
            egui::Panel::top("staging").frame(egui::Frame::NONE.fill(Color32::from_rgb(0x8a, 0x1c, 0x6e)).inner_margin(5.0)).show(ui, |ui| {
                ui.label(RichText::new(format!("STAGING: a test window with its own settings, chat and board ({}). It starts and watches no agents and shares nothing with the other machine.", config::path().parent().map(|p| p.display().to_string()).unwrap_or_default())).strong().color(Color32::WHITE));
            });
        } else if let Some(why) = chat::chat_isolated() {
            // a second window on this computer: it says why its chat stays its own
            egui::Panel::top("isolated").frame(egui::Frame::NONE.fill(Color32::from_rgb(0x5a, 0x4a, 0x1c)).inner_margin(5.0)).show(ui, |ui| {
                ui.label(RichText::new(format!("A SECOND WINDOW: {why}.")).strong().color(Color32::WHITE));
            });
        }
        // pingpong input acted on this machine a moment ago: the window takes no clicks or keys (see App::raw_input_hook)
        if self.input_locked {
            egui::Panel::top("input-locked").frame(egui::Frame::NONE.fill(Color32::from_rgb(0x8a, 0x3a, 0x10)).inner_margin(5.0)).show(ui, |ui| {
                ui.label(RichText::new(format!("An agent is using this machine's mouse and keyboard (pingpong input): this window ignores clicks and keys until it has stopped for {} s.", crate::input::LOCK_SECONDS)).strong().color(Color32::WHITE));
            });
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        if let Some((who, text, since)) = self.attention.clone() {
            let shown = egui::Panel::top("attention").frame(egui::Frame::NONE.fill(BAR).inner_margin(6.0)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let ink = Color32::from_rgb(0x20, 0x18, 0x00);
                    let waited = since.elapsed().as_secs();
                    let waited = if waited < 60 { format!("{waited} s") } else if waited < 3600 { format!("{} min", waited / 60) } else { format!("{} h {} min", waited / 3600, waited % 3600 / 60) };
                    ui.label(RichText::new(format!("{who} needs you ({waited} ago):")).strong().color(ink));
                    ui.add(egui::Label::new(RichText::new(text.replace('\n', " ")).color(ink)).wrap());
                });
            });
            // a click anywhere on the bar puts it away (answering in the chat does too)
            if shown.response.interact(egui::Sense::click()).on_hover_text("Click to put this away").clicked() {
                self.attention = None;
            }
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        // agents' questions for the person: a bar each (each agent's newest unanswered one), with a button
        // per choice and how long it has waited; it goes on both machines once either one answers
        let open: Vec<(String, String, String, Vec<String>, u64)> = chat::open_asks(&self.chat.lines)
            .iter()
            .filter(|l| !self.asks_dismissed.contains(&l.id))
            .map(|l| {
                let (question, choices) = chat::read_ask(&l.text);
                (l.id.clone(), l.from.clone(), question, choices, l.time)
            })
            .collect();
        let (mut answer, mut dismiss) = (None, None);
        for (id, who, question, choices, time) in &open {
            egui::Panel::top(egui::Id::unique(("ask-bar", id.as_str()))).frame(egui::Frame::NONE.fill(BAR).inner_margin(6.0)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let ink = Color32::from_rgb(0x20, 0x18, 0x00);
                    let waited = chat::now().saturating_sub(*time);
                    let waited = if waited < 60 { format!("{waited} s") } else if waited < 3600 { format!("{} min", waited / 60) } else { format!("{} h {} min", waited / 3600, waited % 3600 / 60) };
                    ui.label(RichText::new(format!("{who} asks you ({waited} ago):")).strong().color(ink));
                    ui.label(RichText::new(question).color(ink));
                    if choices.is_empty() {
                        ui.label(RichText::new(format!("answer in the chat: @{who} and your answer")).small().color(ink));
                    }
                    for c in choices {
                        if btn(ui, c).on_hover_text(format!("Answer {who}: {c}")).clicked() {
                            answer = Some((id.clone(), who.clone(), c.clone()));
                        }
                    }
                    // (out of the way without answering: the question stays open in Questions)
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if btn(ui, "Dismiss").on_hover_text(format!("Hide this bar without answering. {who} isn't told; the question stays open under Questions, where you can still answer it.")).clicked() {
                            dismiss = Some(id.clone());
                        }
                    });
                });
            });
        }
        if let Some((id, who, choice)) = answer {
            self.answer_ask(&id, &who, &choice);
        }
        if let Some(id) = dismiss {
            self.asks_dismissed.insert(id);
            // (only the ones still open are kept: the file doesn't grow for ever)
            let open_ids: Vec<String> = chat::open_asks(&self.chat.lines).iter().map(|l| l.id.clone()).collect();
            self.asks_dismissed.retain(|i| open_ids.contains(i));
            let _ = std::fs::write(config::path().with_file_name("asks-dismissed"), self.asks_dismissed.iter().map(|i| format!("{i}\n")).collect::<String>());
        }
        if !open.is_empty() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        // (in a narrow window, half a screen in a tiling desktop, the list gives way first: it kept the width it was
        // dragged to in a wide one, and the chat on the far side was pushed off the window's edge)
        let hosts_max = (ui.available_width() - 440.0).max(170.0);
        egui::Panel::left("hosts").default_size(230.0_f32.min(hosts_max)).min_size(170.0).max_size(hosts_max).resizable(true).show(ui, |ui| { backdrop(ui); self.hosts_panel(ui) });
        let progress = self.progress_now();
        if !self.tabs.is_empty() || progress.is_some() {
            egui::Panel::top("tabs").show(ui, |ui| {
                backdrop(ui);
                ui.horizontal(|ui| {
                    // the request's bar on the right, the tabs taking the rest
                    if let Some((p, grew)) = &progress {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            progress_bar(ui, p, *grew);
                            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| self.tab_bar(ui));
                        });
                    } else {
                        self.tab_bar(ui);
                    }
                });
            });
        }
        self.chat_panel(ui);
        if let Some((name, machine)) = self.want_agent.take() {
            self.open_agent(&name, machine);
        }
        let modal = self.editor.is_some() || self.delete_host.is_some() || self.settings_before.is_some() || self.notice.is_some();
        self.active = self.active.min(self.tabs.len().saturating_sub(1));
        let active = self.active;
        let hosts = self.cfg.hosts.clone();
        // the tab beside (split view): drawn first, in the right half
        let beside = self.split.and_then(|id| self.tabs.iter().position(|t| t.id == id)).filter(|i| *i != active);
        if let Some(i) = beside {
            let half = ((ui.available_width() - 8.0) / 2.0).max(200.0);
            let (rt, style) = (self.rt.handle().clone(), self.style.clone());
            let t = &mut self.tabs[i];
            let (mut reconnect, mut unsplit) = (false, false);
            egui::Panel::right("beside").default_size(half).min_size(160.0).resizable(true).show(ui, |ui| {
                backdrop(ui);
                (reconnect, unsplit) = t.side_ui(ui, modal, &style)
            });
            if reconnect {
                t.stopped = false;
                t.reconnect(&rt, hosts.clone(), &ctx);
            }
            if unsplit {
                self.split = None;
            }
        }
        // the other tabs' open folders, for "Copy to"
        // (only for a connected tab: that's where Deploy agent is offered)
        let in_use = if self.tabs.get(active).is_some_and(|t| t.state == State::Connected) { self.names_in_use() } else { Vec::new() };
        let others: Vec<(u64, String, String)> =
            self.tabs.iter().enumerate().filter(|(i, t)| *i != active && t.state == State::Connected && t.files.available && !t.files.path.is_empty()).map(|(_, t)| (t.id, t.host.title(), t.files.path.clone())).collect();
        if let Some(t) = self.tabs.get_mut(active) {
            if self.focused {
                t.attention = false;
            }
            t.names_in_use = in_use;
            if t.ui(ui, modal, &self.style, &others) {
                t.stopped = false;
                t.reconnect(self.rt.handle(), hosts, &ctx);
            }
            if let Some((name, _is_dir, to)) = t.files.copy_to.take() {
                self.relay(active, &name, to);
            }
        } else {
            egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
                let rect = ui.max_rect();
                scene(ui.painter(), rect);
                // the name, as raised lettering: a shadow, a body, a light top
                let at = egui::pos2(rect.center().x, rect.top() + rect.height() * 0.2);
                // (the word is about 4.3 times as wide as its size: it shrinks to the panel's width too, as
                // with the chat open beside it the panel can be narrow)
                let font = egui::FontId::proportional((rect.height() * 0.12).min((rect.width() - 32.0) / 4.4).clamp(22.0, 84.0));
                let mut body = egui::Rect::NOTHING;
                for (dx, dy, colour) in [(3.0, 4.0, Color32::from_rgba_unmultiplied(0, 0, 20, if skin().light { 40 } else { 170 })), (0.0, 1.5, skin().letters.0), (0.0, 0.0, skin().letters.1)] {
                    body = ui.painter().text(at + egui::vec2(dx, dy), egui::Align2::CENTER_CENTER, "pingpong", font.clone(), colour);
                }
                // Aero: a highlight band across the letters' upper half, as on glass
                if skin().depth.as_ref().is_some_and(|d| d.aero) {
                    let band = egui::Rect::from_min_max(body.left_top(), egui::pos2(body.right(), body.top() + body.height() * 0.52));
                    let top = skin().letters.1;
                    let light = Color32::from_rgb(top.r() / 2 + 120, top.g() / 2 + 120, top.b() / 2 + 127);
                    ui.painter().with_clip_rect(band).text(at, egui::Align2::CENTER_CENTER, "pingpong", font.clone(), light);
                }
                let (start, new) = (self.agents.is_empty(), self.cfg.hosts.is_empty());
                let hint = match (start, new) {
                    (true, true) => "Start an agent on this computer and give it work in the chat, or save a connection to another machine.",
                    (true, false) => "Start an agent on this computer and give it work in the chat, or open a connection on the left.",
                    (false, true) => "Save a connection to reach another machine: its terminal, its files and its agents.",
                    (false, false) => "Click a connection on the left to open it.",
                };
                // (wrapped to the room there is: with the chat open beside it, that can be narrow)
                let mut job = egui::text::LayoutJob::simple(hint.to_string(), egui::FontId::proportional(14.0), skin().text, (rect.width() - 40.0).clamp(120.0, 560.0));
                job.halign = egui::Align::Center;
                let galley = ui.painter().layout_job(job);
                let hint_top = at.y + font.size * 0.75;
                let hint_bottom = hint_top + galley.size().y;
                let plate = galley.rect.translate(egui::vec2(at.x, hint_top)).expand2(egui::vec2(10.0, 5.0));
                let fill = ui.visuals().panel_fill;
                ui.painter().rect_filled(plate, 6.0, Color32::from_rgba_unmultiplied(fill.r(), fill.g(), fill.b(), 215));
                ui.painter().galley(egui::pos2(at.x, hint_top), galley, skin().text);
                if start || new {
                    let place = egui::Rect::from_center_size(egui::pos2(at.x, hint_bottom + 26.0), egui::vec2(rect.width().min(420.0), 32.0));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(place).layout(egui::Layout::left_to_right(egui::Align::Center).with_main_justify(false)), |ui| {
                        // (centred: the buttons' width is known once they're laid out, so a row of them is
                        // put in the middle by leaving half of what's left on its left)
                        let wanted = if start && new { 330.0 } else { 160.0 };
                        ui.add_space(((ui.available_width() - wanted) / 2.0).max(0.0));
                        if start && btn(ui, "Start an agent here").on_hover_text(START_AGENT_HOVER).clicked() {
                            self.want_start_agent = true;
                        }
                        if new && btn(ui, "New connection").on_hover_text("Save a connection to another machine (the same as + New on the left)").clicked() {
                            self.editor = Some(Editor { index: None, host: Host::default(), port: "22".into(), error: None });
                        }
                    });
                }
            });
        }
        // Deploy agent, the first time: how agents treat Claude Code's permission checks is asked
        // once (unless they run another program), before anything starts
        let unchosen = self.cfg.settings.agent_permissions.is_empty() && self.cfg.settings.agent_command.trim().is_empty();
        if unchosen && self.deploy_ask.is_none() && self.want_start_agent {
            // (a Start an agent button, with no tab behind it)
            self.want_start_agent = false;
            self.deploy_ask = Some((NO_TAB, false));
        }
        if unchosen && self.deploy_ask.is_none() {
            if let Some(t) = self.tabs.iter_mut().find(|t| t.want_local_agent || t.want_far_agent) {
                self.deploy_ask = Some((t.id, t.want_far_agent));
                (t.want_local_agent, t.want_far_agent) = (false, false);
            }
        }
        self.deploy_question(&ctx);
        // "Deploy agent > On the other machine"
        let permissions = self.cfg.settings.agent_permissions.clone();
        if let Some(t) = self.tabs.iter_mut().find(|t| t.want_far_agent) {
            t.want_far_agent = false;
            t.deploy_far(None, &permissions);
        }
        // "Deploy agent > On this machine": started here, under the next free name (what's missing
        // for it, or anything else in the way, comes back as a notice)
        if let Some(t) = self.tabs.iter_mut().find(|t| t.want_local_agent) {
            t.want_local_agent = false;
            self.want_start_agent = true;
        }
        if std::mem::take(&mut self.want_start_agent) {
            self.start_local_agent();
        }
        // (a role's brief: its agent was just started, so it waits in the inbox until the agent is ready)
        while let Ok((name, brief)) = self.briefs.1.try_recv() {
            let m = self.machine();
            let l = self.chat.line(&m, &format!("you@{m}"), true, chat::Kind::Order, &name, &brief);
            let _ = self.chat_post(l);
        }
        while let Ok(why) = self.deploy_failed.1.try_recv() {
            self.chat_note(&why);
            self.notice = Some(why);
        }
        self.steps_over();
        while let Ok((agent, id, shown, result)) = self.root_done.1.try_recv() {
            self.root_finished(&agent, &id, &shown, result);
        }
        // "Edit..." in a tab's Commands menu: that connection's editor
        if let Some(t) = self.tabs.iter_mut().find(|t| t.want_edit) {
            t.want_edit = false;
            let title = t.host.title();
            if let Some((i, h)) = self.cfg.hosts.iter().enumerate().find(|(_, h)| h.title() == title) {
                self.editor = Some(Editor { index: Some(i), host: h.clone(), port: h.port.to_string(), error: None });
            } else {
                self.notice = Some("This tab's connection isn't in your saved list (it was deleted, or never saved), so there's nowhere to keep commands for it.".into());
            }
        }
        self.editor_window(&ctx);
        self.delete_host_window(&ctx);
        self.settings_window(&ctx);
        self.review_window(&ctx);
        self.remember_tabs();
        if let Some(n) = self.notice.clone() {
            egui::Window::new("pingpong").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).show(&ctx, |ui| {
                ui.label(n);
                if btn(ui, "OK").clicked() {
                    self.notice = None;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_tab(id: u64) -> Tab {
        let conn = Conn {
            cmd: tokio::sync::mpsc::unbounded_channel().0,
            answer: tokio::sync::mpsc::unbounded_channel().0,
            events: std::sync::mpsc::channel().1,
        };
        let mut t = Tab::new(id, Host { address: "server".into(), ..Host::default() }, conn, Terminal::new(100));
        t.state = State::Connected;
        t.os = Some("Linux".into());
        t
    }

    #[test]
    fn quiet_windows_polling_still_sends_a_new_line_promptly() {
        let now = Instant::now();
        let mut chat = chat::Chat::load(None);
        let line = chat.line("here", "a", true, chat::Kind::Say, "", "hello");
        chat.add(line);
        let mut check = |ms, sent, age, expected: (bool, bool)| {
            let mut t = test_tab(1);
            t.os = Some("Windows".into());
            t.chat_at = Some(now);
            t.stats_at = Some(now);
            t.chat_far = FarLog::Index;
            t.chat_sent = sent;
            chat.lines[0].time = chat::now() - age;
            t.poll(now + Duration::from_millis(ms), &chat, "here", true);
            assert_eq!((t.waiting.values().any(|w| matches!(w, Waiting::Chat(..))), t.waiting.values().any(|w| matches!(w, Waiting::Stats))), expected);
        };
        check(150, 0, 90, (true, false));
        check(2000, 1, 30, (true, false));
        check(5999, 1, 60, (false, false));
        check(6000, 1, 90, (true, false));
        check(59999, 1, 90, (true, false));
        check(60000, 1, 90, (true, true));
    }

    #[test]
    fn one_poller_survives_reordering_and_hands_over_on_close() {
        let mut tabs = vec![test_tab(1), test_tab(2), test_tab(3)];
        tabs[0].stats = Some("up".into());
        tabs[2].host.address = "alias".into();
        Tab::choose_pollers(&mut tabs);
        assert!(tabs[0].polling && !tabs[1].polling && tabs[2].polling);
        assert_eq!(tabs[1].stats.as_deref(), Some("up"));
        for t in &mut tabs { t.far = Some(("there".into(), vec![])); }
        tabs.swap(0, 1);
        Tab::choose_pollers(&mut tabs);
        assert!(!tabs[0].polling && tabs[1].polling && !tabs[2].polling);
        tabs.remove(1);
        Tab::choose_pollers(&mut tabs);
        assert!(tabs[0].polling && !tabs[1].polling);
    }

    #[test]
    fn on_disconnect_only_the_peers_receipt_counts() {
        for delivered in [false, true] {
            let mut tabs = [test_tab(1), test_tab(2)];
            Tab::choose_pollers(&mut tabs);
            let mut here = chat::Chat::load(None);
            let mut there = chat::Chat::load(None);
            for text in ["first", "second", "third"] {
                let line = here.line("here", "a", true, chat::Kind::Say, "", text);
                here.add(line);
            }
            let log = there.swap(0, 0, None).log;
            let batch = here.swap(0, 2, Some((&log, 0)));
            let count = if delivered { 2 } else { 1 };
            for line in &here.lines[..count] { there.add(line.clone()); }
            there.answer(&here.swap(0, count, Some((&log, 0))), "here").unwrap();
            tabs[0].waiting.insert(7, Waiting::Chat(2, vec![]));
            tabs[0].state = State::Closed("lost".into());
            tabs[1].chat_far = FarLog::Known { log, has: batch.to, got: 9 };
            Tab::choose_pollers(&mut tabs);
            let t = &mut tabs[1];
            assert!(t.polling && matches!(t.chat_far, FarLog::Unknown));
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            t.conn.cmd = tx;
            t.poll(Instant::now(), &here, "here", true);
            let Cmd::Exec {id, command} = rx.try_recv().unwrap() else { panic!("missing probe") };
            let probe = chat::Swap::find(&command).unwrap();
            assert_eq!((probe.from, probe.to, probe.of.as_str()), (0, 0, "-"));
            let waiting = t.waiting.remove(&id).unwrap();
            assert!(matches!(waiting, Waiting::Chat(0, _)));
            let (ack, _) = there.answer(&probe, "here").unwrap();
            let reply = format!("0 there - - - {}\n", ack.write());
            t.answered(waiting, true, chat::hex(reply.as_bytes()), vec![], &egui::Context::default());
            let FarLog::Known { has, got, .. } = &t.chat_far else { panic!("missing receipt") };
            assert_eq!(*got, 0);
            assert_eq!(here.after(*has), count);
            let Cmd::Exec { command, .. } = rx.try_recv().unwrap() else { panic!("missing stats") };
            assert!(chat::Swap::find(&command).is_none());
            t.poll(Instant::now() + Duration::from_secs(1), &here, "here", true);
            let Cmd::Exec { command, .. } = rx.try_recv().unwrap() else { panic!("missing continuation") };
            let swap = chat::Swap::find(&command).unwrap();
            assert_eq!((swap.from, swap.to), (ack.had, 3));
            let hex = command.split_once("chat-sync 0 ").unwrap().1.split_whitespace().next().unwrap();
            let text = String::from_utf8(chat::unhex(hex).unwrap()).unwrap();
            for line in text.lines() { assert!(there.add(chat::Line::read(line).unwrap())); }
            assert!(there.lines == here.lines);
        }
    }

    #[test]
    fn settings_that_wait_for_the_next_start_are_named() {
        let before = Settings::default();
        let mut s = before.clone();
        assert!(later_changes(&s, &before).is_empty());
        s.phone = true;
        s.guest = true;
        s.font_size = 30.0;
        assert_eq!(later_changes(&s, &before), ["the phone page", "the guest page"]);
        // (turning the command off takes at once; only turning it on waits)
        let (mut on, mut off) = (before.clone(), before.clone());
        on.control = false;
        off.control = true;
        assert!(later_changes(&on, &off).is_empty());
        assert_eq!(later_changes(&off, &on), ["the pingpong command"]);
    }

    #[test]
    fn chat_sync_takes_no_line_that_claims_to_be_from_here() {
        let mut chat = chat::Chat::load(None);
        // (a line's id starts with the machine it was made on)
        let mut line = |machine: &str, from: &str, human: bool| chat.line(machine, from, human, chat::Kind::Say, "", "hello");
        // the other machine's own lines, its person's and its agents': taken in
        assert!(from_elsewhere(&line("laptop", "you@laptop", true), "desk"));
        assert!(from_elsewhere(&line("laptop", "white", false), "desk"));
        // a line with this machine's id, or this machine's person speaking, from outside: forged
        assert!(!from_elsewhere(&line("desk", "claude", false), "desk"));
        assert!(!from_elsewhere(&line("laptop", "you@desk", true), "desk"), "the user here, said by someone else");
        // (a window that doesn't know its name yet takes what comes)
        assert!(from_elsewhere(&line("desk", "you@desk", true), ""));
    }

    /// Scout's finding 1: a line in the chat, however it's marked, never starts a root command. A
    /// window (with a settings folder of its own, nothing real touched) has a root command waiting;
    /// a forged answer saying run, marked as the person's, is handed to chat_post the way chat-sync
    /// hands the other machine's lines in: nothing runs, and the command is still waiting.
    #[test]
    fn the_persons_answered_tags_age_out_of_the_counts() {
        let task = |from: &str, time: u64| chat::Task { id: "x".into(), agent: "sam".into(), from: from.into(), time, text: String::new(), state: chat::TaskState::Taken, parent: Default::default() };
        let open = |from: &str, last: u64| chat::OpenTask { task: task(from, 100), machine: "laptop".into(), last, stuck: None };
        let later = 100 + chat::TASK_FOLD_SECS + 1;
        assert!(answered_long_ago(&open("you@desk", 200), later));
        assert!(!answered_long_ago(&open("you@desk", 100), later), "not answered: still open");
        assert!(!answered_long_ago(&open("you@desk", 200), 200), "answered, but within the hour");
        assert!(!answered_long_ago(&open("claude", 200), later), "an agent's order stays until it's closed");
    }

    #[test]
    fn a_message_to_several_agents_is_shown_once() {
        let mut chat = chat::Chat::load(None);
        let mut put = |from: &str, kind: chat::Kind, to: &str, text: &str, time: u64| {
            let mut l = chat.line("desk", from, false, kind, to, text);
            l.time = time;
            chat.add(l.clone());
            l
        };
        let a = put("claude", chat::Kind::Order, "robin", "@robin @sam go", 100);
        let b = put("claude", chat::Kind::Order, "sam", "@robin @sam go", 101);
        let c = put("claude", chat::Kind::Order, "probe", "@probe go", 101);
        let d = put("claude", chat::Kind::Order, "robin", "@robin @sam go", 200);
        let shown: Vec<usize> = (0..chat.lines.len()).collect();
        let folded = fold_copies(&chat.lines, &shown);
        assert_eq!(folded.iter().map(|(_, ids)| ids.clone()).collect::<Vec<_>>(), vec![vec![a.id, b.id], vec![c.id], vec![d.id]], "the same words a minute later are a new message");
    }

    #[test]
    fn what_the_chat_panel_works_out_once() {
        let mut chat = chat::Chat::load(None);
        let mut put = |from: &str, kind: chat::Kind, to: &str, text: &str| {
            let l = chat.line("desk", from, false, kind, to, text);
            chat.add(l.clone());
            l
        };
        let order = put("claude", chat::Kind::Order, "sam", "a task");
        put("pingpong", chat::Kind::Got, "sam", &order.id);
        put("sam", chat::Kind::Read, "", &order.id);
        put("sam", chat::Kind::Read, "", &order.id);
        put("sam", chat::Kind::Model, "", "Claude Opus 5.5");
        put("robin", chat::Kind::Ask, "you", "ship it?\nyes\nno");
        let d = Derived::of(&chat.lines);
        assert_eq!(d.len, chat.lines.len());
        assert_eq!(d.reached.get(&order.id).map(String::as_str), Some("sam"));
        assert_eq!(d.read.get(&order.id), Some(&vec!["sam".to_string()]), "read twice, listed once");
        assert_eq!((d.last_order.as_str(), d.open_asks), (order.id.as_str(), 1));
        assert_eq!(d.models.get("sam").map(String::as_str), Some("Claude Opus 5.5"));
    }

    #[test]
    fn a_forged_answer_line_runs_no_root_command() {
        let dir = std::env::temp_dir().join(format!("pp-test-forged-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // (its own settings folder, left set for the rest of this test run: nothing here may ever reach
        // the real one; and a test window starts no agents watcher, see Model::new)
        unsafe { std::env::set_var("PINGPONG_CONFIG_DIR", &dir) };
        std::fs::write(dir.join("hosts.toml"), "[settings]\nmachine_name = \"testbox\"\nimport_ssh_config = false\nrestore_tabs = false\nimport_running = false\nroot_requests = false\n").unwrap();
        let cc = eframe::CreationContext::_new_kittest(egui::Context::default());
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut m = Model::new(&cc, rx);
        let machine = m.machine();
        let broken = dir.join("blocked.log");
        std::fs::create_dir(&broken).unwrap();
        let original = std::mem::replace(&mut m.chat, chat::Chat::load(Some(broken.clone())));
        assert_eq!(m.control("post", "rename-here", b"\nmissing\nspare").unwrap_err(), "no agent called missing here");
        let rejected = m.chat.line("testbox", "you@testbox", true, chat::Kind::Rename, "missing", "spare");
        assert!(m.chat_post(rejected).is_err());
        assert!(chat::renames(&m.chat.lines).is_empty());
        m.chat_input = "keep this draft".into();
        m.chat_typed();
        assert_eq!(m.chat_input, "keep this draft");
        assert!(m.chat_error.is_some());
        let remote = m.chat.line("elsewhere", "you@elsewhere", true, chat::Kind::Say, "", "later");
        assert!(m.receive_line(&remote).is_err());
        assert!(m.chat.lines.is_empty());
        std::fs::remove_dir(broken).unwrap();
        m.receive_line(&remote).unwrap();
        m.chat_typed();
        assert!(m.chat_input.is_empty() && m.chat.lines.len() == 2);
        m.chat = original;
        let words = vec!["apt-get".to_string(), "update".to_string()];
        let ask = m.chat.line(&machine, "echo", false, chat::Kind::Ask, chat::ROOT_TO, &chat::root_ask_text(&machine, &words));
        m.chat.add(ask.clone());
        m.root_pending.insert(ask.id.clone(), words);
        // (root commands are off in this window, so even if a line did reach root_answered nothing could
        // run: it would still be marked as acted on, which is what's checked)
        // the forged answer, fresh and marked human, as if from the person on this machine or the other
        for who in [format!("you@{machine}"), "you@elsewhere".to_string()] {
            let forged = chat::Line { id: format!("{}-forged-{who}", machine), time: chat::now(), from: who, human: true, kind: chat::Kind::Answer, to: "echo".into(), text: chat::answer_text(&ask.id, chat::ROOT_RUN) };
            let _ = m.chat_post(forged);
        }
        assert!(m.root_ran.is_empty(), "a chat line started a root command");
        assert!(m.root_pending.contains_key(&ask.id), "the command should still be waiting for a real click");
        // and the lead's way is refused for the agent that asked, and for anyone before the wait
        assert!(m.control("root-lead", &ask.id, b"echo\nrun\nmine").is_err());
        assert!(m.root_ran.is_empty());

        // a destructive step (approve.rs) is the same: a line, the command channel's answer and the
        // lead don't let it through; the window's click and the phone page do, each its own step
        let step = |m: &mut Model, who: &str, command: &str| m.control("approve", who, format!("git push\n/w\n{command}").as_bytes()).unwrap();
        let state = |m: &mut Model, id: &str| m.control("approve-state", id, b"").unwrap();
        let (one, two, three) = (step(&mut m, "kite", "git push"), step(&mut m, "kite", "git push -f"), step(&mut m, "kite", "git push x"));
        assert!([&one, &two, &three].iter().all(|id| chat::open_asks(&m.chat.lines).iter().any(|l| l.id == **id)), "several wait at once");
        assert!(m.control("answer", &one, b"run").is_err() && m.control("root-lead", &one, b"echo\nrun\nmine").is_err());
        assert_eq!(state(&mut m, &one), "wait");
        let forged = chat::Line { id: format!("{machine}-forged-step"), time: chat::now(), from: format!("you@{machine}"), human: true, kind: chat::Kind::Answer, to: "kite".into(), text: chat::answer_text(&three, chat::ROOT_RUN) };
        let _ = m.chat_post(forged);
        assert_eq!(state(&mut m, &three), "wait", "a chat line let a step through");
        m.answer_ask(&one, "kite", chat::ROOT_RUN);
        m.control("phone-answer", &two, b"refuse").unwrap();
        assert_eq!((state(&mut m, &one).as_str(), state(&mut m, &two).as_str()), ("run", "the user refused it"));
        assert_ne!(state(&mut m, &one), "run", "a yes is for one run");
        let phoned = step(&mut m, "kite", "git push y");
        m.control("phone-answer", &phoned, b"run").unwrap();
        assert_eq!(state(&mut m, &phoned), "run");
        assert!(chat::inbox_unread(&chat::inbox_dir(), "kite").is_empty(), "the hook has the answer, not the inbox");
        // its hook gone, a step is closed, and a late yes runs nothing
        let left = step(&mut m, "kite", "git push z");
        m.steps.as_mut().unwrap().get_mut(&left).unwrap().polled -= Duration::from_secs(crate::approve::GONE_SECS);
        m.steps_over();
        assert!(!chat::open_asks(&m.chat.lines).iter().any(|l| l.id == left));
        assert!(m.control("phone-answer", &left, b"run").is_err() && state(&mut m, &left) != "run");
        // steps asked before the window started are closed, not left to be clicked for nothing
        let before = step(&mut m, "kite", "git push old");
        m.steps = None;
        assert!(state(&mut m, &before).contains("started again"));
        assert!(!chat::open_asks(&m.chat.lines).iter().any(|l| l.id == before));
        // off is kept with the agent's name, through a rename
        assert!(crate::approve::is_on("kite"));
        crate::approve::set("kite", false).unwrap();
        chat::remember_rename("kite", "wren");
        assert!(crate::approve::is_on("kite") && !crate::approve::is_on("wren"));
        crate::approve::set("wren", true).unwrap();
        assert!(crate::approve::is_on("wren"));

        // an order another machine sends again reaches its agent once: sent twice, sent after it was
        // read, and sent to a window started again whose chat log is gone. (The agent's session is
        // down, so nothing is typed: its inbox is what's looked at.)
        chat::remember(chat::Remembered { name: "dozer".into(), dir: "/w".into(), session: String::new(), command: String::new(), extra: Vec::new() });
        let line = |n: u32| chat::Line { id: format!("laptop-18ee235d490f54cc-{n}"), time: chat::now(), from: "you@laptop".into(), human: true, kind: chat::Kind::Order, to: "dozer".into(), text: format!("job {n}") };
        let (one, two) = (line(1), line(2));
        for l in [&one, &one, &two, &one] {
            m.chat_post(l.clone()).unwrap();
        }
        assert_eq!(chat::inbox_take(&chat::inbox_dir(), "dozer").unwrap().iter().map(|l| l.id.clone()).collect::<Vec<_>>(), [one.id.clone(), two.id.clone()]);
        drop(m);
        let _ = std::fs::remove_file(dir.join("chat.log"));
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut m = Model::new(&cc, rx);
        assert!(m.chat.lines.iter().all(|l| l.id != one.id), "this window knows nothing of it");
        for l in [&one, &two, &line(3)] {
            m.chat_post(l.clone()).unwrap();
        }
        assert_eq!(chat::inbox_take(&chat::inbox_dir(), "dozer").unwrap().iter().map(|l| l.id.clone()).collect::<Vec<_>>(), [line(3).id], "only what's new");
        board_orders_across_machines(&mut m);
        old_tasks_go_and_a_free_one_changes_hands(&mut m);
        what_an_agent_can_do_is_written_once_and_shown(&mut m);
        two_agents_on_one_file_hear_of_it(&mut m);
        the_lead_answers_only_what_a_rule_leaves_to_it(&mut m);
        task_views_follow_the_log(&mut m);
        m.cfg.settings.agent_orders = true;
        for _ in 0..chat::ORDERS_A_MINUTE {
            let l = m.chat.line("desk", "wren", false, chat::Kind::Order, "kite", "work");
            m.chat.add(l);
        }
        let count = m.chat.lines.len();
        for _ in 0..2 {
            let why = m.chat_say("wren", false, "kite", "later").unwrap_err();
            assert!(why.starts_with(crate::control::LIMITED));
        }
        assert_eq!(m.chat.lines.len(), count + 1, "one note across retries");
    }

    // In the isolated window above, a clock refresh must reuse the history,
    // but even an immediate change to the log must reach the progress bar.
    fn task_views_follow_the_log(m: &mut Model) {
        m.chat = chat::Chat::load(None);
        let put = |m: &mut Model, from: &str, to: &str| {
            let l = m.chat.line("desk", from, from == "you@desk", chat::Kind::Order, to, "work");
            assert!(m.chat.add(l));
        };
        put(m, "you@desk", "finch");
        put(m, "finch", "robin");
        let _ = m.open_tasks_now();
        let before = m.derived();
        assert!(before.tasks.get().is_some());
        assert_eq!(m.progress_now().unwrap().0.total, 1);
        m.open_seen = None;
        let _ = m.open_tasks_now();
        assert!(Arc::ptr_eq(&before, &m.derived()));
        put(m, "finch", "sparrow");
        assert_eq!(m.progress_now().unwrap().0.total, 2);
    }

    // Use the isolated window above. The remote order reaches a sleeping
    // recipient, so there is no terminal and we can inspect the actual inbox.
    fn board_orders_across_machines(m: &mut Model) {
        let body = format!("Read this. {} End of the plan.", "word ".repeat(400));
        let post = format!("author\nProjects\nA project\n{body}");
        let result = m.control("forum", "post", post.as_bytes()).unwrap();
        let tag = result.split_whitespace().nth(1).unwrap();
        let order = |n| chat::Line { id: format!("laptop-18ee235d490f54cc-{n}"),
            time: chat::now(), from: "you@laptop".into(), human: true, kind: chat::Kind::Order,
            to: "dozer".into(), text: format!("Can you review {tag}?") };
        let take = || chat::inbox_take(&chat::inbox_dir(), "dozer").unwrap().remove(0).text;
        m.receive_line(&order(4)).unwrap();
        let first = take();
        assert!(first.contains(&body) && first.ends_with("read them first"));
        assert_eq!(first.matches("\nboard:").count(), 1);
        assert!(m.control("board", "dozer", b"").unwrap().contains(&format!("Watching  {tag}")));
        assert!(!m.control("board", "dozer", b"--all").unwrap().contains("Watching  "));
        m.receive_line(&order(5)).unwrap();
        let next = take();
        assert!(!next.contains(&body) && next.ends_with("read them first"));
        let arg = format!("dozer\n{tag}");
        assert!(m.control("forum", "read", arg.as_bytes()).unwrap().contains(&body));
        m.receive_line(&order(6)).unwrap();
        assert!(!take().contains(&format!("in {tag}")));
        m.agents.push("dozer".into());
        assert!(m.control("forum", "who", arg.as_bytes()).unwrap().contains("watching, 0 unread, last read"));
        m.agents.pop();
    }

    /// (Part of the test above too: finch is the lead, lark asks.)
    fn the_lead_answers_only_what_a_rule_leaves_to_it(m: &mut Model) {
        let machine = m.machine();
        let named = m.chat.line(&machine, &format!("you@{machine}"), true, chat::Kind::Lead, "finch", "");
        m.chat_post(named).unwrap();
        let step = |m: &mut Model, who: &str, rule: &str, n: u32| m.control("approve", who, format!("{rule}\n/w\ngit push {n}").as_bytes()).unwrap();
        let state = |m: &mut Model, id: &str| m.control("approve-state", id, b"").unwrap();
        let told = |who: &str| chat::inbox_take_step(&chat::inbox_dir(), who).unwrap().iter().filter(|l| l.text.starts_with("[step]")).map(|l| l.text.clone()).collect::<Vec<_>>();
        let mine = step(m, "lark", "git push", 1);
        assert!(told("finch").is_empty(), "the person's alone");
        assert!(m.control("step-lead", &mine, b"finch\nrun\nit's fine").unwrap_err().contains("waits for the user"));
        assert_eq!(state(m, &mine), "wait");
        let left = step(m, "lark", "lead:push, by Settings, line 1", 2);
        let note = told("finch");
        assert!(note.len() == 1 && note[0].contains(&left) && note[0].contains("git push 2") && !note[0].contains("lead:"), "{note:?}");
        for (who, why) in [("lark", "mine"), ("claude", "far"), ("finch", " ")] {
            assert!(m.control("step-lead", &left, format!("{who}\nrun\n{why}").as_bytes()).is_err(), "{who}");
        }
        assert_eq!(state(m, &left), "wait");
        m.control("step-lead", &left, b"finch\nrun\nthe tests passed").unwrap();
        assert_eq!(state(m, &left), "run");
        assert!(m.chat.lines.iter().any(|l| l.text.contains("the lead, finch, answered lark's step") && l.text.contains("the tests passed")));
        // the person can answer it too, and the lead can't answer its own
        let (no, own) = (step(m, "lark", "lead:push", 3), step(m, "finch", "lead:push", 4));
        m.control("step-lead", &no, b"finch\nrefuse\nnot yet").unwrap();
        assert_eq!(state(m, &no), "the lead, finch, refused it");
        assert!(m.control("step-lead", &own, b"finch\nrun\nmine").is_err());
        m.answer_ask(&own, "finch", chat::ROOT_RUN);
        assert_eq!(state(m, &own), "run");

        // a root command: no wait where a rule says lead, never the lead's where it says person
        m.cfg.settings.root_requests = true;
        let root = |m: &mut Model, rule: Option<crate::rules::Who>| {
            let words = vec!["true".to_string()];
            let l = m.chat.line(&machine, "lark", false, chat::Kind::Ask, chat::ROOT_TO, &chat::root_ask_text(&machine, &words));
            m.chat.add(l.clone());
            m.root_who.extend(rule.map(|r| (l.id.clone(), r)));
            l.id
        };
        let answer = |m: &mut Model, id: &str| m.control("root-lead", id, b"finch\nrefuse\nnot now");
        let id = root(m, None);
        assert!(answer(m, &id).unwrap_err().contains("min more"), "as it always was");
        let id = root(m, Some(crate::rules::Who::Person));
        assert!(answer(m, &id).unwrap_err().contains("to the user alone"));
        let id = root(m, Some(crate::rules::Who::Lead));
        answer(m, &id).unwrap();
        m.cfg.settings.root_requests = false;
    }

    /// (Part of the test above too: lark and finch are this machine's, claude is on a far one.)
    fn two_agents_on_one_file_hear_of_it(m: &mut Model) {
        let machine = m.machine();
        let order = |m: &mut Model, to: &str, text: &str| {
            let l = m.chat.line(&machine, "claude", false, chat::Kind::Order, to, text);
            m.chat.add(l.clone());
            l.id
        };
        let (a, b) = (order(m, "lark", "build the page"), order(m, "finch", "fix the page"));
        let wrote = |m: &mut Model, who: &str, task: &str, copy: &str, path: &str| m.control("wrote", who, format!("{task}\nabc\n{copy}\n{path}").as_bytes()).unwrap();
        let inbox = |who: &str| chat::inbox_take_step(&chat::inbox_dir(), who).unwrap().iter().filter(|l| l.text.starts_with("[files]")).count();
        let before = m.chat.lines.len();
        wrote(m, "lark", &a, "/app", "src/page.rs");
        wrote(m, "lark", &a, "/app", "src/page.rs");
        assert_eq!(m.chat.lines.len(), before + 1, "kept once");
        wrote(m, "finch", &b, "/app", "src/page.rs");
        wrote(m, "finch", &b, "/app", "src/page.rs");
        let new = &m.chat.lines[before..];
        assert_eq!(new.iter().filter(|l| l.kind == chat::Kind::Say && l.text.contains("both changed src/page.rs")).count(), 1);
        assert_eq!(new.iter().filter(|l| l.kind == chat::Kind::Blocked && l.to == "claude" && l.text.contains("both changed")).count(), 1, "on another machine");
        assert_eq!((inbox("lark"), inbox("finch"), inbox("finch")), (1, 1, 0), "mid-job, once");
        assert!(m.tools_verb("claims", "lark", vec![], "").unwrap().contains("src/page.rs  lark ("));

        // several files claimed at once, refused whole when one is held, and let go with the task
        let claim = |m: &mut Model, who: &str, w: &[&str]| m.tools_verb("claim", who, w.iter().map(|w| w.to_string()).collect(), "");
        claim(m, "lark", &["@files=2:abc", "src/a.rs", "src/b.rs", "the", "look"]).unwrap();
        let held = |m: &Model| chat::claims(&m.chat.lines, chat::now()).into_iter().filter(|c| c.agent == "lark").map(|c| (c.area, c.note)).collect::<Vec<_>>();
        assert_eq!(held(m), [("src/a.rs".to_string(), "the look".to_string()), ("src/b.rs".into(), "the look".into())]);
        assert!(claim(m, "finch", &["@files=2:abc", "src/c.rs", "src/b.rs"]).is_err());
        assert!(!chat::claims(&m.chat.lines, chat::now()).iter().any(|c| c.agent == "finch"));
        m.control("close-task", "done", format!("lark\n{a} it's built").as_bytes()).unwrap();
        assert!(held(m).is_empty());
        assert!(!m.tools_verb("claims", "lark", vec![], "").unwrap().contains("src/page.rs"));
    }

    /// (Part of the test above too. No session is made: the window is only told of one.)
    fn what_an_agent_can_do_is_written_once_and_shown(m: &mut Model) {
        chat::remember(chat::Remembered { name: "lark".into(), dir: "/w".into(), session: String::new(), command: "pingpong turns lark ./bot".into(), extra: vec![("sandbox".into(), "read".into())] });
        m.tmux_agents = vec![("lark".into(), &adapter::Turns as &dyn Adapter)];
        m.listeners.insert("finch".into(), Instant::now());
        m.add_listeners();
        let before = m.chat.lines.len();
        let finch = m.control("caps", "finch", b"caps\nimages=yes\ncontext=200k\n").unwrap();
        assert!(finch.contains("images     yes  (declared)") && finch.contains("kind       listen  (known)"), "{finch}");
        m.write_caps();
        assert_eq!(m.chat.lines.len(), before + 3, "what's known of each once, and what one declared");
        assert!(m.chat.lines[before..].iter().all(|l| l.kind.hidden()));
        assert!(m.control("caps", "finch", b"caps\nkind=turns\n").is_err() && m.control("caps", "", b"nobody\n").is_err());
        let lark = m.control("caps", "", b"lark\n").unwrap();
        assert!(lark.contains("kind       turns  (known)") && lark.contains("edits      no  (known)") && lark.contains("runs       unknown"), "{lark}");
        let both = m.control("caps", "", b"\n").unwrap();
        assert!(both.contains("finch (on ") && both.contains("): listen, 200k context, images\n"), "{both}");
        assert!(serde_json::from_str::<serde_json::Value>(&m.control("caps", "", b"\njson").unwrap()).unwrap().as_array().unwrap().len() >= 2);
    }

    /// (Part of the test above: the settings folder is the whole program's. The agents are on a far
    /// machine, so nothing here touches tmux.)
    fn old_tasks_go_and_a_free_one_changes_hands(m: &mut Model) {
        let (machine, now) = (m.machine(), chat::now());
        m.callers.insert("farbox".into(), (vec!["claude".into(), "robin".into()], Instant::now()));
        let put = |m: &mut Model, from: &str, kind: chat::Kind, to: &str, text: &str, time: u64| {
            let mut l = m.chat.line(&machine, from, false, kind, to, text);
            l.time = time;
            m.chat.add(l.clone());
            l.id
        };
        let day = 24 * 3600;
        put(m, "x", chat::Kind::Done, "y", &chat::done_text("before", true, ""), now - 30 * day);
        let old: Vec<String> = (0..8).map(|i| put(m, "claude", chat::Kind::Order, "sam", "an old one", now - 20 * day + i)).collect();
        let taken = put(m, "claude", chat::Kind::Order, "sam", "build the page", now - 7200);
        put(m, "pingpong", chat::Kind::Got, "sam", &taken, now - 7100);
        let open = |m: &Model, id: &str| chat::tasks(&m.chat.lines).iter().any(|t| t.id == id && t.state.open());

        let before = m.chat.lines.len();
        m.expire(now);
        assert!(old.iter().all(|id| !open(m, id)) && open(m, &taken));
        assert_eq!(m.chat.lines[before..].iter().filter(|l| !l.kind.hidden()).count(), 1, "a first clean-up is one line");
        assert!(m.chat.lines.last().unwrap().text.contains("8 open tasks"));
        m.expire(now);
        assert_eq!(m.chat.lines.len(), before + 2, "and said once");

        // one at a time: its giver is told, once
        let one = put(m, "claude", chat::Kind::Order, "sam", "one more", now - 4 * day);
        m.expire(now);
        m.expire(now);
        let told: Vec<&chat::Line> = m.chat.lines.iter().filter(|l| l.kind == chat::Kind::Blocked && l.text.starts_with(&one)).collect();
        assert_eq!((told.len(), told[0].to.as_str()), (1, "claude"));

        // sam runs nowhere: after the health check's minutes its task is free, and claude hears it once
        m.watch_gone(now - 600);
        assert!(m.open_tasks().iter().any(|o| o.task.id == taken && o.stuck.as_deref().is_some_and(|s| s.starts_with("free"))));
        m.watch_gone(now);
        m.watch_gone(now + 60);
        assert_eq!(m.chat.lines.iter().filter(|l| l.text.contains("pingpong reassign")).count(), 1);
        let give = |m: &mut Model, who: &str, to: &str| m.control("tools", "reassign", format!("{who}\n{taken}\n{to}").as_bytes());
        assert!(give(m, "robin", "robin").is_err() && give(m, "claude", "nobody").is_err() && open(m, &taken));
        give(m, "claude", "robin").unwrap();
        assert!(!open(m, &taken));
        assert!(chat::tasks(&m.chat.lines).iter().any(|t| t.agent == "robin" && t.text == "build the page" && t.state.open()));
        // back on a machine in sight: not free
        m.callers.get_mut("farbox").unwrap().0.push("sam".into());
        m.watch_gone(now + 120);
        assert!(m.gone.is_empty());
    }

    #[test]
    fn only_real_fonts_are_accepted() {
        assert!(check_font(b"not a font at all").is_err());
        let mut fake = vec![0, 1, 0, 0];
        fake.extend(std::iter::repeat_n(0xA5u8, 4000));
        assert!(check_font(&fake).is_err(), "the right first bytes aren't enough");
        assert!(check_font(epaint_default_fonts::HACK_REGULAR).is_ok());
    }

    #[test]
    fn a_machines_load_is_read_from_what_it_prints() {
        let linux = "0.52 0.58 0.59 1/736 12345\n4\nMem:  7730000000 4000000000 500000000 100000000 3230000000 3200000000\n/dev/sda6 401000000 186000000 215000000 47% /\n";
        assert_eq!(unix_stats(linux).unwrap(), "load 0.52 (4 cores) · mem 4.2 of 7.2 GB · disk 47%");
        assert_eq!(unix_stats("0.10 0.1 0.1 1/2 3\n1\n").unwrap(), "load 0.10 (1 core)", "a machine without free or df still says its load");
        assert!(unix_stats("'cat' is not recognized").is_none());
        let win = "noise\r\nPPWIN 12 16000000000 8000000000 200000000000 50000000000\r\n";
        assert_eq!(windows_stats(win).unwrap(), "cpu 12% · mem 7.5 of 14.9 GB · disk 80%");
        assert!(windows_stats("PPWIN 1 2").is_none());
    }

    #[test]
    fn a_dropped_connection_is_tried_again_and_an_ended_one_is_left() {
        assert!(worth_reconnecting(ssh::LOST));
        assert!(worth_reconnecting("Couldn't connect to 10.0.0.5 port 22: Connection refused"));
        assert!(worth_reconnecting("No answer from 10.0.0.5 port 22 (timed out)"));
        assert!(!worth_reconnecting(ssh::DISCONNECTED));
        assert!(!worth_reconnecting(ssh::SHELL_ENDED));
        assert!(!worth_reconnecting("The host's key has CHANGED since you last connected (known_hosts line 3)."));
        assert!(!worth_reconnecting("Sign-in was cancelled"));
        assert_eq!((retry_delay(0), retry_delay(1), retry_delay(50)), (2, 5, 30));
    }

    #[test]
    fn a_failed_carry_is_tried_again_then_given_up() {
        let waits: Vec<Option<u64>> = (1..=CARRY_TRIES).map(|n| carry_wait(n).map(|d| d.as_secs())).collect();
        assert_eq!(waits, vec![Some(10), Some(20), Some(40), Some(80), Some(120), None]);
        assert_eq!(carry_wait(0).map(|d| d.as_secs()), Some(10));
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(size_text(0), "0 B");
        assert_eq!(size_text(999), "999 B");
        assert_eq!(size_text(1536), "1.5 KB");
        assert_eq!(size_text(300_000), "293 KB");
        assert_eq!(size_text(5 * 1024 * 1024 * 1024), "5.0 GB");
    }
}
