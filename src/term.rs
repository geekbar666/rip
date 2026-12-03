// rip in a terminal: the same menu tree, keys and actions as the window (src/app.rs, src/tui.rs), drawn as text
// with ratatui. Skins and capes are drawn as pixel art from half blocks (▀, two pixels per cell) in true colour.
// Works in any terminal on Linux and in Windows Terminal / the Windows console.
use crate::app::{App, Panel};
use crate::img::Img;
use crate::store::Theme;
use crate::tui::{Kind, Node, KEYS};
use crate::{picker, skin3d};
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy)]
struct Colors { bg: Color, fg: Color, grey: Color, sel: Color }

fn colors(t: &Theme) -> Colors {
    let bg = picker::parse_hex(&t.bg).unwrap_or([0, 0, 0]);
    let fg = picker::parse_hex(&t.fg).unwrap_or([255, 255, 255]);
    let mix = |a: [u8; 3], b: [u8; 3], k: f32| { let m = |x: u8, y: u8| (x as f32 * k + y as f32 * (1.0 - k)).round() as u8; Color::Rgb(m(a[0], b[0]), m(a[1], b[1]), m(a[2], b[2])) };
    Colors { bg: Color::Rgb(bg[0], bg[1], bg[2]), fg: Color::Rgb(fg[0], fg[1], fg[2]), grey: mix(fg, bg, 0.5), sel: mix(fg, bg, 0.9) }
}

/// typing into a text or colour item, in its row: Enter saves, Esc cancels
struct Edit { level: usize, index: usize, buf: String, color: bool }

fn width(s: &str) -> usize { ratatui::text::Span::raw(s).width() }

/// `s` cut to `w` cells
fn fit(s: &str, w: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        let mut t = out.clone(); t.push(c);
        if width(&t) > w { break; }
        out = t;
    }
    out
}

pub fn run() -> std::io::Result<()> {
    let mut app = App::core(Arc::new(|| {}), None);   // the loop below wakes up every 100 ms anyway
    let mut term = ratatui::init();
    let _ = ratatui::crossterm::execute!(std::io::stdout(), ratatui::crossterm::event::EnableMouseCapture);
    let mut edit: Option<Edit> = None;
    let mut drag: Option<(String, u16, u16)> = None;   // turning the Play preview: its view, last mouse cell
    let result = (|| -> std::io::Result<()> {
        loop {
            app.tick();
            let root = app.tree();
            term.draw(|f| { let a = f.area(); draw(f.buffer_mut(), a, &mut app, &root, &edit) })?;
            if !event::poll(Duration::from_millis(50))? { continue; }   // ~20 redraws a second: turning previews
            let k = match event::read()? {
                Event::Key(k) => k,
                Event::Mouse(m) => {
                    // drag the still preview (Play) to turn it, like in the window
                    match m.kind {
                        MouseEventKind::Down(MouseButton::Left) => {
                            let hit = DRAGGABLE.lock().unwrap().clone().filter(|(r, _)| r.contains(ratatui::layout::Position::new(m.column, m.row)));
                            drag = hit.map(|(_, v)| (v, m.column, m.row));
                        }
                        MouseEventKind::Drag(MouseButton::Left) => {
                            if let Some((v, x, y)) = &mut drag {
                                let (dx, dy) = (m.column as f32 - *x as f32, m.row as f32 - *y as f32);
                                let mut views = VIEWS.lock().unwrap();
                                let e = views.entry(v.clone()).or_insert((0.0, 0.0));
                                // a cell is ~9×20 px: the window's 0.012 / 0.008 rad per pixel
                                e.0 += dx * 0.11;
                                e.1 = (e.1 + dy * 0.16).clamp(-0.7, 0.7);
                                (*x, *y) = (m.column, m.row);
                            }
                        }
                        MouseEventKind::Up(_) => drag = None,
                        _ => {}
                    }
                    continue;
                }
                _ => continue,
            };
            if k.kind != KeyEventKind::Press { continue; }
            if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == KeyCode::Char('c') { return Ok(()); }
            let mut out = vec![];
            if let Some(e) = &mut edit {
                match k.code {
                    KeyCode::Esc => edit = None,
                    KeyCode::Enter => {
                        let (_, nodes) = app.nav().columns(&root);
                        let set = nodes.get(e.level).copied().flatten().and_then(|n| match &n.kind { Kind::Text { set, .. } | Kind::Color { set, .. } => Some(set.clone()), _ => None });
                        let value = if e.color {
                            let h = e.buf.trim().trim_start_matches('#');
                            picker::parse_hex(&format!("#{h}")).map(|c| format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2]))
                        } else { Some(e.buf.clone()) };
                        if let (Some(set), Some(v)) = (set, value) { out.push(set(v)); }
                        edit = None;
                    }
                    KeyCode::Backspace => { e.buf.pop(); }
                    KeyCode::Char(c) => {
                        let (_, nodes) = app.nav().columns(&root);
                        let max = match nodes.get(e.level).copied().flatten().map(|n| &n.kind) { Some(Kind::Text { max, .. }) => *max, Some(Kind::Color { .. }) => 7, _ => 0 };
                        if max == 0 || e.buf.chars().count() < max { e.buf.push(c); }
                    }
                    _ => {}
                }
            } else {
                let key = match k.code {
                    KeyCode::Char(c) => c.to_string(),
                    KeyCode::Up => "Up".into(), KeyCode::Down => "Down".into(), KeyCode::Left => "Left".into(), KeyCode::Right => "Right".into(),
                    KeyCode::Enter => "Enter".into(), KeyCode::Esc => "Esc".into(), KeyCode::Backspace => "Back".into(),
                    _ => continue,
                };
                let nav = app.nav();
                // text and colour items are typed into here; everything else is the shared menu logic
                let (cols, nodes) = nav.columns(&root);
                let level = nav.level();
                let cur = nodes.get(level).copied().flatten();
                let opens = matches!(key.as_str(), "l" | "Right" | "Enter") && !nav.help_open();
                match cur.map(|n| (&n.kind, n.disabled)) {
                    Some((Kind::Text { value, .. }, false)) if opens => {
                        let index = nav.sel_in(level, cols.get(level).map(|c| c.len()).unwrap_or(0));
                        edit = Some(Edit { level, index, buf: value.clone(), color: false });
                    }
                    Some((Kind::Color { value, .. }, false)) if opens => {
                        let index = nav.sel_in(level, cols.get(level).map(|c| c.len()).unwrap_or(0));
                        edit = Some(Edit { level, index, buf: value.clone(), color: true });
                    }
                    _ => { if nav.key(&root, &key, &mut out) { return Ok(()); } }
                }
            }
            for m in out { app.apply(m); }
        }
    })();
    let _ = ratatui::crossterm::execute!(std::io::stdout(), ratatui::crossterm::event::DisableMouseCapture);
    ratatui::restore();
    result
}

