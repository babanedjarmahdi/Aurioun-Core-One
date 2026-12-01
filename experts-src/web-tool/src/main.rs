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
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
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

#[derive(Debug, Clone)]
struct ParsedUrl {
    scheme: String,
    authority: String,
    host: String,
    port: Option<u16>,
    has_userinfo: bool,
}

fn parse_url(url: &str) -> Result<ParsedUrl> {
    if url.is_empty() || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return invalid("URL is empty or contains invalid whitespace/control characters");
    }
    let (scheme, rest) = if url.len() >= 8 && url[..8].eq_ignore_ascii_case("https://") {
        ("https".to_string(), &url[8..])
    } else if url.len() >= 7 && url[..7].eq_ignore_ascii_case("http://") {
        ("http".to_string(), &url[7..])
    } else {
        return invalid("only http:// and https:// URLs");
    };
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..auth_end];
    if authority.is_empty() || authority.contains('\\') {
        return invalid("URL has an invalid or missing host");
    }
    let has_userinfo = authority.contains('@');
    let host_port = authority.rsplit('@').next().unwrap_or("");
    if host_port.is_empty() {
        return invalid("URL is missing a host");
    }
    let (raw_host, port) = if host_port.starts_with('[') {
        let Some(close) = host_port.find(']') else {
            return invalid("malformed IPv6 host in URL");
        };
        let ip_inner = &host_port[1..close];
        let after = &host_port[close + 1..];
        let port = if after.is_empty() {
            None
        } else if let Some(p_str) = after.strip_prefix(':') {
            if p_str.is_empty() {
                None
            } else {
                let p = p_str.parse::<u16>().map_err(|_| err("INVALID_INPUT", "invalid port in URL"))?;
                if p == 0 {
                    return invalid("invalid port 0 in URL");
                }
                Some(p)
            }
        } else {
            return invalid("malformed host after IPv6 bracket");
        };
        let ip_only = ip_inner.split('%').next().unwrap_or("");
        if ip_only.parse::<std::net::Ipv6Addr>().is_err() {
            return invalid("invalid IPv6 address in URL");
        }
        (ip_inner, port)
    } else {
        let mut parts = host_port.split(':');
        let h = parts.next().unwrap_or("");
        let port = match parts.next() {
            Some("") | None => None,
            Some(p_str) => {
                let p = p_str.parse::<u16>().map_err(|_| err("INVALID_INPUT", "invalid port in URL"))?;
                if p == 0 {
                    return invalid("invalid port 0 in URL");
                }
                Some(p)
            }
        };
        if parts.next().is_some() {
            return invalid("malformed host:port in URL");
        }
        (h, port)
    };
    let host = raw_host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return invalid("URL is missing a host");
    }
    Ok(ParsedUrl {
        scheme,
        authority: authority.to_string(),
        host,
        port,
        has_userinfo,
    })
}

#[cfg(test)]
fn host_of(url: &str) -> Option<String> {
    parse_url(url).ok().map(|p| p.host)
}

fn is_private_ipv4(ip: std::net::Ipv4Addr) -> bool {
    let o = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_unspecified()
        || ip.is_multicast()
        || ip.is_broadcast()
        || ip.is_documentation()
        || o[0] == 0 // 0.0.0.0/8 ("this network")
        || (o[0] == 100 && (o[1] & 0xC0) == 64) // CGNAT 100.64.0.0/10
        || (o[0] == 198 && (o[1] & 0xFE) == 18) // Benchmarking 198.18.0.0/15
        || (o[0] == 192 && o[1] == 0 && o[2] == 0) // IETF Protocol Assignments 192.0.0.0/24
        || o[0] >= 240 // Reserved 240.0.0.0/4
}

fn is_private_ipv6(ip: std::net::Ipv6Addr) -> bool {
    let segs = ip.segments();
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return true;
    }
    // Link-local fe80::/10, site-local fec0::/10, unique-local fc00::/7
    if (segs[0] & 0xffc0) == 0xfe80 || (segs[0] & 0xffc0) == 0xfec0 || (segs[0] & 0xfe00) == 0xfc00 {
        return true;
    }
    // Documentation 2001:db8::/32 and discard 100::/64
    if (segs[0] == 0x2001 && segs[1] == 0x0db8)
        || (segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0)
    {
        return true;
    }
    // IPv4-mapped ::ffff:0:0/96, IPv4-compatible ::/96, IPv4-translated ::ffff:0:0:0/96
    if (segs[0..5] == [0, 0, 0, 0, 0] && (segs[5] == 0xffff || segs[5] == 0))
        || segs[0..6] == [0, 0, 0, 0xffff, 0, 0]
    {
        let v4 = std::net::Ipv4Addr::from(((segs[6] as u32) << 16) | (segs[7] as u32));
        return is_private_ipv4(v4);
    }
    // NAT64 64:ff9b::/96 and local NAT64 64:ff9b:1::/48
    if segs[0] == 0x0064 && segs[1] == 0xff9b {
        if segs[2] == 1 {
            return true;
        }
        if segs[2..6] == [0, 0, 0, 0] {
            let v4 = std::net::Ipv4Addr::from(((segs[6] as u32) << 16) | (segs[7] as u32));
            return is_private_ipv4(v4);
        }
    }
    // 6to4 2002::/16
    if segs[0] == 0x2002 {
        let v4 = std::net::Ipv4Addr::from(((segs[1] as u32) << 16) | (segs[2] as u32));
        return is_private_ipv4(v4);
    }
    // Teredo 2001::/32
    if segs[0] == 0x2001 && segs[1] == 0 {
        let v4 = std::net::Ipv4Addr::from(((!segs[6] as u32) << 16) | (!segs[7] as u32));
        return is_private_ipv4(v4);
    }
    false
}

