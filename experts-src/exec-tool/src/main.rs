//! exec: system shell and command execution expert for Windows, Linux and macOS.
//! Executes arbitrary shell/cmd commands, runs utilities, checks system info,
//! and manages processes through the native OS environment.

use acp::{approved, clean, invalid, needs_approval, Component, Core, Grant, Out, Result};
use serde_json::{json, Value};
use std::env;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const FORBIDDEN_META: &[&str] = &["&", "|", ";", "`", "$(", "${", ">", "<", "\n", "\r", "\0"];

const DENIED_PROGRAMS: &[&str] = &[
    // Nested shell interpreters that would bypass per-program allowlisting
    "cmd", "powershell", "pwsh", "bash", "sh", "zsh", "dash", "ksh", "fish", "wscript", "cscript", "mshta",
    // Destructive or privilege-escalation system commands
    "format", "diskpart", "fdisk", "mkfs", "bcdedit", "vssadmin", "wbadmin", "cipher", "sdelete",
    "shutdown", "reboot", "halt", "poweroff", "runas", "sudo", "su", "doas", "reg", "regedit",
];

const DENIED_KILL_NAMES: &[&str] = &[
    "system", "registry", "smss", "csrss", "wininit", "winlogon", "services", "lsass", "svchost",
    "dwm", "init", "systemd", "launchd",
];

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 300_000;

fn err(code: &'static str, m: impl Into<String>) -> acp::Error {
    acp::Error { code, message: m.into() }
}

fn no_window(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        cmd.creation_flags(0x0800_0000);
    }
    cmd
}

/// Case-insensitive prefix strip using char_indices so multi-byte UTF-8 never panics.
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let mut s_indices = s.char_indices();
    for p_ch in prefix.chars() {
        let (_, s_ch) = s_indices.next()?;
        if s_ch.to_lowercase().ne(p_ch.to_lowercase()) {
            return None;
        }
    }
    let rest_start = s_indices.next().map_or(s.len(), |(idx, _)| idx);
    Some(&s[rest_start..])
}

/// Strip command trigger prefixes like "run ", "exec ", "cmd ", "نفذ ", "exécute ".
fn clean_command(raw: &str) -> String {
    let mut s = raw.trim();
    let prefixes = &[
        "run ", "exec ", "execute ", "cmd ", "shell ", "powershell ", "bash ", "terminal ",
        "ouvre ", "lance ", "exécute ",
        "نفذ ", "شغل ", "طبق ", "امر ", "اوامر ",
    ];
    for p in prefixes {
        if let Some(rest) = strip_prefix_ci(s, p) {
            s = rest.trim();
            break;
        }
    }
    s.to_string()
}

/// Split a command string into `(program, inline_args)` respecting single/double quotes.
/// Backslashes are treated literally so Windows paths are preserved.
fn tokenize_command(cmd: &str) -> Option<(String, Vec<String>)> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;

    for ch in cmd.trim().chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                in_token = true;
            }
            None if ch.is_whitespace() => {
                if in_token {
                    tokens.push(std::mem::take(&mut cur));
                    in_token = false;
                }
            }
            None => {
                cur.push(ch);
                in_token = true;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    if in_token {
        tokens.push(cur);
    }
    if tokens.is_empty() {
        return None;
    }
    let prog = tokens.remove(0);
    Some((prog, tokens))
}

fn has_path_sep(s: &str) -> bool {
    s.contains('/') || s.contains('\\') || s.contains(':')
}

fn program_name_and_stem(prog: &str) -> (String, String) {
    let trimmed = prog.trim().trim_matches('"').trim_end_matches(['.', ' ']);
    let file = Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(trimmed)
        .trim_end_matches(['.', ' '])
        .to_lowercase();
    let stem = Path::new(&file)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&file)
        .to_lowercase();
    (file, stem)
}

fn norm_path_str(s: &str) -> String {
    let p = Path::new(s.trim().trim_matches('"'));
    let cleaned = p.canonicalize().map(|c| clean(&c)).unwrap_or_else(|_| clean(p));
    #[cfg(windows)]
    {
        cleaned.to_string_lossy().replace('/', "\\").to_lowercase()
    }
    #[cfg(not(windows))]
    {
        cleaned.to_string_lossy().to_string()
    }
}