fn put(buf: &mut Buffer, x: u16, y: u16, s: &str, style: Style) { buf.set_string(x, y, s, style); }

fn draw(buf: &mut Buffer, area: Rect, app: &mut App, root: &Node, edit: &Option<Edit>) {
    *DRAGGABLE.lock().unwrap() = None;
    let c = colors(app.theme());
    let base = Style::default().fg(c.fg).bg(c.bg);
    buf.set_style(area, base);
    if area.width < 20 || area.height < 6 { put(buf, 0, 0, "rip: window too small", base); return; }
    let line = Style::default().fg(c.grey).bg(c.bg);
    let (x0, y0, x1, y1) = (area.x, area.y, area.x + area.width - 1, area.y + area.height - 1);

    // the frame
    for x in x0..=x1 { buf[(x, y0)].set_char('─').set_style(line); buf[(x, y1)].set_char('─').set_style(line); }
    for y in y0..=y1 { buf[(x0, y)].set_char('│').set_style(line); buf[(x1, y)].set_char('│').set_style(line); }
    buf[(x0, y0)].set_char('┌'); buf[(x1, y0)].set_char('┐'); buf[(x0, y1)].set_char('└'); buf[(x1, y1)].set_char('┘');

    let nav = app.nav();
    let (cols, nodes) = nav.columns(root);
    let level = nav.level();
    let cur = nodes.get(level).copied().flatten();
    let help_open = nav.help_open();
    let sels: Vec<usize> = (0..cols.len()).map(|i| nav.sel_in(i, cols[i].len())).collect();

    // columns: the open path, plus a preview of what's under the highlighted item
    struct Col<'a> { level: Option<usize>, list: &'a [Node], owner: Option<&'a Node> }
    let mut all: Vec<Col> = cols.iter().enumerate().map(|(i, l)| Col { level: Some(i), list: l, owner: if i > 0 { nodes[i - 1] } else { None } }).collect();
    if let Some(n) = cur {
        if edit.is_none() && matches!(n.kind, Kind::List(_)) && !n.no_preview && (!n.children().is_empty() || n.panel.is_some()) {
            all.push(Col { level: None, list: n.children(), owner: Some(n) });
        }
    }
    let start = level.saturating_sub(1).max(all.len().saturating_sub(3)).min(all.len());
    let vis = &all[start..];
    let fr: &[u16] = match vis.len() { 3 => &[2, 4, 3], 2 => &[1, 2], _ => &[1] };
    let inner = Rect::new(x0 + 1, y0 + 1, area.width - 2, area.height - 2);
    let gaps = vis.len().saturating_sub(1) as u16;
    let total: u16 = fr.iter().sum();
    let unit = (inner.width.saturating_sub(gaps)) as f32 / total as f32;
    let mut x = inner.x as f32;
    let mut rects = vec![];
    for (i, f) in fr.iter().enumerate() {
        if i > 0 {
            let sx = x.round() as u16;
            for y in inner.y..inner.y + inner.height { buf[(sx, y)].set_char('│').set_style(line); }
            buf[(sx, y0)].set_char('┬'); buf[(sx, y1)].set_char('┴');
            x += 1.0;
        }
        let w = unit * *f as f32;
        rects.push(Rect::new(x.round() as u16, inner.y, ((x + w).round() - x.round()) as u16, inner.height));
        x += w;
    }

    for (col, r) in vis.iter().zip(&rects) {
        let r = *r;
        let rows_fit = r.height.max(1) as usize;
        let sel = col.level.map(|l| sels[l]);
        let first = match sel { Some(s) if s >= rows_fit => s + 1 - rows_fit, _ => 0 };
        let shown = col.list.len().saturating_sub(first).min(rows_fit);
        let active = col.level == Some(level);
        for (ri, n) in col.list.iter().enumerate().skip(first).take(rows_fit) {
            let y = r.y + (ri - first) as u16;
            let is_sel = sel == Some(ri);
            let mut st = if is_sel { Style::default().fg(c.bg).bg(c.sel) } else { Style::default().fg(if n.disabled || n.dim { c.grey } else { c.fg }).bg(c.bg) };
            if (is_sel && active) || (!is_sel && n.bold) { st = st.add_modifier(Modifier::BOLD); }
            if is_sel { buf.set_style(Rect::new(r.x, y, r.width, 1), st); }
            let w = r.width.saturating_sub(2) as usize;
            let typing = edit.as_ref().is_some_and(|e| col.level == Some(e.level) && e.index == ri);
            let right = if typing { format!("{}▏", edit.as_ref().unwrap().buf) } else { n.right_text() };
            let (lw, rw) = (width(&n.label), width(&right));
            // like the window: when the name and the value don't both fit, both shrink in proportion
            let room = w.saturating_sub(1);
            let rw_shown = if right.is_empty() { 0 } else if lw + rw <= room { rw } else { rw * room / (lw + rw).max(1) };
            let lw_shown = if rw_shown == 0 { w } else { w.saturating_sub(rw_shown + 1) };
            put(buf, r.x + 1, y, &fit(&n.label, lw_shown), st);
            if rw_shown > 0 {
                let rs = if typing { let t: Vec<char> = right.chars().collect(); t[t.len().saturating_sub(rw_shown)..].iter().collect() } else { fit(&right, rw_shown) };
                let mut rst = st;
                if typing { rst = rst.add_modifier(Modifier::BOLD); }
                put(buf, r.x + 1 + (w - width(&rs)) as u16, y, &rs, rst);
            }
        }
        // a panel (player, cape, sign-in code) sits under the list
        if let Some(panel) = col.owner.and_then(|o| o.panel.as_ref()) {
            let top = r.y + shown as u16 + 1;
            if r.y + r.height > top + 3 {
                let pr = Rect::new(r.x + 1, top, r.width.saturating_sub(2), r.y + r.height - top);
                draw_panel(buf, pr, panel, app, c);
            }
        }
    }

    // title on the top line, message / help on the bottom one
    let crumbs: Vec<String> = std::iter::once("rip".to_string()).chain(nodes.iter().flatten()
        .filter(|n| !matches!(n.kind, Kind::Opt { .. })).map(|n| n.label.trim_start_matches(['›', '+', ' ']).trim().to_string())).collect();
    let maxw = (area.width as usize).saturating_sub(6);
    put(buf, x0 + 2, y0, &fit(&format!(" {} ", crumbs.join(" › ")), maxw), base.add_modifier(Modifier::BOLD));
    let msg = app.message().to_string();
    let help_line = cur.and_then(|n| n.help.clone());
    let bottom = if edit.as_ref().is_some_and(|e| e.color) { Some(("type a colour code like #ff8800 · Enter saves · Esc cancels".to_string(), c.grey)) }
        else if edit.is_some() { Some(("Enter saves · Esc cancels".to_string(), c.grey)) }
        else if !msg.is_empty() { Some((msg, c.fg)) } else { help_line.map(|h| (h, c.grey)) };
    if let Some((t, col)) = bottom { put(buf, x0 + 2, y1, &fit(&format!(" {t} "), maxw), Style::default().fg(col).bg(c.bg)); }

    if help_open { draw_help(buf, area, c); }
}

