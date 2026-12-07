// HTTP helpers: one shared agent (rustls, so no OpenSSL on Windows), JSON in and out, errors as plain strings.
use serde_json::Value;
use std::sync::OnceLock;
use std::time::Duration;

pub type Res<T> = Result<T, String>;

fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| {
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(120)))
            .user_agent("rip-launcher/1.0")
            .build()
            .into()
    })
}

fn body_json(mut r: ureq::http::Response<ureq::Body>, url: &str) -> Res<Value> {
    let status = r.status().as_u16();
    let text = r.body_mut().with_config().limit(64 << 20).read_to_string().map_err(|e| format!("{url}: {e}"))?;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if status >= 400 {
        let msg = ["error_description", "errorMessage", "error"].iter()
            .find_map(|k| v.get(*k).and_then(|x| x.as_str()).map(str::to_string))
            .unwrap_or_else(|| format!("{url}: HTTP {status}"));
        let code = v.get("error").and_then(|x| x.as_str()).unwrap_or("");
        return Err(if code.is_empty() { msg } else { format!("{code}|{msg}") });
    }
    if v.is_null() { return Err(format!("{url}: not JSON")); }
    Ok(v)
}

pub fn get_json(url: &str) -> Res<Value> {
    let r = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    body_json(r, url)
}

pub fn get_json_auth(url: &str, bearer: &str) -> Res<(u16, Value)> {
    let mut r = agent().get(url).header("Authorization", format!("Bearer {bearer}")).call().map_err(|e| format!("{url}: {e}"))?;
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap_or_default();
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

pub fn get_bytes(url: &str) -> Res<Vec<u8>> {
    let mut r = agent().get(url).call().map_err(|e| format!("{url}: {e}"))?;
    let status = r.status().as_u16();
    if status >= 400 { return Err(format!("{url}: HTTP {status}")); }
    r.body_mut().with_config().limit(1 << 30).read_to_vec().map_err(|e| format!("{url}: {e}"))
}

pub fn get_text(url: &str) -> Res<String> {
    String::from_utf8(get_bytes(url)?).map_err(|e| e.to_string())
}

pub fn post_form(url: &str, form: &[(&str, &str)]) -> Res<Value> {
    let r = agent().post(url).send_form(form.iter().copied()).map_err(|e| format!("{url}: {e}"))?;
    body_json(r, url)
}

pub fn post_json(url: &str, body: &Value) -> Res<Value> {
    let r = agent().post(url).header("Accept", "application/json").send_json(body).map_err(|e| format!("{url}: {e}"))?;
    body_json(r, url)
}

/// an authorized request with any method and body; returns (status, JSON or Null)
pub fn send_auth(method: &str, url: &str, bearer: &str, content_type: Option<&str>, body: &[u8]) -> Res<(u16, Value)> {
    let req = ureq::http::Request::builder().method(method).uri(url)
        .header("Authorization", format!("Bearer {bearer}")).header("Accept", "application/json");
    let req = match content_type { Some(c) => req.header("Content-Type", c), None => req };
    let req = req.body(body.to_vec()).map_err(|e| e.to_string())?;
    let mut r = agent().run(req).map_err(|e| format!("{url}: {e}"))?;
    let status = r.status().as_u16();
    let text = r.body_mut().read_to_string().unwrap_or_default();
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}
