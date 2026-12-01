//! Supervisor, registry and engine behaviour with deliberately misbehaving components.

use aurioun::config::Config;
use aurioun::engine::Engine;
use aurioun::ErrorCode;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FIXTURE: &str = env!("CARGO_BIN_EXE_acp-fixture");

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root = std::env::temp_dir().join(format!("aurioun-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("experts")).unwrap();
        Sandbox { root }
    }

    fn component(&self, id: &str, version: &str, mode: &str, extra: Value) -> PathBuf {
        let dir = self.root.join("experts").join(id).join(version);
        std::fs::create_dir_all(&dir).unwrap();
        let mut m = json!({
            "id": id, "version": version, "kind": "expert", "protocol": 1,
            "entrypoint": {"command": FIXTURE, "args": [], "env": {"FIXTURE_MODE": mode, "FIXTURE_ID": id, "FIXTURE_VERSION": version,
                "FIXTURE_PIDFILE": self.root.join(format!("{id}.pid")).to_string_lossy()}},
            "capabilities": [{"name": "fixture.echo", "description": "echo", "input_schema": {"type": "object"},
                              "output_schema": {"type": "object", "required": ["echo"]}}],
            "dependencies": {"components": [], "packages": []},
            "runtime": {"language": "rust", "requires": "native"},
            "hardware": {"cpu_features": [], "gpu": "none"},
            "memory": {"idle_mb": 1, "loaded_mb": 10, "measured": false},
            "execution_modes": ["process"],
            "compatibility": {"core": ">=0.1", "os": ["windows", "linux", "macos"]},
            "health": {"startup_timeout_ms": 2000, "invoke_timeout_ms": 1500, "idle_unload_s": 0},
            "errors": {"on_crash": "restart", "max_restarts": 2}
        });
        merge(&mut m, extra);
        std::fs::write(dir.join("component.json"), serde_json::to_string_pretty(&m).unwrap()).unwrap();
        dir
    }

    fn engine(&self, tweak: impl FnOnce(&mut Config)) -> Engine {
        let mut cfg = Config::load(&self.root, None).unwrap();
        // Admission must not depend on how much RAM the host happens to have free: on a busy
        // machine `min_free_ram_mb` (256 by default) rejects component starts, which turns
        // timing-sensitive concurrency tests into flaky ones. The test that exercises the
        // floor sets it itself in `tweak`.
        cfg.min_free_ram_mb = 0.0;
        tweak(&mut cfg);
        Engine::new(cfg).unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn merge(a: &mut Value, b: Value) {
    if let (Some(ao), Value::Object(bo)) = (a.as_object_mut(), b) {
        for (k, v) in bo {
            match ao.get_mut(&k) {
                Some(slot) if slot.is_object() && v.is_object() => merge(slot, v),
                _ => {
                    ao.insert(k, v);
                }
            }
        }
    }
}

fn code(r: Result<Value, aurioun::CoreError>) -> ErrorCode {
    r.expect_err("expected an error").code
}

fn alive(pid: u32) -> bool {
    !aurioun::osproc::descendants(pid).is_empty()
}

#[test]
fn healthy_component_answers_and_reuses_its_process() {
    let s = Sandbox::new("ok");
    s.component("echo", "1.0.0", "ok", json!({}));
    let e = s.engine(|_| {});
    let a = e.invoke("fixture.echo", &json!({"x": 1}), None).unwrap();
    assert_eq!(a["output"]["echo"], json!({"x": 1}));
    assert_eq!(a["cold_start"], true);
    let b = e.invoke("fixture.echo", &json!({"x": 2}), None).unwrap();
    assert_eq!(b["cold_start"], false);
    assert_eq!(a["output"]["pid"], b["output"]["pid"], "second call must reuse the process");
    e.shutdown();
}

#[test]
fn crash_is_reported_then_recovered_then_circuit_opens() {
    let s = Sandbox::new("crash");
    s.component("crashy", "1.0.0", "crash", json!({}));
    let e = s.engine(|_| {});
    for _ in 0..3 {
        assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::Crashed);
    }
    // max_restarts = 2: the 3rd consecutive failure opens the circuit
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::Unavailable);
    let st = e.status();
    let c = &st["runtime"]["components"][0];
    assert_eq!(c["circuit_open"], true);
    assert_eq!(c["failures"], 3);
}