/// Parse standard dotted-decimal as well as octal, hex, integer, and shorthand IPv4 notations.
fn parse_ipv4_lenient(h: &str) -> Option<std::net::Ipv4Addr> {
    let parts: Vec<&str> = h.split('.').collect();
    if !(1..=4).contains(&parts.len()) || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let mut vals = [0u64; 4];
    for (idx, part) in parts.iter().enumerate() {
        let v = if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let t = hex.trim_start_matches('0');
            if t.is_empty() {
                0
            } else if t.len() > 8 {
                return None;
            } else {
                u64::from_str_radix(t, 16).ok()?
            }
        } else if part.starts_with('0') && part.len() > 1 {
            if !part.bytes().all(|b| matches!(b, b'0'..=b'7')) {
                return None;
            }
            let t = part.trim_start_matches('0');
            if t.is_empty() {
                0
            } else if t.len() > 11 {
                return None;
            } else {
                u64::from_str_radix(t, 8).ok()?
            }
        } else {
            if !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let t = part.trim_start_matches('0');
            if t.is_empty() {
                0
            } else if t.len() > 10 {
                return None;
            } else {
                t.parse::<u64>().ok()?
            }
        };
        vals[idx] = v;
    }
    let addr = match parts.len() {
        1 => {
            if vals[0] > 0xFFFF_FFFF {
                return None;
            }
            vals[0] as u32
        }
        2 => {
            if vals[0] > 0xFF || vals[1] > 0xFF_FFFF {
                return None;
            }
            ((vals[0] as u32) << 24) | (vals[1] as u32)
        }
        3 => {
            if vals[0] > 0xFF || vals[1] > 0xFF || vals[2] > 0xFFFF {
                return None;
            }
            ((vals[0] as u32) << 24) | ((vals[1] as u32) << 16) | (vals[2] as u32)
        }
        4 => {
            if vals[0] > 0xFF || vals[1] > 0xFF || vals[2] > 0xFF || vals[3] > 0xFF {
                return None;
            }
            ((vals[0] as u32) << 24) | ((vals[1] as u32) << 16) | ((vals[2] as u32) << 8) | (vals[3] as u32)
        }
        _ => return None,
    };
    Some(std::net::Ipv4Addr::from(addr))
}

fn private_host(h: &str) -> bool {
    let h = h.trim();
    let h = h.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(h);
    let h = h.trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() {
        return true;
    }
    if h == "localhost"
        || h.ends_with(".localhost")
        || h == "local"
        || h.ends_with(".local")
        || h.ends_with(".localdomain")
        || h == "internal"
        || h.ends_with(".internal")
    {
        return true;
    }
    let (ip6_part, has_zone) = match h.split_once('%') {
        Some((ip, _)) => (ip, true),
        None => (h.as_str(), false),
    };
    if let Ok(ip6) = ip6_part.parse::<std::net::Ipv6Addr>() {
        return has_zone || is_private_ipv6(ip6);
    }
    if has_zone {
        return true;
    }
    if let Some(ip4) = parse_ipv4_lenient(&h) {
        return is_private_ipv4(ip4);
    }
    false
}

const MAX_REDIRECTS: usize = 5;

#[derive(Debug)]
struct Resp {
    status: u16,
    body: String,
    content_type: String,
}

#[derive(Debug, Clone)]
struct RawResp {
    status: u16,
    body: String,
    content_type: String,
    location: Option<String>,
}

fn split_scheme(s: &str) -> Option<(&str, &str)> {
    let limit = s.find(['/', '?', '#']).unwrap_or(s.len());
    let head = &s[..limit];
    let colon = head.find(':')?;
    let scheme = &head[..colon];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some((scheme, &s[colon + 1..]))
}

fn remove_dot_segments(path: &str) -> String {
    let mut segs: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            segs.pop();
        } else {
            segs.push(seg);
        }
    }
    let trailing = path == "." || path == ".." || path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    if segs.is_empty() {
        "/".to_string()
    } else if trailing {
        format!("/{}/", segs.join("/"))
    } else {
        format!("/{}", segs.join("/"))
    }
}

