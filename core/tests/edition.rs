use aurioun::config::Config;
use aurioun::engine::Engine;
use aurioun::ErrorCode;
use serde_json::{json, Value};
use std::path::PathBuf;

const FIXTURE: &str = env!("CARGO_BIN_EXE_acp-fixture");

fn write_fixture(root: &PathBuf, id: &str, version: &str, cap: &str) {
    let dir = root.join(id).join(version);
    std::fs::create_dir_all(&dir).unwrap();
    let m = json!({
        "id": id,
        "version": version,
        "kind": "expert",
        "protocol": 1,
        "entrypoint": {"command": FIXTURE, "args": [], "env": {"FIXTURE_MODE": "ok", "FIXTURE_ID": id, "FIXTURE_VERSION": version}},
        "capabilities": [{"name": cap, "description": "fixture", "input_schema": {"type": "object"}, "output_schema": {"type": "object", "required": ["echo"]}}],
        "dependencies": {"components": [], "packages": []},
        "runtime": {"language": "rust", "requires": "native"},
        "hardware": {"cpu_features": [], "gpu": "none"},
        "memory": {"idle_mb": 1, "loaded_mb": 10, "measured": false},
        "execution_modes": ["process"],
        "compatibility": {"core": ">=0.1", "os": ["windows", "linux", "macos"]},
        "health": {"startup_timeout_ms": 2000, "invoke_timeout_ms": 1500, "idle_unload_s": 0},
        "errors": {"on_crash": "restart", "max_restarts": 1}
    });
    std::fs::write(dir.join("component.json"), serde_json::to_string_pretty(&m).unwrap()).unwrap();
}

#[test]
fn multi_edition_boundaries_isolate_components_and_memory() {
    let base = std::env::temp_dir().join(format!("aco-edition-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let shared_data = base.join("shared-data");
    let exp_re = base.join("experts-terraflow");
    let exp_fin = base.join("experts-finance");
    write_fixture(&exp_re, "real-estate", "1.0.0", "listing.read");
    write_fixture(&exp_fin, "finance", "1.0.0", "finance.audit");

    let mut cfg_tf = Config::load(&base, None).unwrap();
    cfg_tf.edition = "terraflow".into();
    cfg_tf.experts_dir = exp_re;
    cfg_tf.data_dir = shared_data.clone();
    let eng_tf = Engine::new(cfg_tf).unwrap();

    let mut cfg_fin = Config::load(&base, None).unwrap();
    cfg_fin.edition = "finance-suite".into();
    cfg_fin.experts_dir = exp_fin;
    cfg_fin.data_dir = shared_data.clone();
    let eng_fin = Engine::new(cfg_fin).unwrap();

    // Status exposes edition identity and edition-namespaced memory paths
    assert_eq!(eng_tf.status()["edition"], "terraflow");
    assert_eq!(eng_fin.status()["edition"], "finance-suite");

    // Memory written in terraflow never leaks into finance-suite (even sharing data_dir)
    eng_tf.remember("terraflow exclusive villa in oran").unwrap();
    assert_eq!(eng_tf.recall("villa oran", 5).unwrap()["memories"].as_array().unwrap().len(), 1);
    assert_eq!(eng_fin.recall("villa oran", 5).unwrap()["memories"].as_array().unwrap().len(), 0);
    assert!(shared_data.join("editions").join("terraflow").join("memory.jsonl").is_file());
    assert!(!shared_data.join("editions").join("finance-suite").join("memory.jsonl").exists());

    // Excluded capability across editions returns UnknownCapability
    assert_eq!(eng_tf.invoke("listing.read", &json!({"x": 1}), None).unwrap()["output"]["echo"]["x"], 1);
    let cross = eng_tf.invoke("finance.audit", &json!({}), None).unwrap_err();
    assert_eq!(cross.code, ErrorCode::UnknownCapability);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn terraflow_edition_manifest_config_loads_and_invalid_edition_rejected() {
    let manifest_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("editions/terraflow/edition.json");
    let raw: Value = serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(raw["edition"], "terraflow");
    assert_eq!(raw["config"]["edition"], "terraflow");
    assert_eq!(raw["config"]["language_model"]["fallback"], false);

    let base = std::env::temp_dir().join(format!("aco-edition-cfg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let tf_cfg = base.join("tf.json");
    std::fs::write(&tf_cfg, serde_json::to_string_pretty(&raw["config"]).unwrap()).unwrap();
    let loaded = Config::load(&base, Some(&tf_cfg)).unwrap();
    assert_eq!(loaded.edition, "terraflow");
    assert!(!loaded.language_model.fallback);
    assert!(!loaded.permissions.net.enabled);

    let bad_cfg = base.join("bad.json");
    std::fs::write(&bad_cfg, r#"{"edition": "../escape"}"#).unwrap();
    assert_eq!(Config::load(&base, Some(&bad_cfg)).unwrap_err().code, ErrorCode::BadRequest);
    let _ = std::fs::remove_dir_all(&base);
}
