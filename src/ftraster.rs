// Text drawn the way Chromium draws it on Linux, so rip's text looks like the Electron version's, pixel for pixel:
// glyphs rendered by FreeType (grayscale, "slight" hinting: snapped to the pixel grid vertically only), placed at
// their exact (linear) advances in quarter-pixel steps, on a baseline found the way CSS finds it in a line box.
//
// `draw` / `width` do all of rip's own text. egui's text (the text field) still uses egui's layout, so for that
// `rasterizer()` lends egui the same FreeType glyph shapes. Characters the fonts lack (emoji, symbols) fall back
// to egui's fonts.
//
// RIP_FT=light|light-auto|normal|none picks the FreeType load mode, RIP_FT_GAMMA the coverage curve (for comparing).
use eframe::egui::{
    self, Align2, Color32, Pos2, Rect,
    epaint::text::{FontFamily, FontId, FontPriority, GlyphBitmap, GlyphRasterizer, GlyphRasterizerRequest, RasterizedGlyph},
};
use freetype as ft;
use std::{collections::HashMap, rc::Rc, sync::{atomic::{AtomicU64, Ordering}, Arc, Mutex, OnceLock, RwLock}};

// family name ("ui", "ui-b") -> its fonts in order: (id, file bytes)
type Chain = Vec<(u64, Arc<Vec<u8>>)>;
static FAMILIES: OnceLock<RwLock<HashMap<String, Chain>>> = OnceLock::new();
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn families() -> &'static RwLock<HashMap<String, Chain>> { FAMILIES.get_or_init(Default::default) }

/// The fonts of a family, first to last; the font settings call this whenever the chosen font changes.
pub fn set_family(name: &str, fonts: Vec<Arc<Vec<u8>>>) {
    let chain = fonts.into_iter().map(|b| (NEXT_ID.fetch_add(1, Ordering::Relaxed), b)).collect();
    families().write().unwrap().insert(name.to_string(), chain);
    if let Some(st) = FT.lock().unwrap().as_mut() { st.lookup.clear(); }
}

const ATLAS: usize = 1024;

#[derive(Clone, Copy)]
struct Glyph {
    advance: f32,           // linear advance, px
    uv: Option<(usize, usize, usize, usize)>,   // place in the atlas (x, y, w, h); None = nothing to draw
    left: i32, top: i32,    // bitmap offset from the pen position (FreeType's bitmap_left / bitmap_top)
}

#[derive(Clone, Copy)]
struct Metrics { ascent: f32, descent: f32 }   // rounded, as Blink rounds them

struct Ft {
    lib: ft::Library,
    faces: HashMap<u64, Option<ft::Face>>,
    glyphs: HashMap<(u64, u32, u32, u8), Glyph>,      // (font, glyph index, size × 64, quarter-pixel bin)
    lookup: HashMap<(String, char), Option<(u64, u32)>>,   // which font of a family has a character
    atlas: egui::ColorImage,
    shelf: (usize, usize, usize),   // next free x, y, and the current shelf's height
    pending: Vec<(usize, usize, egui::ColorImage)>,   // glyphs not yet uploaded
    texture: Option<egui::TextureHandle>,
}
// FreeType objects are only ever touched with the mutex held
unsafe impl Send for Ft {}
static FT: Mutex<Option<Ft>> = Mutex::new(None);

fn with_ft<R>(f: impl FnOnce(&mut Ft) -> R) -> Option<R> {
    let mut guard = FT.lock().unwrap();
    if guard.is_none() {
        *guard = Some(Ft {
            lib: ft::Library::init().ok()?, faces: HashMap::new(), glyphs: HashMap::new(), lookup: HashMap::new(),
            atlas: egui::ColorImage::filled([ATLAS, ATLAS], Color32::TRANSPARENT), shelf: (0, 0, 0), pending: vec![], texture: None,
        });
    }
    guard.as_mut().map(f)
}

fn load_flags() -> ft::face::LoadFlag {
    use ft::face::LoadFlag as L;
    static MODE: OnceLock<String> = OnceLock::new();
    match MODE.get_or_init(|| std::env::var("RIP_FT").unwrap_or_else(|_| "light".into())).as_str() {
        "light-auto" => L::TARGET_LIGHT | L::FORCE_AUTOHINT | L::NO_BITMAP,
        "normal" => L::TARGET_NORMAL | L::NO_BITMAP,
        "none" => L::NO_HINTING | L::NO_BITMAP,
        _ => L::TARGET_LIGHT | L::NO_BITMAP,
    }
}

