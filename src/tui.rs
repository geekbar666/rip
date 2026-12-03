// Miller-column menu drawn like a terminal UI: h/l in and out, j/k move, Enter picks. A port of Tui.jsx.
// The tree is rebuilt by the app every frame; picking things produces `Msg`s the app applies afterwards.
use crate::app::{Msg, Panel};
use crate::fonts;
use crate::picker::Picker;
use crate::ftraster;
use eframe::egui::{self, Align2, Color32, Pos2, Rect, Sense, Stroke, StrokeKind};
use std::rc::Rc;

pub const CW: f32 = 9.0;    // character cell
pub const CH: f32 = 20.0;
pub const FS: f32 = 14.67;  // font size

pub type SetFn = Rc<dyn Fn(String) -> Msg>;

pub enum Kind {
    List(Vec<Node>),
    Action(Msg),
    Choice { value: String, opts: Vec<Node>, wrap: bool },   // wrap: false for numbers (+/- stop at the ends)
    Text { value: String, placeholder: String, max: usize, set: SetFn },
    Color { value: String, set: SetFn },
    Info,
    Opt { value: String, text: String, pick: Msg, back: usize },
}

pub struct Node {
    pub key: String,
    pub label: String,
    pub kind: Kind,
    pub right: Option<String>,
    pub bold: bool,
    pub dim: bool,
    pub disabled: bool,
    pub cur: bool,
    pub help: Option<String>,
    pub panel: Option<Panel>,
    pub no_preview: bool,
    pub preview: Option<&'static str>,   // reports its highlighted option as `Tui::hover` while open
}

