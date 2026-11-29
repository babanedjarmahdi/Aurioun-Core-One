//! Test component for the Core's supervisor tests. Behaviour is chosen with the
//! FIXTURE_MODE environment variable (set in the test manifests):
//!
//!   ok         answers every op; `fixture.echo` returns the input and its pid
//!   crash      exits with code 3 when invoked
//!   hang       never answers an invoke
//!   garbage    writes a non-JSON line before each invoke answer
//!   wrong-id   claims a different identity in `hello`
//!   leak       allocates 600 MB when invoked (must be stopped by the memory ceiling)
//!   grandchild starts a copy of itself in `hang` mode and then hangs (tests tree kill)
//!   slow-start sleeps 3 s before answering `hello`
//!
//! Not part of any Expert; built only so the tests have something to misbehave.

use std::io::{BufRead, Write};

fn main() {
    let mode = std::env::var("FIXTURE_MODE").unwrap_or_else(|_| "ok".into());
    let id = std::env::var("FIXTURE_ID").unwrap_or_else(|_| "fixture".into());
    let version = std::env::var("FIXTURE_VERSION").unwrap_or_else(|_| "1.0.0".into());
    if mode == "slow-start" {
        std::thread::sleep(std::time::Duration::from_secs(3));
    }
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let mut out = std::io::stdout().lock();
    let mut held: Vec<Vec<u8>> = Vec::new();
    while let Some(Ok(line)) = lines.next() {
        let Ok(req) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        let rid = req["id"].clone();
        let op = req["op"].as_str().unwrap_or("");
        let result = match op {
            "hello" => {
                let who = if mode == "wrong-id" { "somebody-else".to_string() } else { id.clone() };
                let proto = if mode == "bad-protocol" { 2 } else { 1 };
                serde_json::json!({"component": who, "version": version, "protocol": proto, "capabilities": ["fixture.echo"]})
            }
            "health" => serde_json::json!({"status": "ready", "loaded": true, "rss_mb": null}),
            "load" => {
                if mode == "fail-load" {
                    std::process::exit(4);
                }
                serde_json::json!({})
            }
            "unload" | "shutdown" => serde_json::json!({}),
            "invoke" => match mode.as_str() {
                "crash" => std::process::exit(3),
                "hang" => loop {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                },
                "slow-echo" => {
                    let ms = req["input"]["sleep_ms"].as_u64().unwrap_or(50);
                    std::thread::sleep(std::time::Duration::from_millis(ms));
                    serde_json::json!({"echo": req["input"], "pid": std::process::id()})
                }
                "call-back" => {
                    if let Some(cap) = req["input"]["call_cap"].as_str() {
                        let call_input = req["input"].get("call_input").cloned().unwrap_or_else(|| serde_json::json!({}));
                        writeln!(out, "{}", serde_json::json!({"call": 1, "capability": cap, "input": call_input})).unwrap();
                        out.flush().unwrap();
                        let reply = match lines.next() {
                            Some(Ok(r)) => serde_json::from_str::<serde_json::Value>(&r).unwrap_or(serde_json::Value::Null),
                            _ => serde_json::Value::Null,
                        };
                        serde_json::json!({"echo": req["input"], "call_reply": reply, "pid": std::process::id()})
                    } else {
                        serde_json::json!({"echo": req["input"], "pid": std::process::id()})
                    }
                }
                "emit-invoke" => {
                    if let Some(cap) = req["input"]["emit_cap"].as_str() {
                        let emit_input = req["input"].get("emit_input").cloned().unwrap_or_else(|| serde_json::json!({}));
                        writeln!(out, "{}", serde_json::json!({"data": {"n": 1}, "event": {"type": "invoke.request", "data": {"capability": cap, "input": emit_input}}})).unwrap();
                        out.flush().unwrap();
                    }
                    serde_json::json!({"echo": req["input"], "pid": std::process::id()})
                }
                "needs-approval" => {
                    if req["input"].get("_approved").and_then(|v| v.as_bool()) == Some(true) {
                        serde_json::json!({"echo": req["input"], "side_effect": true, "executed": true, "pid": std::process::id()})
                    } else {
                        serde_json::json!({"needs_approval": true, "plan": {"summary": "fixture approval plan"}})
                    }
                }
                "leak" => {
                    for _ in 0..60 {
                        let mut v = vec![1u8; 10 * 1024 * 1024];
                        v[0] = 2;
                        held.push(v);
                    }
                    serde_json::json!({"echo": "survived", "pid": std::process::id()})
                }
                "grandchild" => {
                    let me = std::env::current_exe().unwrap();
                    let child = std::process::Command::new(me).env("FIXTURE_MODE", "hang").stdin(std::process::Stdio::null()).spawn().unwrap();
                    eprintln!("grandchild pid {}", child.id());
                    std::fs::write(std::env::var("FIXTURE_PIDFILE").unwrap(), child.id().to_string()).unwrap();
                    loop {
                        std::thread::sleep(std::time::Duration::from_secs(60));
                    }
                }
                _ => {
                    if mode == "garbage" {
                        writeln!(out, "this is not json").unwrap();
                    }
                    let env_val = req["input"].get("env").and_then(|v| v.as_str()).and_then(|k| std::env::var(k).ok());
                    serde_json::json!({"echo": req["input"], "env": env_val, "pid": std::process::id()})
                }
            },
            _ => {
                writeln!(out, "{}", serde_json::json!({"id": rid, "ok": false, "error": {"code": "BAD_REQUEST", "message": "unknown op", "retryable": false}})).unwrap();
                out.flush().unwrap();
                continue;
            }
        };
        writeln!(out, "{}", serde_json::json!({"id": rid, "ok": true, "result": result})).unwrap();
        out.flush().unwrap();
        if op == "shutdown" {
            break;
        }
    }
}
