// Downloads and starts Minecraft (vanilla, Fabric or Quilt), like the official launcher:
// version JSON → libraries + client jar → assets → Mojang's own Java runtime → java command line.
// Shared files live in <data>/minecraft; each instance plays in <data>/instances/<id>.
use crate::net::{self, Res};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const JAVA_ALL: &str = "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const RESOURCES: &str = "https://resources.download.minecraft.net";
const FORGE_META: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml";
const NEO_META: &str = "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";
const FORGE_PROMOS: &str = "https://files.minecraftforge.net/net/minecraftforge/forge/promotions_slim.json";

#[cfg(windows)] const OS: &str = "windows";
#[cfg(not(windows))] const OS: &str = "linux";
#[cfg(windows)] const JAVA_PLATFORM: &str = "windows-x64";
#[cfg(not(windows))] const JAVA_PLATFORM: &str = "linux";
#[cfg(windows)] const JAVA_BIN: &str = "bin/javaw.exe";
#[cfg(not(windows))] const JAVA_BIN: &str = "bin/java";
#[cfg(windows)] const CP_SEP: &str = ";";
#[cfg(not(windows))] const CP_SEP: &str = ":";

pub fn root() -> PathBuf { crate::store::data_dir().join("minecraft") }
pub fn instance_dir(id: &str) -> PathBuf {
    let safe: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || "_.-".contains(c) { c } else { '_' }).collect();
    crate::store::data_dir().join("instances").join(safe)
}
pub fn make_instance_dirs(id: &str) -> PathBuf {
    let dir = instance_dir(id);
    for sub in ["mods", "config", "resourcepacks", "shaderpacks", "saves"] { let _ = std::fs::create_dir_all(dir.join(sub)); }
    dir
}

pub type Progress<'a> = &'a (dyn Fn(&str, usize, usize) + Sync);

// ------------------------------------------------------------------ downloads

// cached JSON: fetched once, then read from disk (version files never change)
fn cached_json(url: &str, file: &Path) -> Res<Value> {
    if let Ok(b) = std::fs::read(file) { if let Ok(v) = serde_json::from_slice(&b) { return Ok(v); } }
    let v = net::get_json(url)?;
    let _ = std::fs::create_dir_all(file.parent().unwrap());
    let _ = std::fs::write(file, serde_json::to_vec(&v).unwrap());
    Ok(v)
}

#[derive(Clone)]
struct Dl { url: String, dest: PathBuf, sha1: Option<String>, size: Option<u64> }

// a file that's already there with the right size is trusted; new downloads are checked against their sha1
fn download(d: &Dl) -> Res<()> {
    if let Ok(m) = std::fs::metadata(&d.dest) { if d.size.is_none_or(|s| s == m.len()) { return Ok(()); } }
    let _ = std::fs::create_dir_all(d.dest.parent().unwrap());
    let mut last = String::new();
    for _ in 0..3 {
        match net::get_bytes(&d.url) {
            Ok(buf) => {
                if let Some(want) = &d.sha1 {
                    if &sha1_smol::Sha1::from(&buf).digest().to_string() != want { last = "checksum mismatch".into(); continue; }
                }
                let tmp = d.dest.with_extension("part");
                std::fs::write(&tmp, &buf).map_err(|e| e.to_string())?;
                std::fs::rename(&tmp, &d.dest).map_err(|e| e.to_string())?;
                return Ok(());
            }
            Err(e) => last = e,
        }
    }
    Err(format!("Couldn't download {}: {last}", d.url))
}

// run f over items, n at a time, reporting progress
fn pool<T: Sync>(items: &[T], n: usize, stage: &str, progress: Progress, f: impl Fn(&T) -> Res<()> + Sync) -> Res<()> {
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let shown = AtomicUsize::new(0);
    let err: Mutex<Option<String>> = Mutex::new(None);
    std::thread::scope(|s| {
        for _ in 0..n.min(items.len()) {
            s.spawn(|| loop {
                if err.lock().unwrap().is_some() { break; }
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= items.len() { break; }
                if let Err(e) = f(&items[i]) { *err.lock().unwrap() = Some(e); break; }
                // threads finish out of order: only ever report a higher count
                let n = done.fetch_add(1, Ordering::Relaxed) + 1;
                if shown.fetch_max(n, Ordering::Relaxed) < n { progress(stage, n, items.len()); }
            });
        }
    });
    match err.into_inner().unwrap() { Some(e) => Err(e), None => Ok(()) }
}

