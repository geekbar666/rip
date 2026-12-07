// The launcher: its menu tree (a port of App.jsx), what the menu items do, and the work done in the background
// (version lists, sign-in, downloading and starting the game, file pickers).
use crate::auth::{self, Account};
use crate::img::{self, Img};
use crate::skin3d::{self, SkinGl};
use crate::store::{self, Instance, State};
use crate::tui::{self, Colors, Node, Tui};
use crate::{fonts, mc, picker};
use eframe::egui::{self, Align2, Color32, Pos2, Rect, Sense};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

const LOADERS: [&str; 5] = ["Vanilla", "Fabric", "Quilt", "Forge", "NeoForge"];
const FALLBACK_VERSIONS: [&str; 10] = ["1.21.4", "1.21.1", "1.20.6", "1.20.4", "1.20.1", "1.19.4", "1.18.2", "1.16.5", "1.12.2", "1.8.9"];
const DEFAULT_PLAYER: &str = "4200000000";
const TEXT_GAMMA: f32 = 1.0;
const TEXT_HINTING: bool = true;

#[derive(Clone, Debug, PartialEq)]
pub enum Target { Draft, Inst(String) }
#[derive(Clone, Debug)]
pub enum Field { Name, Version, Loader, LoaderVersion, CapesMod }

#[derive(Clone, Debug)]
pub enum Msg {
    Play,
    SelectInstance(String), SelectSkin(String),
    Inst(Target, Field, String),
    CreateInstance, OpenFolder(String), DeleteInstance(String),
    SkinDraftName(String), PickSkin, SkinDraftModel(String), AddSkin,
    SkinModel(String, String), SkinCape(String, String), DeleteSkin(String), SkinTemplate,
    CapeDraftName(String), PickCape, AddCape, DeleteCape(String), CapeTemplate, UploadCape(String),
    Font(String), Bg(String), Fg(String), ResetStyle,
    Memory(String), JavaPath(String), JvmArgs(String), Width(String), Height(String),
    SwitchAccount(String), LoginMicrosoft, Offline(String), SignOut,
}

/// what sits under a list in its column
#[derive(Clone)]
pub enum Panel {
    /// the 3D player: `view` names its turn state; skin / cape are image sources (see App::image)
    Player { view: String, skin: String, cape: Option<String>, slim: bool, big: bool, spin: f32 },
    Flat(String),
    Code { code: Option<(String, String)>, error: Option<String> },
}

enum Ev {
    Versions(Vec<String>),
    LoaderGames(HashMap<String, Vec<String>>),
    LoaderVers(String, Vec<String>, String),
    Progress(String),
    Running(String),
    Failed(String),
    Exited(Option<i32>),
    DeviceCode(String, String),
    LoggedIn(Result<String, String>),
    Picked(&'static str, Option<(String, PathBuf)>),
    Image(String, Option<Img>),
    Say(String),
    LookSet(Result<Vec<&'static str>, String>),
}

#[derive(PartialEq)]
enum Game { Idle, Starting, Running }

struct SkinDraft { name: String, file: Option<(String, PathBuf)>, model: String }
struct CapeDraft { name: String, file: Option<(String, PathBuf)> }

pub struct App {
    st: State,
    tui: Tui,
    msg: String,
    msg_until: f64,
    draft: Instance,
    versions: Vec<String>,
    loader_games: Option<HashMap<String, Vec<String>>>,
    loader_vers: HashMap<String, (Vec<String>, String)>,
    asked: HashSet<String>,
    game: Game,
    skin_draft: SkinDraft,
    cape_draft: CapeDraft,
    offline_name: String,
    accounts: Vec<Account>,
    active: Option<String>,
    device: Option<(String, String)>,
    login_err: Option<String>,
    logging_in: bool,
    tx: Sender<Ev>,
    rx: Receiver<Ev>,
    wake: Wake,   // redraw: background work finished
    gl: Option<Arc<Mutex<SkinGl>>>,
    images: HashMap<String, Arc<Img>>,
    fetching: HashSet<String>,
    flat: HashMap<String, egui::TextureHandle>,
    views: HashMap<String, (f32, f32)>,
    spins: HashMap<String, (f32, u64)>,   // previews: (shown since, frame last drawn in)
    applied_font: String,
    script: std::collections::VecDeque<String>,
}

/// refresh the token if needed, then put skin + cape on the account (one at a time: picks in a row land in order)
fn put_look(acct: &Account, (file, variant, cape): (PathBuf, String, auth::CapeWant)) -> Result<Vec<&'static str>, String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let png = std::fs::read(&file).map_err(|e| format!("Couldn't read {}: {e}", file.display()))?;
    let a = auth::active().filter(|a| a.id == acct.id).unwrap_or_else(|| acct.clone());
    let a = auth::refresh(&a)?;
    let (a, done) = auth::apply_look(&a, Some((&png, &variant)), Some(cape))?;
    auth::save(a);
    Ok(done)
}

pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// seconds since rip started (message timeouts)
pub fn clock() -> f64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64()
}