fn draw_help(buf: &mut Buffer, area: Rect, c: Colors) {
    let (w, h) = (44u16.min(area.width), (KEYS.len() as u16 + 3).min(area.height));
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    let base = Style::default().fg(c.fg).bg(c.bg);
    let line = Style::default().fg(c.grey).bg(c.bg);
    buf.set_style(r, base);
    for x in r.x..r.x + r.width { buf[(x, r.y)].set_char('─').set_style(line); buf[(x, r.y + r.height - 1)].set_char('─').set_style(line); }
    for y in r.y..r.y + r.height { buf[(r.x, y)].set_char('│').set_style(line); buf[(r.x + r.width - 1, y)].set_char('│').set_style(line); }
    let (x1, y1) = (r.x + r.width - 1, r.y + r.height - 1);
    buf[(r.x, r.y)].set_char('┌'); buf[(x1, r.y)].set_char('┐'); buf[(r.x, y1)].set_char('└'); buf[(x1, y1)].set_char('┘');
    for x in r.x + 1..x1 { for y in r.y + 1..y1 { buf[(x, y)].set_char(' ').set_style(base); } }
    put(buf, r.x + 2, r.y, " Keys ", base.add_modifier(Modifier::BOLD));
    for (i, (k, d)) in KEYS.iter().enumerate() {
        let y = r.y + 1 + i as u16;
        if y >= y1 { break; }
        put(buf, r.x + 2, y, k, base.add_modifier(Modifier::BOLD));
        put(buf, r.x + 18, y, &fit(d, (w as usize).saturating_sub(20)), Style::default().fg(c.grey).bg(c.bg));
    }
}

