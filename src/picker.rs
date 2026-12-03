// Colour picker in the style of System Preferences' one: shade square (saturation → right, brightness ↑),
// hue bar, grey strip, old / new swatches. Changes show live; Enter keeps the colour, Esc puts the old one back.
// Keys: h/l saturation, j/k brightness (H L J K fine), [ ] hue, { } hue in big steps, type a hex code (fff works).
use crate::app::Msg;
use crate::fonts;
use crate::tui::{Colors, SetFn, CH, CW, FS};
use eframe::egui::{self, Align2, Color32, Pos2, Rect, Sense, Stroke, StrokeKind};

pub fn hsv2rgb(h: f32, s: f32, v: f32) -> [u8; 3] {
    let f = |n: f32| { let k = (n + h / 60.0) % 6.0; v - v * s * k.min(4.0 - k).clamp(0.0, 1.0) };
    [f(5.0), f(3.0), f(1.0)].map(|x| (x * 255.0).round() as u8)
}
pub fn hex(c: [u8; 3]) -> String { format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]) }
pub fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    let s = if s.len() == 3 { s.chars().flat_map(|c| [c, c]).collect() } else { s.to_string() };
    if s.len() != 6 { return None; }
    let n = u32::from_str_radix(&s, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}
fn rgb2hsv(c: [u8; 3], fallback_h: f32) -> (f32, f32, f32) {
    let [r, g, b] = c.map(|x| x as f32 / 255.0);
    let mx = r.max(g).max(b);
    let d = mx - r.min(g).min(b);
    let mut h = fallback_h;
    if d > 0.0 { h = 60.0 * if mx == r { ((g - b) / d + 6.0) % 6.0 } else if mx == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 }; }
    (h, if mx > 0.0 { d / mx } else { 0.0 }, mx)
}
fn c32(c: [u8; 3]) -> Color32 { Color32::from_rgb(c[0], c[1], c[2]) }
const GREYS: usize = 11;

pub struct Picker {
    label: String,
    old: String,
    set: SetFn,
    h: f32, s: f32, v: f32,
    typed: Option<String>,
    last_sent: String,
    square: Option<(egui::TextureHandle, [usize; 2], i32)>,
    hue_tex: Option<(egui::TextureHandle, usize)>,
}

impl Picker {
    pub fn new(label: &str, value: &str, set: SetFn) -> Self {
        let (h, s, v) = rgb2hsv(parse_hex(value).unwrap_or([0, 0, 0]), 210.0);
        Self { label: label.into(), old: value.into(), set, h, s, v, typed: None, last_sent: value.into(), square: None, hue_tex: None }
    }
    fn cur(&self) -> String { hex(hsv2rgb(self.h, self.s, self.v)) }