impl Node {
    fn new(label: impl Into<String>, kind: Kind) -> Self {
        Self { key: String::new(), label: label.into(), kind, right: None, bold: false, dim: false, disabled: false, cur: false, help: None, panel: None, no_preview: false, preview: None }
    }
    pub fn list(label: impl Into<String>, children: Vec<Node>) -> Self { Self::new(label, Kind::List(children)) }
    pub fn action(label: impl Into<String>, msg: Msg) -> Self { Self::new(label, Kind::Action(msg)) }
    pub fn info(label: impl Into<String>, right: impl Into<String>) -> Self { let mut n = Self::new(label, Kind::Info); n.right = Some(right.into()); n }
    pub fn text(label: impl Into<String>, value: impl Into<String>, set: impl Fn(String) -> Msg + 'static) -> Self {
        Self::new(label, Kind::Text { value: value.into(), placeholder: String::new(), max: 0, set: Rc::new(set) })
    }
    pub fn color(label: impl Into<String>, value: impl Into<String>, set: impl Fn(String) -> Msg + 'static) -> Self {
        Self::new(label, Kind::Color { value: value.into(), set: Rc::new(set) })
    }
    /// pick one of (value, label); the current one is marked
    pub fn choice(label: impl Into<String>, value: &str, opts: Vec<(String, String)>, set: impl Fn(String) -> Msg) -> Self {
        let opts = opts.into_iter().map(|(v, l)| Node::opt(&v, &l, v == value, set(v.clone()), 1)).collect();
        Self::new(label, Kind::Choice { value: value.to_string(), opts, wrap: true })
    }
    pub fn number(label: impl Into<String>, value: &str, opts: Vec<(String, String)>, set: impl Fn(String) -> Msg) -> Self {
        let mut n = Self::choice(label, value, opts, set);
        if let Kind::Choice { wrap, .. } = &mut n.kind { *wrap = false; }
        n
    }
    pub fn opt(value: &str, text: &str, cur: bool, pick: Msg, back: usize) -> Self {
        let mut n = Self::new(format!("{}{text}", if cur { "› " } else { "  " }), Kind::Opt { value: value.into(), text: text.into(), pick, back });
        n.key = format!("opt:{value}");
        n.bold = cur;
        n.cur = cur;
        n
    }
    pub fn key(mut self, k: impl Into<String>) -> Self { self.key = k.into(); self }
    pub fn right(mut self, r: impl Into<String>) -> Self { self.right = Some(r.into()); self }
    pub fn bold(mut self) -> Self { self.bold = true; self }
    pub fn bold_if(mut self, b: bool) -> Self { self.bold = b; self }
    pub fn dim(mut self) -> Self { self.dim = true; self }
    pub fn dim_if(mut self, b: bool) -> Self { self.dim = b; self }
    pub fn disabled(mut self, b: bool) -> Self { self.disabled = b; self }
    pub fn cur(mut self, b: bool) -> Self { self.cur = b; self }
    pub fn help(mut self, h: impl Into<String>) -> Self { self.help = Some(h.into()); self }
    pub fn panel(mut self, p: Option<Panel>) -> Self { self.panel = p; self }
    pub fn no_preview(mut self) -> Self { self.no_preview = true; self }
    pub fn preview(mut self, id: &'static str) -> Self { self.preview = Some(id); self }
    pub fn placeholder(mut self, p: &str) -> Self { if let Kind::Text { placeholder, .. } = &mut self.kind { *placeholder = p.into(); } self }
    pub fn max_len(mut self, m: usize) -> Self { if let Kind::Text { max, .. } = &mut self.kind { *max = m; } self }

    pub(crate) fn children(&self) -> &[Node] {
        match &self.kind { Kind::List(c) => c, Kind::Choice { opts, .. } => opts, _ => &[] }
    }
    pub(crate) fn right_text(&self) -> String {
        if let Some(r) = &self.right { return r.clone(); }
        match &self.kind {
            Kind::Choice { value, opts, .. } => opts.iter().find_map(|o| match &o.kind { Kind::Opt { value: v, text, .. } if v == value => Some(text.clone()), _ => None }).unwrap_or_else(|| value.clone()),
            Kind::Text { value, .. } => value.clone(),
            Kind::Color { value, .. } => value.clone(),
            Kind::Action(_) => if self.disabled { String::new() } else { "↗".into() },
            _ => String::new(),
        }
    }
}

enum Edit { Text { lvl: usize, idx: usize, text: String, focused: bool }, Picker(Box<Picker>) }

pub struct Colors { pub bg: Color32, pub fg: Color32, pub grey: Color32, pub sel: Color32 }
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let m = |x: u8, y: u8| (x as f32 * t + y as f32 * (1.0 - t)).round() as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

#[derive(Default)]
pub struct Tui {
    path: Vec<usize>,
    level: usize,
    editing: Option<Edit>,
    help: bool,
    pending_g: bool,
    /// (preview id of the open item, highlighted option value) while an item with `preview` is open
    pub hover: Option<(&'static str, String)>,
}

pub(crate) const KEYS: [(&str, &str); 8] = [
    ("j k / ↓ ↑", "move"), ("l / → / Enter", "open / pick"), ("h / ← / Esc", "back"), ("gg  G", "top / bottom"),
    ("Space", "run an action"), ("+  -", "change value in place"), ("q", "quit"), ("~ ?", "this help"),
];

struct Col<'a> { level: Option<usize>, list: &'a [Node], owner: Option<&'a Node> }   // level None = preview column

impl Tui {
    pub fn show(&mut self, ui: &mut egui::Ui, root: &Node, title: &str, msg: &str, c: &Colors, out: &mut Vec<Msg>,
                draw_panel: &mut dyn FnMut(&mut egui::Ui, Rect, &Panel)) {
        let (cols, nodes) = self.columns(root);
        let cur = nodes[self.level];

        // hover report for items with `preview`
        self.hover = None;
        if let (Some(n), true) = (cur, self.level > 0) {
            if let (Kind::Opt { value, .. }, Some(Some(owner))) = (&n.kind, nodes.get(self.level - 1)) {
                if let Some(id) = owner.preview { self.hover = Some((id, value.clone())); }
            }
        }

        // ---- keys
        let typing = matches!(self.editing, Some(Edit::Text { .. }));
        let picking = matches!(self.editing, Some(Edit::Picker(_)));
        if !typing && !picking {
            let events = ui.input(|i| i.events.clone());
            for e in events {
                let k: Option<String> = match &e {
                    egui::Event::Text(t) => Some(t.clone()),
                    egui::Event::Key { key, pressed: true, modifiers, .. } if !modifiers.ctrl && !modifiers.alt && !modifiers.command => match key {
                        egui::Key::ArrowUp => Some("Up".into()), egui::Key::ArrowDown => Some("Down".into()),
                        egui::Key::ArrowLeft => Some("Left".into()), egui::Key::ArrowRight => Some("Right".into()),
                        egui::Key::Enter => Some("Enter".into()), egui::Key::Escape => Some("Esc".into()),
                        egui::Key::Backspace => Some("Back".into()), _ => None,
                    },
                    _ => None,
                };
                let Some(k) = k else { continue };
                if self.key(root, &k, out) { ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close); }
                // one key per frame: the tree changes with what it did
                ui.ctx().request_repaint();
                break;
            }
        }

