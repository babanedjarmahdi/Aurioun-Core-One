//! HTTP for components through the operating system's curl.exe (TLS by Windows, nothing
//! compiled in). Callers check their own permission grant before using it.

use crate::{Error, Result};
use serde_json::Value;
use std::process::{Command, Stdio};

pub struct Response {
    pub status: u16,
    pub body: String,
}

impl Response {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

pub enum Body<'a> {
    None,
    Json(&'a Value),
    /// Multipart form: text fields (sent with --form-string: never read as files) and at
    /// most one file field.
    Form(&'a [(&'a str, String)], Option<(&'a str, &'a std::path::Path)>),
}

pub fn request(method: &str, url: &str, headers: &[(&str, String)], body: Body, timeout_s: u64) -> Result<Response> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(Error { code: "INVALID_INPUT", message: "only http(s) URLs".into() });
    }
    let mut cmd = Command::new(if cfg!(windows) { "curl.exe" } else { "curl" });
    cmd.args(["-sS", "--max-time", &timeout_s.to_string(), "-X", method, "--proto", "=http,https", "-w", "\n\u{1}%{http_code}"]);
    for (k, v) in headers {
        cmd.arg("-H").arg(format!("{k}: {v}"));
    }
    let mut stdin_data = None;
    match body {
        Body::None => {}
        Body::Json(v) => {
            cmd.args(["-H", "Content-Type: application/json", "--data-binary", "@-"]);
            stdin_data = Some(v.to_string());
        }
        Body::Form(fields, file) => {
            for (k, v) in fields {
                cmd.arg("--form-string").arg(format!("{k}={v}"));
            }
            if let Some((k, p)) = file {
                let s = p.to_string_lossy();
                if s.contains([';', ',', '"']) {
                    return Err(Error { code: "INVALID_INPUT", message: "unsupported characters in file path".into() });
                }
                cmd.arg("-F").arg(format!("{k}=@{s}"));
            }
        }
    }
    cmd.arg("--").arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| Error { code: "NOT_READY", message: format!("curl not available: {e}") })?;
    {
        use std::io::Write;
        let mut si = child.stdin.take().unwrap();
        if let Some(d) = stdin_data {
            let _ = si.write_all(d.as_bytes());
        }
    }
    let out = child.wait_with_output().map_err(|e| Error { code: "INTERNAL", message: e.to_string() })?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    match text.rsplit_once("\n\u{1}") {
        Some((b, code)) if code.trim().parse::<u16>().unwrap_or(0) > 0 => Ok(Response { status: code.trim().parse().unwrap(), body: b.to_string() }),
        _ => Err(Error { code: "UNAVAILABLE", message: format!("request failed: {}", String::from_utf8_lossy(&out.stderr).trim()) }),
    }
}

pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn b64() {
        assert_eq!(super::base64(b"Man"), "TWFu");
        assert_eq!(super::base64(b"Ma"), "TWE=");
        assert_eq!(super::base64(b"M"), "TQ==");
    }
}
