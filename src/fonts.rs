// The UI font: "Terminal" (JetBrains Mono, built in so it looks the same everywhere) or one of the fonts
// installed on this computer. Each choice gives egui two families: "ui" (regular) and "ui-b" (bold).
use eframe::egui::{self, FontData, FontDefinitions, FontFamily};
use std::sync::{Arc, OnceLock};

static REGULAR: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Regular.ttf");
static BOLD: &[u8] = include_bytes!("../assets/fonts/JetBrainsMono-Bold.ttf");

// families: installed fonts to look for, in order; none found (or none listed) = the built-in JetBrains Mono
pub struct FontOption { pub id: &'static str, pub label: &'static str, families: &'static [&'static str], always: bool }

// monospace first, since the menus are laid out in character cells
pub const OPTIONS: &[FontOption] = &[
    FontOption { id: "terminal", label: "Terminal", families: &["JetBrainsMono Nerd Font Mono", "JetBrainsMono NFM"], always: true },
    FontOption { id: "jetbrains", label: "JetBrains Mono", families: &[], always: true },
    FontOption { id: "jetbrains-nl", label: "JetBrains Mono NL", families: &["JetBrains Mono NL", "JetBrainsMonoNL Nerd Font Mono"], always: false },
    FontOption { id: "dejavu-mono", label: "DejaVu Mono", families: &["DejaVu Sans Mono"], always: false },
    FontOption { id: "liberation-mono", label: "Liberation Mono", families: &["Liberation Mono"], always: false },
    FontOption { id: "noto-mono", label: "Noto Mono", families: &["Noto Sans Mono"], always: false },
    FontOption { id: "courier", label: "Courier", families: &["Nimbus Mono PS", "Courier 10 Pitch", "Courier New"], always: false },
    FontOption { id: "consolas", label: "Consolas", families: &["Consolas"], always: false },
    FontOption { id: "typewriter", label: "Typewriter", families: &["Latin Modern Mono"], always: false },
    FontOption { id: "system", label: "System", families: &["Segoe UI", "Cantarell", "DejaVu Sans"], always: false },
    FontOption { id: "inter", label: "Inter", families: &["Inter"], always: false },
    FontOption { id: "google-sans", label: "Google Sans", families: &["Google Sans Flex"], always: false },
    FontOption { id: "open-sans", label: "Open Sans", families: &["Open Sans"], always: false },
    FontOption { id: "cantarell", label: "Cantarell", families: &["Cantarell"], always: false },
    FontOption { id: "quicksand", label: "Quicksand", families: &["Quicksand"], always: false },
    FontOption { id: "gothic", label: "Gothic", families: &["URW Gothic", "Century Gothic"], always: false },
    FontOption { id: "times", label: "Times", families: &["Liberation Serif", "Nimbus Roman", "Times New Roman"], always: false },
    FontOption { id: "palatino", label: "Palatino", families: &["P052", "Palatino Linotype"], always: false },
    FontOption { id: "century", label: "Century", families: &["C059", "Century Schoolbook"], always: false },
    FontOption { id: "bookman", label: "Bookman", families: &["URW Bookman", "Bookman Old Style"], always: false },
    FontOption { id: "charter", label: "Charter", families: &["Bitstream Charter"], always: false },
    FontOption { id: "georgia", label: "Georgia", families: &["Georgia"], always: false },
    FontOption { id: "computer-modern", label: "Computer Modern", families: &["Latin Modern Roman"], always: false },
    FontOption { id: "chancery", label: "Chancery", families: &["Z003"], always: false },
];

fn db() -> &'static fontdb::Database {
    static DB: OnceLock<fontdb::Database> = OnceLock::new();
    DB.get_or_init(|| { let mut d = fontdb::Database::new(); d.load_system_fonts(); d })
}

fn find(families: &[&str], weight: u16) -> Option<Vec<u8>> {
    for f in families {
        let q = fontdb::Query { families: &[fontdb::Family::Name(f)], weight: fontdb::Weight(weight), ..Default::default() };
        if let Some(id) = db().query(&q) {
            // the query falls back to other weights / names: make sure the family really is this one
            let ok = db().face(id).is_some_and(|fi| fi.families.iter().any(|(n, _)| n.eq_ignore_ascii_case(f)));
            if ok { if let Some(d) = db().with_face_data(id, |data, _| data.to_vec()) { return Some(d); } }
        }
    }
    None
}

/// the options this computer can show (Terminal always)
pub fn available() -> Vec<&'static FontOption> {
    static A: OnceLock<Vec<&'static FontOption>> = OnceLock::new();
    A.get_or_init(|| OPTIONS.iter().filter(|o| o.always || find(o.families, 400).is_some()).collect()).clone()
}