fn blank_draft() -> Instance { Instance { id: String::new(), name: String::new(), version: "1.21.4".into(), loader: "Fabric".into(), loader_version: String::new(), capes_mod: true } }
fn gb(mb: u32) -> String { format!("{mb} MB ({:.1} GB)", mb as f32 / 1024.0) }
fn model_of(m: &str) -> &'static str { if m == "classic" { "classic" } else { "slim" } }

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let ctx = cc.egui_ctx.clone();
        let gl = cc.gl.as_ref().and_then(|gl| match SkinGl::new(gl) {
            Ok(g) => Some(Arc::new(Mutex::new(g))),
            Err(e) => { eprintln!("player preview off: {e}"); None }
        });
        // text like the Electron version's: egui's dark-mode default makes glyph edges heavier (alpha = 2c - c²);
        // RIP_TEXT="gamma,hint" overrides for comparing
        let (gamma, hint) = std::env::var("RIP_TEXT").ok().and_then(|v| {
            let (g, h) = v.split_once(',')?;
            Some((g.parse().ok()?, h == "1"))
        }).unwrap_or((TEXT_GAMMA, TEXT_HINTING));
        cc.egui_ctx.add_glyph_rasterizer(crate::ftraster::rasterizer());   // glyphs drawn like Chromium's
        cc.egui_ctx.all_styles_mut(|s| {
            s.visuals.text_options.color_transfer_function = if gamma == 0.0 { egui::epaint::FontColorTransferFunction::TwoCoverageMinusCoverageSq }
                else { egui::epaint::FontColorTransferFunction::Gamma(gamma) };
            s.visuals.text_options.font_hinting = hint;
        });
        Self::core(Arc::new(move || ctx.request_repaint()), gl)
    }

    /// everything but the window: the terminal front end (src/term.rs) uses this too
    pub fn core(wake: Wake, gl: Option<Arc<Mutex<SkinGl>>>) -> Self {
        let (tx, rx) = channel();
        let st = State::load();
        let (accounts, active) = auth::list();
        let app = Self {
            st, tui: Tui::default(), msg: String::new(), msg_until: 0.0, draft: blank_draft(),
            versions: FALLBACK_VERSIONS.iter().map(|s| s.to_string()).collect(), loader_games: None,
            loader_vers: HashMap::new(), asked: HashSet::new(), game: Game::Idle,
            skin_draft: SkinDraft { name: String::new(), file: None, model: "slim".into() },
            cape_draft: CapeDraft { name: String::new(), file: None },
            offline_name: String::new(), accounts, active, device: None, login_err: None, logging_in: false,
            tx, rx, wake, gl, images: HashMap::new(), fetching: HashSet::new(), flat: HashMap::new(), views: HashMap::new(), spins: HashMap::new(),
            applied_font: String::new(),
            script: std::env::var("RIP_KEYS").unwrap_or_default().split_whitespace().map(str::to_string).collect(),
        };
        // every release Mojang lists (newest first), and which loader supports what
        app.spawn(|| mc::releases().map(Ev::Versions).unwrap_or(Ev::Say(String::new())));
        app.spawn(|| Ev::LoaderGames(mc::loader_games()));
        app
    }

    /// background results in, loader lists kept up to date, old messages cleared: once per frame
    pub(crate) fn tick(&mut self) {
        while let Ok(e) = self.rx.try_recv() { self.handle(e); }
        self.loader_upkeep();
        if !self.msg.is_empty() && clock() > self.msg_until { self.msg.clear(); }
    }
    pub(crate) fn message(&self) -> &str { &self.msg }
    pub(crate) fn theme(&self) -> &store::Theme { &self.st.theme }
    pub(crate) fn nav(&mut self) -> &mut Tui { &mut self.tui }

    fn spawn(&self, f: impl FnOnce() -> Ev + Send + 'static) {
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || { let _ = tx.send(f()); wake(); });
    }
    fn say(&mut self, m: impl Into<String>) {
        self.msg = m.into();
        self.msg_until = clock() + 4.0;
    }
    fn save(&self) { self.st.save(); }
    fn reload_accounts(&mut self) { (self.accounts, self.active) = auth::list(); }
    fn account(&self) -> Option<&Account> { self.accounts.iter().find(|a| Some(&a.id) == self.active.as_ref()) }

    // ---------------------------------------------------------------- loaders

    fn supports(&self, loader: &str, mc: &str) -> bool {
        loader == "Vanilla" || self.loader_games.as_ref().is_none_or(|g| g.get(loader).is_some_and(|l| l.iter().any(|v| v == mc)))
    }
    fn rec_of(&self, loader: &str, mc: &str) -> String {
        self.loader_vers.get(&format!("{loader}@{mc}")).map(|x| x.1.clone()).unwrap_or_default()
    }
    // ask for loader versions as they're needed; a loader picked without a version gets the recommended one
    fn loader_upkeep(&mut self) {
        let wanted: Vec<(String, String)> = self.st.instances.iter().chain(std::iter::once(&self.draft))
            .filter(|d| d.loader != "Vanilla").map(|d| (d.loader.clone(), d.version.clone())).collect();
        for (l, v) in wanted {
            let k = format!("{l}@{v}");
            if !self.asked.insert(k.clone()) { continue; }
            self.spawn(move || match mc::loader_versions(&l, &v) {
                Ok((vs, rec)) => Ev::LoaderVers(k, vs, rec),
                Err(_) => Ev::LoaderVers(k, vec![], String::new()),
            });
        }
        let mut changed = false;
        for i in 0..self.st.instances.len() {
            let d = &self.st.instances[i];
            if d.loader_version.is_empty() && d.loader != "Vanilla" {
                let r = self.rec_of(&d.loader, &d.version);
                if !r.is_empty() { self.st.instances[i].loader_version = r; changed = true; }
            }
        }
        if changed { self.save(); }
        if self.draft.loader_version.is_empty() && self.draft.loader != "Vanilla" {
            self.draft.loader_version = self.rec_of(&self.draft.loader, &self.draft.version);
        }
    }

    // ---------------------------------------------------------------- images

    /// image sources: "file:<path>", "user:<name>" (that player's skin, fetched once), or a built-in cape id
    pub(crate) fn image(&mut self, src: &str) -> Option<Arc<Img>> {
        if let Some(i) = self.images.get(src) { return Some(i.clone()); }
        let img = if let Some(path) = src.strip_prefix("file:") {
            std::fs::read(path).ok().and_then(|b| img::decode(&b).ok())
        } else if let Some(name) = src.strip_prefix("user:") {
            let cache = store::data_dir().join("skins").join(format!("_user_{name}.png"));
            match std::fs::read(&cache).ok().and_then(|b| img::decode(&b).ok()) {
                Some(i) => Some(i),
                None => {
                    if self.fetching.insert(src.to_string()) {
                        let (key, name) = (src.to_string(), name.to_string());
                        self.spawn(move || {
                            let got = crate::net::get_bytes(&format!("https://mc-heads.net/skin/{name}")).ok().and_then(|b| {
                                let i = img::decode(&b).ok()?;
                                let _ = std::fs::create_dir_all(cache.parent().unwrap());
                                let _ = std::fs::write(&cache, &b);
                                Some(i)
                            });
                            Ev::Image(key, got)
                        });
                    }
                    None
                }
            }
        } else if let Some(url) = src.strip_prefix("url:") {
            // a Mojang cape texture (textures.minecraft.net/texture/<hash>): fetched once, kept in capes/
            let cache = store::data_dir().join("capes").join(format!("_mojang_{}.png", url.rsplit('/').next().unwrap_or("x")));
            match std::fs::read(&cache).ok().and_then(|b| img::decode(&b).ok()) {
                Some(i) => Some(i),
                None => {
                    if self.fetching.insert(src.to_string()) {
                        let (key, url) = (src.to_string(), url.replace("http://", "https://"));
                        self.spawn(move || {
                            let got = crate::net::get_bytes(&url).ok().and_then(|b| {
                                let i = img::decode(&b).ok()?;
                                let _ = std::fs::create_dir_all(cache.parent().unwrap());
                                let _ = std::fs::write(&cache, &b);
                                Some(i)
                            });
                            Ev::Image(key, got)
                        });
                    }
                    None
                }
            }
        } else if src == "builtin_black" { Some(img::plain_cape([0, 0, 0, 255])) }
        else if src == "builtin_white" { Some(img::plain_cape([255, 255, 255, 255])) }
        else { None };
        let img = Arc::new(img?);
        self.images.insert(src.to_string(), img.clone());
        Some(img)
    }
    fn skin_src(&self, s: &store::Skin) -> String { format!("file:{}", store::data_dir().join("skins").join(&s.file).display()) }
    /// every cape you can pick: built-in, the ones the Mojang account owns ("mojang:<id>"), then your own
    fn capes(&self) -> Vec<store::Cape> {
        let mojang = self.account().filter(|a| !a.offline).map(|a| a.capes.clone()).unwrap_or_default();
        let mut v = store::builtin_capes();
        v.extend(mojang.iter().filter_map(|c| Some(store::Cape {
            id: format!("mojang:{}", c["id"].as_str()?), name: c["alias"].as_str().unwrap_or("Mojang cape").into(),
            file: String::new(), builtin: true, url: c["url"].as_str().map(str::to_string) })));
        v.extend(self.st.capes.iter().cloned());
        v
    }
    fn cape_src(&self, id: &str) -> Option<String> {
        if id.starts_with("builtin_") { return Some(id.to_string()); }
        if id.starts_with("mojang:") { return self.capes().into_iter().find(|c| c.id == id).and_then(|c| c.url).map(|u| format!("url:{u}")); }
        self.st.capes.iter().find(|c| c.id == id).map(|c| format!("file:{}", store::data_dir().join("capes").join(&c.file).display()))
    }
    fn cape_name(&self, id: &str) -> String { self.capes().into_iter().find(|c| c.id == id).map(|c| c.name).unwrap_or_else(|| "cape".into()) }

    /// the look to put on the Microsoft account: the current skin (file, model) and its cape
    fn look(&self) -> Option<(PathBuf, String, auth::CapeWant)> {
        let s = self.st.current_skin()?;
        let cape = match s.cape.as_deref().and_then(|c| c.strip_prefix("mojang:")) {
            Some(id) => auth::CapeWant::Mojang(id.to_string()),
            None => auth::CapeWant::Hidden,   // no cape, or one of yours (that one comes from MinecraftCapes)
        };
        Some((store::data_dir().join("skins").join(&s.file), model_of(&s.model).to_string(), cape))
    }
    /// put the current skin + cape on the signed-in Minecraft account, in the background
    fn sync_look(&mut self) {
        let Some(acct) = self.account().cloned().filter(|a| !a.offline) else { return };
        let Some(look) = self.look() else { return };
        self.spawn(move || Ev::LookSet(put_look(&acct, look)));
    }

    // ---------------------------------------------------------------- what menu items do

    pub(crate) fn apply(&mut self, m: Msg) {
        match m {
            Msg::Play => self.start_game(),
            Msg::SelectInstance(id) => { self.st.selected_instance = Some(id); self.save(); }
            Msg::SelectSkin(id) => { self.st.selected_skin = Some(id); self.save(); self.sync_look(); }
            Msg::Inst(target, field, v) => {
                let supports_new = |app: &Self, loader: &str, mc: &str| app.supports(loader, mc);
                let mut d = match &target { Target::Draft => self.draft.clone(), Target::Inst(id) => match self.st.instances.iter().find(|i| &i.id == id) { Some(i) => i.clone(), None => return } };
                match field {
                    Field::Name => d.name = v,
                    // a new game version keeps the loader only if it supports that version, otherwise Vanilla
                    Field::Version => {
                        if !supports_new(self, &d.loader, &v) { d.loader = "Vanilla".into(); }
                        d.loader_version = self.rec_of(&d.loader, &v);
                        d.version = v;
                    }
                    Field::Loader => { d.loader_version = self.rec_of(&v, &d.version); d.loader = v; }
                    Field::LoaderVersion => d.loader_version = v,
                    Field::CapesMod => d.capes_mod = v == "on",
                }
                match target {
                    Target::Draft => self.draft = d,
                    Target::Inst(id) => { if let Some(i) = self.st.instances.iter_mut().find(|i| i.id == id) { *i = d; } self.save(); }
                }
            }
            Msg::CreateInstance => {
                let mut i = self.draft.clone();
                i.id = store::new_id("inst");
                i.name = i.name.trim().to_string();
                self.say(format!("Created {}", i.name));
                self.st.selected_instance = Some(i.id.clone());
                self.st.instances.push(i);
                self.draft = blank_draft();
                self.save();
            }
            Msg::OpenFolder(id) => {
                let dir = mc::make_instance_dirs(&id);
                match opener::open(&dir) { Ok(_) => self.say(dir.display().to_string()), Err(e) => self.say(format!("Couldn't open {}: {e}", dir.display())) }
            }
            Msg::DeleteInstance(id) => {
                if let Some(i) = self.st.instances.iter().position(|i| i.id == id) {
                    let gone = self.st.instances.remove(i);
                    if self.st.selected_instance.as_deref() == Some(&id) { self.st.selected_instance = self.st.instances.first().map(|i| i.id.clone()); }
                    self.say(format!("Deleted {}", gone.name));
                    self.save();
                }
            }
            Msg::SkinDraftName(n) => self.skin_draft.name = n,
            Msg::SkinDraftModel(m) => self.skin_draft.model = m,
            Msg::PickSkin => self.pick("skin"),
            Msg::AddSkin => {
                let Some((fname, path)) = self.skin_draft.file.clone() else { return };
                let id = store::new_id("skin");
                match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| store::import_png("skins", &id, &b)) {
                    Ok(file) => {
                        let name = if self.skin_draft.name.trim().is_empty() { fname.trim_end_matches(".png").to_string() } else { self.skin_draft.name.trim().to_string() };
                        self.st.skins.push(store::Skin { id, name, file, model: self.skin_draft.model.clone(), cape: None });
                        self.skin_draft = SkinDraft { name: String::new(), file: None, model: "slim".into() };
                        self.save();
                        self.say("Skin added");
                    }
                    Err(e) => self.say(e),
                }
            }
            Msg::SkinModel(id, m) => {
                if let Some(s) = self.st.skins.iter_mut().find(|s| s.id == id) { s.model = m; }
                self.save();
                if self.st.current_skin().is_some_and(|s| s.id == id) { self.sync_look(); }
            }
            Msg::SkinCape(id, c) => {
                if let Some(s) = self.st.skins.iter_mut().find(|s| s.id == id) { s.cape = if c.is_empty() { None } else { Some(c) }; }
                self.save();
                if self.st.current_skin().is_some_and(|s| s.id == id) { self.sync_look(); }
            }
            Msg::DeleteSkin(id) => {
                if let Some(i) = self.st.skins.iter().position(|s| s.id == id) {
                    let s = self.st.skins.remove(i);
                    let _ = std::fs::remove_file(store::data_dir().join("skins").join(&s.file));
                    self.say(format!("Deleted {}", s.name));
                    self.save();
                }
            }
            Msg::SkinTemplate => self.save_template("skin-template.png", img::skin_template()),
            Msg::CapeDraftName(n) => self.cape_draft.name = n,
            Msg::PickCape => self.pick("cape"),
            Msg::AddCape => {
                let Some((fname, path)) = self.cape_draft.file.clone() else { return };
                let id = store::new_id("cape");
                match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| store::import_png("capes", &id, &b)) {
                    Ok(file) => {
                        let name = if self.cape_draft.name.trim().is_empty() { fname.trim_end_matches(".png").to_string() } else { self.cape_draft.name.trim().to_string() };
                        self.st.capes.push(store::Cape { id, name, file, builtin: false, url: None });
                        self.cape_draft = CapeDraft { name: String::new(), file: None };
                        self.save();
                        self.say("Cape added");
                    }
                    Err(e) => self.say(e),
                }
            }
            Msg::DeleteCape(id) => {
                if let Some(i) = self.st.capes.iter().position(|c| c.id == id) {
                    let c = self.st.capes.remove(i);
                    let _ = std::fs::remove_file(store::data_dir().join("capes").join(&c.file));
                    for s in self.st.skins.iter_mut() { if s.cape.as_deref() == Some(&id) { s.cape = None; } }
                    self.say(format!("Deleted {}", c.name));
                    self.save();
                }
            }
            Msg::UploadCape(id) => self.upload_cape(&id),
            Msg::CapeTemplate => self.save_template("cape-template.png", img::cape_template()),
            Msg::Font(f) => { self.st.theme.font = f; self.save(); }
            Msg::Bg(c) => { self.st.theme.bg = c; self.save(); }
            Msg::Fg(c) => { self.st.theme.fg = c; self.save(); }
            Msg::ResetStyle => { self.st.theme = store::Theme::default(); self.save(); self.say("Style reset"); }
            Msg::Memory(v) => { if let Ok(n) = v.parse() { self.st.settings.memory = n; self.save(); } }
            Msg::JavaPath(v) => { self.st.settings.java_path = v.trim().into(); self.save(); }
            Msg::JvmArgs(v) => { self.st.settings.jvm_args = v; self.save(); }
            Msg::Width(v) => { if let Ok(n) = v.trim().parse::<u32>() { if n > 0 { self.st.settings.width = n; self.save(); } } }
            Msg::Height(v) => { if let Ok(n) = v.trim().parse::<u32>() { if n > 0 { self.st.settings.height = n; self.save(); } } }
            Msg::SwitchAccount(id) => { auth::set_active(&id); self.reload_accounts(); }
            Msg::LoginMicrosoft => {
                if self.logging_in { return; }
                self.logging_in = true;
                self.login_err = None;
                self.device = None;
                self.say("Signing in…");
                let tx = self.tx.clone();
                let wake = self.wake.clone();
                self.spawn(move || {
                    let r = auth::login(|code| {
                        let _ = opener::open_browser(&code.uri);
                        let _ = tx.send(Ev::DeviceCode(code.user_code, code.uri));
                        wake();
                    });
                    Ev::LoggedIn(r.map(|a| { let name = a.name.clone(); auth::save(a); name }))
                });
            }
            Msg::Offline(name) => {
                let name = name.trim().to_string();
                self.offline_name = name.clone();
                if !name.is_empty() {
                    let a = auth::offline(&name);
                    self.say(format!("Signed in offline as {}", a.name));
                    auth::save(a);
                    self.reload_accounts();
                }
            }
            Msg::SignOut => {
                if let Some(id) = self.active.clone() { auth::remove(&id); self.reload_accounts(); self.say("Signed out"); }
            }
        }
    }

    fn pick(&self, what: &'static str) {
        self.spawn(move || {
            let f = rfd::FileDialog::new().set_title(if what == "skin" { "Skin file" } else { "Cape file" }).add_filter("PNG image", &["png"]).pick_file();
            Ev::Picked(what, f.map(|p| (p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), p)))
        });
    }

    /// minecraftcapes.net only takes uploads on its website (you verify your account there): put the cape's PNG
    /// in <data>/upload/<name>.png, open that folder and the site, and the rest is a drag and drop
    fn upload_cape(&mut self, id: &str) {
        let name = self.cape_name(id);
        let Some(img) = self.cape_src(id).and_then(|src| self.image(&src)) else { return self.say("Couldn't read that cape") };
        let dir = store::data_dir().join("upload");
        let safe: String = name.chars().map(|c| if c.is_alphanumeric() || " _-".contains(c) { c } else { '_' }).collect();
        let file = dir.join(format!("{}.png", safe.trim()));
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, img::encode(&img))) { return self.say(e.to_string()); }
        let _ = opener::open(&dir);
        let _ = opener::open_browser("https://minecraftcapes.net/");
        self.say(format!("Upload {} on minecraftcapes.net", file.display()));
    }

    fn save_template(&self, name: &'static str, img: Img) {
        self.spawn(move || {
            match rfd::FileDialog::new().set_file_name(name).add_filter("PNG image", &["png"]).save_file() {
                Some(p) => match std::fs::write(&p, img::encode(&img)) { Ok(_) => Ev::Say(format!("Saved {}", p.display())), Err(e) => Ev::Say(e.to_string()) },
                None => Ev::Say(String::new()),
            }
        });
    }

    fn start_game(&mut self) {
        let Some(inst) = self.st.selected_instance().cloned() else { return };
        if self.game != Game::Idle { return self.say("Minecraft is already running"); }
        let Some(acct) = auth::active() else { return self.say("Sign in first (Account)") };
        self.game = Game::Starting;
        self.msg = format!("Starting {}…", inst.name);
        self.msg_until = f64::MAX;
        let settings = self.st.settings.clone();
        let look = self.look();
        // the cape you see on yourself (MinecraftCapes mod): one of rip's capes as a PNG, or None = the Mojang one / none
        let local_cape: Option<Option<Vec<u8>>> = (inst.capes_mod && crate::mods::supported(&inst.loader)).then(|| {
            let c = self.st.current_skin()?.cape.clone().filter(|c| !c.starts_with("mojang:"))?;
            let src = self.cape_src(&c)?;
            self.image(&src).map(|i| img::encode(&i))
        });
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || {
            let send = |e: Ev| { let _ = tx.send(e); wake(); };
            let acct = if acct.offline { acct } else {
                match auth::refresh(&acct) { Ok(a) => { auth::save(a.clone()); a } Err(e) => return send(Ev::Failed(e)) }
            };
            // the skin / cape picked in rip are what the game shows: make sure the account has them
            if let (false, Some(l)) = (acct.offline, look) {
                send(Ev::Progress("Skin…".into()));
                if let Err(e) = put_look(&acct, l) { send(Ev::Say(e)); }
            }
            let acct = auth::active().filter(|a| a.id == acct.id).unwrap_or(acct);
            if let Some(cape) = &local_cape {
                send(Ev::Progress("Cape…".into()));
                let hex = auth::uuid_of(&acct).replace('-', "");
                if let Some(note) = crate::mods::local_cape(&mc::make_instance_dirs(&inst.id), &hex, &acct.name, cape.as_deref()) { send(Ev::Say(note)); }
            }
            let a = mc::Auth { name: acct.name.clone(), uuid: auth::uuid_of(&acct), token: if acct.offline { "0".into() } else { acct.access_token.clone().unwrap_or_default() },
                xuid: acct.xuid.clone().unwrap_or_default(), offline: acct.offline };
            let progress = |stage: &str, done: usize, total: usize| {
                send(Ev::Progress(if total > 1 { format!("{stage} {done}/{total}") } else { format!("{stage}…") }));
            };
            match mc::launch(&inst, &settings, &a, &progress, false) {
                Ok((mut child, _)) => {
                    send(Ev::Running(inst.name.clone()));
                    let code = child.wait().ok().and_then(|s| s.code());
                    send(Ev::Exited(code));
                }
                Err(e) => send(Ev::Failed(e)),
            }
        });
    }

    fn handle(&mut self, e: Ev) {
        match e {
            Ev::Versions(v) => if !v.is_empty() { self.versions = v },
            Ev::LoaderGames(g) => self.loader_games = Some(g),
            Ev::LoaderVers(k, vs, rec) => { self.loader_vers.insert(k, (vs, rec)); }
            Ev::Progress(p) => { if self.game == Game::Starting { self.msg = p; self.msg_until = f64::MAX; } }
            Ev::Running(name) => { self.game = Game::Running; self.say(format!("{name} is running")); }
            Ev::Failed(e) => { self.game = Game::Idle; self.say(e); }
            Ev::Exited(code) => {
                self.game = Game::Idle;
                self.say(match code { Some(0) => "Minecraft closed".into(), Some(c) => format!("Minecraft quit with code {c}: see launcher.log in the instance folder"), None => "Minecraft closed".into() });
            }
            Ev::DeviceCode(code, uri) => self.device = Some((code, uri)),
            Ev::LoggedIn(r) => {
                self.logging_in = false;
                self.device = None;
                match r { Ok(name) => self.say(format!("Signed in as {name}")), Err(e) => { self.login_err = Some(e); self.say(String::new()); } }
                self.reload_accounts();
            }
            Ev::Picked(what, f) => {
                if let Some(f) = f {
                    if what == "skin" { self.skin_draft.file = Some(f) } else { self.cape_draft.file = Some(f) }
                }
            }
            Ev::Image(key, img) => { self.fetching.remove(&key); if let Some(i) = img { self.images.insert(key, Arc::new(i)); } }
            Ev::Say(s) => self.say(s),
            Ev::LookSet(r) => {
                self.reload_accounts();
                match r {
                    Ok(done) if done.is_empty() => {}
                    Ok(done) => self.say(format!("{} set on your Minecraft account", if done.len() == 2 { "Skin and cape" } else if done[0] == "skin" { "Skin" } else { "Cape" })),
                    Err(e) => self.say(e),
                }
            }
        }
    }

    // ---------------------------------------------------------------- the menu tree

    fn fields_for(&self, d: &Instance, t: Target) -> Vec<Node> {
        // versions grouped by line: 26, 1.21, 1.20 ... 1.12, 1.8 (newest first, as Mojang lists them)
        let mut groups: Vec<(String, Vec<String>)> = vec![];
        for v in &self.versions {
            let g = if v.starts_with("1.") { v.split('.').take(2).collect::<Vec<_>>().join(".") } else { v.split('.').next().unwrap_or("").to_string() };
            if groups.last().is_none_or(|x| x.0 != g) { groups.push((g, vec![])); }
            groups.last_mut().unwrap().1.push(v.clone());
        }
        let ver_groups = groups.into_iter().map(|(g, vs)| {
            let has = vs.contains(&d.version);
            Node::list(g.clone(), vs.iter().map(|v| Node::opt(v, v, *v == d.version, Msg::Inst(t.clone(), Field::Version, v.clone()), 2)).collect())
                .key(format!("g{g}")).cur(has).bold_if(has)
        }).collect();
        let lv = self.loader_vers.get(&format!("{}@{}", d.loader, d.version));
        let tt = t.clone();
        let loader_version = if d.loader == "Vanilla" { Node::info("Loader version", "-").dim() }
            else { match lv {
                Some((vs, rec)) if !vs.is_empty() => Node::choice("Loader version", &d.loader_version,
                    vs.iter().map(|v| (v.clone(), if v == rec { format!("{v} (recommended)") } else { v.clone() })).collect(),
                    |v| Msg::Inst(tt.clone(), Field::LoaderVersion, v)),
                Some(_) => Node::info("Loader version", "none found").dim(),
                None => Node::info("Loader version", "loading…").dim(),
            } };
        let (t1, t2, t3) = (t.clone(), t.clone(), t.clone());
        let capes_mod = if crate::mods::supported(&d.loader) {
            Node::choice("Capes mod", if d.capes_mod { "on" } else { "off" }, vec![("on".into(), "On".into()), ("off".into(), "Off".into())],
                move |v| Msg::Inst(t3.clone(), Field::CapesMod, v))
                .help("MinecraftCapes: rip adds it (and Fabric API) to mods at launch, so capes uploaded to minecraftcapes.net show in-game.")
        } else { Node::info("Capes mod", "needs a mod loader").dim() };
        vec![
            Node::text("Name", &d.name, move |v| Msg::Inst(t1.clone(), Field::Name, v)).placeholder("My instance"),
            Node::list("Version", ver_groups).right(&d.version).no_preview(),
            Node::choice("Mod loader", &d.loader, LOADERS.iter().filter(|l| self.supports(l, &d.version)).map(|l| (l.to_string(), l.to_string())).collect(),
                move |l| Msg::Inst(t2.clone(), Field::Loader, l)),
            loader_version,
            capes_mod,
        ]
    }

    pub(crate) fn tree(&mut self) -> Node {
        let hover = self.tui.hover.clone();
        let hover_of = |id: &str| hover.as_ref().filter(|h| h.0 == id).map(|h| h.1.clone());

        // Play
        let shown_skin_id = hover_of("play.skin").or_else(|| self.st.current_skin().map(|s| s.id.clone()));
        let shown = shown_skin_id.and_then(|id| self.st.skins.iter().find(|s| s.id == id).cloned());
        let default_user = self.account().map(|a| a.name.clone()).unwrap_or_else(|| DEFAULT_PLAYER.into());
        let play_panel = match &shown {
            Some(s) => Panel::Player { view: "play".into(), skin: self.skin_src(s), cape: s.cape.as_deref().and_then(|c| self.cape_src(c)), slim: s.model != "classic", big: true, spin: 0.0 },
            None => Panel::Player { view: "play".into(), skin: format!("user:{default_user}"), cape: None, slim: true, big: true, spin: 0.0 },
        };
        let sel_inst = self.st.selected_instance().cloned();
        let play = Node::list("Play", vec![
            Node::action("Play", Msg::Play).bold().disabled(sel_inst.is_none() || self.game != Game::Idle)
                .right(match self.game { Game::Running => "running", Game::Starting => "…", Game::Idle => if sel_inst.is_none() { "" } else { "↗" } }),
            if self.st.instances.is_empty() { Node::info("Instance", "none: make one in Instances").dim() }
            else { Node::choice("Instance", &sel_inst.as_ref().map(|i| i.id.clone()).unwrap_or_default(),
                self.st.instances.iter().map(|i| (i.id.clone(), i.name.clone())).collect(), Msg::SelectInstance) },
            if self.st.skins.is_empty() { Node::info("Skin", "none: add one in Skins").dim() }
            else { Node::choice("Skin", &self.st.current_skin().map(|s| s.id.clone()).unwrap_or_default(),
                self.st.skins.iter().map(|s| (s.id.clone(), s.name.clone())).collect(), Msg::SelectSkin).preview("play.skin") },
            Node::info("Account", self.account().map(|a| a.name.clone()).unwrap_or_else(|| "not signed in".into())).dim_if(self.account().is_none()),
        ]).bold().panel(Some(play_panel));

        // Instances
        let mut inst_items = vec![{
            let mut f = self.fields_for(&self.draft, Target::Draft);
            f.push(Node::action("Create", Msg::CreateInstance).bold().disabled(self.draft.name.trim().is_empty()));
            Node::list("+ New instance", f)
        }];
        let selected_id = sel_inst.as_ref().map(|i| i.id.clone());
        for i in &self.st.instances {
            let is_sel = Some(&i.id) == selected_id.as_ref();
            let mut kids = vec![Node::action("Open folder", Msg::OpenFolder(i.id.clone())).help("Mods, config, resource packs, shaders and saves for this instance.")];
            kids.extend(self.fields_for(i, Target::Inst(i.id.clone())));
            kids.push(if is_sel { Node::info("Selected", "yes") } else { Node::action("Select", Msg::SelectInstance(i.id.clone())) });
            kids.push(Node::action("Delete", Msg::DeleteInstance(i.id.clone())));
            inst_items.push(Node::list(format!("{}{}", if is_sel { "› " } else { "  " }, i.name), kids)
                .key(i.id.clone()).right(format!("{} {}", i.loader, i.version)).bold_if(is_sel));
        }
        let instances = Node::list("Instances", inst_items).bold();

        // Skins
        let models = || vec![("slim".to_string(), "Slim".to_string()), ("classic".to_string(), "Classic".to_string())];
        let all_capes = self.capes();
        let hover_cape = hover_of("skin.cape");
        let draft_panel = self.skin_draft.file.as_ref().map(|(_, p)| Panel::Player { view: "draft".into(), skin: format!("file:{}", p.display()), cape: None,
            slim: self.skin_draft.model != "classic", big: false, spin: 1.5 });
        let mut skin_items = vec![Node::list("+ Add skin", vec![
            Node::text("Name", &self.skin_draft.name, Msg::SkinDraftName).placeholder("My skin"),
            Node::action("Skin file", Msg::PickSkin).right(self.skin_draft.file.as_ref().map(|f| f.0.clone()).unwrap_or_else(|| "↗".into())),
            Node::choice("Model", &self.skin_draft.model, models(), Msg::SkinDraftModel),
            Node::action("Add", Msg::AddSkin).bold().disabled(self.skin_draft.file.is_none()),
        ]).panel(draft_panel)];
        for s in &self.st.skins {
            let (id1, id2) = (s.id.clone(), s.id.clone());
            // skin + cape as one combo: pick from the capes you've added (the highlighted one shows on the player)
            let mut cape_opts: Vec<(String, String)> = all_capes.iter().map(|c| (c.id.clone(), c.name.clone())).collect();
            cape_opts.push((String::new(), "None".into()));   // always last
            let cape_shown = hover_cape.clone().map(|c| if c.is_empty() { None } else { Some(c) }).unwrap_or(s.cape.clone());
            skin_items.push(Node::list(s.name.clone(), vec![
                Node::choice("Model", model_of(&s.model), models(), move |v| Msg::SkinModel(id1.clone(), v)),
                Node::choice("Cape", s.cape.as_deref().unwrap_or(""), cape_opts, move |v| Msg::SkinCape(id2.clone(), v))
                    .right(s.cape.as_deref().map(|c| self.cape_name(c)).unwrap_or_else(|| "None".into())).preview("skin.cape"),
                Node::action("Delete skin", Msg::DeleteSkin(s.id.clone())),
            ]).key(s.id.clone())
                .right([model_of(&s.model).to_string(), s.cape.as_deref().map(|c| self.cape_name(c)).unwrap_or_default()].iter().filter(|x| !x.is_empty()).cloned().collect::<Vec<_>>().join(" + "))
                .panel(Some(Panel::Player { view: format!("skin:{}", s.id), skin: self.skin_src(s), cape: cape_shown.as_deref().and_then(|c| self.cape_src(c)),
                    slim: s.model != "classic", big: false, spin: 0.8 })));
        }
        skin_items.push(Node::action("Download template", Msg::SkinTemplate).dim());
        let skins = Node::list("Skins", skin_items).bold();

        // Capes
        let cur = self.st.current_skin().cloned();
        let (wear_skin, wear_slim) = match &cur { Some(s) => (self.skin_src(s), s.model != "classic"), None => (format!("user:{default_user}"), true) };
        let mut cape_items = vec![Node::list("+ Add cape", vec![
            Node::text("Name", &self.cape_draft.name, Msg::CapeDraftName).placeholder("My cape"),
            Node::action("Cape file", Msg::PickCape).right(self.cape_draft.file.as_ref().map(|f| f.0.clone()).unwrap_or_else(|| "↗".into())),
            Node::action("Add", Msg::AddCape).bold().disabled(self.cape_draft.file.is_none()),
        ]).panel(self.cape_draft.file.as_ref().map(|(_, p)| Panel::Flat(format!("file:{}", p.display()))))];
        for c in &all_capes {
            let mut kids = vec![];
            if c.url.is_none() {
                kids.push(Node::action("Upload to MinecraftCapes", Msg::UploadCape(c.id.clone())).right("↗")
                    .help("Opens minecraftcapes.net and the folder with this cape's PNG: drag it in there. Shows in-game on instances with the Capes mod on."));
            }
            if !c.builtin { kids.push(Node::action("Delete cape", Msg::DeleteCape(c.id.clone()))); }
            cape_items.push(Node::list(c.name.clone(), kids).key(c.id.clone()).right(if c.url.is_some() { "Mojang" } else { "" })
                .panel(Some(Panel::Player { view: format!("cape:{}", c.id), skin: wear_skin.clone(), cape: self.cape_src(&c.id), slim: wear_slim, big: false, spin: 0.8 })));
        }
        cape_items.push(Node::action("Download template", Msg::CapeTemplate).dim());
        let capes = Node::list("Capes", cape_items).bold();

        // Settings
        let s = &self.st.settings;
        let settings = Node::list("Settings", vec![
            Node::list("Style", vec![
                Node::choice("Font", &self.st.theme.font, fonts::available().iter().map(|f| (f.id.to_string(), f.label.to_string())).collect(), Msg::Font).preview("style.font"),
                Node::color("Background colour", &self.st.theme.bg, Msg::Bg),
                Node::color("Text colour", &self.st.theme.fg, Msg::Fg),
                Node::action("Reset", Msg::ResetStyle),
            ]).bold(),
            Node::list("Java", vec![
                Node::number("Memory", &s.memory.to_string(), (1024..=16384).step_by(512).map(|m| (m.to_string(), gb(m))).collect(), Msg::Memory),
                Node::text("Java path", &s.java_path, Msg::JavaPath).placeholder("Automatic").help("Leave blank to use the Java rip downloads for each version."),
                Node::text("JVM arguments", &s.jvm_args, Msg::JvmArgs),
                Node::text("Window width", s.width.to_string(), Msg::Width),
                Node::text("Window height", s.height.to_string(), Msg::Height),
            ]).bold(),
        ]).bold();

        // Account
        let active = self.account().cloned();
        let mut acc_items: Vec<Node> = self.accounts.iter().map(|a| {
            if Some(&a.id) == self.active.as_ref() { Node::info(format!("› {}", a.name), if a.offline { "offline" } else { "microsoft" }).key(a.id.clone()).bold() }
            else { Node::action(format!("  {}", a.name), Msg::SwitchAccount(a.id.clone())).key(a.id.clone()).right("switch ↗") }
        }).collect();
        // gone while a Microsoft account is signed in (an offline one can still upgrade)
        if active.as_ref().is_none_or(|a| a.offline) {
            acc_items.push(Node::action("Sign in with Microsoft", Msg::LoginMicrosoft).disabled(self.logging_in));
        }
        acc_items.push(Node::text("Play offline as", &self.offline_name, Msg::Offline).placeholder("Steve").max_len(16));
        if active.is_some() { acc_items.push(Node::action("Sign out", Msg::SignOut)); }
        let code_panel = if self.device.is_some() || self.login_err.is_some() { Some(Panel::Code { code: self.device.clone(), error: self.login_err.clone() }) } else { None };
        let account = Node::list("Account", acc_items).bold().panel(code_panel);

        Node::list("rip", vec![play, instances, skins, capes, settings, account])
    }

    // ---------------------------------------------------------------- panels

    fn draw_panel(&mut self, ui: &mut egui::Ui, area: Rect, panel: &Panel, c: &Colors) {
        match panel {
            Panel::Player { view, skin, cape, slim, big, spin } => {
                let want = if *big { egui::vec2(260.0, 320.0) } else { egui::vec2(160.0, 200.0) };
                let k = (area.width() / want.x).min(area.height() / want.y).min(1.0);
                let r = Rect::from_center_size(area.center(), want * k);
                let Some(skin_img) = self.image(skin) else {
                    crate::ftraster::draw(&ui.painter(), r.center(), Align2::CENTER_CENTER, "loading…", &fonts::ui(tui::FS), c.grey);
                    return;
                };
                let cape_img = cape.as_ref().and_then(|s| self.image(s).map(|i| (i, s.clone())));
                let t = ui.input(|i| i.time) as f32;
                // every preview starts head-on each time it appears, like a fresh skinview3d viewer in the Electron version
                // (counted in frames, not seconds: the still Play preview only redraws when something happens,
                // so a pause while you look at it isn't it reappearing)
                let frame = ui.ctx().cumulative_pass_nr();
                let seen = self.spins.entry(view.clone()).or_insert((t, frame));
                let fresh = frame > seen.1 + 1;
                if fresh { seen.0 = t; }
                seen.1 = frame;
                let since = seen.0;
                let (yaw, pitch) = if *spin > 0.0 {
                    // then turns at `spin` rad/s (skinview3d's autoRotateSpeed)
                    (((t - since) * spin) % std::f32::consts::TAU, 0.0)
                } else {
                    // drag to turn the big one
                    let resp = ui.interact(r, egui::Id::new(("player", view.as_str())), Sense::drag());
                    let e = self.views.entry(view.clone()).or_insert((0.0, 0.0));
                    if fresh { *e = (0.0, 0.0); }
                    if resp.dragged() { let d = resp.drag_delta(); e.0 += d.x * 0.012; e.1 = (e.1 + d.y * 0.008).clamp(-0.7, 0.7); }
                    if resp.hovered() { ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab }); }
                    *e
                };
                if *spin > 0.0 { ui.ctx().request_repaint_after(std::time::Duration::from_millis(16)); }
                if let Some(gl) = &self.gl {
                    let req = skin3d::Req { skin: skin_img, skin_key: skin.clone(), cape: cape_img, slim: *slim,
                        view: skin3d::View { yaw, pitch, zoom: if *big { 0.9 } else { 0.85 } } };
                    ui.painter().add(skin3d::callback(gl.clone(), r, req));
                }
            }
            Panel::Flat(src) => {
                let Some(img) = self.image(src) else { return };
                let tex = self.flat.entry(src.clone()).or_insert_with(|| {
                    let ci = egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.px);
                    ui.ctx().load_texture(src.clone(), ci, egui::TextureOptions::NEAREST)
                });
                let h = 160f32.min(area.height());
                let w = h * img.w as f32 / img.h.max(1) as f32;
                let r = Rect::from_center_size(area.center(), egui::vec2(w.min(area.width()), h));
                ui.painter().image(tex.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            Panel::Code { code, error } => {
                let p = ui.painter();
                let mut y = area.center().y - tui::CH * 2.0;
                if let Some((code, uri)) = code {
                    for line in ["Enter this code at", uri.as_str()] {
                        crate::ftraster::draw(p, Pos2::new(area.center().x, y), Align2::CENTER_CENTER, line, &fonts::ui(tui::FS), c.fg);
                        y += tui::CH;
                    }
                    y += tui::CH;
                    let spaced: String = code.chars().map(|ch| format!("{ch} ")).collect();
                    crate::ftraster::draw(p, Pos2::new(area.center().x, y), Align2::CENTER_CENTER, spaced.trim_end(), &fonts::bold(29.0), c.fg);
                    y += tui::CH * 2.0;
                }
                if let Some(e) = error {
                    let g = p.layout(e.clone(), fonts::ui(tui::FS), c.fg, area.width() - tui::CW * 2.0);
                    p.galley(Pos2::new(area.center().x - g.size().x / 2.0, y), g, c.fg);
                }
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.tick();
        // RIP_KEYS="j j l Enter": keys typed into rip itself, one per frame (for testing without touching the desktop)
        if let Some(k) = self.script.pop_front() {
            let e = match k.as_str() {
                "Enter" => egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
                "Esc" => egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
                "Space" => egui::Event::Text(" ".into()),
                "wait" => egui::Event::PointerGone,
                t => egui::Event::Text(t.into()),
            };
            ui.ctx().input_mut(|i| i.events.push(e));
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(if k == "wait" { 400 } else { 60 }));
        }
        let now = clock();
        if self.msg_until < now + 3600.0 && self.msg_until > now { ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(self.msg_until - now)); }

        // font: the chosen one, or the one highlighted in Settings › Style › Font
        let font = self.tui.hover.as_ref().filter(|h| h.0 == "style.font").map(|h| h.1.clone()).unwrap_or_else(|| self.st.theme.font.clone());
        if font != self.applied_font { ui.ctx().set_fonts(fonts::definitions(&font)); self.applied_font = font; }

        let bg = picker::parse_hex(&self.st.theme.bg).unwrap_or([0, 0, 0]);
        let fg = picker::parse_hex(&self.st.theme.fg).unwrap_or([255, 255, 255]);
        let (bg, fg) = (Color32::from_rgb(bg[0], bg[1], bg[2]), Color32::from_rgb(fg[0], fg[1], fg[2]));
        let colors = Colors { bg, fg, grey: tui::mix(fg, bg, 0.5), sel: tui::mix(fg, bg, 0.9) };

        let root = self.tree();
        let mut out = vec![];
        let mut t = std::mem::take(&mut self.tui);
        let msg = self.msg.clone();
        t.show(ui, &root, "rip", &msg, &colors, &mut out, &mut |ui, r, p| self.draw_panel(ui, r, p, &colors));
        self.tui = t;
        let any = !out.is_empty();
        for m in out { self.apply(m); }
        if any { ui.ctx().request_repaint(); }
    }
}
