//! desktop: control of this PC for every component (permission "desktop").
//!
//! Screen capture, mouse, keyboard (any Unicode text, shortcuts), windows, starting
//! applications and opening URLs, the UI elements of the active window (Windows UI
//! Automation through the built-in PowerShell), and CPU / RAM / battery.
//!
//! Applications start without a shell: a name is resolved to a program on PATH or a known
//! install path; nothing the caller sends is ever interpreted by cmd.exe. URLs open through
//! the URL protocol handler, only http(s).

mod png;
mod win;

use acp::{approved, clean, invalid, needs_approval, str_field, Component, Core, Grant, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use win::*;

fn err(code: &'static str, m: impl Into<String>) -> acp::Error {
    acp::Error { code, message: m.into() }
}

fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

// ---- screen ----------------------------------------------------------------------------------

/// The whole virtual screen as RGB (all monitors).
fn capture() -> Result<(Vec<u8>, u32, u32, i32, i32)> {
    unsafe {
        let (x, y) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (w, h) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        if w <= 0 || h <= 0 {
            return Err(err("UNAVAILABLE", "no screen (locked session or service context)"));
        }
        let screen = GetDC(0);
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp);
        BitBlt(mem, 0, 0, w, h, screen, x, y, SRCCOPY | CAPTUREBLT);
        let mut info = BITMAPINFOHEADER { size: 40, width: w, height: -h, planes: 1, bit_count: 32, compression: 0, size_image: 0, x_ppm: 0, y_ppm: 0, clr_used: 0, clr_important: 0 };
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let lines = GetDIBits(mem, bmp, 0, h as u32, bgra.as_mut_ptr() as *mut _, &mut info, 0);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(0, screen);
        if lines == 0 {
            return Err(err("UNAVAILABLE", "screen capture failed"));
        }
        let rgb: Vec<u8> = bgra.chunks(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        Ok((rgb, w as u32, h as u32, x, y))
    }
}

// ---- input -----------------------------------------------------------------------------------

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<INPUT>() as i32);
    }
}

fn mouse(flags: u32, data: u32) -> INPUT {
    INPUT { kind: 0, u: InputU { mi: MouseInput { dx: 0, dy: 0, data, flags, time: 0, extra: 0 } } }
}

fn key(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT { kind: 1, u: InputU { ki: KeybdInput { vk, scan, flags, time: 0, extra: 0 } } }
}