fn draw_panel(buf: &mut Buffer, r: Rect, panel: &Panel, app: &mut App, c: Colors) {
    let center = |buf: &mut Buffer, y: u16, s: &str, st: Style| {
        let s = fit(s, r.width as usize);
        put(buf, r.x + (r.width - width(&s) as u16) / 2, y, &s, st);
    };
    let base = Style::default().fg(c.fg).bg(c.bg);
    match panel {
        Panel::Player { view, skin, cape, slim, spin, .. } => {
            let Some(img) = app.image(skin) else { center(buf, r.y + r.height / 2, "loading…", base.fg(c.grey)); return };
            let cape_img = cape.as_ref().and_then(|s| app.image(s));
            // like the window: every preview starts head-on each time it appears; turning ones then turn at `spin` rad/s
            let t = crate::app::clock() as f32;
            let (yaw, pitch) = {
                let mut seen = SEEN.lock().unwrap();
                let e = seen.entry(view.clone()).or_insert((t, t));
                let fresh = t - e.1 > 0.25;
                if fresh { e.0 = t; }
                e.1 = t;
                if *spin > 0.0 { (((t - e.0) * spin) % std::f32::consts::TAU, 0.0) } else {
                    // the still one turns by dragging (see `run`)
                    *DRAGGABLE.lock().unwrap() = Some((r, view.clone()));
                    let mut views = VIEWS.lock().unwrap();
                    let v = views.entry(view.clone()).or_insert((0.0, 0.0));
                    if fresh { *v = (0.0, 0.0); }
                    *v
                }
            };
            // two pixels per cell (▀): about square in a terminal; drawn sharp (whole texture pixels, no blur)
            let pic = skin3d::render_sharp(&img, cape_img.as_deref(), *slim, yaw, pitch, r.width as usize, r.height as usize * 2);
            cells(buf, r, &pic, c.bg);
        }
        Panel::Flat(src) => {
            let Some(img) = app.image(src) else { return };
            pixels(buf, r, &[(*img).clone()], c.bg);
        }
        Panel::Code { code, error } => {
            let mut y = r.y + r.height / 3;
            if let Some((code, uri)) = code {
                for l in ["Enter this code at", uri.as_str()] { center(buf, y, l, base); y += 1; }
                y += 1;
                let spaced: String = code.chars().map(|ch| format!("{ch} ")).collect();
                center(buf, y, spaced.trim_end(), base.add_modifier(Modifier::BOLD));
                y += 2;
            }
            if let Some(e) = error {
                for chunk in e.chars().collect::<Vec<_>>().chunks(r.width.max(1) as usize) {
                    if y >= r.y + r.height { break; }
                    center(buf, y, &chunk.iter().collect::<String>(), base);
                    y += 1;
                }
            }
        }
    }
}