        // ---- layout
        // on Windows the title and the window buttons get their own line above the frame
        let winctl = cfg!(windows) || std::env::var("RIP_WINCTL").is_ok_and(|v| v == "1");
        let screen = ui.max_rect();
        let full = if winctl { screen.with_min_y(screen.top() + CH * 0.6) } else { screen };   // frame line just under the top line
        let p = ui.painter().clone();
        p.rect_filled(screen, 0.0, c.bg);
        let frame = Rect::from_min_max(full.min + egui::vec2(CW / 2.0, CH / 2.0), full.max - egui::vec2(CW / 2.0, CH / 2.0));
        border(&p, frame, c.grey);

        let mut all: Vec<Col> = cols.iter().enumerate().map(|(i, l)| Col { level: Some(i), list: l, owner: if i > 0 { nodes[i - 1] } else { None } }).collect();
        let mut picker_col = false;
        if picking { picker_col = true; }
        else if let Some(n) = cur {
            if !typing && matches!(n.kind, Kind::List(_)) && !n.no_preview && (!n.children().is_empty() || n.panel.is_some()) {
                all.push(Col { level: None, list: n.children(), owner: Some(n) });
            }
        }
        let n_all = all.len() + picker_col as usize;
        let start = self.level.saturating_sub(1).max(n_all.saturating_sub(3)).min(all.len());
        let vis: Vec<&Col> = all[start..].iter().collect();
        let n_vis = vis.len() + picker_col as usize;
        let fr: &[f32] = match n_vis { 3 => &[2.0, 4.0, 3.0], 2 => &[1.0, 2.0], _ => &[1.0] };
        let area = Rect::from_min_max(full.min + egui::vec2(CW, CH), full.max - egui::vec2(CW, CH));
        let total_fr: f32 = fr.iter().sum();
        let unit = (area.width() - CW * (n_vis as f32 - 1.0)) / total_fr;
        let mut x = area.left();
        let mut rects = vec![];
        for (i, f) in fr.iter().enumerate() {
            if i > 0 {
                p.vline((x + CW / 2.0).round() + 0.5, (area.top() - CH / 2.0)..=(area.bottom() + CH / 2.0), Stroke::new(1.0, c.grey));
                x += CW;
            }
            rects.push(Rect::from_min_size(Pos2::new(x, area.top()), egui::vec2(unit * f, area.height())));
            x += unit * f;
        }