fn resolve_redirect(base_url: &str, location: &str) -> Result<String> {
    let loc = location.trim();
    if loc.is_empty() {
        return invalid("empty redirect Location header");
    }
    if loc.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return invalid("redirect Location contains invalid characters");
    }
    if let Some((scheme, rest)) = split_scheme(loc) {
        if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
            if !rest.starts_with("//") {
                return invalid("malformed redirect URL");
            }
            return Ok(format!("{}:{}", scheme.to_ascii_lowercase(), rest));
        }
        return invalid(format!("redirect to unsupported scheme '{scheme}:' is not allowed"));
    }
    let base = parse_url(base_url)?;
    if loc.starts_with("//") {
        return Ok(format!("{}:{}", base.scheme, loc));
    }
    let base_rest = &base_url[base_url.find("://").unwrap() + 3..];
    let auth_end = base_rest.find(['/', '?', '#']).unwrap_or(base_rest.len());
    let base_tail = &base_rest[auth_end..];
    let (base_pq, _) = base_tail.split_once('#').unwrap_or((base_tail, ""));
    let (base_path, base_query) = base_pq.split_once('?').map(|(p, q)| (p, Some(q))).unwrap_or((base_pq, None));
    if loc.starts_with('#') {
        let p = if base_path.is_empty() { "/" } else { base_path };
        return Ok(match base_query {
            Some(q) => format!("{}://{}{p}?{q}{loc}", base.scheme, base.authority),
            None => format!("{}://{}{p}{loc}", base.scheme, base.authority),
        });
    }
    if loc.starts_with('?') {
        let p = if base_path.is_empty() { "/" } else { base_path };
        return Ok(format!("{}://{}{p}{loc}", base.scheme, base.authority));
    }
    let suf_idx = loc.find(['?', '#']).unwrap_or(loc.len());
    let (rel_path, rel_suffix) = (&loc[..suf_idx], &loc[suf_idx..]);
    let merged = if rel_path.starts_with('/') {
        rel_path.to_string()
    } else {
        let dir = match base_path.rfind('/') {
            Some(idx) => &base_path[..=idx],
            None => "/",
        };
        format!("{dir}{rel_path}")
    };
    let norm_path = remove_dot_segments(&merged);
    Ok(format!("{}://{}{norm_path}{rel_suffix}", base.scheme, base.authority))
}

fn same_origin(a: &str, b: &str) -> bool {
    let default_port = |s: &str| if s == "https" { 443u16 } else { 80u16 };
    let (Ok(pa), Ok(pb)) = (parse_url(a), parse_url(b)) else {
        return false;
    };
    pa.scheme == pb.scheme
        && pa.host == pb.host
        && pa.port.unwrap_or_else(|| default_port(&pa.scheme)) == pb.port.unwrap_or_else(|| default_port(&pb.scheme))
}

fn parse_curl_response(raw_stdout: &str, stderr: &str) -> Result<RawResp> {
    let Some((head_and_body, meta)) = raw_stdout.rsplit_once("\n\u{1}") else {
        return Err(err("UNAVAILABLE", format!("request failed: {}", stderr.trim())));
    };
    let (code, ctype) = meta.split_once('\u{1}').unwrap_or((meta, ""));
    let status: u16 = code.trim().parse().unwrap_or(0);
    if status == 0 {
        return Err(err("UNAVAILABLE", format!("request failed: {}", stderr.trim())));
    }
    let mut rest = head_and_body;
    let mut location = None;
    let mut body = rest;
    while rest.starts_with("HTTP/") {
        let sep = match (rest.find("\r\n\r\n"), rest.find("\n\n")) {
            (Some(a), Some(b)) => {
                if a <= b { Some((a, 4)) } else { Some((b, 2)) }
            }
            (Some(a), None) => Some((a, 4)),
            (None, Some(b)) => Some((b, 2)),
            (None, None) => None,
        };
        let (header_block, after) = match sep {
            Some((idx, len)) => (&rest[..idx], &rest[idx + len..]),
            None => (rest, ""),
        };
        let status_line = header_block.lines().next().unwrap_or("").trim_end_matches('\r');
        let hdr_status: u16 = status_line.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        if ((100..200).contains(&hdr_status)
            || (hdr_status == 200 && status_line.to_ascii_lowercase().contains("connection established")))
            && after.starts_with("HTTP/")
        {
            rest = after;
            continue;
        }
        for line in header_block.lines().skip(1) {
            let line = line.trim_end_matches('\r');
            if let Some((name, val)) = line.split_once(':') {
                if name.trim().eq_ignore_ascii_case("location") {
                    location = Some(val.trim().to_string());
                }
            }
        }
        body = after;
        break;
    }
    Ok(RawResp {
        status,
        body: body.to_string(),
        content_type: ctype.to_string(),
        location,
    })
}

fn send_curl(method: &str, url: &str, headers: &[(String, String)], body: Option<&str>, timeout_s: u64) -> Result<RawResp> {
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args(["-sS", "-i", "--compressed", "--max-time", &timeout_s.to_string(), "-A", UA, "-X", method])
        .args(["-w", "\n\u{1}%{http_code}\u{1}%{content_type}"])
        .arg("--proto").arg("=http,https");
    for (k, v) in headers {
        if k.contains(['\r', '\n', '\0', ':']) || v.contains(['\r', '\n', '\0']) {
            return invalid("header contains invalid characters");
        }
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
    parse_curl_response(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr))
}