fn has_forbidden_meta(s: &str) -> bool {
    FORBIDDEN_META.iter().any(|m| s.contains(m))
}

fn parse_timeout_ms(input: &Value) -> Result<u64> {
    match input.get("timeout_ms") {
        None | Some(Value::Null) => Ok(DEFAULT_TIMEOUT_MS),
        Some(v) => {
            let ms = v.as_u64().filter(|&n| n > 0).ok_or_else(|| err("INVALID_INPUT", "'timeout_ms' must be a positive integer"))?;
            Ok(ms.min(MAX_TIMEOUT_MS))
        }
    }
}

fn parse_args_array(input: &Value) -> Result<Vec<String>> {
    match input.get("args") {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(v) => {
            let arr = v.as_array().ok_or_else(|| err("INVALID_INPUT", "'args' must be an array of strings"))?;
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or_else(|| err("INVALID_INPUT", "'args' elements must be strings"))?;
                if has_forbidden_meta(s) {
                    return invalid("disallowed shell metacharacter in 'args'");
                }
                out.push(s.to_string());
            }
            Ok(out)
        }
    }
}

fn parse_cwd(input: &Value) -> Result<Option<PathBuf>> {
    match input.get("cwd") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let raw = v.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| err("INVALID_INPUT", "'cwd' must be a non-empty string"))?;
            if raw.contains('\0') {
                return invalid("'cwd' contains invalid null byte");
            }
            let p = Path::new(raw);
            if !p.is_dir() {
                return invalid(format!("'cwd' directory does not exist: {raw}"));
            }
            let canon = p.canonicalize().map(|c| clean(&c)).unwrap_or_else(|_| p.to_path_buf());
            Ok(Some(canon))
        }
    }
}

fn spawn_wait_with_timeout(cmd: &mut Command, timeout_ms: u64) -> std::result::Result<(i32, String, String, f64), (bool, acp::Error)> {
    no_window(cmd);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let t0 = Instant::now();
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let not_found = e.kind() == std::io::ErrorKind::NotFound;
            return Err((not_found, err("INTERNAL", format!("failed to start process: {e}"))));
        }
    };

    let stdout_handle = child.stdout.take().map(|mut out| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = out.read_to_end(&mut buf);
            buf
        })
    });
    let stderr_handle = child.stderr.take().map(|mut err_pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err_pipe.read_to_end(&mut buf);
            buf
        })
    });

    let deadline = Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if t0.elapsed() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(h) = stdout_handle {
                        let _ = h.join();
                    }
                    if let Some(h) = stderr_handle {
                        let _ = h.join();
                    }
                    return Err((false, err("TIMEOUT", format!("command timed out after {timeout_ms} ms"))));
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => return Err((false, err("INTERNAL", format!("process wait failed: {e}")))),
        }
    };

    let out_bytes = stdout_handle.and_then(|h| h.join().ok()).unwrap_or_default();
    let err_bytes = stderr_handle.and_then(|h| h.join().ok()).unwrap_or_default();
    let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;
    Ok((
        status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out_bytes).trim().to_string(),
        String::from_utf8_lossy(&err_bytes).trim().to_string(),
        elapsed_ms,
    ))
}

fn run_command_with_timeout(cmd: &mut Command, timeout_ms: u64) -> Result<(i32, String, String, f64)> {
    spawn_wait_with_timeout(cmd, timeout_ms).map_err(|(_, e)| e)
}

fn ps_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

fn is_windows_cmd_builtin(prog_stem: &str) -> bool {
    matches!(prog_stem, "dir" | "echo" | "type" | "ver" | "vol" | "date" | "time")
}