        let pointer_moved = ui.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        let mut clicked: Option<(Option<usize>, usize)> = None;
        for (vi, col) in vis.iter().enumerate() {
            let r = rects[vi];
            let rows_fit = ((r.height()) / CH).floor().max(1.0) as usize;
            let sel = col.level.map(|l| self.sel_in(l, col.list.len()));
            let first = match sel { Some(s) if s >= rows_fit => s + 1 - rows_fit, _ => 0 };
            let shown = col.list.len().saturating_sub(first).min(rows_fit);
            for (ri, n) in col.list.iter().enumerate().skip(first).take(rows_fit) {
                let row = Rect::from_min_size(Pos2::new(r.left(), r.top() + (ri - first) as f32 * CH), egui::vec2(r.width(), CH));
                let active = col.level == Some(self.level);
                let is_sel = sel == Some(ri);
                let (fg, font) = if is_sel {
                    p.rect_filled(row, 0.0, c.sel);
                    (c.bg, if active { fonts::bold(FS) } else { fonts::ui(FS) })
                } else {
                    (if n.disabled || n.dim { c.grey } else { c.fg }, if n.bold { fonts::bold(FS) } else { fonts::ui(FS) })
                };
                let inner = row.shrink2(egui::vec2(CW, 0.0));
                let typing_here = matches!(&self.editing, Some(Edit::Text { lvl, idx, .. }) if col.level == Some(*lvl) && *idx == ri);
                let right = n.right_text();
                let mut label_clip = inner;
                if typing_here {
                    let lw = ftraster::width(ui.ctx(), &n.label, &font);
                    let input_rect = Rect::from_min_max(Pos2::new(inner.left() + lw + CW, inner.top()), inner.max);
                    self.text_input(ui, input_rect, n, out, c, is_sel);
                } else if !right.is_empty() {
                    // like CSS flex: when the name and the value don't both fit, both shrink in proportion to their length
                    let lw = ftraster::width(ui.ctx(), &n.label, &font);
                    let rw = ftraster::width(ui.ctx(), &right, &font);
                    let room = inner.width() - CW;
                    let w = if lw + rw <= room { rw } else { (rw * room / (lw + rw)).floor() };
                    let rr = Rect::from_min_max(Pos2::new(inner.right() - w, inner.top()), inner.max);
                    ftraster::draw(&p.with_clip_rect(rr), Pos2::new(rr.left(), row.center().y), Align2::LEFT_CENTER, &right, &font, fg);
                    label_clip.max.x = rr.left() - CW;
                }
                ftraster::draw(&p.with_clip_rect(label_clip), Pos2::new(inner.left(), row.center().y), Align2::LEFT_CENTER, &n.label, &font, fg);

                let resp = ui.interact(row, egui::Id::new(("row", col.level, vi, ri)), Sense::click());
                if resp.clicked() && !typing_here { clicked = Some((col.level, ri)); }
                if resp.hovered() && pointer_moved && active && !is_sel && matches!(n.kind, Kind::Opt { .. }) {
                    if let Some(l) = col.level { self.set_sel(l, ri); }
                }
            }
            // a panel (player, cape, sign-in code) sits under the list
            if let Some(panel) = col.owner.and_then(|o| o.panel.as_ref()) {
                let top = r.top() + shown as f32 * CH + CH;
                let pr = Rect::from_min_max(Pos2::new(r.left(), top), Pos2::new(r.right(), r.bottom() - CH));
                if pr.height() > 40.0 { draw_panel(ui, pr, panel); }
            }
        }
        if picker_col {
            let r = rects[n_vis - 1];
            if let Some(Edit::Picker(pk)) = &mut self.editing {
                if pk.show(ui, r, c, out) { self.editing = None; }
            }
        }
        if let Some((lvl, idx)) = clicked {
            let col = vis.iter().find(|cl| cl.level == lvl).map(|cl| cl.list);
            if let Some(n) = col.and_then(|l| l.get(idx)) { self.click(lvl, idx, n, out); }
        }

