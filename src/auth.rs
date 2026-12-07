// Accounts: Microsoft sign-in (device code → Xbox Live → XSTS → Minecraft), token refresh, offline players.
// Saved in <data>/accounts.json, same layout as the Electron launcher's file.
use crate::net::{self, Res};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CLIENT_ID: &str = "c7926737-efd0-4ceb-a6e9-4acb7fa5c1ed";
const SCOPE: &str = "XboxLive.signin offline_access";

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub name: String,
    #[serde(default)] pub skins: Vec<Value>,
    #[serde(default)] pub capes: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub access_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub refresh_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub expires_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub xuid: Option<String>,
    #[serde(default)] pub offline: bool,
    /// the last skin rip put on the account: "<sha1>:<variant> <texture url Mojang gave it>"
    #[serde(default, skip_serializing_if = "Option::is_none")] pub rip_skin: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct File { #[serde(default)] accounts: Vec<Account>, #[serde(default)] active_id: Option<String> }

fn path() -> PathBuf { crate::store::data_dir().join("accounts.json") }
fn read() -> File { std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() }
fn write(f: &File) {
    let p = path();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(&json!(f)).unwrap()).is_ok() { let _ = std::fs::rename(tmp, p); }
}

pub fn list() -> (Vec<Account>, Option<String>) { let f = read(); (f.accounts, f.active_id) }
pub fn active() -> Option<Account> { let f = read(); f.accounts.into_iter().find(|a| Some(&a.id) == f.active_id.as_ref()) }
pub fn save(a: Account) {
    let mut f = read();
    match f.accounts.iter_mut().find(|x| x.id == a.id) { Some(x) => *x = a.clone(), None => f.accounts.push(a.clone()) }
    f.active_id = Some(a.id);
    write(&f);
}
pub fn remove(id: &str) {
    let mut f = read();
    f.accounts.retain(|a| a.id != id);
    if f.active_id.as_deref() == Some(id) { f.active_id = f.accounts.first().map(|a| a.id.clone()); }
    write(&f);
}
pub fn set_active(id: &str) { let mut f = read(); f.active_id = Some(id.to_string()); write(&f); }

fn now_ms() -> f64 { SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as f64 }

// md5 of the name, like the Electron launcher, so offline players keep their id (and their UUID in game)
pub fn offline(name: &str) -> Account {
    let clean: String = name.trim().chars().take(16).collect();
    let clean = if clean.is_empty() { "Player".to_string() } else { clean };
    Account { id: format!("offline_{:032x}", md5(clean.as_bytes())), name: clean, offline: true, ..Default::default() }
}

/// The UUID the game gets: the profile id for Microsoft accounts, one made from the name offline.
pub fn uuid_of(a: &Account) -> String {
    let hex = a.id.trim_start_matches("offline_");
    if hex.len() == 32 { format!("{}-{}-{}-{}-{}", &hex[0..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]) } else { hex.to_string() }
}

// ------------------------------------------------------------------ Microsoft → Minecraft

pub struct DeviceCode { pub user_code: String, pub uri: String }

fn split_err(e: &str) -> (&str, &str) { e.split_once('|').unwrap_or(("", e)) }
fn s(v: &Value, ptr: &str) -> Res<String> {
    v.pointer(ptr).and_then(|x| x.as_str()).map(str::to_string).ok_or_else(|| format!("unexpected reply (no {ptr})"))
}

fn xbox_to_minecraft(ms_access: &str) -> Res<(String, f64, String)> {
    let xbl = net::post_json("https://user.auth.xboxlive.com/user/authenticate", &json!({
        "Properties": { "AuthMethod": "RPS", "SiteName": "user.auth.xboxlive.com", "RpsTicket": format!("d={ms_access}") },
        "RelyingParty": "http://auth.xboxlive.com", "TokenType": "JWT" }))?;
    let uhs = s(&xbl, "/DisplayClaims/xui/0/uhs")?;
    let xsts = net::post_json("https://xsts.auth.xboxlive.com/xsts/authorize", &json!({
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [s(&xbl, "/Token")?] },
        "RelyingParty": "rp://api.minecraftservices.com/", "TokenType": "JWT" }))?;
    let xuid = xsts.pointer("/DisplayClaims/xui/0/xid").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let mc = net::post_json("https://api.minecraftservices.com/authentication/login_with_xbox",
        &json!({ "identityToken": format!("XBL3.0 x={uhs};{}", s(&xsts, "/Token")?) }))?;
    let expires = mc.get("expires_in").and_then(|x| x.as_f64()).unwrap_or(86400.0);
    Ok((s(&mc, "/access_token")?, now_ms() + expires * 1000.0, xuid))
}

