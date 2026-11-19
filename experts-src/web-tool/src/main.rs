//! web: the internet for every component, through Windows' own curl.exe (TLS by the OS,
//! nothing to compile, nothing to install).
//!
//! - web.search       keyless search (DuckDuckGo HTML); providers are pluggable
//! - web.fetch        a page as readable text
//! - knowledge.lookup Wikipedia summaries (any language)
//! - api.call         HTTP JSON; non-GET needs approval when required
//! - url.watch        poll a URL and emit url.changed
//!
//! Loopback and private-network addresses are refused unless listed in
//! permissions.net.hosts: a component must not reach the Core's own API (or a router)
//! through this tool.

use acp::{approved, invalid, needs_approval, str_field, Component, Core, Grant, Out, Result};
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

fn err(code: &'static str, m: impl Into<String>) -> acp::Error {
    acp::Error { code, message: m.into() }
}

pub fn pct(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn unpct(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let h = rest.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let h = if h.starts_with('[') { h.split(']').next()?.trim_start_matches('[') } else { h.split(':').next()? };
    Some(h.to_lowercase())
}

fn private_host(h: &str) -> bool {
    if h == "localhost" || h.ends_with(".localhost") || h == "::1" || h == "0.0.0.0" || h.starts_with("fe80:") || h.starts_with("fc") || h.starts_with("fd") {
        return true;
    }
    let p: Vec<u8> = h.split('.').filter_map(|x| x.parse().ok()).collect();
    p.len() == 4 && (p[0] == 127 || p[0] == 10 || (p[0] == 192 && p[1] == 168) || (p[0] == 172 && (16..=31).contains(&p[1])) || (p[0] == 169 && p[1] == 254))
}

struct Resp {
    status: u16,
    body: String,
    content_type: String,
}

fn http(method: &str, url: &str, headers: &[(String, String)], body: Option<&str>, timeout_s: u64) -> Result<Resp> {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args(["-sS", "-L", "--max-redirs", "5", "--compressed", "--max-time", &timeout_s.to_string(), "-A", UA, "-X", method])
        .args(["-w", "\n\u{1}%{http_code}\u{1}%{content_type}"])
        .arg("--proto").arg("=http,https");
    for (k, v) in headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }
    if body.is_some() {
        cmd.args(["--data-binary", "@-"]);
    }
    cmd.arg("--").arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| err("NOT_READY", format!("curl not available: {e}")))?;
    if let Some(b) = body {
        use std::io::Write;
        let _ = child.stdin.take().unwrap().write_all(b.as_bytes());
    } else {
        drop(child.stdin.take());
    }
    let out = child.wait_with_output().map_err(|e| err("INTERNAL", e.to_string()))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let Some((body, meta)) = text.rsplit_once("\n\u{1}") else {
        return Err(err("UNAVAILABLE", format!("request failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
    };
    let (code, ctype) = meta.split_once('\u{1}').unwrap_or((meta, ""));
    let status: u16 = code.trim().parse().unwrap_or(0);
    if status == 0 {
        return Err(err("UNAVAILABLE", format!("request failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(Resp { status, body: body.to_string(), content_type: ctype.to_string() })
}

fn entities(s: &str) -> String {
    let mut out = s.replace("&nbsp;", " ").replace("&quot;", "\"").replace("&#39;", "'").replace("&#x27;", "'").replace("&lt;", "<").replace("&gt;", ">");
    // numeric entities
    while let Some(i) = out.find("&#") {
        let Some(j) = out[i..].find(';').map(|j| i + j) else { break };
        let num = &out[i + 2..j];
        let c = if let Some(h) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) { u32::from_str_radix(h, 16).ok() } else { num.parse().ok() };
        match c.and_then(char::from_u32) {
            Some(c) => out.replace_range(i..=j, &c.to_string()),
            None => break,
        }
    }
    out.replace("&amp;", "&")
}

/// Readable text of an HTML page: no scripts/styles, block tags as line breaks.
pub fn html_text(html: &str) -> (String, String) {
    let lower = html.to_lowercase();
    let title = lower.find("<title").and_then(|i| {
        let s = html[i..].find('>')? + i + 1;
        let e = lower[s..].find("</title")? + s;
        Some(entities(html[s..e].trim()))
    }).unwrap_or_default();
    let mut out = String::new();
    let (mut i, b) = (0, html.as_bytes());
    while i < b.len() {
        if b[i] == b'<' {
            let rest = &lower[i..];
            for skip in ["<script", "<style", "<noscript", "<svg", "<head"] {
                if rest.starts_with(skip) {
                    let close = format!("</{}", &skip[1..]);
                    if let Some(e) = rest.find(&close) {
                        i += e;
                    }
                    break;
                }
            }
            let end = lower[i..].find('>').map_or(b.len(), |e| i + e + 1);
            let tag = &lower[i..end.min(lower.len())];
            if ["<br", "<p", "</p", "<li", "<h1", "<h2", "<h3", "<h4", "<tr", "<div", "</div", "<section", "<article"].iter().any(|t| tag.starts_with(t)) {
                out.push('\n');
            }
            i = end;
        } else {
            let next = lower[i..].find('<').map_or(b.len(), |n| i + n);
            out.push_str(&html[i..next]);
            i = next;
        }
    }
    let text = entities(&out);
    let lines: Vec<String> = text.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|l| !l.is_empty()).collect();
    (title, lines.join("\n"))
}

/// DuckDuckGo HTML results: (title, url, snippet).
pub fn parse_ddg(html: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    for block in html.split("class=\"result__a\"").skip(1) {
        let href = block.split("href=\"").nth(1).and_then(|h| h.split('"').next()).unwrap_or("");
        let url = match href.split("uddg=").nth(1) {
            Some(u) => unpct(u.split('&').next().unwrap_or(u)),
            None => entities(href),
        };
        let title = block.split_once('>').and_then(|(_, t)| t.split("</a").next()).map(|t| html_text(t).1.replace('\n', " ")).unwrap_or_default();
        let snippet = block.split("class=\"result__snippet\"").nth(1).and_then(|s| s.split_once('>')).and_then(|(_, s)| s.split("</a").next()).map(|s| html_text(s).1.replace('\n', " ")).unwrap_or_default();
        if url.starts_with("http") && !url.contains("duckduckgo.com/y.js") {
            out.push((title, url, snippet));
        }
    }
    out
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

#[derive(Clone)]
struct UrlWatch {
    id: String,
    url: String,
    every_s: u64,
}

struct Web {
    grant: Grant,
    watches: Arc<Mutex<Vec<UrlWatch>>>,
    started: bool,
}

impl Web {
    fn need_net(&self) -> Result<()> {
        if self.grant.net() { Ok(()) } else { Err(err("NOT_READY", "network access is not granted (permissions.net.enabled)")) }
    }
    /// Public web pages: any public host. Private/loopback hosts only when listed.
    fn check_url(&self, url: &str, api: bool) -> Result<()> {
        self.need_net()?;
        let h = host_of(url).ok_or_else(|| err("INVALID_INPUT", "only http:// and https:// URLs"))?;
        let listed = self.grant.raw["net"]["hosts"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|x| h == x || h.ends_with(&format!(".{x}")));
        if private_host(&h) && !listed {
            return invalid(format!("{h} is a local or private address; add it to permissions.net.hosts to allow it"));
        }
        if api && !self.grant.net_host_allowed(&h) {
            return invalid(format!("{h} is not in permissions.net.hosts"));
        }
        Ok(())
    }
    fn watches_file(&self) -> Option<std::path::PathBuf> {
        self.grant.data_dir().map(|d| d.join("watches").join("web.json"))
    }
    fn save(&self) {
        if let Some(f) = self.watches_file() {
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            let v: Vec<Value> = self.watches.lock().unwrap().iter().map(|w| json!({"id": w.id, "url": w.url, "every_s": w.every_s})).collect();
            let _ = std::fs::write(f, serde_json::to_string_pretty(&v).unwrap_or_default());
        }
    }
}

impl Component for Web {
    fn id(&self) -> &str {
        "web"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["web.search", "web.fetch", "knowledge.lookup", "api.call", "url.watch", "url.unwatch", "url.watches"]
    }
    fn load(&mut self, out: &Out) -> Result<()> {
        if self.started || !self.grant.net() {
            return Ok(());
        }
        self.started = true;
        if let Some(t) = self.watches_file().and_then(|f| std::fs::read_to_string(f).ok()) {
            for w in serde_json::from_str::<Vec<Value>>(&t).unwrap_or_default() {
                if let (Some(id), Some(url)) = (w["id"].as_str(), w["url"].as_str()) {
                    self.watches.lock().unwrap().push(UrlWatch { id: id.into(), url: url.into(), every_s: w["every_s"].as_u64().unwrap_or(300) });
                }
            }
        }
        let (ws, out) = (Arc::clone(&self.watches), out.clone());
        std::thread::spawn(move || {
            let mut state: std::collections::HashMap<String, (u64, std::time::Instant)> = Default::default();
            loop {
                for w in ws.lock().unwrap().clone() {
                    let due = state.get(&w.id).map_or(true, |(_, t)| t.elapsed().as_secs() >= w.every_s);
                    if !due {
                        continue;
                    }
                    let (sig, status) = match http("GET", &w.url, &[], None, 30) {
                        Ok(r) => (fnv(&r.body), r.status),
                        Err(_) => (0, 0),
                    };
                    if let Some((before, _)) = state.get(&w.id) {
                        if *before != sig {
                            out.event("url.changed", json!({"watch": w.id, "url": w.url, "status": status}));
                        }
                    }
                    state.insert(w.id.clone(), (sig, std::time::Instant::now()));
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        Ok(())
    }
    fn invoke(&mut self, cap: &str, input: &Value, _core: &mut Core) -> Result {
        match cap {
            "web.search" => {
                self.need_net()?;
                let q = str_field(input, "query")?;
                let limit = input["limit"].as_u64().unwrap_or(8).min(25) as usize;
                let lang = input["region"].as_str().unwrap_or("wt-wt");
                let r = http("GET", &format!("https://html.duckduckgo.com/html/?q={}&kl={}", pct(q), pct(lang)), &[], None, 20)?;
                let results: Vec<Value> = parse_ddg(&r.body).into_iter().take(limit).map(|(t, u, s)| json!({"title": t, "url": u, "snippet": s})).collect();
                if results.is_empty() && r.status != 200 {
                    return Err(err("UNAVAILABLE", format!("search provider answered HTTP {}", r.status)));
                }
                Ok(json!({"query": q, "provider": "duckduckgo-html", "results": results}))
            }
            "web.fetch" => {
                let url = str_field(input, "url")?;
                self.check_url(url, false)?;
                let r = http("GET", url, &[], None, 30)?;
                let max = input["max_chars"].as_u64().unwrap_or(20_000) as usize;
                let (title, text) = if r.content_type.contains("html") || r.body.trim_start().starts_with('<') { html_text(&r.body) } else { (String::new(), r.body.clone()) };
                let truncated = text.chars().count() > max;
                Ok(json!({"url": url, "status": r.status, "title": title, "text": text.chars().take(max).collect::<String>(), "truncated": truncated, "content_type": r.content_type}))
            }
            "knowledge.lookup" => {
                self.need_net()?;
                let q = str_field(input, "query")?;
                let lang = input["lang"].as_str().unwrap_or("en");
                if !lang.chars().all(|c| c.is_ascii_lowercase()) || lang.len() > 3 {
                    return invalid("lang must be a Wikipedia language code such as ar, fr, en");
                }
                let s = http("GET", &format!("https://{lang}.wikipedia.org/w/api.php?action=opensearch&limit=3&format=json&search={}", pct(q)), &[], None, 20)?;
                let found: Value = serde_json::from_str(&s.body).unwrap_or(Value::Null);
                let titles: Vec<String> = found[1].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                let Some(title) = titles.first() else { return Ok(json!({"query": q, "found": false, "abstain": true})) };
                let r = http("GET", &format!("https://{lang}.wikipedia.org/api/rest_v1/page/summary/{}", pct(&title.replace(' ', "_"))), &[], None, 20)?;
                let v: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
                Ok(json!({"query": q, "found": true, "title": v["title"], "summary": v["extract"], "url": v["content_urls"]["desktop"]["page"],
                          "description": v["description"], "other_titles": &titles[1..], "source": format!("{lang}.wikipedia.org")}))
            }
            "api.call" => {
                let url = str_field(input, "url")?;
                self.check_url(url, true)?;
                let method = input["method"].as_str().unwrap_or("GET").to_uppercase();
                if !["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].contains(&method.as_str()) {
                    return invalid("method must be GET, POST, PUT, PATCH, DELETE or HEAD");
                }
                let mut headers: Vec<(String, String)> = input["headers"].as_object().into_iter().flatten().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).collect();
                let body = match &input["json"] {
                    Value::Null => input["body"].as_str().map(String::from),
                    j => {
                        headers.push(("Content-Type".into(), "application/json".into()));
                        Some(j.to_string())
                    }
                };
                if method != "GET" && method != "HEAD" && self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "api.call", "method": method, "url": url, "body": body}));
                }
                let r = http(&method, url, &headers, body.as_deref(), input["timeout_s"].as_u64().unwrap_or(30).min(120))?;
                let parsed = serde_json::from_str::<Value>(&r.body).ok();
                Ok(json!({"status": r.status, "content_type": r.content_type, "json": parsed,
                          "text": if parsed.is_none() { Some(r.body.chars().take(20_000).collect::<String>()) } else { None },
                          "side_effect": method != "GET" && method != "HEAD"}))
            }
            "url.watch" => {
                let url = str_field(input, "url")?;
                self.check_url(url, true)?;
                let id = input["id"].as_str().map(String::from).unwrap_or_else(|| format!("u{}", self.watches.lock().unwrap().len() + 1));
                let every = input["every_s"].as_u64().unwrap_or(300).max(30);
                self.watches.lock().unwrap().retain(|w| w.id != id);
                self.watches.lock().unwrap().push(UrlWatch { id: id.clone(), url: url.into(), every_s: every });
                self.save();
                Ok(json!({"watch": id, "url": url, "every_s": every, "events": "url.changed"}))
            }
            "url.unwatch" => {
                let id = str_field(input, "id")?;
                self.watches.lock().unwrap().retain(|w| w.id != id);
                self.save();
                Ok(json!({"removed": id}))
            }
            "url.watches" => Ok(json!({"watches": self.watches.lock().unwrap().iter().map(|w| json!({"id": w.id, "url": w.url, "every_s": w.every_s})).collect::<Vec<_>>()})),
            _ => unreachable!(),
        }
    }
}

fn main() {
    acp::serve(Web { grant: Grant::from_env(), watches: Arc::default(), started: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_hosts() {
        assert_eq!(host_of("https://user@Example.com:8443/x?y").as_deref(), Some("example.com"));
        assert_eq!(host_of("http://[::1]:7311/v1").as_deref(), Some("::1"));
        assert!(host_of("file:///c:/x").is_none());
        for h in ["127.0.0.1", "localhost", "192.168.1.1", "10.0.0.5", "172.20.0.1", "::1"] {
            assert!(private_host(h), "{h}");
        }
        assert!(!private_host("wikipedia.org"));
        assert_eq!(pct("فيلا وهران"), "%D9%81%D9%8A%D9%84%D8%A7%20%D9%88%D9%87%D8%B1%D8%A7%D9%86");
        assert_eq!(unpct("https%3A%2F%2Fa.dz%2Fx%3Fq%3D1"), "https://a.dz/x?q=1");
    }

    #[test]
    fn html_to_text() {
        let (t, x) = html_text("<html><head><title>Oran &amp; co</title><style>p{}</style></head><body><p>Villa<br>R+1</p><script>x()</script><li>F3 &#1588;&#1602;&#1577;</li></body></html>");
        assert_eq!(t, "Oran & co");
        assert_eq!(x, "Villa\nR+1\nF3 شقة");
    }

    #[test]
    fn ddg_results() {
        let html = r#"<div><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fexample.org%2Fa&amp;rut=1">Example <b>A</b></a>
        <a class="result__snippet" href="x">Snippet <b>one</b></a></div>"#;
        let r = parse_ddg(html);
        assert_eq!(r, vec![("Example A".to_string(), "https://example.org/a".to_string(), "Snippet one".to_string())]);
    }
}