fn http_follow<F>(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    timeout_s: u64,
    check: impl Fn(&str) -> Result<()>,
    mut send: F,
) -> Result<Resp>
where
    F: FnMut(&str, &str, &[(String, String)], Option<&str>, u64) -> Result<RawResp>,
{
    let mut cur_method = method.to_string();
    let mut cur_url = url.to_string();
    let mut cur_headers = headers.to_vec();
    let mut cur_body = body.map(String::from);

    for hop in 0..=MAX_REDIRECTS {
        check(&cur_url)?;
        let resp = send(&cur_method, &cur_url, &cur_headers, cur_body.as_deref(), timeout_s)?;
        if matches!(resp.status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = resp.location {
                if hop == MAX_REDIRECTS {
                    return invalid("too many redirects (max 5)");
                }
                let next_url = resolve_redirect(&cur_url, &loc)?;
                check(&next_url)?;
                if !same_origin(&cur_url, &next_url) {
                    cur_headers.retain(|(k, _)| {
                        !k.eq_ignore_ascii_case("authorization")
                            && !k.eq_ignore_ascii_case("cookie")
                            && !k.eq_ignore_ascii_case("proxy-authorization")
                    });
                }
                match resp.status {
                    301 | 302 if cur_method == "POST" => {
                        cur_method = "GET".to_string();
                        cur_body = None;
                        cur_headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type") && !k.eq_ignore_ascii_case("content-length"));
                    }
                    303 if cur_method != "HEAD" => {
                        cur_method = "GET".to_string();
                        cur_body = None;
                        cur_headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type") && !k.eq_ignore_ascii_case("content-length"));
                    }
                    _ => {}
                }
                cur_url = next_url;
                continue;
            }
        }
        return Ok(Resp {
            status: resp.status,
            body: resp.body,
            content_type: resp.content_type,
        });
    }
    invalid("too many redirects (max 5)")
}

fn check_url_with_grant(grant: &Grant, url: &str, api: bool) -> Result<()> {
    if !grant.net() {
        return Err(err("NOT_READY", "network access is not granted (permissions.net.enabled)"));
    }
    let parsed = parse_url(url)?;
    if parsed.has_userinfo {
        return invalid("URL userinfo (user:pass@host) is not allowed");
    }
    let h = &parsed.host;
    let listed = grant.raw["net"]["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|x| {
            let x = x.trim().trim_start_matches('[').trim_end_matches(']').trim_end_matches('.').to_ascii_lowercase();
            !x.is_empty() && (h == &x || h.ends_with(&format!(".{x}")))
        });
    if private_host(h) && !listed {
        return invalid(format!("{h} is a local or private address; add it to permissions.net.hosts to allow it"));
    }
    if api && !grant.net_host_listed(h) {
        return invalid(format!("{h} is not in permissions.net.hosts"));
    }
    Ok(())
}

