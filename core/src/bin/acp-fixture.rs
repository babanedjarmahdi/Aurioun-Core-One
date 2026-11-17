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
    let mut out = std::io::stdout().lock();
    let mut held: Vec<Vec<u8>> = Vec::new();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let Ok(req) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        let rid = req["id"].clone();
        let op = req["op"].as_str().unwrap_or("");
        let result = match op {
            "hello" => {
                let who = if mode == "wrong-id" { "somebody-else".to_string() } else { id.clone() };
                serde_json::json!({"component": who, "version": version, "protocol": 1, "capabilities": ["fixture.echo"]})
            }
            "health" => serde_json::json!({"status": "ready", "loaded": true, "rss_mb": null}),
            "load" | "unload" | "shutdown" => serde_json::json!({}),
            "invoke" => match mode.as_str() {
                "crash" => std::process::exit(3),
                "hang" => loop {
                    std::thread::sleep(std::time::Duration::from_secs(60));
                },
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
                    serde_json::json!({"echo": req["input"], "pid": std::process::id()})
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