fn script_denied(script: &str, custom_denied: &[String]) -> Option<&'static str> {
    if script.contains('\0') {
        return Some("script contains null byte");
    }
    let lower = script.to_lowercase();
    let blocked_patterns = [
        "invoke-expression",
        "iex ",
        "iex(",
        "-encodedcommand",
        "frombase64string",
        "format-volume",
        "diskpart",
        "bcdedit",
        "vssadmin",
        "wbadmin",
        "stop-computer",
        "restart-computer",
        "shutdown",
        "reg delete",
        "set-mppreference",
        "add-mppreference",
        "new-localuser",
        "add-localgroupmember",
        "rm -rf /",
        "mshta",
        "wscript",
        "cscript",
    ];
    for pat in blocked_patterns {
        if lower.contains(pat) {
            return Some("script uses a prohibited command or obfuscation pattern");
        }
    }
    if (lower.contains("remove-item") || lower.contains("del ") || lower.contains("rmdir "))
        && (lower.contains("-recurse") || lower.contains("/s"))
        && (lower.contains("c:\\") || lower.contains(" /"))
    {
        return Some("destructive recursive deletion targeting root path is prohibited");
    }
    for d in custom_denied {
        if !d.is_empty() && lower.contains(d) {
            return Some("script references a command denied by permissions.exec.denied");
        }
    }
    None
}

struct Exec {
    grant: Grant,
}

impl Exec {
    fn need(&self) -> Result<()> {
        if self.grant.raw["exec"].is_null() {
            Err(err("NOT_READY", "execution is not granted (permissions.exec.enabled)"))
        } else {
            Ok(())
        }
    }

    fn allowed_programs(&self) -> Vec<String> {
        let cmds = self.grant.raw["exec"]["commands"].as_array();
        let progs = self.grant.raw["exec"]["programs"].as_array();
        cmds.into_iter()
            .flatten()
            .chain(progs.into_iter().flatten())
            .filter_map(Value::as_str)
            .map(|s| s.trim().trim_matches('"').to_lowercase())
            .filter(|s| !s.is_empty() && s != "*")
            .collect()
    }