// ------------------------------------------------------------------ versions

fn allowed(rules: Option<&Value>, features: &HashMap<&str, bool>) -> bool {
    let Some(rules) = rules.and_then(|r| r.as_array()) else { return true };
    if rules.is_empty() { return true; }
    let mut ok = false;
    for r in rules {
        let mut m = true;
        if let Some(os) = r.get("os") {
            if os.get("name").and_then(|x| x.as_str()).is_some_and(|n| n != OS) { m = false; }
            if os.get("arch").and_then(|x| x.as_str()).is_some_and(|a| a != "x64" && a != "x86_64") { m = false; }
        }
        if let Some(fs) = r.get("features").and_then(|x| x.as_object()) {
            for (k, v) in fs { if features.get(k.as_str()).copied().unwrap_or(false) != v.as_bool().unwrap_or(false) { m = false; } }
        }
        if m { ok = r.get("action").and_then(|x| x.as_str()) == Some("allow"); }
    }
    ok
}

fn manifest() -> Res<Value> {
    static M: OnceLock<Value> = OnceLock::new();
    if let Some(m) = M.get() { return Ok(m.clone()); }
    let m = net::get_json(MANIFEST)?;
    Ok(M.get_or_init(|| m).clone())
}

/// every release, newest first
pub fn releases() -> Res<Vec<String>> {
    Ok(manifest()?["versions"].as_array().ok_or("bad manifest")?.iter()
        .filter(|v| v["type"] == "release").filter_map(|v| v["id"].as_str().map(str::to_string)).collect())
}

fn vanilla_json(mc: &str) -> Res<Value> {
    let file = root().join("versions").join(mc).join(format!("{mc}.json"));
    if let Ok(b) = std::fs::read(&file) { if let Ok(v) = serde_json::from_slice(&b) { return Ok(v); } }
    let m = manifest()?;
    let v = m["versions"].as_array().and_then(|a| a.iter().find(|x| x["id"] == mc)).ok_or(format!("Minecraft {mc} doesn't exist"))?;
    cached_json(v["url"].as_str().unwrap_or(""), &file)
}

// Fabric / Quilt ship a small profile that sits on top of the vanilla version
fn loader_meta(loader: &str) -> Option<&'static str> {
    match loader {
        "Fabric" => Some("https://meta.fabricmc.net/v2/versions/loader"),
        "Quilt" => Some("https://meta.quiltmc.org/v3/versions/loader"),
        _ => None,
    }
}

fn loader_profile(loader: &str, mc: &str, wanted: &str) -> Res<Value> {
    let meta = loader_meta(loader).unwrap();
    let lv = if !wanted.is_empty() { wanted.to_string() } else {
        let list = net::get_json(&format!("{meta}/{mc}"))?;
        let list = list.as_array().cloned().unwrap_or_default();
        if list.is_empty() { return Err(format!("{loader} doesn't support Minecraft {mc} yet")); }
        let pick = list.iter().find(|x| x["loader"]["stable"] != false).unwrap_or(&list[0]);
        pick["loader"]["version"].as_str().unwrap_or("").to_string()
    };
    let file = root().join("versions").join(format!("{}-{lv}-{mc}", loader.to_lowercase())).join("profile.json");
    cached_json(&format!("{meta}/{mc}/{lv}/profile/json"), &file)
}

fn lib_key(name: &str) -> String {
    let p: Vec<&str> = name.split(':').collect();
    format!("{}:{}:{}", p.first().unwrap_or(&""), p.get(1).unwrap_or(&""), p.get(3).unwrap_or(&""))
}