// coverage -> alpha (Skia adjusts glyph masks a little; tuned against the Electron version)
fn coverage_lut() -> &'static [u8; 256] {
    static LUT: OnceLock<[u8; 256]> = OnceLock::new();
    LUT.get_or_init(|| {
        let g: f32 = std::env::var("RIP_FT_GAMMA").ok().and_then(|v| v.parse().ok()).unwrap_or(GAMMA);
        std::array::from_fn(|i| ((i as f32 / 255.0).powf(g) * 255.0).round() as u8)
    })
}
const GAMMA: f32 = 0.83;   // Skia lifts the mid-tones of light text on dark: fitted to the Electron window

impl Ft {
    fn face(&mut self, id: u64, bytes: &Arc<Vec<u8>>) -> Option<&ft::Face> {
        if !self.faces.contains_key(&id) {
            let face = self.lib.new_memory_face(Rc::new(bytes.to_vec()), 0).ok();
            self.faces.insert(id, face);
        }
        self.faces.get(&id).and_then(|f| f.as_ref())
    }

    /// the font of `family` that has `c`, and the glyph's index in it
    fn find(&mut self, family: &str, c: char) -> Option<(u64, u32)> {
        if let Some(hit) = self.lookup.get(&(family.to_string(), c)) { return *hit; }
        let chain = families().read().unwrap().get(family).cloned().unwrap_or_default();
        let mut hit = None;
        for (id, bytes) in &chain {
            if let Some(i) = self.face(*id, bytes).and_then(|f| f.get_char_index(c as usize)) { hit = Some((*id, i)); break; }
        }
        self.lookup.insert((family.to_string(), c), hit);
        hit
    }

    fn metrics(&mut self, family: &str, size: f32) -> Option<Metrics> {
        let chain = families().read().unwrap().get(family).cloned()?;
        let (id, bytes) = chain.first()?;
        let face = self.face(*id, bytes)?;
        let upem = face.em_size() as f32;
        Some(Metrics { ascent: (face.ascender() as f32 * size / upem).round(), descent: (-(face.descender() as f32) * size / upem).round() })
    }

    fn glyph(&mut self, id: u64, index: u32, size: f32, bin: u8) -> Option<Glyph> {
        let key = (id, index, (size * 64.0).round() as u32, bin);
        if let Some(g) = self.glyphs.get(&key) { return Some(*g); }
        let face = self.faces.get(&id)?.as_ref()?;
        face.set_char_size(0, (size * 64.0).round() as isize, 72, 72).ok()?;
        let mut m = ft::Matrix { xx: 0x10000, xy: 0, yx: 0, yy: 0x10000 };
        let mut d = ft::Vector { x: bin as ft::ffi::FT_Pos * 16, y: 0 };   // 26.6: a quarter pixel = 16
        face.set_transform(&mut m, &mut d);
        let loaded = face.load_glyph(index, load_flags()).is_ok();
        let mut z = ft::Vector { x: 0, y: 0 };
        if !loaded { face.set_transform(&mut m, &mut z); return None; }
        let slot = face.glyph();
        let ok = slot.render_glyph(ft::RenderMode::Normal).is_ok();
        face.set_transform(&mut m, &mut z);
        if !ok { return None; }
        // the unhinted advance in HarfBuzz's 1/64 px units, as Chromium lays text out
        let advance = (slot.linear_hori_advance() as f32 / 65536.0 * 64.0).round() / 64.0;
        let bm = slot.bitmap();
        let (w, h, pitch) = (bm.width().max(0) as usize, bm.rows().max(0) as usize, bm.pitch());
        let mut g = Glyph { advance, uv: None, left: slot.bitmap_left(), top: slot.bitmap_top() };
        if w > 0 && h > 0 {
            let lut = coverage_lut();
            let buf = bm.buffer();
            let mut px = Vec::with_capacity(w * h);
            for y in 0..h {
                let row = if pitch >= 0 { y * pitch as usize } else { (h - 1 - y) * (-pitch) as usize };
                for x in 0..w { let a = lut[buf[row + x] as usize]; px.push(Color32::from_rgba_premultiplied(a, a, a, a)); }
            }
            let img = egui::ColorImage::new([w, h], px);
            // shelf packing, 1 px apart; a full atlas starts over (the texture is re-sent)
            if self.shelf.0 + w + 1 > ATLAS { self.shelf = (0, self.shelf.1 + self.shelf.2 + 1, 0); }
            if self.shelf.1 + h + 1 > ATLAS {
                self.glyphs.clear();
                self.atlas = egui::ColorImage::filled([ATLAS, ATLAS], Color32::TRANSPARENT);
                self.shelf = (0, 0, 0);
                self.pending.clear();
                self.texture = None;
            }
            let (x, y) = (self.shelf.0, self.shelf.1);
            for yy in 0..h { for xx in 0..w { self.atlas[(x + xx, y + yy)] = img[(xx, yy)]; } }
            self.shelf = (x + w + 1, y, self.shelf.2.max(h));
            self.pending.push((x, y, img));
            g.uv = Some((x, y, w, h));
        }
        self.glyphs.insert(key, g);
        Some(g)
    }