/// Sign in with a code shown to the user (they enter it at microsoft.com/link); blocks until done.
pub fn login(on_code: impl FnOnce(DeviceCode)) -> Res<Account> {
    let dev = net::post_form("https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode", &[("client_id", CLIENT_ID), ("scope", SCOPE)])?;
    let device_code = s(&dev, "/device_code")?;
    let mut interval = dev.get("interval").and_then(|x| x.as_u64()).unwrap_or(5);
    let deadline = now_ms() + dev.get("expires_in").and_then(|x| x.as_f64()).unwrap_or(900.0) * 1000.0;
    on_code(DeviceCode { user_code: s(&dev, "/user_code")?, uri: s(&dev, "/verification_uri")? });
    let tok = loop {
        if now_ms() > deadline { return Err("The code expired before sign-in finished".into()); }
        std::thread::sleep(Duration::from_secs(interval));
        match net::post_form("https://login.microsoftonline.com/consumers/oauth2/v2.0/token", &[
            ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("client_id", CLIENT_ID), ("device_code", &device_code)]) {
            Ok(t) => break t,
            Err(e) => match split_err(&e).0 {
                "authorization_pending" => continue,
                "slow_down" => { interval += 5; continue }
                _ => return Err(split_err(&e).1.to_string()),
            },
        }
    };
    let (access, expires, xuid) = xbox_to_minecraft(&s(&tok, "/access_token")?)?;
    let (status, prof) = net::get_json_auth("https://api.minecraftservices.com/minecraft/profile", &access)?;
    if status == 404 { return Err("This Microsoft account doesn't own Minecraft".into()); }
    Ok(Account {
        id: s(&prof, "/id")?, name: s(&prof, "/name")?,
        skins: prof.get("skins").and_then(|x| x.as_array()).cloned().unwrap_or_default(),
        capes: prof.get("capes").and_then(|x| x.as_array()).cloned().unwrap_or_default(),
        access_token: Some(access), refresh_token: tok.get("refresh_token").and_then(|x| x.as_str()).map(str::to_string),
        expires_at: Some(expires), xuid: Some(xuid), offline: false, rip_skin: None,
    })
}

/// Minecraft tokens last about a day: get a fresh one from the saved Microsoft refresh token.
pub fn refresh(a: &Account) -> Res<Account> {
    if a.offline || a.expires_at.is_some_and(|t| t - now_ms() > 600_000.0) { return Ok(a.clone()); }
    let rt = a.refresh_token.as_deref().ok_or("Sign in with Microsoft again")?;
    let tok = net::post_form("https://login.microsoftonline.com/consumers/oauth2/v2.0/token", &[
        ("grant_type", "refresh_token"), ("client_id", CLIENT_ID), ("scope", SCOPE), ("refresh_token", rt)])
        .map_err(|e| format!("Sign in with Microsoft again ({})", split_err(&e).1))?;
    let (access, expires, xuid) = xbox_to_minecraft(&s(&tok, "/access_token")?)?;
    Ok(Account {
        access_token: Some(access), expires_at: Some(expires),
        refresh_token: tok.get("refresh_token").and_then(|x| x.as_str()).map(str::to_string).or(a.refresh_token.clone()),
        xuid: if xuid.is_empty() { a.xuid.clone() } else { Some(xuid) },
        ..a.clone()
    })
}

// ------------------------------------------------------------------ skin + cape on the account

const PROFILE: &str = "https://api.minecraftservices.com/minecraft/profile";

/// what the account's cape should be: one of its Mojang capes (by id), or none showing
pub enum CapeWant { Mojang(String), Hidden }

