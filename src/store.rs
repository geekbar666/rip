// Everything the launcher remembers, in <data>/state.json; skin and cape pictures are PNG files in
// <data>/skins and <data>/capes. <data> = ~/.local/share/rip on Linux, %APPDATA%\rip on Windows.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    std::env::var_os("RIP_DATA").map(PathBuf::from)
        .unwrap_or_else(|| dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("rip"))
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub version: String,
    pub loader: String,
    #[serde(default)] pub loader_version: String,
    /// put the MinecraftCapes mod (+ Fabric API) in mods/ at launch, so capes from minecraftcapes.net show in-game
    #[serde(default = "yes")] pub capes_mod: bool,
}
fn yes() -> bool { true }

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Skin {
    pub id: String,
    pub name: String,
    pub file: String,                 // in <data>/skins
    #[serde(default = "slim")] pub model: String,   // "slim" | "classic"
    #[serde(default)] pub cape: Option<String>,     // a cape id (built-in or added)
}
fn slim() -> String { "slim".into() }

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Cape {
    pub id: String,
    pub name: String,
    #[serde(default)] pub file: String,             // in <data>/capes; empty for the built-in ones
    #[serde(skip)] pub builtin: bool,
    #[serde(skip)] pub url: Option<String>,         // a cape the Mojang account owns: its texture
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    pub memory: u32,
    #[serde(default)] pub java_path: String,
    #[serde(default)] pub jvm_args: String,
    pub width: u32,
    pub height: u32,
}
impl Default for Settings {
    fn default() -> Self {
        Self { memory: 4096, java_path: String::new(), jvm_args: "-XX:+UnlockExperimentalVMOptions -XX:+UseG1GC".into(), width: 854, height: 480 }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Theme { pub bg: String, pub fg: String, pub font: String }
impl Default for Theme {
    fn default() -> Self { Self { bg: "#000000".into(), fg: "#ffffff".into(), font: "terminal".into() } }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct State {
    #[serde(default)] pub instances: Vec<Instance>,
    #[serde(default)] pub selected_instance: Option<String>,
    #[serde(default)] pub skins: Vec<Skin>,
    #[serde(default)] pub selected_skin: Option<String>,
    #[serde(default)] pub capes: Vec<Cape>,
    #[serde(default)] pub settings: Settings,
    #[serde(default)] pub theme: Theme,
}

impl Default for State {
    fn default() -> Self {
        Self {
            instances: vec![Instance { id: "default".into(), name: "Fabric 1.21.4".into(), version: "1.21.4".into(), loader: "Fabric".into(), loader_version: String::new(), capes_mod: true }],
            selected_instance: Some("default".into()),
            skins: vec![], selected_skin: None, capes: vec![],
            settings: Settings::default(), theme: Theme::default(),
        }
    }
}

pub fn builtin_capes() -> Vec<Cape> {
    vec![
        Cape { id: "builtin_black".into(), name: "Black".into(), file: String::new(), builtin: true, url: None },
        Cape { id: "builtin_white".into(), name: "White".into(), file: String::new(), builtin: true, url: None },
    ]
}

impl State {
    pub fn load() -> Self {
        std::fs::read(data_dir().join("state.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) {
        let dir = data_dir();
        let _ = std::fs::create_dir_all(&dir);
        let tmp = dir.join("state.json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap()).is_ok() { let _ = std::fs::rename(tmp, dir.join("state.json")); }
    }
    /// built-in capes first, then the added ones
    pub fn all_capes(&self) -> Vec<Cape> { builtin_capes().into_iter().chain(self.capes.iter().cloned()).collect() }
    pub fn selected_instance(&self) -> Option<&Instance> {
        self.instances.iter().find(|i| Some(&i.id) == self.selected_instance.as_ref()).or(self.instances.first())
    }
    pub fn current_skin(&self) -> Option<&Skin> {
        self.skins.iter().find(|s| Some(&s.id) == self.selected_skin.as_ref()).or(self.skins.first())
    }
}

static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub fn new_id(prefix: &str) -> String {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    format!("{prefix}_{ms}_{}", COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// Copy a picked PNG into <data>/<kind>/<id>.png; returns the file name.
pub fn import_png(kind: &str, id: &str, bytes: &[u8]) -> Result<String, String> {
    crate::img::decode(bytes)?;   // make sure it is a PNG we can read
    let dir = data_dir().join(kind);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let name = format!("{id}.png");
    std::fs::write(dir.join(&name), bytes).map_err(|e| e.to_string())?;
    Ok(name)
}
