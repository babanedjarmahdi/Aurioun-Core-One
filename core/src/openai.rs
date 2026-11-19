//! OpenAI-compatible chat endpoint (`GET /v1/models`, `POST /v1/chat/completions`) so chat
//! clients such as OpenCode can select Aurioun Core One as a "model".
//!
//! Aurioun is not a general language model and this endpoint does not pretend to be one:
//! the last user message goes through `Engine::ask` (understand -> Experts -> verify) and
//! the reply is a plain report of that result, including conflicts and abstentions.
//! Tool definitions sent by the client are ignored; the reply never contains tool calls.

use crate::engine::Engine;
use serde_json::{json, Value};

pub const MODEL_ID: &str = "aurioun-core-one";

pub fn models() -> Value {
    json!({"object": "list", "data": [{"id": MODEL_ID, "object": "model", "created": 0, "owned_by": "aurioun"}]})
}

fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p.as_str().map(String::from).or_else(|| p.get("text").and_then(Value::as_str).map(String::from)))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The text of the last user message.
pub fn last_user_text(body: &Value) -> Option<String> {
    body.get("messages")?
        .as_array()?
        .iter()
        .rev()
        .find(|m| m.get("role").and_then(Value::as_str) == Some("user"))
        .map(|m| text_of(m.get("content").unwrap_or(&Value::Null)))
        .filter(|t| !t.trim().is_empty())
}

fn scalar(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "—".into(),
        other => other.to_string(),
    }
}

/// Human-readable report of an `ask` result.
pub fn render(r: &Value) -> String {
    let ms = r["timing_ms"]["total"].as_f64().unwrap_or(0.0);
    format!("{}\n\n_Aurioun Core One · {ms:.1} ms_", body(r))
}