    fn denied_programs(&self) -> Vec<String> {
        self.grant.raw["exec"]["denied"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| s.trim().trim_matches('"').to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn is_denied_invocation(&self, prog: &str, args: &[String]) -> bool {
        let (file, stem) = program_name_and_stem(prog);
        if DENIED_PROGRAMS.contains(&stem.as_str()) || DENIED_PROGRAMS.contains(&file.as_str()) {
            return true;
        }
        let custom = self.denied_programs();
        let prog_lower = prog.trim().trim_matches('"').to_lowercase();
        if custom.iter().any(|d| d == &prog_lower || d == &file || d == &stem) {
            return true;
        }
        let lower_args: Vec<String> = args.iter().map(|a| a.trim().to_lowercase()).collect();
        if lower_args.iter().any(|a| a == "-enc" || a == "-encodedcommand" || a.starts_with("-encodedcommand")) {
            return true;
        }
        if stem == "rm" {
            let has_rf = lower_args.iter().any(|a| a == "-rf" || a == "-fr" || a == "--recursive");
            let hits_root = lower_args.iter().any(|a| matches!(a.as_str(), "/" | "/*" | "~" | "c:\\" | "c:/"));
            if has_rf && hits_root {
                return true;
            }
        }
        false
    }

    fn program_in_allowlist(&self, prog: &str) -> bool {
        let list = self.allowed_programs();
        if list.is_empty() {
            return false;
        }
        let prog_is_path = has_path_sep(prog);
        let (prog_file, prog_stem) = program_name_and_stem(prog);
        list.iter().any(|entry| {
            if has_path_sep(entry) {
                norm_path_str(entry) == norm_path_str(prog)
            } else if prog_is_path {
                false
            } else {
                let (e_file, e_stem) = program_name_and_stem(entry);
                if entry.contains('.') {
                    e_file == prog_file
                        || (cfg!(windows) && entry.ends_with(".exe") && !prog_file.contains('.') && e_stem == prog_stem)
                } else {
                    e_stem == prog_stem
                }
            }
        })
    }

    #[cfg(test)]
    fn allowed(&self, cmd: &str) -> bool {
        let trimmed = cmd.trim();
        if trimmed.is_empty() || has_forbidden_meta(trimmed) {
            return false;
        }
        let Some((prog, args)) = tokenize_command(trimmed) else {
            return false;
        };
        !self.is_denied_invocation(&prog, &args) && self.program_in_allowlist(&prog)
    }

    fn call(&mut self, cap: &str, input: &Value) -> Result {
        self.need()?;
        match cap {
            "shell.run" => {
                let raw_cmd = input["command"]
                    .as_str()
                    .or_else(|| input["cmd"].as_str())
                    .or_else(|| input["text"].as_str())
                    .unwrap_or("")
                    .trim();
                if raw_cmd.is_empty() {
                    return invalid("'command' is required");
                }
                let cleaned = clean_command(raw_cmd);
                let cmd_to_run = if cleaned.is_empty() { raw_cmd } else { &cleaned };
                if has_forbidden_meta(cmd_to_run) {
                    return invalid(format!("command '{cmd_to_run}' contains disallowed shell operators"));
                }
                let (program, inline_args) = tokenize_command(cmd_to_run)
                    .ok_or_else(|| err("INVALID_INPUT", "invalid or empty command syntax"))?;
                let extra_args = parse_args_array(input)?;
                let mut all_args = inline_args;
                all_args.extend(extra_args);

                if self.is_denied_invocation(&program, &all_args) || !self.program_in_allowlist(&program) {
                    return invalid(format!("command '{cmd_to_run}' is not allowed by permissions.exec"));
                }

                let shell_req = input["shell"].as_str().unwrap_or("auto").trim().to_lowercase();
                if !matches!(shell_req.as_str(), "auto" | "direct" | "cmd" | "powershell" | "bash" | "sh") {
                    return invalid(format!("unsupported shell '{shell_req}'"));
                }
                let cwd = parse_cwd(input)?;
                let timeout_ms = parse_timeout_ms(input)?;

                let display_cmd = if all_args.is_empty() {
                    program.clone()
                } else {
                    format!("{program} {}", all_args.join(" "))
                };

                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({
                        "action": "shell.run",
                        "command": display_cmd,
                        "program": program,
                        "args": all_args,
                        "shell": shell_req,
                        "cwd": cwd,
                        "timeout_ms": timeout_ms
                    }));
                }

                let (code, stdout, stderr, elapsed_ms, shell_used) = execute_program(
                    &program,
                    &all_args,
                    &shell_req,
                    cwd.as_deref(),
                    timeout_ms,
                )?;

                Ok(json!({
                    "ok": code == 0,
                    "exit_code": code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "command": display_cmd,
                    "args": all_args,
                    "os": env::consts::OS,
                    "shell": shell_used,
                    "latency_ms": elapsed_ms,
                    "side_effect": true
                }))
            }
            "shell.script" => {
                let script = input["script"].as_str().unwrap_or("").trim();
                let purpose = input["purpose"].as_str().unwrap_or("").trim();
                if script.is_empty() || purpose.is_empty() {
                    return invalid("'script' and 'purpose' are required");
                }
                if script.len() > 65_536 {
                    return invalid("'script' exceeds 64 KB limit");
                }
                if let Some(reason) = script_denied(script, &self.denied_programs()) {
                    return invalid(reason);
                }
                let timeout_ms = parse_timeout_ms(input)?;
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({
                        "action": "shell.script",
                        "purpose": purpose,
                        "shell": "powershell",
                        "script": script,
                        "timeout_ms": timeout_ms
                    }));
                }
                run_script(script, timeout_ms)
            }
            "system.info" => {
                let current_dir = env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
                let temp_dir = env::temp_dir().display().to_string();
                let host = env::var("COMPUTERNAME").or_else(|_| env::var("HOSTNAME")).unwrap_or_else(|_| "localhost".into());
                let user = env::var("USERNAME").or_else(|_| env::var("USER")).unwrap_or_else(|_| "user".into());

                Ok(json!({
                    "os": env::consts::OS,
                    "arch": env::consts::ARCH,
                    "family": env::consts::FAMILY,
                    "hostname": host,
                    "username": user,
                    "current_dir": current_dir,
                    "temp_dir": temp_dir
                }))
            }
            "system.processes" => {
                let mut cmd: Command;
                #[cfg(windows)]
                {
                    cmd = Command::new("tasklist.exe");
                    cmd.args(["/FO", "CSV", "/NH"]);
                }
                #[cfg(not(windows))]
                {
                    cmd = Command::new("ps");
                    cmd.args(["-eo", "pid,user,%cpu,%mem,comm"]);
                }
                no_window(&mut cmd);

                let output = cmd.output().map_err(|e| err("INTERNAL", e.to_string()))?;
                let text = String::from_utf8_lossy(&output.stdout);

                #[cfg(windows)]
                {
                    let procs: Vec<Value> = text.lines().filter_map(|line| {
                        let parts: Vec<&str> = line.split("\",\"").map(|p| p.trim_matches('"').trim()).collect();
                        if parts.len() >= 5 {
                            Some(json!({
                                "name": parts[0],
                                "pid": parts[1].parse::<u32>().unwrap_or(0),
                                "session": parts[2],
                                "mem_usage": parts[4]
                            }))
                        } else {
                            None
                        }
                    }).collect();
                    Ok(json!({"count": procs.len(), "processes": procs}))
                }
                #[cfg(not(windows))]
                {
                    let procs: Vec<Value> = text.lines().skip(1).filter_map(|line| {
                        let parts: Vec<&str> = line.split_whitespace().collect();
                        if parts.len() >= 5 {
                            Some(json!({
                                "pid": parts[0].parse::<u32>().unwrap_or(0),
                                "user": parts[1],
                                "cpu": parts[2],
                                "mem": parts[3],
                                "command": parts[4..].join(" ")
                            }))
                        } else {
                            None
                        }
                    }).collect();
                    Ok(json!({"count": procs.len(), "processes": procs}))
                }
            }
            "system.kill" => {
                let pid = match input.get("pid") {
                    None | Some(Value::Null) => None,
                    Some(v) => Some(v.as_u64().filter(|&p| p > 0).ok_or_else(|| err("INVALID_INPUT", "'pid' must be a positive integer"))?),
                };
                let name = match input.get("name") {
                    None | Some(Value::Null) => None,
                    Some(v) => {
                        let s = v.as_str().map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| err("INVALID_INPUT", "'name' must be a non-empty string"))?;
                        Some(s)
                    }
                };
                if pid.is_none() && name.is_none() {
                    return invalid("either 'pid' (integer) or 'name' (string) is required");
                }
                if let Some(p) = pid {
                    if p == 0 || p == 4 || p == std::process::id() as u64 {
                        return invalid(format!("refusing to terminate protected PID {p}"));
                    }
                }
                if let Some(n) = name {
                    if n.starts_with('-')
                        || n.starts_with('/')
                        || n.chars().any(|c| c.is_whitespace() || c == '"' || c == '\'' || c == '/' || c == '\\')
                        || has_forbidden_meta(n)
                    {
                        return invalid(format!("invalid process name '{n}'"));
                    }
                    let (file, stem) = program_name_and_stem(n);
                    let custom_denied = self.denied_programs();
                    if DENIED_KILL_NAMES.contains(&stem.as_str())
                        || DENIED_KILL_NAMES.contains(&file.as_str())
                        || custom_denied.iter().any(|d| d == &file || d == &stem)
                    {
                        return invalid(format!("refusing to terminate protected process '{n}'"));
                    }
                }
                let timeout_ms = parse_timeout_ms(input)?;
                if self.grant.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": "system.kill", "pid": pid, "name": name}));
                }

                let mut cmd: Command;
                #[cfg(windows)]
                {
                    cmd = Command::new("taskkill.exe");
                    cmd.arg("/F");
                    if let Some(p) = pid {
                        cmd.args(["/PID", &p.to_string()]);
                    } else if let Some(n) = name {
                        cmd.args(["/IM", n]);
                    }
                }
                #[cfg(not(windows))]
                {
                    if let Some(p) = pid {
                        cmd = Command::new("kill");
                        cmd.args(["-9", &p.to_string()]);
                    } else if let Some(n) = name {
                        cmd = Command::new("pkill");
                        cmd.args(["-x", n]);
                    } else {
                        unreachable!();
                    }
                }
                let (code, out_msg, err_msg, _) = run_command_with_timeout(&mut cmd, timeout_ms)?;

                Ok(json!({
                    "ok": code == 0,
                    "exit_code": code,
                    "message": if out_msg.is_empty() { err_msg } else { out_msg },
                    "side_effect": true
                }))
            }
            other => Err(err("UNKNOWN_CAPABILITY", format!("no capability '{other}'"))),
        }
    }
}