fn type_text(text: &str) {
    let mut v = Vec::new();
    for u in text.encode_utf16() {
        if u == '\n' as u16 {
            v.push(key(0x0D, 0, 0));
            v.push(key(0x0D, 0, 2));
        } else {
            v.push(key(0, u, 4)); // KEYEVENTF_UNICODE
            v.push(key(0, u, 4 | 2));
        }
    }
    for c in v.chunks(64) {
        send(c);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn vk_of(name: &str) -> Option<u16> {
    let n = name.trim().to_lowercase();
    Some(match n.as_str() {
        "ctrl" | "control" => 0x11,
        "alt" => 0x12,
        "shift" => 0x10,
        "win" | "windows" | "super" => 0x5B,
        "enter" | "return" => 0x0D,
        "tab" => 0x09,
        "esc" | "escape" => 0x1B,
        "space" => 0x20,
        "backspace" => 0x08,
        "delete" | "del" => 0x2E,
        "insert" => 0x2D,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "up" => 0x26,
        "down" => 0x28,
        "left" => 0x25,
        "right" => 0x27,
        "printscreen" => 0x2C,
        s if s.len() > 1 && s.starts_with('f') && s[1..].parse::<u16>().is_ok_and(|k| (1..=24).contains(&k)) => 0x6F + s[1..].parse::<u16>().unwrap(),
        s if s.chars().count() == 1 => {
            let c = s.chars().next().unwrap();
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase() as u16
            } else {
                (unsafe { VkKeyScanW(c as u16) } & 0xFF) as u16
            }
        }
        _ => return None,
    })
}

fn validate_shortcut(keys: &[String]) -> Result<Vec<u16>> {
    if keys.is_empty() {
        return invalid("'keys' must not be empty");
    }
    keys.iter()
        .map(|k| vk_of(k).ok_or_else(|| err("INVALID_INPUT", format!("unknown key '{k}'"))))
        .collect()
}

fn shortcut(keys: &[String]) -> Result<()> {
    let vks = validate_shortcut(keys)?;
    let mut v: Vec<INPUT> = vks.iter().map(|k| key(*k, 0, 0)).collect();
    v.extend(vks.iter().rev().map(|k| key(*k, 0, 2)));
    send(&v);
    Ok(())
}

fn click(x: i32, y: i32, button: &str, count: u32) -> Result<()> {
    let (down, up) = match button {
        "right" => (0x0008, 0x0010),
        "middle" => (0x0020, 0x0040),
        _ => (0x0002, 0x0004),
    };
    unsafe {
        SetCursorPos(x, y);
    }
    std::thread::sleep(Duration::from_millis(40));
    for _ in 0..count.clamp(1, 3) {
        send(&[mouse(down, 0), mouse(up, 0)]);
        std::thread::sleep(Duration::from_millis(60));
    }
    Ok(())
}

// ---- windows ---------------------------------------------------------------------------------

extern "system" fn collect(h: HWND, lp: isize) -> i32 {
    let v = unsafe { &mut *(lp as *mut Vec<(HWND, String)>) };
    unsafe {
        if IsWindowVisible(h) != 0 {
            let mut buf = [0u16; 512];
            let n = GetWindowTextW(h, buf.as_mut_ptr(), 512);
            if n > 0 {
                v.push((h, String::from_utf16_lossy(&buf[..n as usize])));
            }
        }
    }
    1
}

fn windows() -> Vec<(HWND, String)> {
    let mut v: Vec<(HWND, String)> = Vec::new();
    unsafe {
        EnumWindows(collect, &mut v as *mut _ as isize);
    }
    v.retain(|(_, t)| !["Program Manager", "Windows Input Experience"].contains(&t.as_str()));
    v
}

fn focus(query: &str) -> Result {
    let q = query.to_lowercase();
    let Some((h, title)) = windows().into_iter().find(|(_, t)| t.to_lowercase().contains(&q)) else {
        return invalid(format!("no open window whose title contains '{query}'"));
    };
    unsafe {
        if IsIconic(h) != 0 {
            ShowWindow(h, 9); // SW_RESTORE
        }
        // Windows only lets the foreground process change focus; a tap on Alt satisfies it.
        send(&[key(0x12, 0, 0), key(0x12, 0, 2)]);
        SetForegroundWindow(h);
    }
    Ok(json!({"focused": title}))
}

// ---- applications & policy -------------------------------------------------------------------

const SHELL_INTERPRETERS: &[&str] = &["cmd", "powershell", "pwsh", "wt", "wscript", "cscript", "mshta"];

fn trim_exe_token(s: &str) -> &str {
    s.trim().trim_matches('"').trim_end_matches(['.', ' '])
}

fn looks_like_path(s: &str) -> bool {
    let t = trim_exe_token(s);
    t.contains('/') || t.contains('\\') || t.contains(':')
}

fn exe_stem_and_name(p: &Path) -> (String, String) {
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .map(trim_exe_token)
        .unwrap_or("")
        .to_lowercase();
    let stem = Path::new(&name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(trim_exe_token)
        .unwrap_or("")
        .to_lowercase();
    (stem, name)
}

fn token_stem_and_name(s: &str) -> (String, String) {
    let t = trim_exe_token(s);
    let file = Path::new(t)
        .file_name()
        .and_then(|n| n.to_str())
        .map(trim_exe_token)
        .unwrap_or(t)
        .to_lowercase();
    let stem = Path::new(&file)
        .file_stem()
        .and_then(|st| st.to_str())
        .map(trim_exe_token)
        .unwrap_or(&file)
        .to_lowercase();
    (stem, file)
}

fn norm_path(p: &Path) -> String {
    let resolved = p.canonicalize().map(|c| clean(&c)).unwrap_or_else(|_| clean(p));
    #[cfg(windows)]
    {
        let mut s = resolved.to_string_lossy().replace('/', "\\");
        while s.ends_with('\\') && s.len() > 3 {
            s.pop();
        }
        s.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        resolved.to_string_lossy().to_string()
    }
}

fn is_shell_stem(stem: &str) -> bool {
    SHELL_INTERPRETERS.contains(&stem)
}

fn is_shell_path(p: &Path) -> bool {
    let (stem, _) = exe_stem_and_name(p);
    if is_shell_stem(&stem) {
        return true;
    }
    if let Ok(canon) = p.canonicalize() {
        let (cstem, _) = exe_stem_and_name(&canon);
        if is_shell_stem(&cstem) {
            return true;
        }
    }
    false
}

fn entry_matches_exe(entry: &str, resolved: &Path) -> bool {
    let entry_clean = trim_exe_token(entry);
    if entry_clean.is_empty() {
        return false;
    }
    if looks_like_path(entry_clean) {
        return norm_path(Path::new(entry_clean)) == norm_path(resolved);
    }
    let (exe_stem, exe_name) = exe_stem_and_name(resolved);
    let entry_lower = entry_clean.to_lowercase();
    if entry_lower.contains('.') {
        exe_name == entry_lower
    } else {
        exe_stem == entry_lower
    }
}

fn entry_matches_target(entry: &str, target: &str, raw_name: &str, resolved: Option<&Path>, is_shell: bool) -> bool {
    let entry_clean = trim_exe_token(entry);
    if entry_clean.is_empty() {
        return false;
    }
    if let Some(exe) = resolved {
        if is_shell {
            // Command-shell interpreters must match explicitly by resolved binary (or canonical target),
            // never through an unrelated alias such as "terminal".
            if entry_matches_exe(entry_clean, exe) {
                return true;
            }
            if let Ok(canon) = exe.canonicalize() {
                return entry_matches_exe(entry_clean, &canon);
            }
            return false;
        }
        if entry_matches_exe(entry_clean, exe) {
            return true;
        }
        // Allow non-shell aliases (e.g. "vscode" -> Code.exe) only when the caller used the alias directly,
        // never when the caller passed an explicit path to an arbitrary executable.
        if !looks_like_path(entry_clean) && !looks_like_path(target) && !looks_like_path(raw_name) {
            let entry_lower = entry_clean.to_lowercase();
            return clean_app_name(target) == entry_lower || clean_app_name(raw_name) == entry_lower;
        }
        return false;
    }
    // No binary was resolved on disk (e.g. checking an already-open window or pre-check).
    if looks_like_path(entry_clean) {
        return (looks_like_path(raw_name) && norm_path(Path::new(trim_exe_token(raw_name))) == norm_path(Path::new(entry_clean)))
            || (looks_like_path(target) && norm_path(Path::new(trim_exe_token(target))) == norm_path(Path::new(entry_clean)));
    }
    if looks_like_path(target) || looks_like_path(raw_name) {
        return false;
    }
    let entry_lower = entry_clean.to_lowercase();
    let (t_stem, t_name) = token_stem_and_name(target);
    let (r_stem, r_name) = token_stem_and_name(raw_name);
    if entry_lower.contains('.') {
        t_name == entry_lower || r_name == entry_lower
    } else {
        t_stem == entry_lower || r_stem == entry_lower || (!is_shell && (clean_app_name(target) == entry_lower || clean_app_name(raw_name) == entry_lower))
    }
}

fn clean_app_name(raw: &str) -> String {
    let mut s = raw.trim().to_lowercase();
    let prefixes = &[
        "open ", "launch ", "start ", "run ",
        "ouvre ", "lance ", "demarre ", "démarre ",
        "افتح ", "شغل ", "حل ", "شغل لي ", "افتح لي "
    ];
    for p in prefixes {
        if s.starts_with(p) {
            s = s[p.len()..].trim().to_string();
            break;
        }
    }
    let articles = &["the ", "le ", "la ", "l'", "un ", "une ", "ال"];
    for a in articles {
        if s.starts_with(a) {
            s = s[a.len()..].trim().to_string();
            break;
        }
    }
    s
}

fn find_app(name: &str) -> Option<std::path::PathBuf> {
    let cleaned = clean_app_name(name);
    let n = cleaned.as_str();
    let aliases: &[(&str, &[&str])] = &[
        ("notepad", &["notepad.exe"]),
        ("bloc-notes", &["notepad.exe"]),
        ("المفكرة", &["notepad.exe"]),
        ("مفكرة", &["notepad.exe"]),
        ("calculator", &["calc.exe"]),
        ("calc", &["calc.exe"]),
        ("calculatrice", &["calc.exe"]),
        ("الحاسبة", &["calc.exe"]),
        ("حاسبة", &["calc.exe"]),
        ("explorer", &["explorer.exe"]),
        ("paint", &["mspaint.exe"]),
        ("cmd", &["cmd.exe"]),
        ("terminal", &["wt.exe", "powershell.exe", "cmd.exe"]),
        ("powershell", &["powershell.exe"]),
        ("taskmgr", &["taskmgr.exe"]),
        ("chrome", &[r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"]),
        ("google chrome", &[r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"]),
        ("كروم", &[r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"]),
        ("edge", &[r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe", r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"]),
        ("browser", &[r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"]),
        ("المتصفح", &[r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"]),
        ("متصفح", &[r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"]),
        ("vscode", &["code.cmd"]),
        ("code", &["code.cmd"]),
        ("excel", &[r"C:\Program Files\Microsoft Office\root\Office16\EXCEL.EXE"]),
        ("word", &[r"C:\Program Files\Microsoft Office\root\Office16\WINWORD.EXE"]),
    ];
    let candidates: Vec<String> = aliases.iter().find(|(a, _)| *a == n).map(|(_, c)| c.iter().map(|s| s.to_string()).collect()).unwrap_or_else(|| vec![name.trim().to_string()]);
    for c in candidates {
        let p = std::path::PathBuf::from(&c);
        if p.is_absolute() && p.is_file() {
            return Some(p);
        }
        if let Some(found) = std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths).find_map(|d| {
                [c.clone(), format!("{c}.exe")].into_iter().map(|f| d.join(f)).find(|f| f.is_file())
            })
        }) {
            return Some(found);
        }
    }
    let local = std::env::var_os("LOCALAPPDATA").map(std::path::PathBuf::from);
    if n == "vscode" || n == "code" {
        return local.map(|l| l.join(r"Programs\Microsoft VS Code\Code.exe")).filter(|p| p.is_file());
    }
    None
}

// ---- UI Automation (built-in PowerShell, no Python) -----------------------------------------

const UIA_SCRIPT: &str = r#"
$ErrorActionPreference='Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$h=[IntPtr]::new([Int64]$env:AURIOUN_HWND)
$root=[System.Windows.Automation.AutomationElement]::FromHandle($h)
$all=$root.FindAll([System.Windows.Automation.TreeScope]::Descendants,[System.Windows.Automation.Condition]::TrueCondition)
$q=$env:AURIOUN_QUERY.ToLower(); $max=[int]$env:AURIOUN_MAX; $out=@()
foreach($e in $all){ try{ $c=$e.Current; if($c.IsOffscreen -or [string]::IsNullOrWhiteSpace($c.Name)){continue}
 if($q -and -not $c.Name.ToLower().Contains($q)){continue}
 $r=$c.BoundingRectangle; if($r.Width -le 0){continue}
 $out+=[pscustomobject]@{name=$c.Name;type=$c.ControlType.ProgrammaticName.Replace('ControlType.','');x=[int]($r.X+$r.Width/2);y=[int]($r.Y+$r.Height/2);enabled=$c.IsEnabled}
 if($out.Count -ge $max){break} }catch{} }
ConvertTo-Json -Compress -InputObject @($out)
"#;

fn ui_elements(query: &str, max: u32) -> Result<Vec<Value>> {
    let h = unsafe { GetForegroundWindow() };
    let out = no_window(Command::new("powershell.exe").args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", UIA_SCRIPT]))
        .env("AURIOUN_HWND", h.to_string())
        .env("AURIOUN_QUERY", query)
        .env("AURIOUN_MAX", max.to_string())
        .output()
        .map_err(|e| err("UNAVAILABLE", format!("powershell: {e}")))?;
    if !out.status.success() {
        return Err(err("UNAVAILABLE", format!("UI Automation failed: {}", String::from_utf8_lossy(&out.stderr).lines().next().unwrap_or(""))));
    }
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or(json!([]));
    Ok(match v {
        Value::Array(a) => a,
        Value::Null => vec![],
        o => vec![o],
    })
}

// ---- system ----------------------------------------------------------------------------------

fn cpu_percent() -> f64 {
    let ft = |f: &FILETIME| ((f.high as u64) << 32) | f.low as u64;
    let sample = || {
        let (mut i, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetSystemTimes(&mut i, &mut k, &mut u) };
        (ft(&i), ft(&k) + ft(&u))
    };
    let (i0, t0) = sample();
    std::thread::sleep(Duration::from_millis(400));
    let (i1, t1) = sample();
    let total = (t1 - t0).max(1) as f64;
    ((1.0 - (i1 - i0) as f64 / total) * 1000.0).round() / 10.0
}

// ---- component -------------------------------------------------------------------------------

struct Desktop {
    grant: Grant,
}

impl Desktop {
    fn need(&self) -> Result<()> {
        if self.grant.raw["desktop"].is_null() { Err(err("NOT_READY", "desktop control is not granted (permissions.desktop.enabled)")) } else { Ok(()) }
    }
    fn apps_allowlist(&self) -> Vec<String> {
        self.grant.raw["desktop"]["apps"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| trim_exe_token(s).to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }
    fn app_allowed_with_exe(&self, target: &str, raw_name: &str, resolved: Option<&Path>) -> bool {
        let list = self.apps_allowlist();
        let (t_stem, _) = token_stem_and_name(target);
        let (r_stem, _) = token_stem_and_name(raw_name);
        let is_shell = is_shell_stem(&t_stem)
            || is_shell_stem(&r_stem)
            || clean_app_name(target) == "terminal"
            || clean_app_name(raw_name) == "terminal"
            || resolved.is_some_and(is_shell_path);
        if list.is_empty() {
            return !is_shell;
        }
        list.iter().any(|entry| entry_matches_target(entry, target, raw_name, resolved, is_shell))
    }
    fn shots_dir(&self) -> Result<PathBuf> {
        let dir = if let Some(d) = self.grant.data_dir() {
            d.join("files").join("screens")
        } else if let Some(w) = self.grant.write.first() {
            w.join("screens")
        } else {
            std::env::temp_dir().join("aurioun-screens")
        };
        std::fs::create_dir_all(&dir).map_err(|e| err("INTERNAL", e.to_string()))?;
        Ok(dir)
    }
    fn screenshot_output_path(&self, input: &Value) -> Result<PathBuf> {
        match input.get("path") {
            Some(v) if !v.is_null() => {
                let raw = v.as_str().ok_or_else(|| err("INVALID_INPUT", "'path' must be a string"))?;
                let p = self.grant.writable(raw)?;
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| err("INTERNAL", e.to_string()))?;
                }
                Ok(p)
            }
            _ => {
                let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                Ok(self.shots_dir()?.join(format!("screen-{stamp}.png")))
            }
        }
    }
    fn call(&mut self, cap: &str, input: &Value) -> Result {
        if cap != "system.status" {
            self.need()?;
        }
        let num = |k: &str| input[k].as_i64().map(|v| v as i32).ok_or_else(|| err("INVALID_INPUT", format!("'{k}' (integer) is required")));
        let r = match cap {
            "desktop.screenshot" => {
                let path = self.screenshot_output_path(input)?;
                let (rgb, w, h, ox, oy) = capture()?;
                let (small, sw, sh) = png::downscale(&rgb, w, h, input["max_width"].as_u64().unwrap_or(1600) as u32);
                let encoded = png::encode(&small, sw, sh);
                std::fs::write(&path, &encoded).map_err(|e| err("INTERNAL", e.to_string()))?;
                json!({"path": path, "width": sw, "height": sh, "screen_width": w, "screen_height": h, "origin": [ox, oy],
                       "scale": w as f64 / sw as f64, "note": "screen coordinate = image coordinate x scale + origin", "side_effect": true})
            }
            "desktop.click" => {
                let (x, y) = (num("x")?, num("y")?);
                let button = input["button"].as_str().unwrap_or("left");
                let count = input["count"].as_u64().unwrap_or(1).clamp(1, 3) as u32;
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "desktop.click", "x": x, "y": y, "button": button, "count": count}));
                }
                click(x, y, button, count)?;
                json!({"clicked": [x, y], "side_effect": true})
            }
            "desktop.move" => {
                let (x, y) = (num("x")?, num("y")?);
                unsafe { SetCursorPos(x, y) };
                json!({"moved": [x, y], "side_effect": true})
            }
            "desktop.scroll" => {
                let n = input["amount"].as_i64().unwrap_or(-3) as i32;
                send(&[mouse(0x0800, (n * 120) as u32)]);
                json!({"scrolled": n, "side_effect": true})
            }
            "desktop.type" => {
                let t = str_field(input, "text")?;
                if t.chars().count() > 5000 {
                    return invalid("text longer than 5000 characters");
                }
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "desktop.type", "chars": t.chars().count(), "text": t}));
                }
                type_text(t);
                json!({"typed": t.chars().count(), "side_effect": true})
            }
            "desktop.keys" => {
                let keys: Vec<String> = match &input["keys"] {
                    Value::Array(a) => {
                        if !a.iter().all(Value::is_string) {
                            return invalid("'keys' elements must be strings");
                        }
                        a.iter().filter_map(Value::as_str).map(String::from).collect()
                    }
                    Value::String(s) => s.split('+').map(String::from).collect(),
                    _ => return invalid("'keys': a list such as [\"ctrl\", \"s\"] or \"ctrl+s\""),
                };
                validate_shortcut(&keys)?;
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "desktop.keys", "keys": keys}));
                }
                shortcut(&keys)?;
                json!({"pressed": keys, "side_effect": true})
            }
            "desktop.windows" => {
                let fg = unsafe { GetForegroundWindow() };
                json!({"windows": windows().into_iter().map(|(h, t)| {
                    let mut r = RECT::default();
                    unsafe { GetWindowRect(h, &mut r) };
                    json!({"title": t, "active": h == fg, "minimized": unsafe { IsIconic(h) } != 0, "rect": [r.left, r.top, r.right, r.bottom]})
                }).collect::<Vec<_>>()})
            }
            "desktop.focus" => {
                let raw_title = str_field(input, "title")?;
                let cleaned = clean_app_name(raw_title);
                let mut v = focus(if cleaned.is_empty() { raw_title } else { &cleaned })?;
                v["side_effect"] = json!(true);
                v
            }
            "desktop.open_app" => {
                let raw_name = str_field(input, "name")?;
                let app_name = clean_app_name(raw_name);
                let target = if app_name.is_empty() { raw_name } else { &app_name };
                let args: Vec<String> = match input.get("args") {
                    Some(v) if !v.is_null() => {
                        let arr = v.as_array().ok_or_else(|| err("INVALID_INPUT", "'args' must be an array of strings"))?;
                        arr.iter()
                            .map(|item| item.as_str().map(String::from).ok_or_else(|| err("INVALID_INPUT", "'args' elements must be strings")))
                            .collect::<Result<Vec<_>>>()?
                    }
                    _ => Vec::new(),
                };
                let exe = find_app(target);
                if !self.app_allowed_with_exe(target, raw_name, exe.as_deref()) {
                    return invalid(format!("'{target}' is not allowed by permissions.desktop.apps"));
                }
                let q = target.to_lowercase();
                let window_exists = windows().into_iter().any(|(_, t)| t.to_lowercase().contains(&q));
                if exe.is_none() && !window_exists {
                    return invalid(format!("no program found for '{target}'"));
                }
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "desktop.open_app", "app": target, "exe": exe, "args": args}));
                }
                // Already open? focus it instead of starting another copy.
                if let Ok(v) = focus(target) {
                    return Ok(json!({"focused_existing": v["focused"], "app": target, "side_effect": true}));
                }
                let exe = exe.ok_or_else(|| err("INVALID_INPUT", format!("no program found for '{target}'")))?;
                Command::new(&exe).args(&args).spawn().map_err(|e| err("INTERNAL", format!("{}: {e}", exe.display())))?;
                std::thread::sleep(Duration::from_millis(500));
                json!({"started": exe, "app": target, "side_effect": true})
            }
            "desktop.open_url" => {
                let raw_url = str_field(input, "url")?;
                let url = if let Some(idx) = raw_url.find("http://").or_else(|| raw_url.find("https://")) {
                    raw_url[idx..].split_whitespace().next().unwrap_or(raw_url)
                } else {
                    raw_url
                };
                let host_rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).unwrap_or("");
                if host_rest.is_empty() || host_rest.starts_with('/') || url.chars().any(|c| c.is_control() || c == '"') {
                    return invalid("only http(s) URLs");
                }
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "desktop.open_url", "url": url}));
                }
                Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", url]).spawn().map_err(|e| err("INTERNAL", e.to_string()))?;
                json!({"opened": url, "side_effect": true})
            }
            "desktop.ui_elements" => {
                let els = ui_elements(input["query"].as_str().unwrap_or(""), input["max"].as_u64().unwrap_or(60).min(300) as u32)?;
                json!({"elements": els})
            }
            "desktop.click_text" => {
                let q = str_field(input, "text")?;
                if q.trim().is_empty() {
                    return invalid("'text' must not be empty");
                }
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "desktop.click_text", "text": q}));
                }
                let els = ui_elements(q, 20)?;
                let best = els.iter().find(|e| e["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(q))).or(els.first());
                let Some(e) = best else { return invalid(format!("no visible element named like '{q}' in the active window")) };
                let (x, y) = (e["x"].as_i64().unwrap_or(0) as i32, e["y"].as_i64().unwrap_or(0) as i32);
                click(x, y, "left", 1)?;
                json!({"clicked": e, "side_effect": true})
            }
            "system.status" => {
                let mut ps = SYSTEM_POWER_STATUS { ac_line: 0, battery_flag: 0, battery_percent: 255, system_status: 0, life_time: 0, full_life_time: 0 };
                unsafe { GetSystemPowerStatus(&mut ps) };
                json!({"cpu_percent": cpu_percent(), "battery_percent": if ps.battery_percent == 255 { Value::Null } else { json!(ps.battery_percent) },
                       "on_ac_power": ps.ac_line == 1,
                       "screen": [unsafe { GetSystemMetrics(SM_CXSCREEN) }, unsafe { GetSystemMetrics(SM_CYSCREEN) }]})
            }
            "system.power" => {
                let raw = input["action"].as_str().or_else(|| input["text"].as_str()).unwrap_or("").to_lowercase();
                let action = if raw.contains("cancel") || raw.contains("abort") || raw.contains("الغ") {
                    "cancel"
                } else if raw.contains("shut") || raw.contains("turn off") || raw.contains("power off")
                    || raw.contains("طفي") || raw.contains("اطفئ") || raw.contains("إطفاء") || raw.contains("ايقاف") || raw.contains("étein") || raw.contains("arrete") {
                    "shutdown"
                } else if raw.contains("restart") || raw.contains("reboot")
                    || raw.contains("اعد") || raw.contains("اعادة") || raw.contains("ريديماري") || raw.contains("redémar") || raw.contains("redemar") {
                    "restart"
                } else if raw.contains("lock") || raw.contains("قفل") || raw.contains("اقفل") || raw.contains("verrouil") {
                    "lock"
                } else if raw.contains("sleep") || raw.contains("سكون") || raw.contains("veille") {
                    "sleep"
                } else {
                    raw.as_str()
                };
                if !matches!(action, "shutdown" | "restart" | "lock" | "sleep" | "cancel") {
                    return Err(err("INVALID_INPUT", format!("unknown power action '{action}'; supported: shutdown, restart, lock, sleep, cancel")));
                }
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "system.power", "power": action, "timeout": input["timeout"]}));
                }
                match action {
                    "lock" => {
                        unsafe { LockWorkStation() };
                        json!({"status": "ok", "action": "lock", "side_effect": true, "message": "Workstation locked successfully.", "message_ar": "تم قفل الشاشة بنجاح."})
                    }
                    "shutdown" => {
                        let timeout = input["timeout"].as_u64().unwrap_or(20).min(315_360_000);
                        let _ = Command::new("shutdown.exe")
                            .args(["/s", "/t", &timeout.to_string(), "/c", "Shutdown requested via Aurioun Core One. Type 'cancel shutdown' to abort."])
                            .spawn();
                        json!({
                            "status": "ok",
                            "action": "shutdown",
                            "timeout_seconds": timeout,
                            "side_effect": true,
                            "cancel_hint": "Type 'cancel shutdown' or run 'shutdown /a' to abort.",
                            "message": format!("PC shutdown scheduled in {timeout} seconds."),
                            "message_ar": format!("جاري إيقاف تشغيل الكمبيوتر خلال {timeout} ثانية. لإلغاء الأمر اكتب 'الغاء ايقاف التشغيل'.")
                        })
                    }
                    "restart" => {
                        let timeout = input["timeout"].as_u64().unwrap_or(20).min(315_360_000);
                        let _ = Command::new("shutdown.exe")
                            .args(["/r", "/t", &timeout.to_string(), "/c", "Restart requested via Aurioun Core One. Type 'cancel restart' to abort."])
                            .spawn();
                        json!({
                            "status": "ok",
                            "action": "restart",
                            "timeout_seconds": timeout,
                            "side_effect": true,
                            "cancel_hint": "Type 'cancel restart' or run 'shutdown /a' to abort.",
                            "message": format!("PC restart scheduled in {timeout} seconds."),
                            "message_ar": format!("جاري إعادة تشغيل الكمبيوتر خلال {timeout} ثانية.")
                        })
                    }
                    "cancel" => {
                        let _ = Command::new("shutdown.exe").args(["/a"]).spawn();
                        json!({"status": "ok", "action": "cancel", "side_effect": true, "message": "Scheduled shutdown or restart canceled.", "message_ar": "تم إلغاء إيقاف التشغيل المجدول."})
                    }
                    "sleep" => {
                        let _ = Command::new("rundll32.exe").args(["powrprof.dll,SetSuspendState", "0,1,0"]).spawn();
                        json!({"status": "ok", "action": "sleep", "side_effect": true, "message": "Entering sleep mode.", "message_ar": "تم تفعيل وضع السكون."})
                    }
                    _ => unreachable!(),
                }
            }
            other => return Err(err("UNKNOWN_CAPABILITY", format!("unknown capability '{other}'"))),
        };
        Ok(r)
    }
}