fn body(r: &Value) -> String {
    let status = r["status"].as_str().unwrap_or("error");
    // What to show follows the shape of the answer, not a domain: an Expert that returns
    // "orders" or "looking_for" gets the matching layout.
    let intent = match r["understanding"]["intent"]["type"].as_str().unwrap_or("") {
        "handoff" if r["answer"]["orders"].is_array() => "orders",
        "handoff" if r["answer"].get("looking_for").is_some() => "search",
        other => other,
    };
    let mut out = String::new();
    match intent {
        "plan" => {
            out.push_str(&format!("**Plan: {} steps, status {status}**\n", r["results"].as_array().map_or(0, |a| a.len())));
            for s in r["results"].as_array().into_iter().flatten() {
                let after: Vec<String> = s["depends_on"].as_array().into_iter().flatten().map(scalar).collect();
                let after = if after.is_empty() { String::new() } else { format!(" (uses {})", after.join(", ")) };
                out.push_str(&format!("\n**{}** {}{after}\n\n", scalar(&s["id"]), scalar(&s["request"]["text"])));
                if s["status"] == "skipped" || s["status"] == "abstained" {
                    out.push_str(&format!("Not done ({}): {}\n", scalar(&s["status"]), scalar(&s["reason"])));
                } else {
                    out.push_str(&body(s));
                    out.push('\n');
                }
            }
        }
        "calculate" if status == "ok" => {
            out.push_str(&format!("`{}` = **{}**", scalar(&r["answer"]["expression"]), scalar(&r["answer"]["result"])));
            if let Some(u) = r["answer"]["unit"].as_str() {
                out.push_str(&format!(" {u}"));
            }
            if r["answer"]["dzd_per_m2"].is_number() {
                out.push_str(&format!(" (= {} DA per m²)", scalar(&r["answer"]["dzd_per_m2"])));
            }
        }
        "remember" if status == "ok" => out.push_str("Saved to memory."),
        "recall" if status == "ok" => {
            out.push_str("From memory:\n");
            for m in r["answer"]["memories"].as_array().into_iter().flatten() {
                out.push_str(&format!("- {}\n", scalar(&m["text"])));
            }
        }
        "greeting" => out.push_str(r["answer"]["greeting"].as_str().unwrap_or("Hello!")),
        "search" if status != "abstained" && status != "error" => {
            out.push_str("**Property search**\n");
            if let Some(o) = r["answer"]["looking_for"].as_object() {
                for (k, v) in o {
                    out.push_str(&format!("- {k}: {}\n", scalar(v)));
                }
            }
            let notes = r["answer"]["matching_notes"].as_array().cloned().unwrap_or_default();
            if notes.is_empty() {
                out.push_str("\nNo related notes in memory.");
            } else {
                out.push_str("\nRelated notes:\n");
                for m in &notes {
                    out.push_str(&format!("- {}\n", scalar(&m["text"])));
                }
            }
        }
        "capabilities" => {
            out.push_str("Aurioun Core One can currently do:\n");
            for c in r["answer"]["capabilities"].as_array().into_iter().flatten() {
                out.push_str(&format!("- `{}` ({}): {}\n", scalar(&c["capability"]), scalar(&c["provider"]), scalar(&c["description"])));
            }
        }
        "delegate" => {
            out.push_str(&format!("**Status: {status}**\n\n| Field | Value | Sources |\n|---|---|---|\n"));
            let fields = r["reconciliation"]["fields"].as_object();
            for (k, f) in fields.into_iter().flatten() {
                let srcs: Vec<String> = f["values"].as_object().into_iter().flatten().map(|(s, v)| format!("{s}: {}", scalar(v))).collect();
                let val = if f["status"] == "conflict" { "conflict".to_string() } else { scalar(&r["answer"][k]) };
                out.push_str(&format!("| {k} | {val} | {} |\n", srcs.join("; ")));
            }
            for s in r["steps"].as_array().into_iter().flatten().filter(|s| s["ok"] != true) {
                out.push_str(&format!("\n{} failed: {}", scalar(&s["component"]), scalar(&s["error"]["message"])));
            }
            match status {
                "conflict" => out.push_str("\nThe Experts disagree on the fields marked *conflict*; no value was chosen."),
                "uncertain" => out.push_str("\nLow confidence: treat this answer as uncertain."),
                "partial" => out.push_str("\nOnly some Experts answered."),
                _ => {}
            }
        }
        "orders" if r["answer"]["orders"].is_array() => {
            let sm = &r["answer"]["summary"];
            if !sm["stock"].is_null() {
                out.push_str(&format!("**Stock: {} allocated of {}, {} left** (status {status})\n\n", scalar(&sm["allocated"]), scalar(&sm["stock"]), scalar(&sm["remaining"])));
            }
            out.push_str("| Order | Customer | Quantity | Read from | Model reading | Status |\n|---|---|---|---|---|---|\n");
            for o in r["answer"]["orders"].as_array().into_iter().flatten() {
                let model = if o.get("model_quantity").is_some() { format!("{} ({})", scalar(&o["model_quantity"]), scalar(&o["agreement"])) } else { "—".into() };
                out.push_str(&format!("| {} | {} | {} | {} | {model} | {} |\n", scalar(&o["label"]), scalar(&o["customer"]), scalar(&o["quantity"]),
                    scalar(&o["quantity_read_from"]), scalar(&o["status"]).replace('_', " ")));
            }
            if let Some(why) = r["reason"].as_str() {
                out.push_str(&format!("\n{why}."));
            }
            for n in r["notes"].as_array().into_iter().flatten() {
                out.push_str(&format!("\n- {}", scalar(n)));
            }
        }
        _ if r["answer"]["generated"].is_string() => {
            out.push_str(r["answer"]["generated"].as_str().unwrap_or(""));
            out.push_str(&format!(
                "\n\n_Generated by the local language model ({}); not verified by Aurioun's Experts._",
                scalar(&r["answer"]["model"])
            ));
        }
        _ => {
            let reason = r["reason"].as_str().or_else(|| r["error"]["message"].as_str()).unwrap_or("no answer");
            out.push_str(&format!(
                "Aurioun Core One cannot answer this ({status}: {reason}).\n\nType `help` to list what the installed Experts and tools can do."
            ));
        }
    }
    out
}

/// Result of a chat completion: either a JSON body or a full server-sent-events body.
pub enum Completion {
    Json(Value),
    Sse(String),
}

/// Chat clients send auxiliary requests (OpenCode: a "title generator" system prompt with
/// the user's message repeated). Answering them through `ask` would run the request a
/// second time, e.g. saving a note twice, so they get a title and nothing is executed.
pub fn is_title_request(body: &Value) -> bool {
    body.get("messages").and_then(Value::as_array).map_or(false, |ms| {
        ms.iter().any(|m| {
            let t = text_of(m.get("content").unwrap_or(&Value::Null)).to_lowercase();
            (m.get("role").and_then(Value::as_str) == Some("system") && t.contains("title generator"))
                || (m.get("role").and_then(Value::as_str) == Some("user") && t.trim_start().starts_with("generate a title"))
        })
    })
}