fn resolve_version(inst: &crate::store::Instance) -> Res<Value> {
    let mut v = vanilla_json(&inst.version)?;
    if inst.loader.is_empty() || inst.loader == "Vanilla" { return Ok(v); }
    if loader_meta(&inst.loader).is_none() { return Err(format!("{} can't be launched yet: use Fabric, Quilt or Vanilla", inst.loader)); }
    let prof = loader_profile(&inst.loader, &inst.version, &inst.loader_version)?;
    let plibs = prof["libraries"].as_array().cloned().unwrap_or_default();
    let seen: std::collections::HashSet<String> = plibs.iter().filter_map(|l| l["name"].as_str()).map(lib_key).collect();
    let mut libs = plibs;
    libs.extend(v["libraries"].as_array().cloned().unwrap_or_default().into_iter()
        .filter(|l| !l["name"].as_str().is_some_and(|n| seen.contains(&lib_key(n)))));
    v["libraries"] = Value::Array(libs);
    v["mainClass"] = prof["mainClass"].clone();
    if v.get("arguments").is_some() {
        for k in ["game", "jvm"] {
            let mut a = v["arguments"][k].as_array().cloned().unwrap_or_default();
            a.extend(prof["arguments"][k].as_array().cloned().unwrap_or_default());
            v["arguments"][k] = Value::Array(a);
        }
    }
    Ok(v)
}

fn maven_path(name: &str) -> String {
    let p: Vec<&str> = name.split(':').collect();
    let (group, artifact, version) = (p[0], p[1], p.get(2).copied().unwrap_or(""));
    let file = match p.get(3) { Some(c) => format!("{artifact}-{version}-{c}.jar"), None => format!("{artifact}-{version}.jar") };
    format!("{}/{artifact}/{version}/{file}", group.replace('.', "/"))
}

struct Natives { jar: PathBuf, exclude: Vec<String> }