    fn texture(&mut self, ctx: &egui::Context) -> egui::TextureId {
        let opts = egui::TextureOptions::NEAREST;
        match &mut self.texture {
            None => {
                self.texture = Some(ctx.load_texture("rip-text", self.atlas.clone(), opts));
                self.pending.clear();
            }
            Some(t) => for (x, y, img) in self.pending.drain(..) { t.set_partial([x, y], img, opts); },
        }
        self.texture.as_ref().unwrap().id()
    }
}

fn family_name(font: &FontId) -> Option<&str> {
    match &font.family { FontFamily::Name(n) => Some(n.as_ref()), _ => None }
}

// one piece of a string: drawn by FreeType (font id, glyph index) or left to egui
enum Piece { Ft(u64, u32), Egui(char) }

fn pieces(st: &mut Ft, family: &str, text: &str) -> Vec<Piece> {
    text.chars().map(|c| match st.find(family, c) { Some((id, i)) => Piece::Ft(id, i), None => Piece::Egui(c) }).collect()
}

fn egui_width(ctx: &egui::Context, c: char, font: &FontId) -> f32 {
    ctx.fonts_mut(|f| f.layout_no_wrap(c.to_string(), font.clone(), Color32::WHITE).size().x)
}

/// how wide `text` is, like the browser measures it
pub fn width(ctx: &egui::Context, text: &str, font: &FontId) -> f32 {
    let Some(family) = family_name(font) else { return ctx.fonts_mut(|f| f.layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x) };
    let size = font.size * ctx.pixels_per_point();
    let ps = with_ft(|st| {
        let ps = pieces(st, family, text);
        ps.into_iter().map(|p| match p {
            Piece::Ft(id, i) => Err(st.glyph(id, i, size, 0).map(|g| g.advance).unwrap_or(0.0)),
            Piece::Egui(c) => Ok(c),
        }).collect::<Vec<_>>()
    }).unwrap_or_default();
    let px: f32 = ps.iter().map(|p| match p { Err(w) => *w, Ok(c) => egui_width(ctx, *c, font) * ctx.pixels_per_point() }).sum();
    px / ctx.pixels_per_point()
}

/// The line box height CSS gives this size in rip (20 px for the 14.67 px text, 40 for the 29 px code).
pub fn line_height(size: f32) -> f32 { (size * 20.0 / 14.67).round() }