// ---- pixel art

// the still preview's turn (yaw, pitch) by view, and where it was last drawn (for the mouse)
static VIEWS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (f32, f32)>>> = std::sync::LazyLock::new(Default::default);
static DRAGGABLE: std::sync::Mutex<Option<(Rect, String)>> = std::sync::Mutex::new(None);

// when each preview appeared and was last drawn (yaw starts at 0 when it appears)
static SEEN: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (f32, f32)>>> = std::sync::LazyLock::new(Default::default);

/// an image exactly the size of `r` (height × 2): ▀ cells, pixels blended over the background by their alpha
fn cells(buf: &mut Buffer, r: Rect, img: &Img, bg: Color) {
    let Color::Rgb(br, bgg, bb) = bg else { return };
    let at = |x: usize, y: usize| -> Option<Color> {
        let p = img.get(x, y);
        if p[3] == 0 { return None; }
        let a = p[3] as f32 / 255.0;
        let m = |c: u8, b: u8| (c as f32 * a + b as f32 * (1.0 - a)).round() as u8;
        Some(Color::Rgb(m(p[0], br), m(p[1], bgg), m(p[2], bb)))
    };
    for cy in 0..r.height as usize {
        for x in 0..(r.width as usize).min(img.w) {
            let (t, b) = (at(x, cy * 2), if cy * 2 + 1 < img.h { at(x, cy * 2 + 1) } else { None });
            if t.is_none() && b.is_none() { continue; }
            buf[(r.x + x as u16, r.y + cy as u16)].set_char('▀').set_fg(t.unwrap_or(bg)).set_bg(b.unwrap_or(bg));
        }
    }
}

fn px(img: &Img, x: usize, y: usize) -> [u8; 4] {
    if x >= img.w || y >= img.h { return [0; 4]; }
    let i = (y * img.w + x) * 4;
    [img.px[i], img.px[i + 1], img.px[i + 2], img.px[i + 3]]
}




/// images side by side, as big as fit (whole-number scale), centered; two pixels per cell with ▀
fn pixels(buf: &mut Buffer, r: Rect, imgs: &[Img], bg: Color) {
    if imgs.is_empty() || r.width == 0 || r.height == 0 { return; }
    let gap = 2usize;
    let total_w: usize = imgs.iter().map(|i| i.w).sum::<usize>() + gap * (imgs.len() - 1);
    let max_h = imgs.iter().map(|i| i.h).max().unwrap_or(1);
    let mut scale = 1usize;
    while (total_w * (scale + 1)) as u16 <= r.width && (max_h * (scale + 1)).div_ceil(2) as u16 <= r.height { scale += 1; }
    if total_w as u16 > r.width || max_h.div_ceil(2) as u16 > r.height {
        // too small even at 1:1: skip it rather than draw a cut-off player
        return;
    }
    let cells_w = (total_w * scale) as u16;
    let cells_h = (max_h * scale).div_ceil(2) as u16;
    let ox = r.x + (r.width - cells_w) / 2;
    let oy = r.y + (r.height - cells_h) / 2;
    let mut x_at = 0usize;
    for img in imgs {
        let (w, h) = (img.w * scale, img.h * scale);
        let top = (max_h * scale - h) / 2;   // smaller images centered vertically
        let color = |x: usize, y: usize| -> Option<Color> {
            if y < top || y - top >= h { return None; }
            let p = px(img, x / scale, (y - top) / scale);
            (p[3] >= 128).then(|| Color::Rgb(p[0], p[1], p[2]))
        };
        for cy in 0..cells_h as usize {
            for x in 0..w {
                let (t, b) = (color(x, cy * 2), color(x, cy * 2 + 1));
                if t.is_none() && b.is_none() { continue; }
                let cell = &mut buf[(ox + (x_at + x) as u16, oy + cy as u16)];
                cell.set_char('▀').set_fg(t.unwrap_or(bg)).set_bg(b.unwrap_or(bg));
            }
        }
        x_at += w + gap * scale;
    }
}