impl Component for Desktop {
    fn id(&self) -> &str {
        "desktop"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["desktop.screenshot", "desktop.click", "desktop.move", "desktop.scroll", "desktop.type", "desktop.keys", "desktop.windows",
             "desktop.focus", "desktop.open_app", "desktop.open_url", "desktop.ui_elements", "desktop.click_text", "system.status", "system.power"]
    }
    fn load(&mut self, _out: &acp::Out) -> Result<()> {
        unsafe { SetProcessDPIAware() };
        Ok(())
    }
    fn invoke(&mut self, cap: &str, input: &Value, _core: &mut Core) -> Result {
        self.call(cap, input)
    }
}

fn main() {
    acp::serve(Desktop { grant: Grant::from_env() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop_with(apps: Value, approval: &str) -> Desktop {
        Desktop {
            grant: Grant {
                raw: json!({
                    "approval": approval,
                    "desktop": { "apps": apps }
                }),
                read: Vec::new(),
                write: Vec::new(),
            },
        }
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("aco-desktop-test-{tag}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn approval_required_for_all_side_effecting_desktop_actions() {
        let mut d = desktop_with(json!([]), "required");

        let click = d.call("desktop.click", &json!({"x": 10, "y": 20})).unwrap();
        assert_eq!(click["needs_approval"], true);
        assert_eq!(click["plan"]["action"], "desktop.click");

        let typed = d.call("desktop.type", &json!({"text": "hello"})).unwrap();
        assert_eq!(typed["needs_approval"], true);
        assert_eq!(typed["plan"]["action"], "desktop.type");

        let keys = d.call("desktop.keys", &json!({"keys": ["ctrl", "c"]})).unwrap();
        assert_eq!(keys["needs_approval"], true);
        assert_eq!(keys["plan"]["action"], "desktop.keys");

        let url = d.call("desktop.open_url", &json!({"url": "https://example.org"})).unwrap();
        assert_eq!(url["needs_approval"], true);
        assert_eq!(url["plan"]["action"], "desktop.open_url");
        assert_eq!(url["plan"]["url"], "https://example.org");

        let click_txt = d.call("desktop.click_text", &json!({"text": "Save"})).unwrap();
        assert_eq!(click_txt["needs_approval"], true);
        assert_eq!(click_txt["plan"]["action"], "desktop.click_text");

        let app = d.call("desktop.open_app", &json!({"name": "notepad"})).unwrap();
        assert_eq!(app["needs_approval"], true);
        assert_eq!(app["plan"]["action"], "desktop.open_app");
        assert_eq!(app["plan"]["app"], "notepad");

        for action in ["lock", "sleep", "shutdown", "restart", "cancel"] {
            let power = d.call("system.power", &json!({"action": action})).unwrap();
            assert_eq!(power["needs_approval"], true, "power action {action} must require approval");
            assert_eq!(power["plan"]["action"], "system.power");
            assert_eq!(power["plan"]["power"], action);
        }
    }

    #[test]
    fn approved_flag_and_validation_precedence() {
        let mut d = desktop_with(json!([]), "required");
        // Invalid inputs fail BEFORE creating an approval request.
        assert_eq!(d.call("desktop.open_url", &json!({"url": "file:///c:/windows/win.ini"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(d.call("desktop.keys", &json!({"keys": ["not_a_real_key_xyz"]})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(d.call("system.power", &json!({"action": "explode"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(d.call("desktop.click_text", &json!({"text": "   "})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(d.call("no.such.cap", &json!({})).unwrap_err().code, "UNKNOWN_CAPABILITY");

        // Legitimate _approved: true bypasses the approval gate (verified without triggering OS side effects).
        let err_approved = d.call("desktop.open_app", &json!({"name": "definitely_missing_app_xyz_123", "_approved": true})).unwrap_err();
        assert_eq!(err_approved.code, "INVALID_INPUT");
        assert!(err_approved.message.contains("no program found"));
    }

    #[test]
    fn shell_interpreters_denied_unless_explicitly_allowlisted() {
        let mut empty_grant = desktop_with(json!([]), "required");
        for shell in ["cmd", "cmd.exe", "powershell", "pwsh", "wt", "wscript", "cscript", "mshta", "terminal"] {
            let e = empty_grant.call("desktop.open_app", &json!({"name": shell})).unwrap_err();
            assert_eq!(e.code, "INVALID_INPUT", "{shell} must be denied when desktop.apps is empty");
            assert!(e.message.contains("not allowed"), "unexpected message for {shell}: {}", e.message);
        }

        // Direct path checks against shell interpreters
        assert!(!empty_grant.app_allowed_with_exe("cmd", "cmd", Some(Path::new(r"C:\Windows\System32\cmd.exe"))));
        assert!(!empty_grant.app_allowed_with_exe("powershell", "powershell", Some(Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"))));
        assert!(!empty_grant.app_allowed_with_exe("terminal", "terminal", Some(Path::new(r"C:\Users\u\AppData\Local\Microsoft\WindowsApps\wt.exe"))));

        // Non-shell app still allowed when apps is empty (gated by approval)
        assert!(empty_grant.app_allowed_with_exe("notepad", "notepad", Some(Path::new(r"C:\Windows\System32\notepad.exe"))));

        // When explicitly allowlisted in desktop.apps, shell interpreter passes allowlist (still gated by approval)
        let mut cmd_allowed = desktop_with(json!(["cmd"]), "required");
        assert!(cmd_allowed.app_allowed_with_exe("cmd", "cmd", Some(Path::new(r"C:\Windows\System32\cmd.exe"))));
        assert!(!cmd_allowed.app_allowed_with_exe("powershell", "powershell", Some(Path::new(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"))));
        let res = cmd_allowed.call("desktop.open_app", &json!({"name": "cmd"})).unwrap();
        assert_eq!(res["needs_approval"], true);

        // Listing "terminal" does NOT bypass explicit shell allowlisting when resolved exe is wt.exe/cmd.exe
        let term_only = desktop_with(json!(["terminal"]), "required");
        assert!(!term_only.app_allowed_with_exe("terminal", "terminal", Some(Path::new(r"C:\Windows\System32\cmd.exe"))));
    }

    #[test]
    fn resolved_exe_allowlist_checks_stem_filename_and_full_path() {
        let by_stem = desktop_with(json!(["notepad"]), "required");
        assert!(by_stem.app_allowed_with_exe("notepad", "notepad", Some(Path::new(r"C:\Windows\System32\notepad.exe"))));
        assert!(!by_stem.app_allowed_with_exe("calc", "calc", Some(Path::new(r"C:\Windows\System32\calc.exe"))));

        let by_filename = desktop_with(json!(["notepad.exe"]), "required");
        assert!(by_filename.app_allowed_with_exe("notepad", "open notepad", Some(Path::new(r"C:\Windows\System32\notepad.exe"))));
        assert!(!by_filename.app_allowed_with_exe("notepad", "notepad", Some(Path::new(r"C:\Windows\System32\notepad.cmd"))));

        let root = temp_test_dir("allowpath");
        let good = root.join("goodapp.exe");
        let spoof = root.join("sub").join("goodapp.exe");
        std::fs::create_dir_all(spoof.parent().unwrap()).unwrap();
        std::fs::write(&good, b"").unwrap();
        std::fs::write(&spoof, b"").unwrap();

        let by_path = desktop_with(json!([good.to_string_lossy().to_string()]), "required");
        assert!(by_path.app_allowed_with_exe("goodapp", "goodapp", Some(&good)));
        assert!(!by_path.app_allowed_with_exe("goodapp", "goodapp", Some(&spoof)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn screenshot_path_confinement_never_uses_pictures_screenshots() {
        let root = temp_test_dir("shots");
        let data_dir = root.join("data");
        let write_dir = root.join("write");
        let outside_dir = root.join("outside");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&write_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();
        let write_canon = clean(&write_dir.canonicalize().unwrap());

        let d = Desktop {
            grant: Grant {
                raw: json!({"approval": "required", "data": data_dir, "desktop": {"apps": []}}),
                read: Vec::new(),
                write: vec![write_canon.clone()],
            },
        };

        // Default screenshot path goes inside grant.data_dir()/files/screens, never Pictures\Screenshots.
        let default_path = d.screenshot_output_path(&json!({})).unwrap();
        assert!(default_path.starts_with(&data_dir));
        let lower = default_path.to_string_lossy().to_lowercase();
        assert!(!lower.contains("pictures") && !lower.contains("screenshots"));

        // Explicit path inside grant.writable succeeds.
        let allowed_custom = d.screenshot_output_path(&json!({"path": write_dir.join("shot.png")})).unwrap();
        assert!(allowed_custom.starts_with(&write_canon));

        // Explicit path outside grant.writable is rejected.
        let denied_custom = d.screenshot_output_path(&json!({"path": outside_dir.join("escape.png")})).unwrap_err();
        assert_eq!(denied_custom.code, "INVALID_INPUT");

        // No data_dir and no grant.write falls back to temp_dir (never Pictures\Screenshots).
        let d_temp = desktop_with(json!([]), "required");
        let temp_shot = d_temp.screenshot_output_path(&json!({})).unwrap();
        assert!(temp_shot.starts_with(std::env::temp_dir()));
        let tlower = temp_shot.to_string_lossy().to_lowercase();
        assert!(!tlower.contains("pictures"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