pub fn label(id: &str) -> &'static str { OPTIONS.iter().find(|o| o.id == id).map(|o| o.label).unwrap_or("Terminal") }

pub fn definitions(id: &str) -> FontDefinitions {
    let opt = OPTIONS.iter().find(|o| o.id == id).unwrap_or(&OPTIONS[0]);
    let (reg, bold) = if opt.families.is_empty() { (None, None) } else {
        let r = find(opt.families, 400);
        let b = find(opt.families, 700).or_else(|| r.clone());
        (r, b)
    };
    let mut d = FontDefinitions::default();   // egui's own fonts stay as a fallback for symbols
    let fallback: Vec<String> = d.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    d.font_data.insert("jbm".into(), Arc::new(FontData::from_owned(autohinted(REGULAR.to_vec())).tweak(tweak())));
    d.font_data.insert("jbm-b".into(), Arc::new(FontData::from_owned(autohinted(BOLD.to_vec())).tweak(tweak())));
    let mut fam = |name: &str, chosen: Option<Vec<u8>>, base: &str| {
        // the same fonts, in the same order, for the FreeType glyph renderer (src/ftraster.rs)
        let base_bytes: &'static [u8] = if base == "jbm" { REGULAR } else { BOLD };
        crate::ftraster::set_family(name, chosen.iter().map(|b| Arc::new(b.clone())).chain([Arc::new(base_bytes.to_vec())]).collect());
        let mut list = vec![];
        if let Some(bytes) = chosen { d.font_data.insert(format!("{name}-chosen"), Arc::new(FontData::from_owned(autohinted(bytes)).tweak(tweak()))); list.push(format!("{name}-chosen")); }
        list.push(base.to_string());
        list.extend(fallback.iter().cloned());
        d.families.insert(FontFamily::Name(name.into()), list);
    };
    fam("ui", reg, "jbm");
    fam("ui-b", bold, "jbm-b");
    d
}

// Chromium (FreeType, "hintslight") ignores a font's own TrueType hinting and uses the auto-hinter.
// skrifa does the same for a font without instructions, so hide them: rename the fpgm / prep / cvt tables in the
// font's table directory (a single font file, or every font of a collection). RIP_AUTOHINT=1 turns it on, for comparing.
fn autohinted(mut f: Vec<u8>) -> Vec<u8> {
    if !std::env::var("RIP_AUTOHINT").is_ok_and(|v| v == "1") { return f; }   // off: measured worse than the font's own hinting
    let be32 = |f: &[u8], at: usize| f.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let heads: Vec<usize> = if f.starts_with(b"ttcf") {
        let n = be32(&f, 8).unwrap_or(0);
        (0..n).filter_map(|i| be32(&f, 12 + 4 * i)).collect()
    } else { vec![0] };
    for h in heads {
        let n = f.get(h + 4..h + 6).map(|b| u16::from_be_bytes([b[0], b[1]]) as usize).unwrap_or(0);
        for i in 0..n {
            let at = h + 12 + 16 * i;
            if let Some(tag) = f.get_mut(at..at + 4) {
                if tag == b"fpgm" || tag == b"prep" || tag == b"cvt " { tag[0] = b'_'; }
            }
        }
    }
    f
}

// Hinted like Chromium on Linux (FreeType "hintslight"): glyphs snapped to the pixel grid vertically only.
// RIP_HINT="light,symmetric,linear" (each 0/1) overrides it for comparing.
const Y_OFFSET: f32 = 0.0;
fn tweak() -> egui::epaint::text::FontTweak {
    let (light, symmetric, linear) = std::env::var("RIP_HINT").ok().and_then(|v| {
        let b: Vec<bool> = v.split(',').map(|x| x == "1").collect();
        (b.len() == 3).then(|| (b[0], b[1], b[2]))
    }).unwrap_or((true, false, true));
    egui::epaint::text::FontTweak {
        hinting_target: egui::epaint::text::HintingTarget::Smooth(egui::epaint::text::SmoothHinting {
            light, symmetric_rendering: symmetric, preserve_linear_metrics: linear }),
        y_offset: std::env::var("RIP_YOFF").ok().and_then(|v| v.parse().ok()).unwrap_or(Y_OFFSET),
        ..Default::default()
    }
}

pub fn ui(size: f32) -> egui::FontId { egui::FontId::new(size, FontFamily::Name("ui".into())) }
pub fn bold(size: f32) -> egui::FontId { egui::FontId::new(size, FontFamily::Name("ui-b".into())) }