        // ---- title, message, help
        let crumbs: Vec<String> = std::iter::once(title.to_string()).chain(nodes.iter().flatten()
            .filter(|n| !matches!(n.kind, Kind::Opt { .. })).map(|n| n.label.trim_start_matches(['›', '+', ' ']).trim().to_string())).collect();
        if winctl {
            // above the frame: the text starts right at the frame's left line
            label_box(&p, Pos2::new((full.left() + CW / 2.0).round(), screen.top()), &crumbs.join(" › "), fonts::bold(FS), c.fg, c.bg, full.width() * 0.6);
        } else {
            label_box(&p, Pos2::new(full.left() + CW * 2.0, full.top()), &format!(" {} ", crumbs.join(" › ")), fonts::bold(FS), c.fg, c.bg, full.width() * 0.6);
        }
        let help_line = cur.and_then(|n| n.help.clone());
        if !msg.is_empty() || help_line.is_some() {
            let (t, col) = if !msg.is_empty() { (msg.to_string(), c.fg) } else { (help_line.unwrap(), c.grey) };
            label_box(&p, Pos2::new(full.left() + CW * 2.0, full.bottom() - CH), &format!(" {t} "), fonts::ui(FS), col, c.bg, full.width() * 0.6);
        }
        if winctl { window_controls(ui, &p, screen, c); }
        if self.help { self.draw_help(ui, full, c); }
    }

    /// the columns down the open path, and the highlighted node in each; indices are clamped because lists change
    pub(crate) fn columns<'a>(&mut self, root: &'a Node) -> (Vec<&'a [Node]>, Vec<Option<&'a Node>>) {
        if self.path.is_empty() { self.path.push(0); }
        let mut cols: Vec<&[Node]> = vec![root.children()];
        let mut nodes: Vec<Option<&Node>> = vec![];
        for i in 0..=self.level {
            let list = cols.get(i).copied().unwrap_or(&[]);
            let idx = self.sel_in(i, list.len());
            let n = list.get(idx);
            nodes.push(n);
            if i < self.level { cols.push(n.map(|n| n.children()).unwrap_or(&[])); }
        }
        // the open path may have shrunk (an item deleted): step back to what exists
        while self.level > 0 && nodes[self.level].is_none() { self.level -= 1; nodes.pop(); cols.pop(); }
        (cols, nodes)
    }

    /// One key ("j", "Enter", "Up", …). Text and colour items open the window's editors; the terminal front end
    /// catches those itself. Returns true for quit.
    pub(crate) fn key(&mut self, root: &Node, k: &str, out: &mut Vec<Msg>) -> bool {
        let (cols, nodes) = self.columns(root);
        let cur = nodes[self.level];
        if self.help { self.help = false; return false; }
        if self.pending_g { self.pending_g = false; if k == "g" { self.set_sel(self.level, 0); return false; } }
        let len = cols.get(self.level).map(|l| l.len()).unwrap_or(0);
        match k {
            "q" => return true,
            "k" | "Up" => self.move_by(-1, len),
            "j" | "Down" => self.move_by(1, len),
            "l" | "Right" | "Enter" => { if let Some(n) = cur { let (l, i) = (self.level, self.sel_in(self.level, len)); self.enter(n, l, i, out); } }
            "h" | "Left" | "Esc" | "Back" => { if self.level > 0 { self.level -= 1; } }
            "g" => self.pending_g = true,
            "G" => { if len > 0 { self.set_sel(self.level, len - 1); } }
            " " => { if let Some(n) = cur { if matches!(n.kind, Kind::Action(_)) { let (l, i) = (self.level, self.sel_in(self.level, len)); self.enter(n, l, i, out); } } }
            "+" | "=" | "L" => { if let Some(n) = cur { self.step(n, 1, out); } }
            "-" | "_" | "H" => { if let Some(n) = cur { self.step(n, -1, out); } }
            "~" | "?" => self.help = true,
            _ => {}
        }
        false
    }
    pub(crate) fn level(&self) -> usize { self.level }
    pub(crate) fn help_open(&self) -> bool { self.help }
    pub(crate) fn close_help(&mut self) { self.help = false; }

    pub(crate) fn sel_in(&self, i: usize, len: usize) -> usize { self.path.get(i).copied().unwrap_or(0).min(len.saturating_sub(1)) }
    fn set_sel(&mut self, i: usize, v: usize) { self.path.truncate(i + 1); while self.path.len() <= i { self.path.push(0); } self.path[i] = v; }
    fn move_by(&mut self, d: isize, len: usize) {
        if len == 0 { return; }
        let v = (self.sel_in(self.level, len) as isize + d).clamp(0, len as isize - 1) as usize;
        self.set_sel(self.level, v);
    }