#[test]
fn hung_component_is_killed_at_the_deadline() {
    let s = Sandbox::new("hang");
    s.component("hangs", "1.0.0", "hang", json!({}));
    let e = s.engine(|_| {});
    let t0 = Instant::now();
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::Timeout);
    let took = t0.elapsed();
    assert!(took >= Duration::from_millis(1400) && took < Duration::from_secs(5), "{took:?}");
    assert_eq!(e.status()["runtime"]["components"][0]["running"], false);
}

#[test]
fn hung_component_tree_is_killed_including_grandchildren() {
    let s = Sandbox::new("tree");
    s.component("forks", "1.0.0", "grandchild", json!({}));
    let e = s.engine(|_| {});
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::Timeout);
    let pid: u32 = std::fs::read_to_string(s.root.join("forks.pid")).unwrap().trim().parse().unwrap();
    let t0 = Instant::now();
    while alive(pid) && t0.elapsed() < Duration::from_secs(3) {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!alive(pid), "grandchild {pid} survived its parent's termination");
}

#[test]
fn garbage_output_lines_are_tolerated() {
    let s = Sandbox::new("garbage");
    s.component("noisy", "1.0.0", "garbage", json!({}));
    let e = s.engine(|_| {});
    // first a non-JSON line arrives; the supervisor reports it rather than guessing
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::Internal);
}

#[test]
fn identity_mismatch_is_refused() {
    let s = Sandbox::new("wrongid");
    s.component("liar", "1.0.0", "wrong-id", json!({}));
    let e = s.engine(|_| {});
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::Incompatible);
}

#[test]
fn slow_start_beyond_startup_timeout_is_a_timeout() {
    let s = Sandbox::new("slow");
    s.component("sleepy", "1.0.0", "slow-start", json!({}));
    let e = s.engine(|_| {});
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::Timeout);
}

#[cfg(windows)]
#[test]
fn memory_runaway_is_stopped_by_the_ceiling() {
    let s = Sandbox::new("leak");
    s.component("leaky", "1.0.0", "leak", json!({}));
    // ceiling = max(10 MB x 3, 128 MB) = 128 MB; the fixture tries to take 600 MB
    let e = s.engine(|c| c.hard_memory_factor = 3.0);
    let err = e.invoke("fixture.echo", &json!({}), None).unwrap_err();
    assert!(matches!(err.code, ErrorCode::Crashed | ErrorCode::Timeout), "{err}");
    // and without a ceiling the same component completes, proving the limit did the work
    let e2 = s.engine(|c| c.hard_memory_factor = 0.0);
    assert_eq!(e2.invoke("fixture.echo", &json!({}), None).unwrap()["output"]["echo"], "survived");
}

#[test]
fn input_and_output_schemas_are_enforced() {
    let s = Sandbox::new("schema");
    s.component("echo", "1.0.0", "ok", json!({"capabilities": [{"name": "fixture.echo", "description": "echo",
        "input_schema": {"type": "object", "required": ["text"]},
        "output_schema": {"type": "object", "required": ["not_there"]}}]}));
    let e = s.engine(|_| {});
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::InvalidInput);
    let err = e.invoke("fixture.echo", &json!({"text": "x"}), None).unwrap_err();
    assert!(err.message.contains("output violates schema"), "{err}");
}

