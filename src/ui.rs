//! The look: deep ink, angled panels, and light that follows the hand. Color
//! always means speed: aqua is slow, yellow is medium, coral is fast.

use eframe::egui::{self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Painter, Pos2, Rect, Response, RichText, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use eframe::epaint::{Mesh, PathStroke};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

pub const BG: Color32 = Color32::from_rgb(10, 12, 24);
pub const PANEL: Color32 = Color32::from_rgb(19, 22, 41);
pub const PANEL_HOT: Color32 = Color32::from_rgb(29, 33, 60);
pub const LINE: Color32 = Color32::from_rgb(58, 64, 104);
pub const GRID: Color32 = Color32::from_rgb(34, 38, 66);
pub const AXIS: Color32 = Color32::from_rgb(86, 94, 146);
pub const TEXT: Color32 = Color32::from_rgb(234, 236, 250);
pub const DIM: Color32 = Color32::from_rgb(158, 164, 200);
pub const SLOW: Color32 = Color32::from_rgb(58, 226, 222);
pub const YELLOW: Color32 = Color32::from_rgb(255, 226, 61);
pub const FAST: Color32 = Color32::from_rgb(255, 96, 118);
pub const GREEN: Color32 = Color32::from_rgb(122, 240, 152);

static STILL: AtomicBool = AtomicBool::new(false);

/// False when the person has animations turned off in their system settings.
pub fn lively() -> bool {
    !STILL.load(Relaxed)
}

pub fn chart(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

/// Color for a hand speed, from 0 (slow) to 1 (fast).
pub fn heat(t: f32) -> Color32 {
    if t < 0.5 { mix(SLOW, YELLOW, t * 2.0) } else { mix(YELLOW, FAST, t * 2.0 - 1.0) }
}

pub fn fade(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0))
}

pub fn install(ctx: &egui::Context) {
    STILL.store(!crate::windows::animations_on(), Relaxed);
    let mut fonts = FontDefinitions::default();
    let spare = fonts.families[&FontFamily::Proportional].clone();
    #[cfg(windows)]
    let files = {
        let dir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        ["segoeui", "bahnschrift"].map(|f| format!(r"{dir}\Fonts\{f}.ttf"))
    };
    #[cfg(not(windows))]
    let files = ["Arial", "DIN Alternate Bold"].map(|f| format!("/System/Library/Fonts/Supplemental/{f}.ttf"));
    for (name, file) in ["text", "bold"].into_iter().zip(files) {
        let family = if name == "text" { FontFamily::Proportional } else { FontFamily::Name(name.into()) };
        let mut list = spare.clone();
        if let Ok(bytes) = std::fs::read(file) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
            list.insert(0, name.into());
        }
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = BG;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, LINE);
        v.window_corner_radius = CornerRadius::same(3);
        v.menu_corner_radius = CornerRadius::same(3);
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = fade(SLOW, 0.35);
        v.selection.stroke = Stroke::new(1.0, SLOW);
        v.slider_trailing_fill = true;
        v.extreme_bg_color = Color32::from_rgb(14, 17, 33);
        for (w, fill) in [(&mut v.widgets.inactive, PANEL_HOT), (&mut v.widgets.hovered, LINE), (&mut v.widgets.active, LINE), (&mut v.widgets.open, PANEL_HOT)] {
            w.corner_radius = CornerRadius::same(2);
            w.weak_bg_fill = fill;
            w.bg_fill = fill;
            w.bg_stroke = Stroke::NONE;
            w.fg_stroke = Stroke::new(1.5, SLOW);
        }
        s.spacing.item_spacing = vec2(8.0, 7.0);
        for f in s.text_styles.values_mut() {
            f.size = f.size.max(13.5);
        }
    });
}

/// A panel outline with two corners cut off.
fn cut(rect: Rect, by: f32) -> Vec<Pos2> {
    vec![
        rect.left_top(),
        pos2(rect.right() - by, rect.top()),
        pos2(rect.right(), rect.top() + by),
        rect.right_bottom(),
        pos2(rect.left() + by, rect.bottom()),
        pos2(rect.left(), rect.bottom() - by),
    ]
}

fn ease(ui: &Ui, r: &Response, on: bool) -> f32 {
    if lively() { ui.ctx().animate_bool_with_time(r.id, on, 0.12) } else { f32::from(u8::from(on)) }
}

/// The main action on a page is filled. The rest are outlines that light up.
pub fn button(ui: &mut Ui, label: &str, enabled: bool) -> Response {
    paint_button(ui, label, enabled, false)
}
pub fn main_button(ui: &mut Ui, label: &str) -> Response {
    paint_button(ui, label, true, true)
}