fn run_via_shell(
    shell: &'static str,
    program: &str,
    args: &[String],
    cwd: Option<&Path>,
    timeout_ms: u64,
) -> Result<(i32, String, String, f64, &'static str)> {
    let mut c = match shell {
        "cmd" => {
            let mut cmd = Command::new("cmd.exe");
            cmd.arg("/C").arg(program).args(args);
            cmd
        }
        "powershell" => {
            let mut line = format!("& {}", ps_single_quote(program));
            for a in args {
                line.push(' ');
                line.push_str(&ps_single_quote(a));
            }
            let mut cmd = Command::new(if cfg!(windows) { "powershell.exe" } else { "pwsh" });
            cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &line]);
            cmd
        }
        "bash" | "sh" => {
            let mut cmd = Command::new(shell);
            cmd.args(["-c", "exec \"$@\"", "_exec", program]).args(args);
            cmd
        }
        _ => unreachable!(),
    };
    if let Some(dir) = cwd {
        c.current_dir(dir);
    }
    let (code, out, err_s, ms) = run_command_with_timeout(&mut c, timeout_ms)?;
    Ok((code, out, err_s, ms, shell))
}

fn execute_program(
    program: &str,
    args: &[String],
    shell_req: &str,
    cwd: Option<&Path>,
    timeout_ms: u64,
) -> Result<(i32, String, String, f64, &'static str)> {
    match shell_req {
        "cmd" => run_via_shell("cmd", program, args, cwd, timeout_ms),
        "powershell" => run_via_shell("powershell", program, args, cwd, timeout_ms),
        "bash" => run_via_shell("bash", program, args, cwd, timeout_ms),
        "sh" => run_via_shell("sh", program, args, cwd, timeout_ms),
        _ => {
            let mut c = Command::new(program);
            c.args(args);
            if let Some(dir) = cwd {
                c.current_dir(dir);
            }
            match spawn_wait_with_timeout(&mut c, timeout_ms) {
                Ok((code, out, err_s, ms)) => Ok((code, out, err_s, ms, "direct")),
                Err((true, _)) if shell_req == "auto" && cfg!(windows) => {
                    let (_, stem) = program_name_and_stem(program);
                    if is_windows_cmd_builtin(&stem) {
                        run_via_shell("cmd", program, args, cwd, timeout_ms)
                    } else if program.contains('-') && !has_path_sep(program) {
                        run_via_shell("powershell", program, args, cwd, timeout_ms)
                    } else {
                        Err(err("INTERNAL", format!("failed to start process: '{program}' not found")))
                    }
                }
                Err((_, e)) => Err(e),
            }
        }
    }
}

