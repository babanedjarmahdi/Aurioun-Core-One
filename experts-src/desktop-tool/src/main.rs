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

use acp::{approved, invalid, needs_approval, str_field, Component, Core, Grant, Result};
use serde_json::{json, Value};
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

fn shortcut(keys: &[String]) -> Result<()> {
    let vks: Vec<u16> = keys.iter().map(|k| vk_of(k).ok_or_else(|| err("INVALID_INPUT", format!("unknown key '{k}'")))).collect::<Result<_>>()?;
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

// ---- applications ----------------------------------------------------------------------------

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
    fn app_allowed(&self, name: &str) -> bool {
        let list: Vec<String> = self.grant.raw["desktop"]["apps"].as_array().into_iter().flatten().filter_map(Value::as_str).map(|s| s.to_lowercase()).collect();
        list.is_empty() || list.contains(&name.trim().to_lowercase())
    }
    fn shots_dir(&self) -> Result<std::path::PathBuf> {
        let d = self.grant.data_dir().ok_or_else(|| err("NOT_READY", "no data folder"))?.join("files").join("screens");
        std::fs::create_dir_all(&d).map_err(|e| err("INTERNAL", e.to_string()))?;
        Ok(d)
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
        if cap != "system.status" {
            self.need()?;
        }
        let num = |k: &str| input[k].as_i64().map(|v| v as i32).ok_or_else(|| err("INVALID_INPUT", format!("'{k}' (integer) is required")));
        let r = match cap {
            "desktop.screenshot" => {
                let (rgb, w, h, ox, oy) = capture()?;
                let (small, sw, sh) = png::downscale(&rgb, w, h, input["max_width"].as_u64().unwrap_or(1600) as u32);
                let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                let path = self.shots_dir()?.join(format!("screen-{stamp}.png"));
                let encoded = png::encode(&small, sw, sh);
                std::fs::write(&path, &encoded).map_err(|e| err("INTERNAL", e.to_string()))?;

                let mut gallery_saved: Option<std::path::PathBuf> = None;
                if let Some(user_profile) = std::env::var_os("USERPROFILE") {
                    let pictures = std::path::PathBuf::from(user_profile).join("Pictures").join("Screenshots");
                    if std::fs::create_dir_all(&pictures).is_ok() {
                        let gpath = pictures.join(format!("screenshot-{stamp}.png"));
                        if std::fs::write(&gpath, &encoded).is_ok() {
                            gallery_saved = Some(gpath);
                        }
                    }
                }

                let mut out = json!({"path": path, "width": sw, "height": sh, "screen_width": w, "screen_height": h, "origin": [ox, oy],
                       "scale": w as f64 / sw as f64, "note": "screen coordinate = image coordinate x scale + origin"});
                if let Some(gp) = gallery_saved {
                    out["gallery_path"] = json!(gp);
                }
                out
            }
            "desktop.click" => {
                let (x, y) = (num("x")?, num("y")?);
                click(x, y, input["button"].as_str().unwrap_or("left"), input["count"].as_u64().unwrap_or(1) as u32)?;
                json!({"clicked": [x, y], "side_effect": true})
            }
            "desktop.move" => {
                let (x, y) = (num("x")?, num("y")?);
                unsafe { SetCursorPos(x, y) };
                json!({"moved": [x, y]})
            }
            "desktop.scroll" => {
                let n = input["amount"].as_i64().unwrap_or(-3) as i32;
                send(&[mouse(0x0800, (n * 120) as u32)]);
                json!({"scrolled": n})
            }
            "desktop.type" => {
                let t = str_field(input, "text")?;
                if t.chars().count() > 5000 {
                    return invalid("text longer than 5000 characters");
                }
                type_text(t);
                json!({"typed": t.chars().count(), "side_effect": true})
            }
            "desktop.keys" => {
                let keys: Vec<String> = match &input["keys"] {
                    Value::Array(a) => a.iter().filter_map(Value::as_str).map(String::from).collect(),
                    Value::String(s) => s.split('+').map(String::from).collect(),
                    _ => return invalid("'keys': a list such as [\"ctrl\", \"s\"] or \"ctrl+s\""),
                };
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
                focus(if cleaned.is_empty() { raw_title } else { &cleaned })?
            }
            "desktop.open_app" => {
                let raw_name = str_field(input, "name")?;
                let app_name = clean_app_name(raw_name);
                let target = if app_name.is_empty() { raw_name } else { &app_name };
                if !self.app_allowed(target) && !self.app_allowed(raw_name) {
                    return invalid(format!("'{target}' is not in permissions.desktop.apps"));
                }
                // Already open? focus it instead of starting another copy.
                if let Ok(v) = focus(target) {
                    return Ok(json!({"focused_existing": v["focused"], "app": target}));
                }
                let exe = find_app(target).ok_or_else(|| err("INVALID_INPUT", format!("no program found for '{target}'")))?;
                let args: Vec<String> = input["args"].as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect();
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
                if !(url.starts_with("https://") || url.starts_with("http://")) || url.chars().any(|c| c.is_control() || c == '"') {
                    return invalid("only http(s) URLs");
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
                // Shutdown, restart and sleep wait for the owner's approval; lock and cancel do not.
                if matches!(action, "shutdown" | "restart" | "sleep") && !approved(input) {
                    return needs_approval(json!({"action": "system.power", "power": action, "timeout": input["timeout"]}));
                }
                match action {
                    "lock" => {
                        unsafe { LockWorkStation() };
                        json!({"status": "ok", "action": "lock", "message": "Workstation locked successfully.", "message_ar": "تم قفل الشاشة بنجاح."})
                    }
                    "shutdown" => {
                        let timeout = input["timeout"].as_u64().unwrap_or(20);
                        let _ = Command::new("shutdown.exe")
                            .args(["/s", "/t", &timeout.to_string(), "/c", "Shutdown requested via Aurioun Core One. Type 'cancel shutdown' to abort."])
                            .spawn();
                        json!({
                            "status": "ok",
                            "action": "shutdown",
                            "timeout_seconds": timeout,
                            "cancel_hint": "Type 'cancel shutdown' or run 'shutdown /a' to abort.",
                            "message": format!("PC shutdown scheduled in {timeout} seconds."),
                            "message_ar": format!("جاري إيقاف تشغيل الكمبيوتر خلال {timeout} ثانية. لإلغاء الأمر اكتب 'الغاء ايقاف التشغيل'.")
                        })
                    }
                    "restart" => {
                        let timeout = input["timeout"].as_u64().unwrap_or(20);
                        let _ = Command::new("shutdown.exe")
                            .args(["/r", "/t", &timeout.to_string(), "/c", "Restart requested via Aurioun Core One. Type 'cancel restart' to abort."])
                            .spawn();
                        json!({
                            "status": "ok",
                            "action": "restart",
                            "timeout_seconds": timeout,
                            "cancel_hint": "Type 'cancel restart' or run 'shutdown /a' to abort.",
                            "message": format!("PC restart scheduled in {timeout} seconds."),
                            "message_ar": format!("جاري إعادة تشغيل الكمبيوتر خلال {timeout} ثانية.")
                        })
                    }
                    "cancel" => {
                        let _ = Command::new("shutdown.exe").args(["/a"]).spawn();
                        json!({"status": "ok", "action": "cancel", "message": "Scheduled shutdown or restart canceled.", "message_ar": "تم إلغاء إيقاف التشغيل المجدول."})
                    }
                    "sleep" => {
                        let _ = Command::new("rundll32.exe").args(["powrprof.dll,SetSuspendState", "0,1,0"]).spawn();
                        json!({"status": "ok", "action": "sleep", "message": "Entering sleep mode.", "message_ar": "تم تفعيل وضع السكون."})
                    }
                    other => return Err(err("INVALID_INPUT", format!("unknown power action '{other}'; supported: shutdown, restart, lock, sleep, cancel"))),
                }
            }
            _ => unreachable!(),
        };
        Ok(r)
    }
}

fn main() {
    acp::serve(Desktop { grant: Grant::from_env() })
}