/// Single-line title of at most 50 characters taken from the user's own words.
pub fn title_for(text: &str) -> String {
    let t: String = text
        .trim()
        .trim_matches(|c: char| "\"'`«»“”‘’".contains(c) || c.is_whitespace())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if t.chars().count() <= 50 {
        return if t.is_empty() { "Aurioun Core One".into() } else { t };
    }
    let cut: String = t.chars().take(49).collect();
    let cut = cut.rsplit_once(' ').map(|(a, _)| a.to_string()).unwrap_or(cut);
    format!("{cut}…")
}

pub fn complete(engine: &Engine, body: &Value) -> Result<Completion, String> {
    let text = last_user_text(body).ok_or("no user message with text")?;
    if let Some(path) = std::env::var_os("AURIOUN_DEBUG_CHAT") {
        // Troubleshooting only: keep the last request body (it may contain the user's text).
        let _ = std::fs::write(path, serde_json::to_string_pretty(body).unwrap_or_default());
    }
    let reply = if is_title_request(body) { title_for(&text) } else { render(&engine.ask(&text)) };
    let id = format!(
        "chatcmpl-{}",
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
    );
    let created = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Character counts, not tokens: there is no tokenizer here. Reported because clients expect the field.
    let prompt = text.chars().count() as u64;
    let completion = reply.chars().count() as u64;
    let usage = json!({"prompt_tokens": prompt, "completion_tokens": completion, "total_tokens": prompt + completion});
    if body.get("stream").and_then(Value::as_bool).unwrap_or(false) {
        let first = json!({"id": id, "object": "chat.completion.chunk", "created": created, "model": MODEL_ID,
            "choices": [{"index": 0, "delta": {"role": "assistant", "content": reply}, "finish_reason": null}]});
        let last = json!({"id": id, "object": "chat.completion.chunk", "created": created, "model": MODEL_ID,
            "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": usage});
        return Ok(Completion::Sse(format!("data: {first}\n\ndata: {last}\n\ndata: [DONE]\n\n")));
    }
    Ok(Completion::Json(json!({
        "id": id, "object": "chat.completion", "created": created, "model": MODEL_ID,
        "choices": [{"index": 0, "message": {"role": "assistant", "content": reply}, "finish_reason": "stop"}],
        "usage": usage,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_last_user_text_from_strings_and_parts() {
        let b = json!({"messages": [
            {"role": "system", "content": "be nice"},
            {"role": "user", "content": "first"},
            {"role": "assistant", "content": "x"},
            {"role": "user", "content": [{"type": "text", "text": "second"}, {"type": "text", "text": "part"}]}
        ]});
        assert_eq!(last_user_text(&b).unwrap(), "second\npart");
        assert!(last_user_text(&json!({"messages": [{"role": "user", "content": "  "}]})).is_none());
        assert!(last_user_text(&json!({})).is_none());
    }

    #[test]
    fn title_requests_are_recognised_and_not_executed() {
        // Shape captured from OpenCode 1.19.6.
        let title = json!({"max_tokens": 4096, "messages": [
            {"role": "system", "content": "You are a title generator. You output ONLY a thread title. Nothing else."},
            {"role": "user", "content": "Generate a title for this conversation: "},
            {"role": "user", "content": "\"remember that X\""}]});
        let main = json!({"tools": [], "messages": [
            {"role": "system", "content": "You are opencode, an interactive CLI tool"},
            {"role": "user", "content": "\"remember that X\""}]});
        assert!(is_title_request(&title));
        assert!(!is_title_request(&main));
        assert_eq!(title_for("\"remember that X\""), "remember that X");
        let long = title_for(&"word ".repeat(40));
        assert!(long.chars().count() <= 50 && long.ends_with('…'));
        assert_eq!(title_for("  "), "Aurioun Core One");
    }

    #[test]
    fn renders_abstention_honestly() {
        let r = json!({"status": "abstained", "reason": "no match", "understanding": {"intent": {"type": "unknown"}}, "timing_ms": {"total": 0.1}});
        let t = render(&r);
        assert!(t.contains("cannot answer") && t.contains("help"));
    }

    #[test]
    fn renders_conflicts_without_choosing() {
        let r = json!({"status": "conflict", "understanding": {"intent": {"type": "delegate"}},
            "answer": {"status": null, "area_m2": 80},
            "reconciliation": {"fields": {
                "status": {"status": "conflict", "values": {"a": "x", "b": "y"}},
                "area_m2": {"status": "single-source", "values": {"b": 80}}}},
            "steps": [], "timing_ms": {"total": 2.0}});
        let t = render(&r);
        assert!(t.contains("| status | conflict | a: x; b: y |"), "{t}");
        assert!(t.contains("| area_m2 | 80 | b: 80 |"));
    }
}