/// Run a PowerShell script from a temporary file. Written with a UTF-8 byte order mark,
/// because Windows PowerShell 5.1 reads a script without one in the ANSI code page, which
/// would break Arabic or accented file names. The file is removed afterwards.
fn run_script(script: &str, timeout_ms: u64) -> Result {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = env::temp_dir().join(format!("aurioun-script-{}-{stamp}.ps1", std::process::id()));
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
    std::fs::write(&path, bytes).map_err(|e| err("INTERNAL", format!("cannot write the script: {e}")))?;

    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]).arg(&path);
        c
    };
    #[cfg(not(windows))]
    let mut cmd = {
        let mut c = Command::new("pwsh");
        c.args(["-NoProfile", "-NonInteractive", "-File"]).arg(&path);
        c
    };
    let res = run_command_with_timeout(&mut cmd, timeout_ms);
    let _ = std::fs::remove_file(&path);
    let (code, stdout, stderr, elapsed_ms) = res?;
    Ok(json!({
        "ok": code == 0,
        "exit_code": code,
        "stdout": stdout,
        "stderr": stderr,
        "shell": "powershell",
        "latency_ms": elapsed_ms,
        "side_effect": true
    }))
}

impl Component for Exec {
    fn id(&self) -> &str {
        "exec"
    }