fn http_checked(grant: &Grant, api: bool, method: &str, url: &str, headers: &[(String, String)], body: Option<&str>, timeout_s: u64) -> Result<Resp> {
    http_follow(method, url, headers, body, timeout_s, |u| check_url_with_grant(grant, u, api), send_curl)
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

fn sleep_interruptible(stop: &AtomicBool, total: Duration) {
    const STEP: Duration = Duration::from_millis(100);
    let mut elapsed = Duration::ZERO;
    while elapsed < total && !stop.load(Ordering::Acquire) {
        let chunk = (total - elapsed).min(STEP);
        std::thread::sleep(chunk);
        elapsed += chunk;
    }
}

#[derive(Default)]
struct WatcherThread {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WatcherThread {
    fn is_running(&self) -> bool {
        self.handle.is_some()
    }

    #[cfg(test)]
    fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    fn start<F>(&mut self, f: F)
    where
        F: FnOnce(Arc<AtomicBool>) + Send + 'static,
    {
        if self.handle.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        self.stop = stop;
        self.handle = Some(std::thread::spawn(move || f(thread_stop)));
    }

    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            // One poll can be a redirect chain of up to 6 curl calls (15 s each) that we cannot
            // interrupt. Wait briefly for the worker to reach its stop check, then detach: the
            // Core gives unload at most 1.5 s (idle sweep) or 5 s, and a detached worker still
            // exits before emitting anything because it checks `stop` right after the fetch.
            let deadline = std::time::Instant::now() + Duration::from_millis(800);
            while !handle.is_finished() {
                if std::time::Instant::now() >= deadline {
                    return;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let _ = handle.join();
        }
    }
}

impl Drop for WatcherThread {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

fn web_watch_loop<F, E>(
    ws: Arc<Mutex<Vec<UrlWatch>>>,
    stop: Arc<AtomicBool>,
    poll_interval: Duration,
    fetch: F,
    emit: E,
) where
    F: Fn(&UrlWatch) -> (u64, u16),
    E: Fn(&str, Value),
{
    let mut state: std::collections::HashMap<String, (u64, std::time::Instant)> = Default::default();
    while !stop.load(Ordering::Acquire) {
        let current_ws = ws.lock().unwrap_or_else(|e| e.into_inner()).clone();
        state.retain(|id, _| current_ws.iter().any(|w| &w.id == id));
        for w in current_ws {
            if stop.load(Ordering::Acquire) {
                return;
            }
            let due = state.get(&w.id).map_or(true, |(_, t)| t.elapsed().as_secs() >= w.every_s);
            if !due {
                continue;
            }
            let (sig, status) = fetch(&w);
            if stop.load(Ordering::Acquire) {
                return;
            }
            if let Some((before, _)) = state.get(&w.id) {
                if *before != sig {
                    emit("url.changed", json!({"watch": w.id, "url": w.url, "status": status}));
                }
            }
            state.insert(w.id.clone(), (sig, std::time::Instant::now()));
        }
        sleep_interruptible(&stop, poll_interval);
    }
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
    watcher: WatcherThread,
}

impl Drop for Web {
    fn drop(&mut self) {
        self.watcher.stop_and_join();
    }
}

impl Web {
    fn need_net(&self) -> Result<()> {
        if self.grant.net() { Ok(()) } else { Err(err("NOT_READY", "network access is not granted (permissions.net.enabled)")) }
    }
    /// Public web pages: any public host. Private/loopback hosts only when listed.
    fn check_url(&self, url: &str, api: bool) -> Result<()> {
        check_url_with_grant(&self.grant, url, api)
    }
    fn watches_file(&self) -> Option<std::path::PathBuf> {
        self.grant.data_dir().map(|d| d.join("watches").join("web.json"))
    }
    fn save(&self) {
        if let Some(f) = self.watches_file() {
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            let v: Vec<Value> = self.watches.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|w| json!({"id": w.id, "url": w.url, "every_s": w.every_s})).collect();
            let _ = std::fs::write(f, serde_json::to_string_pretty(&v).unwrap_or_default());
        }
    }
    fn load_saved_watches(&self) {
        if let Some(t) = self.watches_file().and_then(|f| std::fs::read_to_string(f).ok()) {
            let mut ws = self.watches.lock().unwrap_or_else(|e| e.into_inner());
            for w in serde_json::from_str::<Vec<Value>>(&t).unwrap_or_default() {
                if let (Some(id), Some(url)) = (w["id"].as_str(), w["url"].as_str()) {
                    if self.check_url(url, true).is_ok() && !ws.iter().any(|existing| existing.id == id) {
                        ws.push(UrlWatch { id: id.into(), url: url.into(), every_s: w["every_s"].as_u64().unwrap_or(300) });
                    }
                }
            }
        }
    }
    fn start_watcher_with<F, E>(&mut self, poll_interval: Duration, fetch: F, emit: E)
    where
        F: Fn(&UrlWatch) -> (u64, u16) + Send + 'static,
        E: Fn(&str, Value) + Send + 'static,
    {
        if self.watcher.is_running() || !self.grant.net() {
            return;
        }
        self.load_saved_watches();
        let ws = Arc::clone(&self.watches);
        self.watcher.start(move |stop| web_watch_loop(ws, stop, poll_interval, fetch, emit));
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
        let grant = self.grant.clone();
        let out = out.clone();
        self.start_watcher_with(
            Duration::from_secs(5),
            move |w| match http_checked(&grant, true, "GET", &w.url, &[], None, 15) {
                Ok(r) => (fnv(&r.body), r.status),
                Err(_) => (0, 0),
            },
            move |kind, data| out.event(kind, data),
        );
        Ok(())
    }
    fn unload(&mut self) {
        self.watcher.stop_and_join();
    }
    fn invoke(&mut self, cap: &str, input: &Value, _core: &mut Core) -> Result {
        match cap {
            "web.search" => {
                self.need_net()?;
                let q = str_field(input, "query")?;
                let limit = input["limit"].as_u64().unwrap_or(8).min(25) as usize;
                let lang = input["region"].as_str().unwrap_or("wt-wt");
                let r = http_checked(&self.grant, false, "GET", &format!("https://html.duckduckgo.com/html/?q={}&kl={}", pct(q), pct(lang)), &[], None, 20)?;
                let results: Vec<Value> = parse_ddg(&r.body).into_iter().take(limit).map(|(t, u, s)| json!({"title": t, "url": u, "snippet": s})).collect();
                if results.is_empty() && r.status != 200 {
                    return Err(err("UNAVAILABLE", format!("search provider answered HTTP {}", r.status)));
                }
                Ok(json!({"query": q, "provider": "duckduckgo-html", "results": results}))
            }
            "web.fetch" => {
                let url = str_field(input, "url")?;
                self.check_url(url, false)?;
                let r = http_checked(&self.grant, false, "GET", url, &[], None, 30)?;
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
                let s = http_checked(&self.grant, false, "GET", &format!("https://{lang}.wikipedia.org/w/api.php?action=opensearch&limit=3&format=json&search={}", pct(q)), &[], None, 20)?;
                let found: Value = serde_json::from_str(&s.body).unwrap_or(Value::Null);
                let titles: Vec<String> = found[1].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
                let Some(title) = titles.first() else { return Ok(json!({"query": q, "found": false, "abstain": true})) };
                let r = http_checked(&self.grant, false, "GET", &format!("https://{lang}.wikipedia.org/api/rest_v1/page/summary/{}", pct(&title.replace(' ', "_"))), &[], None, 20)?;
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
                for (k, v) in &headers {
                    if k.contains(['\r', '\n', '\0', ':']) || v.contains(['\r', '\n', '\0']) {
                        return invalid("header contains invalid characters");
                    }
                }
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
                let r = http_checked(&self.grant, true, &method, url, &headers, body.as_deref(), input["timeout_s"].as_u64().unwrap_or(30).min(120))?;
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
    acp::serve(Web { grant: Grant::from_env(), watches: Arc::default(), watcher: WatcherThread::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_grant(hosts: Vec<&str>) -> Grant {
        Grant {
            raw: json!({"net": {"enabled": true, "hosts": hosts}}),
            read: vec![],
            write: vec![],
        }
    }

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
    fn private_host_ssrf_variants() {
        for bad in [
            "localhost.",
            "sub.localhost.",
            "printer.local",
            "printer.local.",
            "service.internal",
            "metadata.google.internal",
            "metadata.google.internal.",
            "[::1]",
            "[::]",
            "[::ffff:127.0.0.1]",
            "::ffff:10.0.0.1",
            "::ffff:169.254.169.254",
            "[fe80::1]",
            "[fe80::1%eth0]",
            "[fc00::1]",
            "[fd12:3456:789a::1]",
            "0.0.0.0",
            "0.1.2.3",
            "0",
            "100.64.0.1",
            "100.127.255.254",
            "198.18.0.1",
            "198.19.255.254",
            "192.0.2.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
            "255.255.255.255",
            "169.254.169.254",
            "0177.0.0.1",
            "0177.0000.0000.0001",
            "0x7f000001",
            "0x7f.0.0.1",
            "2130706433",
            "127.1",
            "10.1",
            "192.168.1",
            "0x7f.1",
            "0177.1",
            "2002:7f00:0001::",
        ] {
            assert!(private_host(bad), "expected private_host({bad:?}) == true");
        }

        for public in [
            "example.com",
            "8.8.8.8",
            "1.1.1.1",
            "100.63.255.255",
            "100.128.0.1",
            "198.17.255.255",
            "198.20.0.1",
            "2001:4860:4860::8888",
            "[::ffff:8.8.8.8]",
        ] {
            assert!(!private_host(public), "expected private_host({public:?}) == false");
        }
    }

    #[test]
    fn rejects_userinfo_and_ssrf_urls() {
        let g = test_grant(vec![]);
        for url in [
            "https://user:pass@example.com/a",
            "https://example.com@127.0.0.1/a",
            "https://example.com\\@127.0.0.1/a",
            "http://0177.0.0.1/",
            "http://0x7f000001/",
            "http://2130706433/",
            "http://127.1/",
            "http://[::ffff:127.0.0.1]/",
            "http://metadata.google.internal/computeMetadata/v1/",
            "file:///c:/windows/win.ini",
        ] {
            assert!(check_url_with_grant(&g, url, false).is_err(), "expected rejection for {url}");
        }
        assert!(check_url_with_grant(&g, "https://example.com/ok", false).is_ok());
    }

    #[test]
    fn resolves_relative_redirects_and_blocks_private_or_excessive_hops() {
        assert_eq!(
            resolve_redirect("https://example.com/a/b/c?x=1", "../d?y=2").unwrap(),
            "https://example.com/a/d?y=2"
        );
        assert_eq!(
            resolve_redirect("https://example.com/a/b", "/v2/items").unwrap(),
            "https://example.com/v2/items"
        );
        assert_eq!(
            resolve_redirect("https://example.com/a/b", "//cdn.example.org/img.png").unwrap(),
            "https://cdn.example.org/img.png"
        );
        assert!(resolve_redirect("https://example.com/", "file:///etc/passwd").is_err());

        let g = test_grant(vec![]);

        // Redirect to loopback/private host is blocked BEFORE fetching hop 1
        let mut calls = Vec::new();
        let err = http_follow(
            "GET",
            "https://example.com/start",
            &[],
            None,
            10,
            |u| check_url_with_grant(&g, u, false),
            |_, u, _, _, _| {
                calls.push(u.to_string());
                Ok(RawResp {
                    status: 302,
                    body: String::new(),
                    content_type: String::new(),
                    location: Some("http://127.0.0.1:8080/admin".into()),
                })
            },
        )
        .unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(calls, vec!["https://example.com/start"]);

        // Protocol-relative redirect to cloud metadata IP is blocked BEFORE fetching hop 1
        let mut calls2 = Vec::new();
        let err2 = http_follow(
            "GET",
            "https://example.com/start",
            &[],
            None,
            10,
            |u| check_url_with_grant(&g, u, false),
            |_, u, _, _, _| {
                calls2.push(u.to_string());
                Ok(RawResp {
                    status: 301,
                    body: String::new(),
                    content_type: String::new(),
                    location: Some("//169.254.169.254/latest/meta-data/".into()),
                })
            },
        )
        .unwrap_err();
        assert_eq!(err2.code, "INVALID_INPUT");
        assert_eq!(calls2, vec!["https://example.com/start"]);

        // Redirect cap: 5 hops succeed, 6th hop fails
        let mut hop = 0usize;
        let ok = http_follow(
            "GET",
            "https://example.com/0",
            &[],
            None,
            10,
            |u| check_url_with_grant(&g, u, false),
            |_, _, _, _, _| {
                hop += 1;
                if hop <= 5 {
                    Ok(RawResp {
                        status: 302,
                        body: String::new(),
                        content_type: String::new(),
                        location: Some(format!("/{hop}")),
                    })
                } else {
                    Ok(RawResp {
                        status: 200,
                        body: "done".into(),
                        content_type: "text/plain".into(),
                        location: None,
                    })
                }
            },
        )
        .unwrap();
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body, "done");

        let mut hop_too_many = 0usize;
        let err_cap = http_follow(
            "GET",
            "https://example.com/0",
            &[],
            None,
            10,
            |u| check_url_with_grant(&g, u, false),
            |_, _, _, _, _| {
                hop_too_many += 1;
                Ok(RawResp {
                    status: 302,
                    body: String::new(),
                    content_type: String::new(),
                    location: Some(format!("/{hop_too_many}")),
                })
            },
        )
        .unwrap_err();
        assert_eq!(err_cap.code, "INVALID_INPUT");
        assert_eq!(hop_too_many, 6);

        // Cross-origin 302 from POST drops Authorization header and switches to GET without body
        let mut seen = Vec::new();
        let headers = vec![
            ("Authorization".into(), "Bearer secret".into()),
            ("X-Trace".into(), "1".into()),
        ];
        let res = http_follow(
            "POST",
            "https://api.example.com/login",
            &headers,
            Some("payload"),
            10,
            |u| check_url_with_grant(&g, u, false),
            |m, u, h, b, _| {
                seen.push((m.to_string(), u.to_string(), h.to_vec(), b.map(String::from)));
                if u.ends_with("/login") {
                    Ok(RawResp {
                        status: 302,
                        body: String::new(),
                        content_type: String::new(),
                        location: Some("https://cdn.example.org/done".into()),
                    })
                } else {
                    Ok(RawResp {
                        status: 200,
                        body: "ok".into(),
                        content_type: "text/plain".into(),
                        location: None,
                    })
                }
            },
        )
        .unwrap();
        assert_eq!(res.status, 200);
        assert_eq!(seen[1].0, "GET");
        assert_eq!(seen[1].2, vec![("X-Trace".to_string(), "1".to_string())]);
        assert_eq!(seen[1].3, None);
    }

    #[test]
    fn parses_curl_headers_and_interim_100() {
        let raw = "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 302 Found\r\nlocation: /target\r\n\r\nRedirect body\n\u{1}302\u{1}text/html";
        let r = parse_curl_response(raw, "").unwrap();
        assert_eq!(r.status, 302);
        assert_eq!(r.location.as_deref(), Some("/target"));
        assert_eq!(r.body, "Redirect body");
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

    #[test]
    fn web_watcher_start_unload_restart_is_clean_and_idempotent() {
        use std::sync::atomic::AtomicUsize;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let data_dir = std::env::temp_dir().join(format!("aurioun-web-test-{}-{stamp}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data_dir);
        std::fs::create_dir_all(&data_dir).unwrap();

        let mut web = Web {
            grant: Grant {
                raw: json!({"net": {"enabled": true, "hosts": ["example.com"]}, "data": data_dir}),
                read: vec![],
                write: vec![],
            },
            watches: Arc::new(Mutex::new(vec![UrlWatch {
                id: "u1".into(),
                url: "https://example.com/status".into(),
                every_s: 0,
            }])),
            watcher: WatcherThread::default(),
        };
        web.save();
        web.watches.lock().unwrap().clear();

        let events = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let events_sink = Arc::clone(&events);
        let fetches = Arc::new(AtomicUsize::new(0));
        let fetches_ref = Arc::clone(&fetches);
        web.start_watcher_with(
            Duration::from_millis(20),
            move |_| {
                let n = fetches_ref.fetch_add(1, Ordering::Relaxed);
                (100 + n as u64, 200)
            },
            move |kind, data| {
                events_sink.lock().unwrap().push((kind.to_string(), data));
            },
        );
        assert!(web.watcher.is_running());
        let first_flag = web.watcher.stop_flag();
        assert!(!first_flag.load(Ordering::Acquire));

        // Duplicate start does not spawn another thread.
        web.start_watcher_with(Duration::from_millis(20), |_| (0, 0), |_, _| {});
        assert!(Arc::ptr_eq(&first_flag, &web.watcher.stop_flag()));
        assert_eq!(web.watches.lock().unwrap().len(), 1);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while events.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!events.lock().unwrap().is_empty(), "expected url.changed event");

        let t0 = std::time::Instant::now();
        web.unload();
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert!(!web.watcher.is_running());
        assert!(first_flag.load(Ordering::Acquire));

        // Idempotent second unload must not panic or hang.
        web.unload();
        assert!(!web.watcher.is_running());

        // Restarting after unload uses a fresh stop flag and avoids duplicating watches.
        web.start_watcher_with(Duration::from_millis(20), |_| (1, 200), |_, _| {});
        assert!(web.watcher.is_running());
        let second_flag = web.watcher.stop_flag();
        assert!(!second_flag.load(Ordering::Acquire));
        assert!(!Arc::ptr_eq(&first_flag, &second_flag));
        assert_eq!(web.watches.lock().unwrap().len(), 1);

        web.unload();
        assert!(!web.watcher.is_running());
        assert!(second_flag.load(Ordering::Acquire));

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn web_watcher_drop_and_idle_unload_do_not_panic_or_leak() {
        struct ExitGuard(Arc<AtomicBool>);
        impl Drop for ExitGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        // Unloading when net is disabled or idle never panics.
        let mut no_net = Web {
            grant: Grant::default(),
            watches: Arc::default(),
            watcher: WatcherThread::default(),
        };
        no_net.start_watcher_with(Duration::from_secs(5), |_| (0, 0), |_, _| {});
        assert!(!no_net.watcher.is_running());
        no_net.unload();
        drop(no_net);

        // Dropping an active Web component stops and joins its watcher thread promptly.
        let mut active = Web {
            grant: test_grant(vec!["example.com"]),
            watches: Arc::default(),
            watcher: WatcherThread::default(),
        };
        active.unload();
        active.start_watcher_with(Duration::from_secs(30), |_| (0, 0), |_, _| {});
        assert!(active.watcher.is_running());
        let flag = active.watcher.stop_flag();
        let t0 = std::time::Instant::now();
        drop(active);
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert!(flag.load(Ordering::Acquire));

        // WatcherThread::drop explicitly joins before returning.
        let exited = Arc::new(AtomicBool::new(false));
        let exited_worker = Arc::clone(&exited);
        let mut wt = WatcherThread::default();
        wt.start(move |stop| {
            let _guard = ExitGuard(exited_worker);
            while !stop.load(Ordering::Acquire) {
                sleep_interruptible(&stop, Duration::from_secs(30));
            }
        });
        let wt_t0 = std::time::Instant::now();
        drop(wt);
        assert!(wt_t0.elapsed() < Duration::from_secs(1));
        assert!(exited.load(Ordering::Acquire));
    }

    #[test]
    fn api_call_and_watch_denied_when_net_hosts_empty() {
        let g = test_grant(vec![]);
        let err = check_url_with_grant(&g, "https://example.com/hook", true).unwrap_err();
        assert_eq!(err.code, "INVALID_INPUT");
        assert_eq!(err.message, "example.com is not in permissions.net.hosts");

        let mut sent = false;
        let post_err = http_follow(
            "POST",
            "https://example.com/hook",
            &[],
            Some("{\"ok\":true}"),
            10,
            |u| check_url_with_grant(&g, u, true),
            |_, _, _, _, _| {
                sent = true;
                unreachable!("must not send POST when host is not listed")
            },
        )
        .unwrap_err();
        assert!(!sent);
        assert_eq!(post_err.code, "INVALID_INPUT");
        assert_eq!(post_err.message, "example.com is not in permissions.net.hosts");
    }

    #[test]
    fn api_call_allows_listed_host_and_subdomain_and_checks_redirects() {
        let g = test_grant(vec!["example.com"]);
        assert!(check_url_with_grant(&g, "https://example.com/v1", true).is_ok());
        assert!(check_url_with_grant(&g, "https://api.example.com/v1", true).is_ok());

        let denied = check_url_with_grant(&g, "https://notexample.com/v1", true).unwrap_err();
        assert_eq!(denied.code, "INVALID_INPUT");
        assert_eq!(denied.message, "notexample.com is not in permissions.net.hosts");

        // Redirect from listed host to unlisted host is blocked before fetching hop 1.
        let mut calls = Vec::new();
        let redir_err = http_follow(
            "POST",
            "https://example.com/start",
            &[],
            Some("{}"),
            10,
            |u| check_url_with_grant(&g, u, true),
            |_, u, _, _, _| {
                calls.push(u.to_string());
                Ok(RawResp {
                    status: 302,
                    body: String::new(),
                    content_type: String::new(),
                    location: Some("https://evil.org/steal".into()),
                })
            },
        )
        .unwrap_err();
        assert_eq!(calls, vec!["https://example.com/start"]);
        assert_eq!(redir_err.code, "INVALID_INPUT");
        assert_eq!(redir_err.message, "evil.org is not in permissions.net.hosts");
    }

    #[test]
    fn public_get_fetch_unaffected_when_net_hosts_empty() {
        let g = test_grant(vec![]);
        assert!(check_url_with_grant(&g, "https://example.com/search?q=test", false).is_ok());
    }
}
