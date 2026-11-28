//! Model Context Protocol server (stdio, newline-delimited JSON-RPC 2.0), so agent hosts
//! such as Hermes Agent can call Aurioun capabilities as tools.
//!
//! The tool list is generated from the registry: one tool per capability of every usable
//! component (its manifest `input_schema` is the tool schema), plus the Core's own ask,
//! calculate and memory tools and two read-only status tools. Administrative operations
//! (install, activate, remove, enable) are deliberately NOT exposed to agents; they stay in
//! the management API / CLI for a human operator.

use crate::engine::Engine;
use crate::logic;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const SUPPORTED: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// MCP tool names allow [a-zA-Z0-9_-]; capability names use dots.
pub fn tool_name(capability: &str) -> String {
    capability.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect()
}

fn builtin_tools() -> Vec<Value> {
    vec![
        json!({"name": "aurioun_ask", "description": "Send a free-text request to Aurioun Core One. It understands it (Arabic, French, English), routes it to the matching Experts, verifies and reconciles their answers, and reports agreement, conflict or abstention.",
               "inputSchema": {"type": "object", "required": ["text"], "properties": {"text": {"type": "string", "description": "The request"}}}}),
        json!({"name": "core_calculate", "description": "Evaluate an arithmetic expression or a single comparison exactly (+ - * / % ^, parentheses, sqrt, abs, round, <, >, =).",
               "inputSchema": {"type": "object", "required": ["expression"], "properties": {"expression": {"type": "string"}}}}),
        json!({"name": "memory_remember", "description": "Store a note in Aurioun's persistent memory.",
               "inputSchema": {"type": "object", "required": ["text"], "properties": {"text": {"type": "string"}}}}),
        json!({"name": "memory_recall", "description": "Search Aurioun's persistent memory (BM25 keyword search).",
               "inputSchema": {"type": "object", "required": ["query"], "properties": {"query": {"type": "string"}, "k": {"type": "integer", "minimum": 1, "maximum": 50}}}}),
        json!({"name": "aurioun_components", "description": "List installed components, their versions, capabilities and whether they are usable.",
               "inputSchema": {"type": "object", "properties": {}}}),
        json!({"name": "aurioun_status", "description": "Runtime status: memory of the Core and each running Expert, failures, hardware.",
               "inputSchema": {"type": "object", "properties": {}}}),
    ]
}

/// Tool name -> capability name for every usable component capability.
fn capability_tools(engine: &Engine) -> Vec<(Value, String)> {
    let mut out = Vec::new();
    for e in engine.entries().iter().filter(|e| e.usable()) {
        for c in &e.manifest.as_ref().unwrap().capabilities {
            let schema = if c.input_schema.is_object() { c.input_schema.clone() } else { json!({"type": "object"}) };
            out.push((
                json!({"name": tool_name(&c.name), "description": format!("{} (Expert '{}', version {})", c.description, e.id, e.active.as_deref().unwrap_or("?")), "inputSchema": schema}),
                c.name.clone(),
            ));
        }
    }
    out
}

fn tool_result(v: Result<Value, String>) -> Value {
    match v {
        Ok(v) => json!({"content": [{"type": "text", "text": serde_json::to_string(&v).unwrap_or_default()}], "structuredContent": v, "isError": false}),
        Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
    }
}

fn call_tool(engine: &Engine, name: &str, args: &Value) -> Option<Value> {
    let s = |k: &str| args.get(k).and_then(Value::as_str).map(str::to_string);
    let r: Result<Value, String> = match name {
        "aurioun_ask" => s("text").ok_or("missing 'text'".into()).map(|t| engine.ask(&t)),
        "core_calculate" => s("expression")
            .ok_or("missing 'expression'".to_string())
            .and_then(|e| logic::evaluate(&e).map(|v| json!({"expression": e, "result": v.to_json()})).map_err(|e| e.to_string())),
        "memory_remember" => s("text").ok_or("missing 'text'".into()).and_then(|t| engine.remember(&t).map_err(|e| e.to_string())),
        "memory_recall" => s("query").ok_or("missing 'query'".into()).and_then(|q| {
            let k = args.get("k").and_then(Value::as_u64).unwrap_or(5).clamp(1, 50) as usize;
            engine.recall(&q, k).map_err(|e| e.to_string())
        }),
        "aurioun_components" => Ok(engine.components()),
        "aurioun_status" => Ok(engine.status()),
        other => {
            let cap = capability_tools(engine).into_iter().find(|(t, _)| t["name"] == other).map(|(_, c)| c)?;
            engine.invoke(&cap, args, None).map_err(|e| e.to_string())
        }
    };
    Some(tool_result(r))
}

/// Handle one JSON-RPC message. Returns the response, or None for notifications.
pub fn handle(engine: &Engine, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(json!({}));
    let id = id?; // notifications (no id) get no response
    let ok = |result: Value| json!({"jsonrpc": "2.0", "id": id, "result": result});
    let fail = |code: i64, message: &str| json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}});
    Some(match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(SUPPORTED[0]);
            let version = if SUPPORTED.contains(&asked) { asked } else { SUPPORTED[0] };
            ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "aurioun-core-one", "version": crate::CORE_VERSION},
                "instructions": "Aurioun Core One: a local, CPU-only intelligence core. Use aurioun_ask for free-text requests; use core_calculate for exact arithmetic; use the Expert and tool capabilities listed by tools/list for specialized domains. Answers carry a status: ok, partial, conflict, uncertain, abstained or error. Do not present an abstained or conflicting answer as certain."
            }))
        }
        "ping" => ok(json!({})),
        "tools/list" => {
            let mut tools = builtin_tools();
            tools.extend(capability_tools(engine).into_iter().map(|(t, _)| t));
            ok(json!({"tools": tools}))
        }
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or(json!({}));
            match call_tool(engine, name, &args) {
                Some(r) => ok(r),
                None => fail(-32602, &format!("unknown tool: {name}")),
            }
        }
        _ => fail(-32601, &format!("method not found: {method}")),
    })
}

/// Serve MCP on stdin/stdout until stdin closes.
pub fn serve_stdio(engine: &Engine) {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let rs: Vec<Value> = batch.iter().filter_map(|m| handle(engine, m)).collect();
                (!rs.is_empty()).then(|| Value::Array(rs))
            }
            Ok(msg) => handle(engine, &msg),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}})),
        };
        if let Some(r) = resp {
            if writeln!(out, "{r}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
    engine.shutdown();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_names_are_mcp_safe() {
        assert_eq!(tool_name("listing.classify"), "listing_classify");
        assert_eq!(tool_name("a-b_c.d"), "a-b_c_d");
    }
}