    /// returns true when done
    pub fn show(&mut self, ui: &mut egui::Ui, r: Rect, c: &Colors, out: &mut Vec<Msg>) -> bool {
        let mut done = None;
        // keys (this column owns the keyboard while open)
        for e in ui.input(|i| i.events.clone()) {
            let k = match &e {
                egui::Event::Text(t) => t.clone(),
                egui::Event::Key { key, pressed: true, .. } => match key {
                    egui::Key::Enter => "Enter".into(), egui::Key::Escape => "Esc".into(), egui::Key::Backspace => "Back".into(),
                    egui::Key::ArrowLeft => "h".into(), egui::Key::ArrowRight => "l".into(), egui::Key::ArrowUp => "k".into(), egui::Key::ArrowDown => "j".into(),
                    _ => continue,
                },
                _ => continue,
            };
            let hexdigit = k.len() == 1 && k.chars().all(|ch| ch.is_ascii_hexdigit());
            if let Some(t) = &mut self.typed {
                if hexdigit && t.len() < 6 {
                    t.push_str(&k.to_lowercase());
                    if t.len() == 6 { if let Some(rgb) = parse_hex(t) { (self.h, self.s, self.v) = rgb2hsv(rgb, self.h); } }
                } else if k == "Back" { t.pop(); }
                else if k == "Esc" { self.typed = None; }
                else if k == "Enter" && (t.len() == 6 || t.len() == 3) {
                    if let Some(rgb) = parse_hex(t) { (self.h, self.s, self.v) = rgb2hsv(rgb, self.h); }
                    self.typed = None;
                }
                continue;
            }
            if hexdigit { self.typed = Some(k.to_lowercase()); continue; }
            let fs = 9.0 / (r.width() - 2.0 * CW).max(10.0);
            let fv = 1.0 / 24.0;
            let (ds, dv) = match k.as_str() {
                "h" => (-fs, 0.0), "l" => (fs, 0.0), "k" => (0.0, fv), "j" => (0.0, -fv),
                "H" => (-0.01, 0.0), "L" => (0.01, 0.0), "K" => (0.0, 0.01), "J" => (0.0, -0.01),
                _ => (0.0, 0.0),
            };
            if ds != 0.0 || dv != 0.0 { self.s = (self.s + ds).clamp(0.0, 1.0); self.v = (self.v + dv).clamp(0.0, 1.0); }
            match k.as_str() {
                "[" => self.h = (self.h - 3.0 + 360.0) % 360.0,
                "]" => self.h = (self.h + 3.0) % 360.0,
                "{" => self.h = (self.h - 30.0 + 360.0) % 360.0,
                "}" => self.h = (self.h + 30.0) % 360.0,
                "Enter" => done = Some(true),
                "Esc" | "q" => done = Some(false),
                _ => {}
            }
        }

        let p = ui.painter().clone();
        let inner = r.shrink2(egui::vec2(CW, 0.0));
        let mut y = inner.top();
        // head: name and the colour code
        crate::ftraster::draw(&p, Pos2::new(inner.left(), y + CH / 2.0), Align2::LEFT_CENTER, &self.label, &fonts::bold(FS), c.fg);
        let code = match &self.typed { Some(t) => format!("#{t}_"), None => self.cur() };
        let cw = crate::ftraster::width(p.ctx(), &code, &fonts::bold(FS));
        let cr = Rect::from_min_size(Pos2::new(inner.right() - cw, y), egui::vec2(cw, CH));
        if self.typed.is_some() { p.rect_filled(cr, 0.0, c.sel); }
        crate::ftraster::draw(&p, Pos2::new(cr.left(), cr.center().y), Align2::LEFT_CENTER, &code, &fonts::bold(FS), if self.typed.is_some() { c.bg } else { c.fg });
        y += CH * 2.0;

        // shade square
        let sq = Rect::from_min_size(Pos2::new(inner.left(), y), egui::vec2(inner.width(), CH * 12.0));
        let (w, h) = (sq.width().max(1.0) as usize, sq.height().max(1.0) as usize);
        let hue_key = (self.h * 10.0) as i32;
        if self.square.as_ref().is_none_or(|(_, size, hk)| *size != [w, h] || *hk != hue_key) {
            let pure = hsv2rgb(self.h, 1.0, 1.0).map(|x| x as f32);
            let mut px = vec![Color32::BLACK; w * h];
            for yy in 0..h { let vv = 1.0 - yy as f32 / (h - 1).max(1) as f32;
                for xx in 0..w { let ss = xx as f32 / (w - 1).max(1) as f32;
                    let ch = |p: f32| ((255.0 + (p - 255.0) * ss) * vv).round() as u8;
                    px[yy * w + xx] = Color32::from_rgb(ch(pure[0]), ch(pure[1]), ch(pure[2]));
                } }
            let img = egui::ColorImage::new([w, h], px);
            let t = ui.ctx().load_texture("pk-square", img, egui::TextureOptions::LINEAR);
            self.square = Some((t, [w, h], hue_key));
        }
        if let Some((t, _, _)) = &self.square { p.image(t.id(), sq, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE); }
        let mark = Pos2::new(sq.left() + self.s * sq.width(), sq.top() + (1.0 - self.v) * sq.height());
        crate::ftraster::draw(&p, mark, Align2::CENTER_CENTER, "◆", &fonts::ui(FS), if self.v > 0.55 { Color32::BLACK } else { Color32::WHITE });
        let resp = ui.interact(sq, egui::Id::new("pk-sq"), Sense::click_and_drag());
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on()) {
            self.s = ((pos.x - sq.left()) / sq.width()).clamp(0.0, 1.0);
            self.v = 1.0 - ((pos.y - sq.top()) / sq.height()).clamp(0.0, 1.0);
        }
        y = sq.bottom() + CH;