fn paint_button(ui: &mut Ui, label: &str, enabled: bool, main: bool) -> Response {
    let width = ui.painter().layout_no_wrap(label.into(), bold(14.5), TEXT).size().x;
    let size = vec2((width + 34.0).max(86.0), 36.0);
    let (rect, r) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    let hot = ease(ui, &r, enabled && (r.hovered() || r.has_focus()));
    let p = ui.painter();
    let rect = if r.is_pointer_button_down_on() { rect.shrink(1.5) } else { rect };
    for i in 1..=3 {
        let a = hot * 0.10 + if main { 0.05 } else { 0.0 };
        p.add(Shape::convex_polygon(cut(rect.expand(i as f32 * 2.0), 10.0), fade(YELLOW, a), Stroke::NONE));
    }
    let fill = if main { mix(YELLOW, Color32::WHITE, hot * 0.35) } else { mix(PANEL, PANEL_HOT, hot) };
    let edge = if main { Color32::TRANSPARENT } else { mix(LINE, YELLOW, hot) };
    p.add(Shape::convex_polygon(cut(rect, 9.0), fill, Stroke::new(1.5, edge)));
    let ink = if main { BG } else if enabled { mix(TEXT, YELLOW, hot) } else { fade(DIM, 0.6) };
    p.text(rect.center(), Align2::CENTER_CENTER, label, bold(14.5), ink);
    r
}

/// A row that can be picked, with a title and a line under it.
pub fn choice(ui: &mut Ui, picked: bool, title: &str, about: &str) -> bool {
    let width = ui.available_width();
    let (rect, r) = ui.allocate_exact_size(vec2(width, 52.0), Sense::click());
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, picked, title));
    let hot = ease(ui, &r, r.hovered() || r.has_focus());
    frame(ui, rect, picked, hot);
    let p = ui.painter();
    let x = rect.left() + 18.0;
    p.text(pos2(x, rect.top() + 8.0), Align2::LEFT_TOP, title, bold(15.0), if picked { YELLOW } else { TEXT });
    p.text(pos2(x, rect.top() + 28.0), Align2::LEFT_TOP, about, FontId::proportional(12.5), DIM);
    r.clicked()
}

pub fn frame(ui: &Ui, rect: Rect, picked: bool, hot: f32) {
    let p = ui.painter();
    if picked {
        for i in 1..=3 {
            p.add(Shape::convex_polygon(cut(rect.expand(i as f32 * 1.5), 13.0), fade(YELLOW, 0.05), Stroke::NONE));
        }
    }
    let fill = if picked { mix(PANEL, YELLOW, 0.07) } else { mix(PANEL, PANEL_HOT, hot) };
    let line = if picked { Stroke::new(1.5, YELLOW) } else { Stroke::new(1.0, mix(LINE, DIM, hot)) };
    p.add(Shape::convex_polygon(cut(rect, 12.0), fill, line));
}

pub fn title(ui: &mut Ui, s: &str) {
    ui.label(RichText::new(s).font(bold(24.0)).color(TEXT));
}
pub fn section(ui: &mut Ui, s: &str) {
    ui.add_space(13.0);
    ui.label(RichText::new(s).font(bold(16.0)).color(SLOW));
}
pub fn note(ui: &mut Ui, s: impl Into<String>) {
    ui.label(RichText::new(s).color(DIM));
}

/// A line of light: bright core, soft halo, colored along its length.
pub fn beam(p: &Painter, pts: &[Pos2], width: f32, color: impl Fn(f32) -> Color32 + Send + Sync + Clone + 'static) {
    for (w, a) in [(width * 7.0, 0.05), (width * 4.0, 0.09), (width * 2.2, 0.18), (width, 1.0)] {
        let c = color.clone();
        p.add(Shape::line(pts.to_vec(), PathStroke::new_uv(w, move |r, at| fade(c((at.x - r.left()) / r.width().max(1.0)), a))));
    }
}

pub fn orb(p: &Painter, at: Pos2, r: f32, c: Color32) {
    for (k, a) in [(3.4, 0.07), (2.4, 0.12), (1.6, 0.25)] {
        // The halo stays thin on big circles, so the real edge is clear.
        p.circle_filled(at, (r * k).min(r + 5.0 * k), fade(c, a));
    }
    p.circle_filled(at, r, c);
    p.circle_filled(at, r * 0.45, mix(c, Color32::WHITE, 0.8));
}

