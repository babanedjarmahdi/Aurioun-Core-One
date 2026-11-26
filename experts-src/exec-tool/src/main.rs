//! exec: system shell and command execution expert for Windows, Linux and macOS.
//! Executes arbitrary shell/cmd commands, runs utilities, checks system info,
//! and manages processes through the native OS environment.

use acp::{approved, invalid, needs_approval, Component, Core, Grant, Out, Result};
use serde_json::{json, Value};
use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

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

/// Strip command trigger prefixes like "run ", "exec ", "cmd ", "نفذ ", "exécute ".
fn clean_command(raw: &str) -> String {
    let mut s = raw.trim();
    let prefixes = &[
        "run ", "exec ", "execute ", "cmd ", "shell ", "powershell ", "bash ", "terminal ",
        "ouvre ", "lance ", "exécute ", "execute ",
        "نفذ ", "شغل ", "طبق ", "امر ", "اوامر "
    ];
    for p in prefixes {
        if s.to_lowercase().starts_with(p) {
            s = s[p.len()..].trim();
            break;
        }
    }
    s.to_string()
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

    fn allowed(&self, cmd: &str) -> bool {
        let list: Vec<String> = self.grant.raw["exec"]["commands"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|s| s.to_lowercase())
            .collect();
        // An empty list allows nothing. A command is allowed when its program (first word)
        // is listed, and it chains no other command.
        let lower = cmd.trim().to_lowercase();
        if ["&", "|", ";", "`", "$(", ">", "<", "\n"].iter().any(|c| lower.contains(c)) {
            return false;
        }
        let program = lower.split_whitespace().next().unwrap_or("");
        list.iter().any(|allowed| allowed == program)
    }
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
        self.need()?;
        match cap {
            "shell.run" => {
                let raw_cmd = input["command"].as_str()
                    .or_else(|| input["cmd"].as_str())
                    .or_else(|| input["text"].as_str())
                    .unwrap_or("")
                    .trim();

                if raw_cmd.is_empty() {
                    return invalid("'command' is required");
                }

                let cleaned = clean_command(raw_cmd);
                let cmd_to_run = if cleaned.is_empty() { raw_cmd } else { &cleaned };

                if !self.allowed(cmd_to_run) {
                    return invalid(format!("command '{cmd_to_run}' is not in permissions.exec.commands"));
                }
                // Running a command always waits for the owner's approval.
                if !approved(input) {
                    return needs_approval(json!({"action": "shell.run", "command": cmd_to_run}));
                }

                let shell_req = input["shell"].as_str().unwrap_or("auto").to_lowercase();
                let cwd = input["cwd"].as_str().map(PathBuf::from);

                let t0 = Instant::now();
                let mut cmd: Command;
                let shell_used: &str;

                #[cfg(windows)]
                {
                    if shell_req == "cmd" {
                        cmd = Command::new("cmd.exe");
                        cmd.args(["/C", cmd_to_run]);
                        shell_used = "cmd";
                    } else {
                        cmd = Command::new("powershell.exe");
                        cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", cmd_to_run]);
                        shell_used = "powershell";
                    }
                }

                #[cfg(not(windows))]
                {
                    if shell_req == "bash" {
                        cmd = Command::new("bash");
                        cmd.args(["-c", cmd_to_run]);
                        shell_used = "bash";
                    } else {
                        cmd = Command::new("sh");
                        cmd.args(["-c", cmd_to_run]);
                        shell_used = "sh";
                    }
                }

                no_window(&mut cmd);
                if let Some(dir) = cwd {
                    cmd.current_dir(dir);
                }

                let output = cmd.output().map_err(|e| err("INTERNAL", format!("failed to execute '{cmd_to_run}': {e}")))?;
                let elapsed_ms = (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0;

                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let code = output.status.code().unwrap_or(-1);

                Ok(json!({
                    "ok": code == 0,
                    "exit_code": code,
                    "stdout": stdout,
                    "stderr": stderr,
                    "command": cmd_to_run,
                    "os": env::consts::OS,
                    "shell": shell_used,
                    "latency_ms": elapsed_ms,
                    "side_effect": true
                }))
            }
            "shell.script" => {
                // A whole script, written by the Core for a request it understood (a file
                // to create, a folder…). The owner sees the purpose and the full script in
                // the approval; nothing runs before that.
                let script = input["script"].as_str().unwrap_or("").trim();
                let purpose = input["purpose"].as_str().unwrap_or("").trim();
                if script.is_empty() || purpose.is_empty() {
                    return invalid("'script' and 'purpose' are required");
                }
                if !approved(input) {
                    return needs_approval(json!({"action": "shell.script", "purpose": purpose, "shell": "powershell", "script": script}));
                }
                run_script(script)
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
                let pid = input["pid"].as_u64();
                let name = input["name"].as_str();
                if !approved(input) {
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
                    } else {
                        return invalid("either 'pid' (integer) or 'name' (string) is required");
                    }
                }
                #[cfg(not(windows))]
                {
                    if let Some(p) = pid {
                        cmd = Command::new("kill");
                        cmd.args(["-9", &p.to_string()]);
                    } else if let Some(n) = name {
                        cmd = Command::new("pkill");
                        cmd.args(["-f", n]);
                    } else {
                        return invalid("either 'pid' (integer) or 'name' (string) is required");
                    }
                }
                no_window(&mut cmd);

                let output = cmd.output().map_err(|e| err("INTERNAL", e.to_string()))?;
                let out_msg = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let err_msg = String::from_utf8_lossy(&output.stderr).trim().to_string();

                Ok(json!({
                    "ok": output.status.success(),
                    "exit_code": output.status.code().unwrap_or(-1),
                    "message": if out_msg.is_empty() { err_msg } else { out_msg }
                }))
            }
            other => Err(err("UNKNOWN_CAPABILITY", format!("no capability '{other}'"))),
        }
    }
}

/// Run a PowerShell script from a temporary file. Written with a UTF-8 byte order mark,
/// because Windows PowerShell 5.1 reads a script without one in the ANSI code page, which
/// would break Arabic or accented file names. The file is removed afterwards.
fn run_script(script: &str) -> Result {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let path = env::temp_dir().join(format!("aurioun-script-{}-{stamp}.ps1", std::process::id()));
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice(script.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
    std::fs::write(&path, bytes).map_err(|e| err("INTERNAL", format!("cannot write the script: {e}")))?;

    let t0 = Instant::now();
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
    no_window(&mut cmd);
    let output = cmd.output();
    let _ = std::fs::remove_file(&path);
    let output = output.map_err(|e| err("INTERNAL", format!("failed to run the script: {e}")))?;
    let code = output.status.code().unwrap_or(-1);
    Ok(json!({
        "ok": code == 0,
        "exit_code": code,
        "stdout": String::from_utf8_lossy(&output.stdout).trim().to_string(),
        "stderr": String::from_utf8_lossy(&output.stderr).trim().to_string(),
        "shell": "powershell",
        "latency_ms": (t0.elapsed().as_secs_f64() * 1000.0 * 100.0).round() / 100.0,
        "side_effect": true
    }))
}

fn main() {
    acp::serve(Exec { grant: Grant::from_env() });
}