// what to download for the libraries, what goes on the classpath, and old-style native jars to unpack
fn plan_libraries(v: &Value) -> (Vec<Dl>, Vec<PathBuf>, Vec<Natives>) {
    let lib_dir = root().join("libraries");
    let (mut files, mut cp, mut natives) = (vec![], vec![], vec![]);
    let none = HashMap::new();
    for lib in v["libraries"].as_array().into_iter().flatten() {
        if !allowed(lib.get("rules"), &none) { continue; }
        let art = &lib["downloads"]["artifact"];
        let sha = |x: &Value| x["sha1"].as_str().map(str::to_string);
        if let Some(url) = art["url"].as_str().filter(|u| !u.is_empty()) {
            let dest = lib_dir.join(art["path"].as_str().unwrap_or(""));
            files.push(Dl { url: url.into(), dest: dest.clone(), sha1: sha(art), size: art["size"].as_u64() });
            cp.push(dest);
        } else if lib.get("downloads").is_none() {
            if let Some(name) = lib["name"].as_str() {   // Fabric / Quilt: plain maven coordinates
                let rel = maven_path(name);
                let dest = lib_dir.join(&rel);
                let base = lib["url"].as_str().unwrap_or("https://libraries.minecraft.net/").trim_end_matches('/');
                files.push(Dl { url: format!("{base}/{rel}"), dest: dest.clone(), sha1: sha(lib), size: lib["size"].as_u64() });
                cp.push(dest);
            }
        }
        // pre-1.19 LWJGL natives: a separate jar to unpack
        if let Some(nat) = lib["natives"][OS].as_str() {
            let c = &lib["downloads"]["classifiers"][nat.replace("${arch}", "64")];
            if let Some(url) = c["url"].as_str() {
                let dest = lib_dir.join(c["path"].as_str().unwrap_or(""));
                files.push(Dl { url: url.into(), dest: dest.clone(), sha1: sha(c), size: c["size"].as_u64() });
                let exclude = lib["extract"]["exclude"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect();
                natives.push(Natives { jar: dest, exclude });
            }
        }
    }
    let mut seen = std::collections::HashSet::new();
    cp.retain(|p| seen.insert(p.clone()));
    (files, cp, natives)
}

// ------------------------------------------------------------------ Java (Mojang's own runtimes)

fn ensure_java(component: &str, progress: Progress) -> Res<PathBuf> {
    let all = net::get_json(JAVA_ALL)?;
    let entry = &all[JAVA_PLATFORM][component][0];
    if entry.is_null() { return Err(format!("No Java runtime \"{component}\" for this system")); }
    let sha = entry["manifest"]["sha1"].as_str().unwrap_or("").to_string();
    let dir = root().join("runtime").join(component);
    let marker = dir.join(".installed");
    let java = dir.join(JAVA_BIN);
    if std::fs::read_to_string(&marker).ok().as_deref() == Some(sha.as_str()) && java.exists() { return Ok(java); }
    let manifest = net::get_json(entry["manifest"]["url"].as_str().unwrap_or(""))?;
    let items: Vec<(String, Value)> = manifest["files"].as_object().ok_or("bad Java manifest")?.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    for (rel, f) in &items { if f["type"] == "directory" { let _ = std::fs::create_dir_all(dir.join(rel)); } }
    let files: Vec<(Dl, bool)> = items.iter().filter(|(_, f)| f["type"] == "file").map(|(rel, f)| {
        let raw = &f["downloads"]["raw"];
        (Dl { url: raw["url"].as_str().unwrap_or("").into(), dest: dir.join(rel), sha1: raw["sha1"].as_str().map(str::to_string), size: raw["size"].as_u64() },
         f["executable"].as_bool().unwrap_or(false))
    }).collect();
    let name = format!("Java {}", entry["version"]["name"].as_str().unwrap_or(""));
    pool(&files, 16, &name, progress, |(d, exe)| {
        download(d)?;
        #[cfg(unix)] if *exe { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&d.dest, std::fs::Permissions::from_mode(0o755)); }
        #[cfg(not(unix))] let _ = exe;
        Ok(())
    })?;
    #[cfg(unix)]
    for (rel, f) in &items {
        if f["type"] != "link" { continue; }
        let dest = dir.join(rel);
        let _ = std::fs::remove_file(&dest);
        let _ = std::os::unix::fs::symlink(f["target"].as_str().unwrap_or(""), &dest);
    }
    let _ = std::fs::write(&marker, &sha);
    Ok(java)
}

// ------------------------------------------------------------------ which loader works with which version

// natural sort, newest first ("1.10" after "1.9")
fn newest_first(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |s: &str| s.split(|c: char| !c.is_ascii_alphanumeric()).map(|p| (p.parse::<u64>().ok(), p.to_string())).collect::<Vec<_>>();
    let (pa, pb) = (parts(a), parts(b));
    for (x, y) in pa.iter().zip(pb.iter()) {
        let o = match (x.0, y.0) { (Some(m), Some(n)) => m.cmp(&n), _ => x.1.cmp(&y.1) };
        if o != std::cmp::Ordering::Equal { return o.reverse(); }
    }
    pb.len().cmp(&pa.len())
}

// NeoForge numbers its builds after the game: 21.1.77 = 1.21.1, 21.0.x = 1.21, 26.3.0.114 = 26.3
fn neo_game(v: &str) -> Option<String> {
    let p: Vec<&str> = v.split('-').next()?.split('.').collect();
    let major: u32 = p.first()?.parse().ok()?;
    let minor = *p.get(1)?;
    if major >= 26 { return Some(format!("{major}.{minor}{}", p.get(2).filter(|x| **x != "0").map(|x| format!(".{x}")).unwrap_or_default())); }
    if major >= 20 { return Some(format!("1.{major}{}", if minor != "0" { format!(".{minor}") } else { String::new() })); }
    None
}

// loader → game version → its versions for that game (newest first); Fabric / Quilt lists stay empty (asked per version)
type Support = BTreeMap<String, BTreeMap<String, Vec<String>>>;
fn support() -> Support {
    static S: OnceLock<Support> = OnceLock::new();
    S.get_or_init(|| {
        let games = |url: &str| -> Vec<String> {
            net::get_json(url).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default().into_iter()
                .filter(|x| x["stable"] == true).filter_map(|x| x["version"].as_str().map(str::to_string)).collect()
        };
        let (fabric, quilt, forge_xml, neo) = std::thread::scope(|s| {
            let a = s.spawn(|| games("https://meta.fabricmc.net/v2/versions/game"));
            let b = s.spawn(|| games("https://meta.quiltmc.org/v3/versions/game"));
            let c = s.spawn(|| net::get_text(FORGE_META).unwrap_or_default());
            let d = s.spawn(|| net::get_json(NEO_META).ok().and_then(|v| v["versions"].as_array().cloned()).unwrap_or_default());
            (a.join().unwrap(), b.join().unwrap(), c.join().unwrap(), d.join().unwrap())
        });
        let mut forge: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for part in forge_xml.split("<version>").skip(1) {
            let v = part.split('<').next().unwrap_or("");
            if let Some((g, rest)) = v.split_once('-') { forge.entry(g.into()).or_default().push(rest.into()); }
        }
        let mut neoforge: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for v in neo.iter().filter_map(|x| x.as_str()) { if let Some(g) = neo_game(v) { neoforge.entry(g).or_default().push(v.into()); } }
        for m in [&mut forge, &mut neoforge] { for l in m.values_mut() { l.sort_by(|a, b| newest_first(a, b)); } }
        let mut s = Support::new();
        s.insert("Fabric".into(), fabric.into_iter().map(|v| (v, vec![])).collect());
        s.insert("Quilt".into(), quilt.into_iter().map(|v| (v, vec![])).collect());
        s.insert("Forge".into(), forge);
        s.insert("NeoForge".into(), neoforge);
        s
    }).clone()
}

/// game versions each loader supports (for the Mod loader list)
pub fn loader_games() -> HashMap<String, Vec<String>> {
    support().into_iter().map(|(k, m)| (k, m.into_keys().collect())).collect()
}

/// a loader's versions for one game version (newest first) and the one to use by default: Fabric's newest stable
/// build, Forge's own "recommended" pick, otherwise the newest that isn't a beta
pub fn loader_versions(loader: &str, mc: &str) -> Res<(Vec<String>, String)> {
    let (versions, mut rec): (Vec<String>, Option<String>) = if let Some(meta) = loader_meta(loader) {
        let list = net::get_json(&format!("{meta}/{mc}"))?.as_array().cloned().unwrap_or_default();
        let vs = list.iter().filter_map(|x| x["loader"]["version"].as_str().map(str::to_string)).collect();
        let rec = list.iter().find(|x| x["loader"]["stable"] == true).and_then(|x| x["loader"]["version"].as_str().map(str::to_string));
        (vs, rec)
    } else {
        let vs = support().get(loader).and_then(|m| m.get(mc)).cloned().unwrap_or_default();
        let mut rec = None;
        if loader == "Forge" {
            static P: OnceLock<Value> = OnceLock::new();
            let promos = P.get_or_init(|| net::get_json(FORGE_PROMOS).map(|v| v["promos"].clone()).unwrap_or(Value::Null));
            let pick = promos[format!("{mc}-recommended")].as_str().or(promos[format!("{mc}-latest")].as_str());
            if let Some(p) = pick { rec = vs.iter().find(|v| *v == p || v.starts_with(&format!("{p}-"))).cloned(); }
        }
        (vs, rec)
    };
    if rec.is_none() {
        rec = versions.iter().find(|v| { let l = v.to_lowercase(); !["beta", "alpha", "rc", "pre"].iter().any(|t| l.contains(t)) }).or(versions.first()).cloned();
    }
    Ok((versions, rec.unwrap_or_default()))
}

// ------------------------------------------------------------------ launch

pub struct Auth { pub name: String, pub uuid: String, pub token: String, pub xuid: String, pub offline: bool }

fn unzip(jar: &Path, dir: &Path, exclude: &[String]) -> Res<()> {
    let f = std::fs::File::open(jar).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| e.to_string())?;
        let name = e.name().map(|n| n.to_string()).unwrap_or_default();
        if e.is_dir() || exclude.iter().any(|x| name.starts_with(x.trim_end_matches('*'))) { continue; }
        let Some(rel) = e.enclosed_name() else { continue };
        let out = dir.join(rel);
        let _ = std::fs::create_dir_all(out.parent().unwrap());
        let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
        std::io::copy(&mut e, &mut w).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn fill(s: &str, vars: &HashMap<&str, String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("${") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find('}') {
            Some(j) => {
                let k = &after[..j];
                match vars.get(k) { Some(v) => out.push_str(v), None => { out.push_str("${"); out.push_str(k); out.push('}'); } }
                rest = &after[j + 1..];
            }
            None => { out.push_str(&rest[i..]); rest = ""; }
        }
    }
    out.push_str(rest);
    out
}

