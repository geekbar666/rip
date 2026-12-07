// Mods rip puts into an instance by itself, from Modrinth: the MinecraftCapes mod (capes from
// minecraftcapes.net show in-game) plus what it needs (Fabric API). Each launch fetches the newest build
// for the instance's game version + loader; the files rip added are listed in mods/.rip-mods.json so
// they get updated or removed later, and mods you put there yourself are never touched.
use crate::net::{self, Res};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

const API: &str = "https://api.modrinth.com/v2";
pub const MINECRAFTCAPES: &str = "9gNVPfzw";
const MANAGED: &str = ".rip-mods.json";

/// Modrinth's loader names for a rip loader (Quilt runs Fabric mods too); None = no mods possible
fn loaders(loader: &str) -> Option<Vec<&'static str>> {
    match loader {
        "Fabric" => Some(vec!["fabric"]),
        "Quilt" => Some(vec!["quilt", "fabric"]),
        "Forge" => Some(vec!["forge"]),
        "NeoForge" => Some(vec!["neoforge"]),
        _ => None,
    }
}
pub fn supported(loader: &str) -> bool { loaders(loader).is_some() }

fn enc(v: &Value) -> String {
    v.to_string().bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// the newest build of a project for this game version + loader: (file name, url, sha1, required project ids)
fn newest(project: &str, mc: &str, loaders: &[&str]) -> Res<Option<(String, String, String, Vec<String>)>> {
    let url = format!("{API}/project/{project}/version?loaders={}&game_versions={}", enc(&json!(loaders)), enc(&json!([mc])));
    let list = net::get_json(&url)?;
    let Some(v) = list.as_array().and_then(|l| l.first()) else { return Ok(None) };
    let files = v["files"].as_array().cloned().unwrap_or_default();
    let Some(f) = files.iter().find(|f| f["primary"].as_bool() == Some(true)).or(files.first()) else { return Ok(None) };
    let name: String = f["filename"].as_str().unwrap_or("mod.jar").chars().map(|c| if "/\\:".contains(c) { '_' } else { c }).collect();
    let deps = v["dependencies"].as_array().into_iter().flatten()
        .filter(|d| d["dependency_type"] == "required").filter_map(|d| d["project_id"].as_str().map(str::to_string)).collect();
    Ok(Some((name, f["url"].as_str().unwrap_or("").into(), f["hashes"]["sha1"].as_str().unwrap_or("").into(), deps)))
}

/// Modrinth projects of the jars already in mods/ (skipping the given files), by their sha1
fn projects_present(dir: &Path, skip: &HashSet<String>) -> HashSet<String> {
    let hashes: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.ends_with(".jar") && !skip.contains(n)))
        .filter_map(|e| std::fs::read(e.path()).ok()).map(|b| sha1_smol::Sha1::from(&b).digest().to_string()).collect();
    if hashes.is_empty() { return HashSet::new(); }
    net::post_json(&format!("{API}/version_files"), &json!({ "hashes": hashes, "algorithm": "sha1" })).ok()
        .and_then(|v| v.as_object().map(|m| m.values().filter_map(|x| x["project_id"].as_str().map(str::to_string)).collect()))
        .unwrap_or_default()
}