/// Draw `text` like `Painter::text`: `pos` is the anchor, `align` says which point of the text's line box it is.
/// Returns the line box.
pub fn draw(p: &egui::Painter, pos: Pos2, align: Align2, text: &str, font: &FontId, color: Color32) -> Rect {
    let ctx = p.ctx();
    let ppp = ctx.pixels_per_point();
    let w = width(ctx, text, font);
    let lh = line_height(font.size);
    let rect = align.anchor_size(pos, egui::vec2(w, lh));
    let Some(family) = family_name(font) else {
        p.text(pos, align, text, font.clone(), color);
        return rect;
    };
    let size = font.size * ppp;
    // characters our fonts lack are measured by egui first: egui may call back into the FreeType lock
    let chars: Vec<char> = text.chars().collect();
    let found: Vec<bool> = with_ft(|st| chars.iter().map(|c| st.find(family, *c).is_some()).collect()).unwrap_or_default();
    let egui_w: Vec<f32> = chars.iter().zip(&found).map(|(c, f)| if *f { 0.0 } else { egui_width(ctx, *c, font) * ppp }).collect();
    let mut egui_bits: Vec<(f32, char)> = vec![];
    let mesh = with_ft(|st| {
        let m = st.metrics(family, size).unwrap_or(Metrics { ascent: size.round(), descent: (size * 0.25).round() });
        // CSS: the text's ascent + descent centered in the line box (half the leading above), baseline on a whole pixel
        let lh_px = lh * ppp;
        let baseline = (rect.top() * ppp + ((lh_px - (m.ascent + m.descent)) / 2.0).floor() + m.ascent).round();
        let ps = pieces(st, family, text);
        let mut pen = rect.left() * ppp;
        let mut quads = vec![];
        for (k, piece) in ps.into_iter().enumerate() {
            match piece {
                Piece::Ft(id, i) => {
                    // the pen position in quarter pixels: whole pixels place the bitmap, the rest picks its rendering
                    let q = (pen * 4.0).round() as i64;
                    let (whole, bin) = (q.div_euclid(4), q.rem_euclid(4) as u8);
                    let Some(g) = st.glyph(id, i, size, bin) else { continue };
                    if let Some((x, y, gw, gh)) = g.uv {
                        let at = Pos2::new((whole as i32 + g.left) as f32, baseline - g.top as f32) / ppp;
                        let r = Rect::from_min_size(at, egui::vec2(gw as f32, gh as f32) / ppp);
                        let uv = Rect::from_min_size(Pos2::new(x as f32, y as f32) / ATLAS as f32, egui::vec2(gw as f32, gh as f32) / ATLAS as f32);
                        quads.push((r, uv));
                    }
                    pen += g.advance;
                }
                Piece::Egui(c) => {
                    egui_bits.push((pen / ppp, c));
                    pen += egui_w.get(k).copied().unwrap_or(0.0);
                }
            }
        }
        let tex = st.texture(ctx);
        let mut mesh = egui::Mesh::with_texture(tex);
        for (r, uv) in quads { mesh.add_rect_with_uv(r, uv, color); }
        mesh
    });
    if let Some(mesh) = mesh { p.add(egui::Shape::mesh(mesh)); }
    for (x, c) in egui_bits {
        p.text(Pos2::new(x, rect.center().y), Align2::LEFT_CENTER, c.to_string(), font.clone(), color);
    }
    rect
}

// ---- for egui's own text (the text field): the same glyph shapes, at whole-pixel positions
fn rasterize(req: &GlyphRasterizerRequest<'_>) -> Option<RasterizedGlyph> {
    let FontFamily::Name(name) = req.family else { return None };
    let mut chars = req.cluster.chars();
    let c = chars.next()?;
    if chars.next().is_some() { return None; }
    with_ft(|st| {
        let (id, i) = st.find(name, c)?;
        let g = st.glyph(id, i, req.font_size_px, 0)?;
        let (image, offset_px) = match g.uv {
            Some((x, y, w, h)) => (st.atlas.region_by_pixels([x, y], [w, h]), egui::vec2(g.left as f32, -g.top as f32)),
            None => (egui::ColorImage::new([1, 1], vec![Color32::TRANSPARENT]), egui::Vec2::ZERO),
        };
        Some(RasterizedGlyph { bitmap: GlyphBitmap { image, offset_px, is_color: false }, advance_px: g.advance })
    }).flatten()
}

pub fn rasterizer() -> GlyphRasterizer {
    GlyphRasterizer::new("rip::freetype", rasterize).with_priority(FontPriority::Highest)
}

#[cfg(test)]
mod tests {
    #[test]
    fn advance() {
        crate::fonts::definitions("terminal");
        let (id, i) = super::with_ft(|st| st.find("ui", '0')).flatten().unwrap();
        for bin in 0..4 {
            let g = super::with_ft(|st| st.glyph(id, i, 14.67, bin)).flatten().unwrap();
            eprintln!("bin {bin}: advance {} left {} top {} uv {:?}", g.advance, g.left, g.top, g.uv);
            if let (Some((x, y, w, h)), Ok(dir)) = (g.uv, std::env::var("RIP_DUMP")) {
                let px: Vec<u8> = super::with_ft(|st| (0..h).flat_map(|yy| (0..w).map(move |xx| (xx, yy))).map(|(xx, yy)| st.atlas[(x + xx, y + yy)].a()).collect()).unwrap();
                let mut f = format!("P5\n{w} {h}\n255\n").into_bytes(); f.extend(px);
                std::fs::write(format!("{dir}/zero_{bin}_{}_{}.pgm", g.left, g.top), f).unwrap();
            }
        }
    }
}