    fn enter(&mut self, n: &Node, lvl: usize, idx: usize, out: &mut Vec<Msg>) {
        if n.disabled { return; }
        match &n.kind {
            Kind::Action(m) => out.push(m.clone()),
            Kind::Opt { pick, back, .. } => { out.push(pick.clone()); self.level = lvl.saturating_sub(*back); }
            Kind::Text { value, .. } => self.editing = Some(Edit::Text { lvl, idx, text: value.clone(), focused: false }),
            Kind::Color { value, set } => self.editing = Some(Edit::Picker(Box::new(Picker::new(&n.label, value, set.clone())))),
            _ => {
                let kids = n.children();
                if kids.is_empty() { return; }
                let start = kids.iter().position(|k| k.cur).unwrap_or(0);
                self.path.truncate(lvl + 1);
                while self.path.len() <= lvl { self.path.push(0); }
                self.path.push(start);
                self.level = lvl + 1;
            }
        }
    }

    fn step(&mut self, n: &Node, d: isize, out: &mut Vec<Msg>) {
        if n.disabled { return; }
        if let Kind::Choice { value, opts, wrap } = &n.kind {
            if opts.is_empty() { return; }
            let i = opts.iter().position(|o| matches!(&o.kind, Kind::Opt { value: v, .. } if v == value)).map(|i| i as isize).unwrap_or(-1) + d;
            let len = opts.len() as isize;
            let i = if *wrap { i.rem_euclid(len) } else { i.clamp(0, len - 1) };
            if let Kind::Opt { pick, .. } = &opts[i as usize].kind { out.push(pick.clone()); }
        }
    }

    fn click(&mut self, lvl: Option<usize>, i: usize, n: &Node, out: &mut Vec<Msg>) {
        if self.editing.is_some() { self.editing = None; }
        match lvl {
            None => {   // one click on what's shown on the right goes there (options / actions: picks it)
                let l = self.level + 1;
                self.path.truncate(l);
                while self.path.len() < l { self.path.push(0); }
                self.path.push(i);
                if let Kind::Opt { pick, back, .. } = &n.kind {
                    out.push(pick.clone());
                    if *back > 1 { self.level = (self.level + 1).saturating_sub(*back); }
                    return;
                }
                self.level = l;
                if matches!(n.kind, Kind::Action(_) | Kind::Text { .. } | Kind::Color { .. }) { self.enter(n, l, i, out); }
            }
            Some(l) => {
                let already = l == self.level && self.path.get(l) == Some(&i);
                self.set_sel(l, i);
                self.level = l;
                if already || matches!(n.kind, Kind::Action(_) | Kind::Opt { .. } | Kind::Text { .. } | Kind::Color { .. }) { self.enter(n, l, i, out); }
            }
        }
    }

    // typing a text item right in its row; Enter saves, Esc (or clicking elsewhere) cancels
    fn text_input(&mut self, ui: &mut egui::Ui, rect: Rect, n: &Node, out: &mut Vec<Msg>, c: &Colors, sel: bool) {
        let Kind::Text { placeholder, max, set, .. } = &n.kind else { return };
        let Some(Edit::Text { text, focused, .. }) = &mut self.editing else { return };
        let color = if sel { c.bg } else { c.fg };
        let mut te = egui::TextEdit::singleline(text).frame(egui::Frame::NONE).font(fonts::bold(FS)).text_color(color)
            .horizontal_align(egui::Align::RIGHT).desired_width(rect.width())
            .hint_text(egui::RichText::new(placeholder.as_str()).color(c.grey).font(fonts::ui(FS)));
        if *max > 0 { te = te.char_limit(*max); }
        let resp = ui.put(rect, te);
        if !*focused { resp.request_focus(); *focused = true; return; }
        if resp.lost_focus() {
            let (enter, esc) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
            if enter && !esc { out.push(set(text.clone())); }
            self.editing = None;
        }
    }

