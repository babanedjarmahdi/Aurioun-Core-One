//! `aurioun mcp` spoken to the way an MCP client (e.g. Hermes Agent) does: a child process,
//! newline-delimited JSON-RPC over stdio.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

const AURIOUN: &str = env!("CARGO_BIN_EXE_aurioun");

struct Client {
    child: std::process::Child,
    out: BufReader<std::process::ChildStdout>,
}

impl Client {
    fn start(root: &std::path::Path) -> Client {
        let mut child = Command::new(AURIOUN)
            .args(["--root", root.to_str().unwrap(), "mcp"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Client { child, out }
    }

    fn send(&mut self, msg: Value) -> Option<Value> {
        let stdin = self.child.stdin.as_mut().unwrap();
        writeln!(stdin, "{msg}").unwrap();
        stdin.flush().unwrap();
        msg.get("id")?;
        let mut line = String::new();
        self.out.read_line(&mut line).unwrap();
        Some(serde_json::from_str(&line).unwrap())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        let _ = self.child.wait();
    }
}

fn project_root() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

#[test]
fn handshake_list_and_call() {
    // An empty root: only the Core's built-in tools exist.
    let root = std::env::temp_dir().join(format!("aurioun-mcp-{}", std::process::id()));
    std::fs::create_dir_all(root.join("experts")).unwrap();
    let mut c = Client::start(&root);
    let init = c.send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}})).unwrap();
    assert_eq!(init["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init["result"]["serverInfo"]["name"], "aurioun-core-one");
    assert!(c.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none());

    let tools = c.send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    for want in ["aurioun_ask", "core_calculate", "memory_remember", "memory_recall", "aurioun_components", "aurioun_status"] {
        assert!(names.contains(&want), "{names:?}");
    }
    for n in &names {
        assert!(n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'), "{n}");
    }
    assert!(!names.iter().any(|n| n.contains("install") || n.contains("remove") || n.contains("activate")), "admin must not be exposed");

    let calc = c.send(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "core_calculate", "arguments": {"expression": "(2+3)*4"}}})).unwrap();
    assert_eq!(calc["result"]["isError"], false);
    assert_eq!(calc["result"]["structuredContent"]["result"], 20);
    let bad = c.send(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "core_calculate", "arguments": {"expression": "1/0"}}})).unwrap();
    assert_eq!(bad["result"]["isError"], true);
    let unknown = c.send(json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "nope", "arguments": {}}})).unwrap();
    assert_eq!(unknown["error"]["code"], -32602);
    let nomethod = c.send(json!({"jsonrpc": "2.0", "id": 6, "method": "resources/list"})).unwrap();
    assert_eq!(nomethod["error"]["code"], -32601);
    let old = c.send(json!({"jsonrpc": "2.0", "id": 7, "method": "initialize", "params": {"protocolVersion": "1999-01-01"}})).unwrap();
    assert_eq!(old["result"]["protocolVersion"], "2025-06-18");
    drop(c);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn real_experts_are_exposed_as_tools() {
    let root = project_root();
    let active_cls = std::fs::read_to_string(root.join("experts/listing-classifier/ACTIVE"))
        .expect("missing experts/listing-classifier/ACTIVE")
        .trim()
        .to_string();
    let native_cls = root.join(format!(
        "experts/listing-classifier/{active_cls}/bin/{}",
        if cfg!(windows) { "listing-classifier.exe" } else { "listing-classifier" }
    ));
    assert!(native_cls.is_file(), "expected active native classifier at {}", native_cls.display());
    let mut c = Client::start(&root);
    c.send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}}));
    let tools = c.send(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).unwrap();
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(names.contains(&"listing_classify") && names.contains(&"listing_extract"), "{names:?}");
    let r = c.send(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "listing_classify",
        "arguments": {"texts": ["شقة F3 للكراء 80m2"]}}})).unwrap();
    assert_eq!(r["result"]["isError"], false, "{r}");
    assert_eq!(r["result"]["structuredContent"]["output"]["predictions"][0]["property_type"]["label"], "شقة");
    let ask = c.send(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "aurioun_ask",
        "arguments": {"text": "Appartement F3 à louer centre ville 80m2"}}})).unwrap();
    let a = &ask["result"]["structuredContent"];
    assert_eq!(a["answer"]["area_m2"], 80, "{a}");
    assert!(["ok", "conflict", "uncertain", "partial"].contains(&a["status"].as_str().unwrap()));
}