/// A slow drift of dots behind everything, so the window feels awake.
pub fn backdrop(ui: &Ui, rect: Rect) {
    let p = ui.painter();
    p.rect_filled(rect, 0.0, BG);
    let t = if lively() { ui.input(|i| i.time) as f32 } else { 0.0 };
    let gap = 27.0;
    let (cols, rows) = ((rect.width() / gap) as i32 + 1, (rect.height() / gap) as i32 + 1);
    for j in 0..rows {
        for i in 0..cols {
            let wave = ((i as f32 * 0.55 + j as f32 * 0.8 - t * 0.9).sin() * (j as f32 * 0.35 + t * 0.35).cos()).max(0.0);
            let at = rect.min + vec2((i as f32 + 0.5) * gap, (j as f32 + 0.5) * gap);
            p.circle_filled(at, 0.9 + wave * 0.6, fade(LINE, 0.35 + wave * 0.5));
        }
    }
}

/// Paw light: the pads pulse in turn while it is learning.
pub fn paw(ui: &mut Ui, color: Color32, awake: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
    let t = if awake && lively() { ui.input(|i| i.time) as f32 } else { 0.0 };
    let p = ui.painter();
    let c = rect.center() + vec2(0.0, 3.0);
    for (i, d) in [vec2(-8.2, -3.5), vec2(-3.2, -9.0), vec2(3.2, -9.0), vec2(8.2, -3.5)].into_iter().enumerate() {
        let lit = if awake { 0.45 + 0.55 * (t * 3.2 - i as f32 * 0.9).sin().max(0.0) } else { 0.45 };
        p.circle_filled(c + d, 4.4, fade(color, lit * 0.2));
        p.circle_filled(c + d, 2.5, fade(color, lit));
    }
    let pad = fade(color, if awake { 0.95 } else { 0.5 });
    p.circle_filled(c + vec2(0.0, 0.8), 4.4, pad);
    p.circle_filled(c + vec2(-2.8, 3.0), 3.0, pad);
    p.circle_filled(c + vec2(2.8, 3.0), 3.0, pad);
}

/// Light under a line, fading to nothing at the bottom.
pub fn glow_under(p: &Painter, pts: &[(Pos2, Color32)], floor: f32, strength: f32) {
    let mut m = Mesh::default();
    for (i, (at, c)) in pts.iter().enumerate() {
        m.colored_vertex(*at, fade(*c, strength));
        m.colored_vertex(pos2(at.x, floor), fade(*c, strength * 0.12));
        if i > 0 {
            let k = i as u32 * 2;
            m.add_triangle(k - 2, k - 1, k);
            m.add_triangle(k - 1, k, k + 1);
        }
    }
    p.add(Shape::mesh(m));
}

/// A bar made of cells. `goal` marks where the next level starts.
pub fn cells(p: &Painter, bar: Rect, value: f32, goal: Option<f32>, color: Color32) {
    const N: usize = 24;
    let w = bar.width() / N as f32;
    for i in 0..N {
        let a = (i as f32 + 0.5) / N as f32;
        let x = bar.left() + w * i as f32;
        let lean = 3.0;
        let quad = vec![pos2(x + lean, bar.top()), pos2(x + w - 2.0 + lean, bar.top()), pos2(x + w - 2.0, bar.bottom()), pos2(x, bar.bottom())];
        let on = a <= value;
        p.add(Shape::convex_polygon(quad, if on { mix(fade(color, 1.0), Color32::WHITE, a * 0.15) } else { PANEL_HOT }, Stroke::NONE));
    }
    if let Some(g) = goal {
        let x = bar.left() + bar.width() * g;
        p.line_segment([pos2(x + 4.0, bar.top() - 4.0), pos2(x, bar.bottom() + 4.0)], Stroke::new(2.0, Color32::WHITE));
    }
}

pub struct Spark {
    pub at: Pos2,
    pub go: Vec2,
    pub life: f32,
    pub color: Color32,
}

/// Moves and draws sparks, dropping the ones that have burned out.
pub fn sparks(p: &Painter, list: &mut Vec<Spark>, dt: f32) {
    list.retain_mut(|s| {
        s.life -= dt * 1.7;
        s.at += s.go * dt;
        s.go *= (1.0 - dt * 3.0).max(0.0);
        s.go.y += 160.0 * dt;
        if s.life <= 0.0 {
            return false;
        }
        p.line_segment([s.at, s.at - s.go * 0.03], Stroke::new(1.0 + 2.0 * s.life, fade(s.color, s.life)));
        true
    });
}