    fn draw_help(&mut self, ui: &mut egui::Ui, full: Rect, c: &Colors) {
        let p = ui.painter();
        let size = egui::vec2(CW * 44.0, CH * (KEYS.len() as f32 + 2.5));
        let r = Rect::from_center_size(full.center(), size);
        p.rect_filled(r, 0.0, c.bg);
        border(p, r.shrink(CW / 2.0), c.grey);
        label_box(p, Pos2::new(r.left() + CW * 2.0, r.top()), " Keys ", fonts::bold(FS), c.fg, c.bg, r.width());
        for (i, (k, d)) in KEYS.iter().enumerate() {
            let y = r.top() + CH * 1.5 + i as f32 * CH + CH / 2.0;
            ftraster::draw(p, Pos2::new(r.left() + CW * 3.0, y), Align2::LEFT_CENTER, k, &fonts::bold(FS), c.fg);
            ftraster::draw(p, Pos2::new(r.left() + CW * 19.0, y), Align2::LEFT_CENTER, d, &fonts::ui(FS), c.grey);
        }
        if ui.interact(full, egui::Id::new("help"), Sense::click()).clicked() { self.help = false; }
    }
}


// Windows has no window manager keys like Hyprland, and the window has no title bar: minimize and close sit on
// the top line (above the frame, next to the title), and the rest of that line moves the window (double click: maximize).
fn window_controls(ui: &mut egui::Ui, p: &egui::Painter, full: Rect, c: &Colors) {
    let ctx = ui.ctx().clone();
    let font = fonts::bold(FS);
    // two cells each, symbol in the middle; the x's box runs to the window's edge so the x lines up with the
    // frame's right line, as the title lines up with the left one
    let mut right = full.right();
    let mut used = Rect::NOTHING;
    for (text, cmd) in [("x", egui::ViewportCommand::Close), ("_", egui::ViewportCommand::Minimized(true))] {
        let r = Rect::from_min_size(Pos2::new(right - CW * 2.0, full.top()), egui::vec2(CW * 2.0, CH));
        let resp = ui.interact(r, egui::Id::new(("window", text)), Sense::click());
        let (fg, bg) = if resp.hovered() { (c.bg, c.sel) } else { (c.fg, c.bg) };
        p.rect_filled(r, 0.0, bg);
        ftraster::draw(p, r.center(), Align2::CENTER_CENTER, text, &font, fg);
        if resp.clicked() { ctx.send_viewport_cmd(cmd); }
        used = used.union(r);
        right = r.left();   // the buttons touch: no gap between their highlights
    }
    let bar = Rect::from_min_max(full.min, Pos2::new(used.left() - CW, full.top() + CH));
    let resp = ui.interact(bar, egui::Id::new("window-drag"), Sense::click_and_drag());
    if resp.double_clicked() {
        let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
    } else if resp.drag_started() {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

// a 1 px box line like a CSS border: on the inside of the box, its edges rounded to whole pixels as the browser does
fn border(p: &egui::Painter, r: Rect, color: Color32) {
    let r = Rect::from_min_max(Pos2::new(r.min.x.round(), r.min.y.round()), Pos2::new(r.max.x.round(), r.max.y.round()));
    p.rect_stroke(r, 0.0, Stroke::new(1.0, color), StrokeKind::Inside);
}

// text on the frame line, with the background behind it so the line stops at the text
fn label_box(p: &egui::Painter, at: Pos2, text: &str, font: egui::FontId, fg: Color32, bg: Color32, max_w: f32) {
    let w = ftraster::width(p.ctx(), text, &font);
    let r = Rect::from_min_size(at, egui::vec2(w.min(max_w), CH));
    p.rect_filled(r, 0.0, bg);
    ftraster::draw(&p.with_clip_rect(r), Pos2::new(at.x, r.center().y), Align2::LEFT_CENTER, text, &font, fg);
}