        // hue bar
        let hb = Rect::from_min_size(Pos2::new(inner.left(), y), egui::vec2(inner.width(), CH));
        if self.hue_tex.as_ref().is_none_or(|(_, hw)| *hw != w) {
            let px = (0..w).map(|x| c32(hsv2rgb(x as f32 / (w - 1).max(1) as f32 * 360.0, 1.0, 1.0))).collect();
            let t = ui.ctx().load_texture("pk-hue", egui::ColorImage::new([w, 1], px), egui::TextureOptions::LINEAR);
            self.hue_tex = Some((t, w));
        }
        if let Some((t, _)) = &self.hue_tex { p.image(t.id(), hb, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE); }
        let resp = ui.interact(hb, egui::Id::new("pk-hue"), Sense::click_and_drag());
        if let Some(pos) = resp.interact_pointer_pos().filter(|_| resp.is_pointer_button_down_on()) {
            self.h = ((pos.x - hb.left()) / hb.width()).clamp(0.0, 1.0) * 360.0;
        }
        y += CH;
        crate::ftraster::draw(&p, Pos2::new(hb.left() + self.h / 360.0 * hb.width(), y + CH / 2.0), Align2::CENTER_CENTER, "▲", &fonts::ui(FS), c.fg);
        y += CH;

        // grey strip
        let gw = inner.width() / GREYS as f32;
        for i in 0..GREYS {
            let g = 1.0 - i as f32 / 10.0;
            let cell = Rect::from_min_size(Pos2::new(inner.left() + i as f32 * gw, y), egui::vec2(gw, CH));
            p.rect_filled(cell, 0.0, c32(hsv2rgb(0.0, 0.0, g)));
            if ui.interact(cell, egui::Id::new(("pk-grey", i)), Sense::click()).is_pointer_button_down_on() { self.s = 0.0; self.v = g; }
        }
        y += CH;
        if self.s < 0.001 {
            if let Some(i) = (0..GREYS).find(|i| (1.0 - *i as f32 / 10.0 - self.v).abs() < 0.002) {
                crate::ftraster::draw(&p, Pos2::new(inner.left() + (i as f32 + 0.5) * gw, y + CH / 2.0), Align2::CENTER_CENTER, "▲", &fonts::ui(FS), c.fg);
            }
        }
        y += CH * 2.0;

        // old / new
        let half = (inner.width() - CW * 9.0) / 2.0;
        crate::ftraster::draw(&p, Pos2::new(inner.left(), y + CH / 2.0), Align2::LEFT_CENTER, "old", &fonts::ui(FS), c.grey);
        let sw1 = Rect::from_min_size(Pos2::new(inner.left() + CW * 4.0, y), egui::vec2(half, CH));
        p.rect_filled(sw1, 0.0, c32(parse_hex(&self.old).unwrap_or([0, 0, 0])));
        p.rect_stroke(sw1, 0.0, Stroke::new(1.0, c.grey), StrokeKind::Inside);
        let x2 = sw1.right() + CW;
        crate::ftraster::draw(&p, Pos2::new(x2, y + CH / 2.0), Align2::LEFT_CENTER, "new", &fonts::ui(FS), c.grey);
        let sw2 = Rect::from_min_size(Pos2::new(x2 + CW * 4.0, y), egui::vec2(half, CH));
        p.rect_filled(sw2, 0.0, c32(hsv2rgb(self.h, self.s, self.v)));
        p.rect_stroke(sw2, 0.0, Stroke::new(1.0, c.grey), StrokeKind::Inside);
        y += CH * 2.0;
        crate::ftraster::draw(&p, Pos2::new(inner.left(), y + CH / 2.0), Align2::LEFT_CENTER, "⏎ keep   esc undo   [ ] hue   type a hex code", &fonts::ui(FS), c.grey);

        // live: send the colour whenever it changes
        let cur = self.cur();
        match done {
            Some(false) => { out.push((self.set)(self.old.clone())); return true; }
            Some(true) => { if cur != self.last_sent { out.push((self.set)(cur)); } return true; }
            None => if cur != self.last_sent { out.push((self.set)(cur.clone())); self.last_sent = cur; }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip() {
        for h in ["#ff0000", "#123456", "#ffffff", "#000000", "#7f3fa0"] {
            let (hh, s, v) = rgb2hsv(parse_hex(h).unwrap(), 0.0);
            assert_eq!(hex(hsv2rgb(hh, s, v)), h);
        }
        assert_eq!(parse_hex("fff"), Some([255, 255, 255]));
    }
}