fn active_url(prof: &Value, key: &str) -> Option<String> {
    prof[key].as_array()?.iter().find(|x| x["state"] == "ACTIVE").and_then(|x| x["url"].as_str()).map(str::to_string)
}
fn active_id(prof: &Value, key: &str) -> Option<String> {
    prof[key].as_array()?.iter().find(|x| x["state"] == "ACTIVE").and_then(|x| x["id"].as_str()).map(str::to_string)
}
fn check(r: Res<(u16, Value)>, what: &str) -> Res<Value> {
    let (status, v) = r?;
    if status == 429 { return Err(format!("Mojang says slow down: {what} later")); }
    if status >= 400 {
        let msg = v["errorMessage"].as_str().or(v["error"].as_str()).unwrap_or("");
        return Err(format!("Couldn't {what} (HTTP {status}{}{msg})", if msg.is_empty() { "" } else { ": " }));
    }
    Ok(v)
}

/// Put a skin (PNG + "slim" / "classic") and cape on a Microsoft account, skipping what's already right.
/// Returns the account with its new skins / capes and what changed (for the status line).
pub fn apply_look(a: &Account, skin: Option<(&[u8], &str)>, cape: Option<CapeWant>) -> Res<(Account, Vec<&'static str>)> {
    let token = a.access_token.as_deref().ok_or("Sign in with Microsoft again")?;
    let mut prof = check(net::get_json_auth(PROFILE, token), "read your profile")?;
    let mut a = a.clone();
    let mut done = vec![];
    if let Some((png, variant)) = skin {
        let key = format!("{}:{variant}", sha1_smol::Sha1::from(png).digest());
        let same = a.rip_skin.as_deref().and_then(|r| r.split_once(' '))
            .is_some_and(|(k, url)| k == key && active_url(&prof, "skins").as_deref() == Some(url));
        if !same {
            let b = "----rip-skin-upload";
            let mut body = format!("--{b}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{variant}\r\n--{b}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\nContent-Type: image/png\r\n\r\n").into_bytes();
            body.extend_from_slice(png);
            body.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
            prof = check(net::send_auth("POST", &format!("{PROFILE}/skins"), token, Some(&format!("multipart/form-data; boundary={b}")), &body), "upload your skin")?;
            a.rip_skin = active_url(&prof, "skins").map(|u| format!("{key} {u}"));
            done.push("skin");
        }
    }
    match cape {
        Some(CapeWant::Mojang(id)) if active_id(&prof, "capes").as_deref() != Some(&id) => {
            let body = json!({ "capeId": id }).to_string();
            prof = check(net::send_auth("PUT", &format!("{PROFILE}/capes/active"), token, Some("application/json"), body.as_bytes()), "set your cape")?;
            done.push("cape");
        }
        Some(CapeWant::Hidden) if active_id(&prof, "capes").is_some() => {
            prof = check(net::send_auth("DELETE", &format!("{PROFILE}/capes/active"), token, None, &[]), "hide your cape")?;
            done.push("cape");
        }
        _ => {}
    }
    if let Some(x) = prof["skins"].as_array() { a.skins = x.clone(); }
    if let Some(x) = prof["capes"].as_array() { a.capes = x.clone(); }
    Ok((a, done))
}

// ------------------------------------------------------------------ md5 (only for offline ids)

fn md5(input: &[u8]) -> u128 {
    const S: [u32; 64] = [7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21];
    let k: Vec<u32> = (0..64).map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32).collect();
    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    let mut msg = input.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 { msg.push(0); }
    msg.extend_from_slice(&((input.len() as u64) * 8).to_le_bytes());
    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk.chunks(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f2 = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d; d = c; c = b;
            b = b.wrapping_add(f2.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a); b0 = b0.wrapping_add(b); c0 = c0.wrapping_add(c); d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[..4].copy_from_slice(&a0.to_le_bytes()); out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes()); out[12..].copy_from_slice(&d0.to_le_bytes());
    u128::from_be_bytes(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn md5_known_values() {
        assert_eq!(format!("{:032x}", super::md5(b"")), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(format!("{:032x}", super::md5(b"abc")), "900150983cd24fb0d6963f7d28e17f72");
    }
}