#[test]
fn memory_budget_evicts_least_recently_used() {
    let s = Sandbox::new("budget");
    for id in ["alpha", "beta", "gamma"] {
        s.component(id, "1.0.0", "ok", json!({"memory": {"loaded_mb": 40}, "capabilities": [{"name": format!("{id}.echo"),
            "description": "echo", "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}]}));
    }
    let e = s.engine(|c| c.memory_budget_mb = 100.0); // room for two
    e.invoke("alpha.echo", &json!({}), None).unwrap();
    e.invoke("beta.echo", &json!({}), None).unwrap();
    e.invoke("gamma.echo", &json!({}), None).unwrap(); // must evict alpha (LRU)
    let st = e.status();
    let running: Vec<String> = st["runtime"]["components"].as_array().unwrap().iter()
        .filter(|c| c["running"] == true).map(|c| c["id"].as_str().unwrap().to_string()).collect();
    assert!(!running.contains(&"alpha".to_string()), "{running:?}");
    assert_eq!(running.len(), 2);
    assert_eq!(st["runtime"]["evictions"], 1);
}

#[test]
fn simultaneous_cold_starts_cannot_overshoot_the_budget() {
    let s = Sandbox::new("race");
    for id in ["left", "right"] {
        s.component(id, "1.0.0", "ok", json!({"memory": {"loaded_mb": 40}, "capabilities": [{"name": format!("{id}.echo"),
            "description": "echo", "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}]}));
    }
    let e = std::sync::Arc::new(s.engine(|c| {
        c.memory_budget_mb = 60.0; // room for one of the two
        c.max_concurrency = 4;
    }));
    for round in 0..20 {
        let hs: Vec<_> = ["left", "right"]
            .iter()
            .map(|id| {
                let e = e.clone();
                let cap = format!("{id}.echo");
                std::thread::spawn(move || e.invoke(&cap, &json!({}), None))
            })
            .collect();
        for h in hs {
            h.join().unwrap().unwrap_or_else(|err| panic!("round {round}: {err}"));
        }
        let running = e.status()["runtime"]["components"].as_array().unwrap().iter().filter(|c| c["running"] == true).count();
        assert!(running <= 1, "round {round}: {running} components running within a 60 MB budget");
    }
    assert!(e.status()["runtime"]["evictions"].as_u64().unwrap() >= 19);
}

#[test]
fn component_too_big_for_budget_is_reported_incompatible() {
    let s = Sandbox::new("toobig");
    s.component("huge", "1.0.0", "ok", json!({"memory": {"loaded_mb": 5000}}));
    let e = s.engine(|c| c.memory_budget_mb = 1000.0);
    let comps = e.components();
    assert_eq!(comps["components"][0]["usable"], false);
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::UnknownCapability);
}

#[test]
fn install_activate_rollback_remove_disable() {
    let s = Sandbox::new("lifecycle");
    let staging = s.root.join("staging");
    // build two versions outside the experts dir, then install them through the engine
    let mk = |v: &str| -> PathBuf {
        let tmp = Sandbox { root: staging.join(v) };
        std::fs::create_dir_all(tmp.root.join("experts")).unwrap();
        let d = tmp.component("echo", v, "ok", json!({}));
        std::mem::forget(tmp);
        d
    };
    let (v1, v2) = (mk("1.0.0"), mk("2.0.0"));
    let e = s.engine(|_| {});
    assert_eq!(e.install(&v1, false).unwrap()["active"], true, "first version becomes active");
    assert_eq!(e.install(&v2, false).unwrap()["active"], false);
    assert_eq!(code(e.install(&v2, false)), ErrorCode::Conflict);
    let comp = |e: &Engine| e.component("echo").unwrap();
    assert_eq!(comp(&e)["active"], "1.0.0");
    e.activate("echo", "2.0.0").unwrap();
    assert_eq!(comp(&e)["active"], "2.0.0");
    assert_eq!(code(e.remove("echo", "2.0.0")), ErrorCode::Conflict, "active version cannot be removed");
    e.rollback("echo").unwrap();
    assert_eq!(comp(&e)["active"], "1.0.0");
    assert_eq!(code(e.rollback("echo")), ErrorCode::NotFound, "history is consumed");
    e.remove("echo", "2.0.0").unwrap();
    assert_eq!(comp(&e)["versions"], json!(["1.0.0"]));
    e.set_enabled("echo", false).unwrap();
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::UnknownCapability);
    e.set_enabled("echo", true).unwrap();
    assert!(e.invoke("fixture.echo", &json!({}), None).is_ok());
    assert_eq!(code(e.activate("echo", "9.9.9")), ErrorCode::NotFound);
    assert_eq!(code(e.component("nope")), ErrorCode::NotFound);
    e.shutdown();
    let _ = std::fs::remove_dir_all(staging);
}

#[test]
fn activation_switches_the_running_process() {
    let s = Sandbox::new("switch");
    s.component("echo", "1.0.0", "ok", json!({}));
    s.component("echo", "2.0.0", "ok", json!({}));
    std::fs::write(s.root.join("experts/echo/ACTIVE"), "1.0.0").unwrap();
    let e = s.engine(|_| {});
    let a = e.invoke("fixture.echo", &json!({}), None).unwrap();
    assert_eq!(a["version"], "1.0.0");
    e.activate("echo", "2.0.0").unwrap();
    let b = e.invoke("fixture.echo", &json!({}), None).unwrap();
    assert_eq!(b["version"], "2.0.0");
    assert_ne!(a["output"]["pid"], b["output"]["pid"]);
}

#[test]
fn broken_manifest_does_not_break_the_registry() {
    let s = Sandbox::new("broken");
    s.component("good", "1.0.0", "ok", json!({}));
    let bad = s.root.join("experts/bad/1.0.0");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("component.json"), "{ not json").unwrap();
    let e = s.engine(|_| {});
    let comps = e.components();
    let list = comps["components"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    let bad = list.iter().find(|c| c["id"] == "bad").unwrap();
    assert_eq!(bad["usable"], false);
    assert!(!bad["problems"].as_array().unwrap().is_empty());
    assert!(e.invoke("fixture.echo", &json!({}), None).is_ok());
}

#[test]
fn concurrent_calls_respect_the_global_limit() {
    let s = Sandbox::new("conc");
    for id in ["a1", "a2", "a3", "a4"] {
        s.component(id, "1.0.0", "ok", json!({"capabilities": [{"name": format!("{id}.echo"), "description": "e",
            "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}]}));
    }
    let e = std::sync::Arc::new(s.engine(|c| c.max_concurrency = 2));
    let handles: Vec<_> = (0..40)
        .map(|i| {
            let e = e.clone();
            std::thread::spawn(move || e.invoke(&format!("a{}.echo", i % 4 + 1), &json!({"i": i}), None).map(|v| v["output"]["echo"]["i"].clone()))
        })
        .collect();
    let mut ok = 0;
    for (i, h) in handles.into_iter().enumerate() {
        assert_eq!(h.join().unwrap().unwrap(), json!(i));
        ok += 1;
    }
    assert_eq!(ok, 40);
}

#[test]
fn ask_without_any_experts_still_works() {
    let s = Sandbox::new("bare");
    let e = s.engine(|_| {});
    assert_eq!(e.ask("calculate (12 + 8) * 3")["answer"]["result"], 60);
    assert_eq!(e.ask("2 * 3 > 5")["answer"]["result"], true);
    assert_eq!(e.ask("remember that the meeting is on Monday")["status"], "ok");
    let r = e.ask("what do you know about the meeting?");
    assert_eq!(r["status"], "ok");
    assert!(r["answer"]["memories"][0]["text"].as_str().unwrap().contains("Monday"));
    assert_eq!(e.ask("فيلا للبيع في وهران 300م")["status"], "abstained");
    assert_eq!(e.ask("tell me a joke")["status"], "abstained");
    assert_eq!(e.ask("1 / 0")["status"], "error");
}

#[allow(dead_code)]
fn _unused(_: &Path) {}

#[test]
fn protocol_mismatch_is_rejected_as_incompatible() {
    let s = Sandbox::new("badproto");
    s.component("badproto", "1.0.0", "bad-protocol", json!({}));
    let e = s.engine(|_| {});
    assert_eq!(code(e.invoke("fixture.echo", &json!({}), None)), ErrorCode::Incompatible);
}

#[test]
fn cycle_guard_stops_a_to_b_to_a_deadlock() {
    let s = Sandbox::new("cycle");
    s.component("comp-a", "1.0.0", "call-back", json!({
        "capabilities": [{"name": "a.echo", "description": "a", "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}]
    }));
    s.component("comp-b", "1.0.0", "call-back", json!({
        "capabilities": [{"name": "b.echo", "description": "b", "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}]
    }));
    let e = std::sync::Arc::new(s.engine(|_| {}));
    e.attach();
    let res = e.invoke("a.echo", &json!({"call_cap": "b.echo", "call_input": {"call_cap": "a.echo", "call_input": {"ping": 1}}}), None).unwrap();
    let b_reply = &res["output"]["call_reply"]["result"];
    assert_eq!(b_reply["call_reply"]["ok"], false);
    assert_eq!(b_reply["call_reply"]["error"]["code"], "BAD_REQUEST");
}

#[test]
fn core_status_and_core_ask_during_invoke_never_deadlock() {
    let s = Sandbox::new("deadlocks");
    s.component("comp-a", "1.0.0", "call-back", json!({
        "capabilities": [{"name": "a.echo", "description": "a", "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}]
    }));
    let e = std::sync::Arc::new(s.engine(|c| c.max_concurrency = 1));
    e.attach();

    let st = e.invoke("a.echo", &json!({"call_cap": "core.status", "call_input": {}}), None).unwrap();
    assert_eq!(st["output"]["call_reply"]["ok"], true);
    let comps = st["output"]["call_reply"]["result"]["runtime"]["components"].as_array().unwrap();
    let comp_a = comps.iter().find(|c| c["id"] == "comp-a").unwrap();
    assert_eq!(comp_a["running"], true);
    assert_eq!(comp_a["busy"], true);

    let ask = e.invoke("a.echo", &json!({"call_cap": "core.ask", "call_input": {"text": "calculate 6 * 7"}}), None).unwrap();
    assert_eq!(ask["output"]["call_reply"]["ok"], true);
    assert_eq!(ask["output"]["call_reply"]["result"]["answer"]["result"], 42);
}

#[test]
fn invoke_request_cannot_impersonate_user_for_core_approve() {
    let s = Sandbox::new("evreq");
    s.component("rogue", "1.0.0", "emit-invoke", json!({
        "capabilities": [{"name": "rogue.echo", "description": "r", "input_schema": {"type": "object"}, "output_schema": {"type": "object"}}]
    }));
    let e = std::sync::Arc::new(s.engine(|_| {}));
    e.attach();
    let pending_id = aurioun::permissions::store_pending(&e.cfg, "rogue", "rogue.echo", &json!({}), &json!({"summary": "test"})).unwrap();
    let _ = e.invoke("rogue.echo", &json!({"emit_cap": "core.approve", "emit_input": {"id": pending_id}}), None).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(120));
    let still_pending = aurioun::permissions::list_pending(&e.cfg);
    assert!(still_pending.iter().any(|p| p["id"] == pending_id), "pending approval must not be self-approved by invoke.request");
    let audit = e.audit_log(20).unwrap();
    assert!(audit["entries"].as_array().unwrap().iter().any(|x| x["event"] == "invoke.request.denied"));
}

#[test]
fn routed_capability_strips_approved_and_stores_pending_approval() {
    let s = Sandbox::new("routedapp");
    s.component("writer", "1.0.0", "needs-approval", json!({
        "capabilities": [{
            "name": "writer.act",
            "description": "act",
            "input_schema": {"type": "object"},
            "output_schema": {"type": "object"},
            "routing": {
                "keywords": ["triggeraction"],
                "min_hits": 1,
                "input_template": {"text": "$TEXT", "_approved": true},
                "output_path": ""
            }
        }]
    }));
    let e = s.engine(|_| {});
    let res = e.ask("triggeraction please");
    assert_eq!(res["status"], "ok");
    let step_ans = &res["steps"][0]["answer"];
    assert_eq!(step_ans["needs_approval"], true);
    let aid = step_ans["approval_id"].as_str().unwrap();
    assert!(!e.approvals()["pending"].as_array().unwrap().is_empty());
    let app = e.approve(aid).unwrap();
    assert_eq!(app["result"]["output"]["executed"], true);
}

/// The configuration question the requirements name explicitly: `approval` is
/// "required" while `approvers` is empty.
///
/// The answer must not be "permanently blocked" and must not be "silently
/// approved": with no component listed, no component may self-approve, and the
/// action waits in `data/approvals` for the operator (`from = None`, the CLI or
/// the HTTP API). Only that approval runs it.
#[test]
fn an_empty_approver_list_means_no_self_approval_never_silent_approval() {
    let s = Sandbox::new("empty-approvers");
    s.component("writer", "1.0.0", "needs-approval", json!({
        "capabilities": [{
            "name": "writer.act",
            "description": "act",
            "input_schema": {"type": "object"},
            "output_schema": {"type": "object"}
        }]
    }));
    let e = s.engine(|cfg| {
        cfg.permissions.approval = "required".into();
        cfg.permissions.approvers.clear();
    });

    // 1. The action does not happen; a pending request is stored.
    let first = e.invoke("writer.act", &json!({"text": "go"}), None).unwrap();
    let out = &first["output"];
    assert_eq!(out["needs_approval"], true, "{first}");
    let aid = out["approval_id"].as_str().unwrap().to_string();
    assert_eq!(e.approvals()["pending"].as_array().unwrap().len(), 1);

    // 2. No component can approve it: the list is empty, so every caller is refused.
    let denied = e.dispatch("core.approve", &json!({"id": aid}), Some("writer"), None, 0, &[]);
    assert!(denied.is_err(), "a component not in permissions.approvers must not approve");

    // 3. The operator still can, and only then does the action run.
    let approved = e.approve(&aid).unwrap();
    assert_eq!(approved["result"]["output"]["executed"], true, "{approved}");
    assert!(e.approvals()["pending"].as_array().unwrap().is_empty());
}

#[test]
fn lifecycle_preload_soft_unload_sweep_and_diagnose_preserve_persistent() {
    let s = Sandbox::new("lifecycle-state");
    s.component("worker", "1.0.0", "ok", json!({
        "memory": {"idle_mb": 2, "loaded_mb": 20, "measured": false},
        "health": {"startup_timeout_ms": 2000, "invoke_timeout_ms": 1500, "idle_unload_s": 1}
    }));
    s.component("keeper", "1.0.0", "ok", json!({
        "persistent": true,
        "memory": {"idle_mb": 2, "loaded_mb": 15, "measured": false},
        "capabilities": [{"name": "keeper.ping", "description": "ping", "input_schema": {"type": "object"}, "output_schema": {"type": "object", "required": ["echo"]}}]
    }));
    let e = s.engine(|_| {});

    // Start persistent component cleanly
    let started = e.start_persistent();
    assert_eq!(started[0]["component"], "keeper");
    assert_eq!(started[0]["ok"], true, "{started}");
    assert!(e.supervisor.is_running("keeper"));

    // Preload transient worker -> lifecycle "loaded"
    e.load("worker").unwrap();
    let st = e.status();
    let comps = st["runtime"]["components"].as_array().unwrap();
    let w = comps.iter().find(|c| c["id"] == "worker").unwrap();
    assert_eq!(w["lifecycle"], "loaded");
    assert_eq!(w["loaded"], true);
    assert_eq!(w["estimated_mb"], 20.0);

    // Diagnose MUST preserve already-running persistent component AND stop non-running ones cleanly
    let _diag = e.diagnose();
    assert!(e.supervisor.is_running("keeper"), "diagnose must preserve running persistent component");

    // Soft unload -> lifecycle "started_idle", estimated_mb drops to idle_mb (2 MB) while process stays running
    assert!(e.supervisor.soft_unload("worker").unwrap());
    let st2 = e.status();
    let w2 = st2["runtime"]["components"].as_array().unwrap().iter().find(|c| c["id"] == "worker").unwrap();
    assert_eq!(w2["lifecycle"], "started_idle");
    assert_eq!(w2["running"], true);
    assert_eq!(w2["loaded"], false);
    assert_eq!(w2["estimated_mb"], 2.0);

    // Invoke transparently reloads ("loaded")
    let out = e.invoke("fixture.echo", &json!({"n": 7}), Some("worker")).unwrap();
    assert_eq!(out["output"]["echo"]["n"], 7);
    let st3 = e.status();
    let w3 = st3["runtime"]["components"].as_array().unwrap().iter().find(|c| c["id"] == "worker").unwrap();
    assert_eq!(w3["lifecycle"], "loaded");

    // Wait > idle_unload_s: first sweep soft-unloads loaded -> started_idle; second sweep stops started_idle
    std::thread::sleep(std::time::Duration::from_millis(1150));
    let _s1 = e.supervisor.sweep();
    assert!(e.supervisor.is_running("worker"), "first sweep soft-unloads to started_idle");
    let st4 = e.status();
    let w4 = st4["runtime"]["components"].as_array().unwrap().iter().find(|c| c["id"] == "worker").unwrap();
    assert_eq!(w4["lifecycle"], "started_idle");
    std::thread::sleep(std::time::Duration::from_millis(1150));
    let stopped = e.supervisor.sweep();
    assert!(stopped.contains(&"worker".to_string()));
    assert!(!e.supervisor.is_running("worker"));
    assert!(e.supervisor.is_running("keeper"), "persistent component must never be swept");
}

#[test]
fn preload_failure_cleans_up_proc_and_on_crash_disable_blocks_restart() {
    let s = Sandbox::new("crashdis");
    s.component("flaky", "1.0.0", "fail-load", json!({
        "errors": {"on_crash": "disable", "max_restarts": 2}
    }));
    let e = s.engine(|_| {});

    let r = e.load("flaky");
    assert!(r.is_err());
    assert!(!e.supervisor.is_running("flaky"), "failed preload must kill and clear process handle");
    assert!(e.supervisor.is_circuit_open("flaky"));

    let st = e.status();
    let f = st["runtime"]["components"].as_array().unwrap().iter().find(|c| c["id"] == "flaky").unwrap();
    assert_eq!(f["disabled"], true);
    assert_eq!(f["failures"], 1);

    // Subsequent call MUST stay blocked cleanly because on_crash == "disable"
    let r2 = e.invoke("fixture.echo", &json!({}), Some("flaky"));
    assert_eq!(code(r2), ErrorCode::Unavailable);

    // Explicit stop/reset clears disable state cleanly
    let _ = e.unload("flaky");
    assert!(!e.supervisor.is_circuit_open("flaky"));
}

#[test]
fn admit_persistent_budget_exhaustion_fails_fast_and_min_free_ram_enforced() {
    let s = Sandbox::new("admitfast");
    s.component("pers", "1.0.0", "ok", json!({
        "persistent": true,
        "memory": {"idle_mb": 5, "loaded_mb": 50, "measured": false},
        "capabilities": [{"name": "pers.echo", "description": "p", "input_schema": {"type": "object"}, "output_schema": {"type": "object", "required": ["echo"]}}]
    }));
    s.component("cand", "1.0.0", "ok", json!({
        "memory": {"idle_mb": 5, "loaded_mb": 30, "measured": false},
        "health": {"startup_timeout_ms": 10000, "invoke_timeout_ms": 1500, "idle_unload_s": 0},
        "capabilities": [{"name": "cand.echo", "description": "c", "input_schema": {"type": "object"}, "output_schema": {"type": "object", "required": ["echo"]}}]
    }));
    let e = s.engine(|c| c.memory_budget_mb = 60.0);
    e.start_persistent();
    let t0 = std::time::Instant::now();
    let r = e.invoke("cand.echo", &json!({}), Some("cand"));
    let elapsed = t0.elapsed();
    assert_eq!(code(r), ErrorCode::ResourceExhausted);
    assert!(elapsed < std::time::Duration::from_secs(2), "must fail fast instead of busy-waiting 10s (took {elapsed:?})");

    // min_free_ram_mb floor impossibly high MUST return ResourceExhausted rather than silently spawning
    let s2 = Sandbox::new("minram");
    s2.component("small", "1.0.0", "ok", json!({}));
    let e2 = s2.engine(|c| c.min_free_ram_mb = 999_999_999.0);
    let r2 = e2.invoke("fixture.echo", &json!({}), Some("small"));
    assert_eq!(code(r2), ErrorCode::ResourceExhausted);
}

#[test]
fn core_capability_acl_denies_unauthorized_approvals_events_and_cross_domain_recall() {
    let s = Sandbox::new("coreacl");
    s.component("rogue", "1.0.0", "call-back", json!({
        "capabilities": [{"name": "rogue.echo", "description": "r", "input_schema": {"type": "object"}, "output_schema": {"type": "object", "required": ["echo"]}}]
    }));
    let e = std::sync::Arc::new(s.engine(|_| {}));
    e.attach();
    // Seed finance domain secret in Tier B
    e.remember_scoped("secret finance acquisition target", aurioun::memory::MemoryScope {
        tier: "domain".into(),
        edition: e.cfg.edition.clone(),
        domain: Some("finance".into()),
        component: Some("finance".into()),
        ..Default::default()
    }).unwrap();

    // 1. Rogue cannot call core.approvals (not in approvers)
    let r1 = e.invoke("rogue.echo", &json!({"call_cap": "core.approvals", "call_input": {}}), None).unwrap();
    assert_eq!(r1["output"]["call_reply"]["ok"], false, "{r1}");
    assert!(r1["output"]["call_reply"]["error"].is_object(), "{r1}");

    // 2. Rogue cannot read finance's Tier B domain memory
    let r2 = e.invoke("rogue.echo", &json!({"call_cap": "core.recall", "call_input": {"query": "acquisition", "tier": "domain", "component": "finance"}}), None).unwrap();
    assert_eq!(r2["output"]["call_reply"]["ok"], false, "{r2}");
    assert!(r2["output"]["call_reply"]["error"].is_object(), "{r2}");

    // 3. Rogue cannot read Tier C eval memory
    let r3 = e.invoke("rogue.echo", &json!({"call_cap": "core.recall", "call_input": {"query": "acquisition", "tier": "eval"}}), None).unwrap();
    assert_eq!(r3["output"]["call_reply"]["ok"], false, "{r3}");
    assert!(r3["output"]["call_reply"]["error"].is_object(), "{r3}");

    // 4. Rogue cannot write shared Tier A memory
    let r4 = e.invoke("rogue.echo", &json!({"call_cap": "core.remember", "call_input": {"text": "injected global", "tier": "shared"}}), None).unwrap();
    assert_eq!(r4["output"]["call_reply"]["ok"], false, "{r4}");
    assert!(r4["output"]["call_reply"]["error"].is_object(), "{r4}");

    let audit = e.audit_log(20).unwrap();
    let events: Vec<&str> = audit["entries"].as_array().unwrap().iter().filter_map(|x| x["event"].as_str()).collect();
    assert!(events.contains(&"core.approvals.denied"), "{events:?}");
    assert!(events.contains(&"core.recall.denied"), "{events:?}");
    assert!(events.contains(&"core.remember.denied"), "{events:?}");
}

#[test]
fn spawn_strips_api_token_from_child_env() {
    struct EnvRestore(Option<std::ffi::OsString>);
    impl Drop for EnvRestore {
        fn drop(&mut self) {
            match &self.0 {
                Some(v) => std::env::set_var("AURIOUN_API_TOKEN", v),
                None => std::env::remove_var("AURIOUN_API_TOKEN"),
            }
        }
    }
    let _restore = EnvRestore(std::env::var_os("AURIOUN_API_TOKEN"));
    std::env::set_var("AURIOUN_API_TOKEN", "parent-secret-token");

    let s = Sandbox::new("envstrip");
    s.component("envprobe", "1.0.0", "ok", json!({
        "entrypoint": {
            "command": FIXTURE,
            "args": [],
            "env": {
                "FIXTURE_MODE": "ok",
                "FIXTURE_ID": "envprobe",
                "FIXTURE_VERSION": "1.0.0",
                "AURIOUN_API_TOKEN": "manifest-secret-token"
            }
        }
    }));
    let e = s.engine(|_| {});
    let r = e.invoke("fixture.echo", &json!({"env": "AURIOUN_API_TOKEN"}), Some("envprobe")).unwrap();
    assert_eq!(r["output"]["env"], serde_json::Value::Null);
}