fn arg_list(list: &Value, vars: &HashMap<&str, String>, features: &HashMap<&str, bool>) -> Vec<String> {
    let mut out = vec![];
    for a in list.as_array().into_iter().flatten() {
        if let Some(s) = a.as_str() { out.push(fill(s, vars)); }
        else if allowed(a.get("rules"), features) {
            match &a["value"] {
                Value::String(s) => out.push(fill(s, vars)),
                Value::Array(xs) => out.extend(xs.iter().filter_map(|x| x.as_str()).map(|s| fill(s, vars))),
                _ => {}
            }
        }
    }
    out
}

/// Download what's missing and start the game; returns the running process (its output goes to launcher.log).
pub fn launch(inst: &crate::store::Instance, opts: &crate::store::Settings, auth: &Auth, progress: Progress, dry_run: bool) -> Res<(std::process::Child, PathBuf)> {
    let v = resolve_version(inst)?;

    progress("Libraries", 0, 1);
    let (mut files, cp, natives) = plan_libraries(&v);
    let client = root().join("versions").join(&inst.version).join(format!("{}.jar", inst.version));
    let c = &v["downloads"]["client"];
    files.push(Dl { url: c["url"].as_str().unwrap_or("").into(), dest: client.clone(), sha1: c["sha1"].as_str().map(str::to_string), size: c["size"].as_u64() });
    pool(&files, 16, "Libraries", progress, download)?;

    let assets = root().join("assets");
    let ai = &v["assetIndex"];
    let index_id = ai["id"].as_str().unwrap_or("legacy").to_string();
    let index = cached_json(ai["url"].as_str().unwrap_or(""), &assets.join("indexes").join(format!("{index_id}.json")))?;
    let mut by_hash: BTreeMap<String, u64> = BTreeMap::new();   // names can share a file
    for o in index["objects"].as_object().into_iter().flatten().map(|(_, o)| o) {
        if let Some(h) = o["hash"].as_str() { by_hash.insert(h.into(), o["size"].as_u64().unwrap_or(0)); }
    }
    let objects: Vec<Dl> = by_hash.into_iter().map(|(h, size)| Dl {
        url: format!("{RESOURCES}/{}/{h}", &h[..2]), dest: assets.join("objects").join(&h[..2]).join(&h), sha1: Some(h), size: Some(size),
    }).collect();
    pool(&objects, 32, "Assets", progress, download)?;

    let java = if !opts.java_path.trim().is_empty() { PathBuf::from(opts.java_path.trim()) }
        else { ensure_java(v["javaVersion"]["component"].as_str().unwrap_or("jre-legacy"), progress)? };

    let game_dir = make_instance_dirs(&inst.id);
    progress("Mods", 1, 1);
    let want: &[&str] = if inst.capes_mod { &[crate::mods::MINECRAFTCAPES] } else { &[] };
    let mods_note = crate::mods::sync(&game_dir, &inst.version, &inst.loader, want);
    let natives_dir = root().join("natives").join(&inst.version);
    let _ = std::fs::create_dir_all(&natives_dir);
    for n in &natives { unzip(&n.jar, &natives_dir, &n.exclude)?; }

    progress("Starting", 1, 1);
    let p = |x: &Path| x.to_string_lossy().to_string();
    let mut classpath: Vec<String> = cp.iter().map(|x| p(x)).collect();
    classpath.push(p(&client));
    let vars: HashMap<&str, String> = HashMap::from([
        ("auth_player_name", auth.name.clone()), ("version_name", inst.version.clone()),
        ("game_directory", p(&game_dir)), ("assets_root", p(&assets)), ("game_assets", p(&assets)),
        ("assets_index_name", index_id), ("auth_uuid", auth.uuid.clone()),
        ("auth_access_token", auth.token.clone()), ("auth_session", auth.token.clone()),
        ("clientid", String::new()), ("auth_xuid", auth.xuid.clone()),
        ("user_type", if auth.offline { "legacy" } else { "msa" }.into()),
        ("version_type", v["type"].as_str().unwrap_or("release").into()),
        ("natives_directory", p(&natives_dir)), ("launcher_name", "rip".into()), ("launcher_version", "1.0".into()),
        ("classpath", classpath.join(CP_SEP)), ("classpath_separator", CP_SEP.into()),
        ("library_directory", p(&root().join("libraries"))),
        ("resolution_width", opts.width.max(1).to_string()), ("resolution_height", opts.height.max(1).to_string()),
        ("user_properties", "{}".into()),
    ]);
    let features = HashMap::from([("has_custom_resolution", true)]);
    let mut jvm = vec![format!("-Xmx{}M", opts.memory.max(512))];
    jvm.extend(opts.jvm_args.split_whitespace().map(str::to_string));
    let game: Vec<String>;
    if let Some(args) = v.get("arguments") {
        jvm.extend(arg_list(&args["jvm"], &vars, &features));
        game = arg_list(&args["game"], &vars, &features);
    } else {   // up to 1.12: one argument string, and the classpath / natives are ours to pass
        jvm.extend([format!("-Djava.library.path={}", vars["natives_directory"]), "-cp".into(), vars["classpath"].clone()]);
        let mut g: Vec<String> = fill(v["minecraftArguments"].as_str().unwrap_or(""), &vars).split(' ').map(str::to_string).collect();
        g.extend(["--width".into(), vars["resolution_width"].clone(), "--height".into(), vars["resolution_height"].clone()]);
        game = g;
    }
    let main_class = v["mainClass"].as_str().ok_or("version has no main class")?.to_string();
    let mut args = jvm;
    args.push(main_class);
    args.extend(game);

    let log_path = game_dir.join("launcher.log");
    if dry_run {
        let shown: Vec<String> = args.iter().enumerate().map(|(i, a)| if i > 0 && args[i - 1] == "--accessToken" { "<token>".into() } else { a.clone() }).collect();
        let note = mods_note.map(|n| format!("[rip] {n}\n")).unwrap_or_default();
        let _ = std::fs::write(&log_path, format!("{note}{}\n{}\n", p(&java), shown.join("\n")));
        return Err("dry run".into());
    }
    let mut log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
    if let Some(n) = &mods_note { use std::io::Write; let _ = writeln!(log, "[rip] {n}"); }
    let mut cmd = std::process::Command::new(&java);
    cmd.args(&args).current_dir(&game_dir).stdin(std::process::Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
    #[cfg(unix)] { use std::os::unix::process::CommandExt; cmd.process_group(0); }   // keeps running if rip closes
    #[cfg(windows)] { use std::os::windows::process::CommandExt; cmd.creation_flags(0x0800_0000); }   // no console window
    let child = cmd.spawn().map_err(|e| format!("Couldn't start Java ({}): {e}", p(&java)))?;
    Ok((child, game_dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neo_versions() {
        assert_eq!(neo_game("21.1.77").as_deref(), Some("1.21.1"));
        assert_eq!(neo_game("21.0.3-beta").as_deref(), Some("1.21"));
        assert_eq!(neo_game("26.3.0.114").as_deref(), Some("26.3"));
        assert_eq!(neo_game("0.25w14craftmine.3-beta"), None);
    }
    #[test]
    fn natural_sort() {
        let mut v = vec!["47.4.9", "47.4.28", "47.4.29", "47.10.1"];
        v.sort_by(|a, b| newest_first(a, b));
        assert_eq!(v, ["47.10.1", "47.4.29", "47.4.28", "47.4.9"]);
    }
    #[test]
    fn fills_vars() {
        let vars = HashMap::from([("a", "1".to_string())]);
        assert_eq!(fill("x${a}y${b}", &vars), "x1y${b}");
    }
}