/// Bring the instance's rip-added mods in line: `want` = the projects it should have (with their
/// dependencies), empty = remove them all. Returns a note when something couldn't be done.
pub fn sync(game_dir: &Path, mc: &str, loader: &str, want: &[&str]) -> Option<String> {
    let dir = game_dir.join("mods");
    let _ = std::fs::create_dir_all(&dir);
    let list_file = dir.join(MANAGED);
    let mut managed: BTreeMap<String, String> = std::fs::read(&list_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let save = |m: &BTreeMap<String, String>| {
        if m.is_empty() { let _ = std::fs::remove_file(&list_file); } else { let _ = std::fs::write(&list_file, serde_json::to_vec_pretty(m).unwrap()); }
    };
    let ldrs = loaders(loader).filter(|_| !want.is_empty());

    // what should be there: the projects and everything they require (offline → keep what we have)
    let mut wanted: BTreeMap<String, (String, String, String)> = BTreeMap::new();
    if let Some(l) = &ldrs {
        let mut todo: Vec<String> = want.iter().map(|s| s.to_string()).collect();
        let mut seen = HashSet::new();
        let ours: HashSet<String> = managed.values().cloned().collect();
        let present = projects_present(&dir, &ours);
        while let Some(p) = todo.pop() {
            if !seen.insert(p.clone()) || present.contains(&p) { continue; }   // already there (you added it yourself)
            match newest(&p, mc, l) {
                Ok(Some((name, url, sha1, deps))) => { wanted.insert(p, (name, url, sha1)); todo.extend(deps); }
                Ok(None) if want.contains(&p.as_str()) => return Some(format!("MinecraftCapes has no build for {loader} {mc}")),
                Ok(None) => {}
                Err(_) => return Some("Couldn't reach Modrinth: mods not updated".into()),
            }
        }
    }

    // remove what's no longer wanted or outdated, then fetch what's missing
    for (p, file) in managed.clone() {
        if wanted.get(&p).is_none_or(|w| w.0 != file) { let _ = std::fs::remove_file(dir.join(&file)); managed.remove(&p); }
    }
    let mut note = None;
    for (p, (name, url, sha1)) in wanted {
        let dest = dir.join(&name);
        if managed.get(&p) == Some(&name) && dest.exists() { continue; }
        let got = net::get_bytes(&url).and_then(|b| {
            if !sha1.is_empty() && sha1_smol::Sha1::from(&b).digest().to_string() != sha1 { return Err("checksum mismatch".into()); }
            std::fs::write(&dest, b).map_err(|e| e.to_string())
        });
        match got { Ok(()) => { managed.insert(p, name); } Err(e) => note = Some(format!("Couldn't download {name}: {e}")) }
    }
    save(&managed);
    note
}

/// The cape you see on yourself in-game, without touching minecraftcapes.net. `cape` = a PNG to wear
/// (one of rip's capes), or None = show no MinecraftCapes capes (your Mojang cape, if any, shows instead).
/// The mod keeps every cape it downloads in config/minecraftcapes/capes/<2>/<hash of its url> and never
/// re-checks a file that's there, so rip writes its picture under the name of your MinecraftCapes cape.
/// Only you see it; other players still see what's on the site. `player` = uuid (32 hex) and name.
pub fn local_cape(game_dir: &Path, uuid_hex: &str, name: &str, cape: Option<&[u8]>) -> Option<String> {
    let dir = game_dir.join("config").join("minecraftcapes");
    let _ = std::fs::create_dir_all(&dir);
    let cfg = dir.join("minecraftcapes.json");
    let mut c: Value = std::fs::read(&cfg).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object)
        .unwrap_or_else(|| json!({ "capeVisible": true, "earsVisible": true }));
    c["capeVisible"] = json!(cape.is_some());
    let _ = std::fs::write(&cfg, serde_json::to_vec(&c).unwrap());
    let png = cape?;
    // the mod asks by uuid for real (version 4) uuids, by name otherwise
    let id = if uuid_hex.len() == 32 && uuid_hex.as_bytes()[12] == b'4' { uuid_hex.to_string() } else { name.to_string() };
    let prof = match net::get_json(&format!("https://api.minecraftcapes.net/profile/{id}")) {
        Ok(p) => p,
        Err(_) => return Some("Couldn't reach MinecraftCapes: cape not changed".into()),
    };
    let Some(url) = prof["cape_url"].as_str() else {
        return Some("Your cape only shows in-game once you have a cape on minecraftcapes.net (any cape: rip swaps it for yours)".into());
    };
    let hash = url.rsplit('/').next().unwrap_or("");
    if hash.is_empty() || hash.contains("..") { return None; }
    let file = dir.join("capes").join(if hash.len() > 2 { &hash[..2] } else { "xx" }).join(hash);
    let _ = std::fs::create_dir_all(file.parent().unwrap());
    std::fs::write(&file, png).err().map(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn encodes_query() { assert_eq!(super::enc(&serde_json::json!(["fabric"])), "%5B%22fabric%22%5D"); }
}