    fn capabilities(&self) -> Vec<&'static str> {
        vec!["shell.run", "shell.script", "system.info", "system.processes", "system.kill"]
    }

    fn load(&mut self, _out: &Out) -> Result<()> {
        Ok(())
    }

    fn invoke(&mut self, cap: &str, input: &Value, _core: &mut Core) -> Result {
        self.call(cap, input)
    }
}

fn main() {
    acp::serve(Exec { grant: Grant::from_env() });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exec_with(commands: Value, denied: Value, approval: &str) -> Exec {
        Exec {
            grant: Grant {
                raw: json!({
                    "approval": approval,
                    "exec": {
                        "commands": commands,
                        "denied": denied
                    }
                }),
                read: Vec::new(),
                write: Vec::new(),
            },
        }
    }

    #[test]
    fn clean_command_utf8_safety() {
        assert_eq!(clean_command("run whoami"), "whoami");
        assert_eq!(clean_command("RUN   git status"), "git status");
        assert_eq!(clean_command("Exécute echo café"), "echo café");
        assert_eq!(clean_command("نفذ echo مرحبا بالعالم"), "echo مرحبا بالعالم");
        assert_eq!(clean_command("شغل   dir"), "dir");
        assert_eq!(clean_command("امر ipconfig"), "ipconfig");
        // Multi-byte chars whose lowercase length differs (İ -> i + combining dot, ﬆ -> st)
        assert_eq!(clean_command("İrun whoami"), "İrun whoami");
        assert_eq!(clean_command("\u{FB06}atus"), "\u{FB06}atus");
        assert_eq!(clean_command("نفذ_شيء"), "نفذ_شيء");
        assert_eq!(clean_command("   "), "");
    }

    #[test]
    fn allowed_allowlist_and_denylist_rules() {
        let empty = exec_with(json!([]), json!([]), "required");
        assert!(!empty.allowed("whoami"));
        assert!(!empty.allowed("echo hi"));

        // Supports both exec.commands and exec.programs
        let e = exec_with(json!(["git", "echo.exe"]), json!(["curl"]), "required");
        assert!(e.allowed("git status"));
        assert!(e.allowed("git.exe log"));
        assert!(e.allowed("echo مرحبا"));
        assert!(!e.allowed("python -c print(1)"));
        assert!(!e.allowed("curl https://example.com"));

        let via_programs = Exec {
            grant: Grant {
                raw: json!({"approval": "required", "exec": {"programs": ["ping"]}}),
                read: Vec::new(),
                write: Vec::new(),
            },
        };
        assert!(via_programs.allowed("ping 127.0.0.1"));
        assert!(!via_programs.allowed("whoami"));

        // Wildcard "*" is never accepted as allow-all
        let wild = exec_with(json!(["*"]), json!([]), "required");
        assert!(!wild.allowed("whoami"));

        // Path-qualified invocation requires matching path entry
        assert!(!e.allowed(r"C:\evil\git.exe status"));

        // Shell metacharacters / chaining rejected
        for bad in [
            "git status && calc",
            "git status | findstr x",
            "git status; whoami",
            "git `whoami`",
            "git $(whoami)",
            "git ${env:PATH}",
            "git status > out.txt",
            "git status < in.txt",
            "git status\nwhoami",
            "git status\rwhoami",
            "git status\0whoami",
        ] {
            assert!(!e.allowed(bad), "metachar bypass allowed: {bad}");
        }

        // Denied shell wrappers & destructive programs blocked even if listed in commands
        let over_permissive = exec_with(json!(["cmd", "powershell", "format", "shutdown", "rm"]), json!([]), "required");
        assert!(!over_permissive.allowed("cmd /c dir"));
        assert!(!over_permissive.allowed("powershell -Command Get-Process"));
        assert!(!over_permissive.allowed("format c:"));
        assert!(!over_permissive.allowed("shutdown /s"));
        assert!(!over_permissive.allowed("rm -rf /"));
    }

    #[test]
    fn shell_run_args_timeout_cwd_and_approval_plan() {
        let mut e = exec_with(json!(["git", "echo"]), json!([]), "required");

        // Rejects non-array args, metacharacters in args, invalid timeout_ms, missing cwd
        assert_eq!(e.call("shell.run", &json!({"command": "git", "args": "status"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.run", &json!({"command": "git", "args": ["status", "&& whoami"]})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.run", &json!({"command": "git", "timeout_ms": 0})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.run", &json!({"command": "git", "timeout_ms": "fast"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.run", &json!({"command": "git", "cwd": r"Z:\definitely_nonexistent_dir_12345"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.run", &json!({"command": "git", "shell": "zsh"})).unwrap_err().code, "INVALID_INPUT");

        // Valid request produces accurate approval plan including args, timeout_ms, cwd
        let tmp = clean(&std::env::temp_dir().canonicalize().unwrap());
        let res = e.call("shell.run", &json!({
            "command": "run git",
            "args": ["status", "--short"],
            "cwd": tmp,
            "timeout_ms": 4500
        })).unwrap();
        assert_eq!(res["needs_approval"], true);
        assert_eq!(res["plan"]["action"], "shell.run");
        assert_eq!(res["plan"]["program"], "git");
        assert_eq!(res["plan"]["args"], json!(["status", "--short"]));
        assert_eq!(res["plan"]["command"], "git status --short");
        assert_eq!(res["plan"]["timeout_ms"], 4500);
        assert_eq!(res["plan"]["cwd"], json!(tmp));
    }

    #[test]
    fn shell_script_validation_and_approval_gating() {
        let mut e = exec_with(json!([]), json!(["custombad"]), "required");

        assert_eq!(e.call("shell.script", &json!({"script": "Write-Output 1"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.script", &json!({"purpose": "test"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.script", &json!({"script": "Invoke-Expression $x", "purpose": "test"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.script", &json!({"script": "diskpart", "purpose": "test"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("shell.script", &json!({"script": "custombad arg", "purpose": "test"})).unwrap_err().code, "INVALID_INPUT");

        let plan = e.call("shell.script", &json!({
            "script": "New-Item -ItemType Directory -Path $env:TEMP\\aco_demo",
            "purpose": "Create demo folder"
        })).unwrap();
        assert_eq!(plan["needs_approval"], true);
        assert_eq!(plan["plan"]["action"], "shell.script");
        assert_eq!(plan["plan"]["purpose"], "Create demo folder");
        assert_eq!(plan["plan"]["shell"], "powershell");
        assert!(plan["plan"]["script"].as_str().unwrap().contains("New-Item"));
    }

    #[test]
    fn system_kill_gating_and_validation() {
        let mut e = exec_with(json!([]), json!(["myservice.exe"]), "required");

        // Missing target rejected BEFORE approval
        assert_eq!(e.call("system.kill", &json!({})).unwrap_err().code, "INVALID_INPUT");
        // Protected PIDs and self PID rejected
        assert_eq!(e.call("system.kill", &json!({"pid": 0})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("system.kill", &json!({"pid": 4})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("system.kill", &json!({"pid": std::process::id()})).unwrap_err().code, "INVALID_INPUT");
        // Flag/metachar injection and protected processes rejected
        assert_eq!(e.call("system.kill", &json!({"name": "/F"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("system.kill", &json!({"name": "notepad.exe & calc"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("system.kill", &json!({"name": "lsass.exe"})).unwrap_err().code, "INVALID_INPUT");
        assert_eq!(e.call("system.kill", &json!({"name": "myservice.exe"})).unwrap_err().code, "INVALID_INPUT");

        // Valid kill target awaits approval with accurate plan
        let plan_pid = e.call("system.kill", &json!({"pid": 99999})).unwrap();
        assert_eq!(plan_pid["needs_approval"], true);
        assert_eq!(plan_pid["plan"]["action"], "system.kill");
        assert_eq!(plan_pid["plan"]["pid"], 99999);

        let plan_name = e.call("system.kill", &json!({"name": "notepad.exe"})).unwrap();
        assert_eq!(plan_name["needs_approval"], true);
        assert_eq!(plan_name["plan"]["action"], "system.kill");
        assert_eq!(plan_name["plan"]["name"], "notepad.exe");

        assert_eq!(e.call("unknown.cap", &json!({})).unwrap_err().code, "UNKNOWN_CAPABILITY");
    }
}
