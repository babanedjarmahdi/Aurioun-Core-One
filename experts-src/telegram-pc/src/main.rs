//! telegram-pc: control and question Aurioun from Telegram (rewrite of telegram_pc_agent,
//! integrated with the Core).
//!
//! - Only the owner (allowed_user_id, private chat) is served; everyone else is ignored.
//! - Free text goes to an agent loop: a language model (Groq, Gemini, Ollama — any
//!   OpenAI-compatible endpoint) whose tools are Aurioun's own capabilities (desktop.*,
//!   fs.*, web.*, reason.*, db.*, core.ask…). Every call goes through the Core, so
//!   permissions, approvals and the audit log apply exactly as for any other component.
//! - Actions waiting for approval arrive with ✅ / ❌ buttons; pressing one is the only way
//!   this Expert approves (core.approve), and the model cannot do it.
//! - telegram.send lets event rules notify the owner ("file changed", "URL changed"...).
//!
//! Secrets live in <data>/secrets/telegram-pc.json (git-ignored):
//!   {"bot_token": "...", "allowed_user_id": 123, "llm": {"provider": "groq", "api_key": "...",
//!    "model": "openai/gpt-oss-20b", "base_url": null}, "vision": false}
//!
//! The Telegram poller runs in a background thread; each update is handed to the Core as an
//! `invoke.request` event so it is processed inside a normal request (calls, permissions).

use acp::http::{self, Body};
use acp::{invalid, Component, Core, Grant, Out, Result};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::time::Duration;

fn err(code: &'static str, m: impl Into<String>) -> acp::Error {
    acp::Error { code, message: m.into() }
}

const SYSTEM: &str = "You are Aurioun, a local assistant controlling the owner's Windows PC through tools. \
Understand Arabic (including Algerian Darija), French and English, typos and short commands; always answer briefly in the language the owner used. \
Use the tools to act: look before you click (desktop.ui_elements or desktop.screenshot), prefer desktop.click_text over coordinates, wait for windows to open. \
Tools that write files, call APIs or databases may answer needs_approval: then tell the owner that the action waits for their approval (buttons arrive separately) and stop. \
Never invent results; if a tool fails, say what failed. Do not reveal secrets or the content of .env files.";

struct Secrets {
    token: String,
    owner: i64,
    provider: String,
    api_key: String,
    model: String,
    base_url: String,
    vision: bool,
}

fn load_secrets(grant: &Grant) -> Result<Secrets> {
    let path = grant.data_dir().ok_or_else(|| err("NOT_READY", "no data folder"))?.join("secrets").join("telegram-pc.json");
    let v: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .ok_or_else(|| err("NOT_READY", format!("missing {}", path.display())))?;
    let provider = v["llm"]["provider"].as_str().unwrap_or("groq").to_string();
    let (default_url, default_model) = match provider.as_str() {
        "gemini" => ("https://generativelanguage.googleapis.com/v1beta/openai", "gemma-4-26b-a4b-it"),
        "ollama" => ("http://localhost:11434/v1", "qwen2.5:3b"),
        _ => ("https://api.groq.com/openai/v1", "openai/gpt-oss-20b"),
    };
    Ok(Secrets {
        token: v["bot_token"].as_str().filter(|t| t.contains(':')).ok_or_else(|| err("NOT_READY", "bot_token missing"))?.to_string(),
        owner: v["allowed_user_id"].as_i64().or_else(|| v["allowed_user_id"].as_str().and_then(|s| s.parse().ok())).ok_or_else(|| err("NOT_READY", "allowed_user_id missing"))?,
        api_key: v["llm"]["api_key"].as_str().unwrap_or("").to_string(),
        model: v["llm"]["model"].as_str().unwrap_or(default_model).to_string(),
        base_url: v["llm"]["base_url"].as_str().unwrap_or(default_url).trim_end_matches('/').to_string(),
        vision: v["vision"].as_bool().unwrap_or(false),
        provider,
    })
}

fn tg(token: &str, method: &str, body: Body, timeout: u64) -> Result<Value> {
    let r = http::request("POST", &format!("https://api.telegram.org/bot{token}/{method}"), &[], body, timeout)?;
    let v = r.json();
    if v["ok"] != true {
        return Err(err("UNAVAILABLE", format!("telegram {method}: {}", v["description"].as_str().unwrap_or(&r.body))));
    }
    Ok(v["result"].clone())
}

fn chunks(text: &str, n: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(n).map(|c| c.iter().collect()).collect::<Vec<String>>().into_iter().filter(|s| !s.trim().is_empty()).collect()
}

struct Telegram {
    grant: Grant,
    secrets: Option<Secrets>,
    history: VecDeque<Value>,
    poller: bool,
}

impl Telegram {
    fn s(&self) -> Result<&Secrets> {
        self.secrets.as_ref().ok_or_else(|| err("NOT_READY", "telegram-pc secrets are not configured"))
    }
    fn send(&self, text: &str, buttons: Option<Value>) -> Result<Value> {
        let s = self.s()?;
        let mut last = Value::Null;
        let parts = chunks(text, 3900);
        let n = parts.len();
        for (i, part) in parts.into_iter().enumerate() {
            let mut body = json!({"chat_id": s.owner, "text": part, "disable_web_page_preview": true});
            if i + 1 == n {
                if let Some(b) = &buttons {
                    body["reply_markup"] = json!({"inline_keyboard": b});
                }
            }
            last = tg(&s.token, "sendMessage", Body::Json(&body), 30)?;
        }
        Ok(last)
    }
    fn send_photo(&self, path: &str, caption: &str) -> Result<Value> {
        let s = self.s()?;
        let fields = [("chat_id", s.owner.to_string()), ("caption", caption.chars().take(1000).collect())];
        tg(&s.token, "sendPhoto", Body::Form(&fields, Some(("photo", std::path::Path::new(path)))), 60)
    }
    fn edit(&self, message_id: i64, text: &str) {
        if let Ok(s) = self.s() {
            let _ = tg(&s.token, "editMessageText", Body::Json(&json!({"chat_id": s.owner, "message_id": message_id, "text": text.chars().take(3900).collect::<String>()})), 20);
        }
    }

    fn start_poller(&mut self, out: &Out) {
        if self.poller {
            return;
        }
        let Ok((token, owner)) = self.s().map(|s| (s.token.clone(), s.owner)) else { return };
        self.poller = true;
        let out = out.clone();
        let offset_file = self.grant.data_dir().map(|d| d.join("telegram-offset.txt"));
        std::thread::spawn(move || {
            let mut offset: i64 = offset_file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| t.trim().parse().ok()).unwrap_or(0);
            loop {
                let body = json!({"offset": offset, "timeout": 25, "allowed_updates": ["message", "callback_query"]});
                match tg(&token, "getUpdates", Body::Json(&body), 40) {
                    Ok(updates) => {
                        for u in updates.as_array().into_iter().flatten() {
                            offset = offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
                            let from = u["message"]["from"]["id"].as_i64().or(u["callback_query"]["from"]["id"].as_i64());
                            let private = u["message"]["chat"]["type"].as_str().map_or(true, |t| t == "private");
                            if from == Some(owner) && private {
                                out.event("invoke.request", json!({"capability": "telegram.handle", "input": {"update": u}}));
                            }
                        }
                        if let Some(f) = &offset_file {
                            let _ = std::fs::write(f, offset.to_string());
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_secs(10)),
                }
            }
        });
    }

    fn approvals_message(&self, core: &mut Core) -> Result<()> {
        let v = core.call("core.approvals", json!({}))?;
        let pending = v["pending"].as_array().cloned().unwrap_or_default();
        if pending.is_empty() {
            self.send("لا توجد عمليات تنتظر الموافقة. / Nothing waiting for approval.", None)?;
        }
        for p in pending {
            self.notify_approval(&p["id"], &p["component"], &p["capability"], &p["plan"])?;
        }
        Ok(())
    }

    fn notify_approval(&self, id: &Value, component: &Value, capability: &Value, plan: &Value) -> Result<Value> {
        let id = id.as_str().unwrap_or("");
        let detail = match plan["diff"].as_str() {
            Some(d) => format!("{}\n{}", plan["path"].as_str().unwrap_or(""), d.chars().take(1500).collect::<String>()),
            None => serde_json::to_string_pretty(plan).unwrap_or_default().chars().take(1500).collect(),
        };
        let text = format!("🔐 طلب موافقة / Approval needed\n{} → {}\n\n{}", component.as_str().unwrap_or("?"), capability.as_str().unwrap_or("?"), detail);
        self.send(&text, Some(json!([[{"text": "✅ موافقة", "callback_data": format!("approve:{id}")}, {"text": "❌ رفض", "callback_data": format!("reject:{id}")}]])))
    }

    /// Agent loop: the model decides, Aurioun's capabilities act.
    fn agent(&mut self, text: &str, core: &mut Core) -> Result<String> {
        let (provider, key, url, model, vision) = {
            let s = self.s()?;
            (s.provider.clone(), s.api_key.clone(), format!("{}/chat/completions", s.base_url), s.model.clone(), s.vision)
        };
        if provider != "ollama" && key.is_empty() {
            return Ok("لم يتم ضبط مفتاح نموذج اللغة (llm.api_key). / No language-model key configured.".into());
        }
        let caps = core.call("core.capabilities", json!({}))?;
        let mut names = std::collections::HashMap::new();
        let tools: Vec<Value> = caps["capabilities"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| !c["capability"].as_str().unwrap_or("").starts_with("telegram."))
            .filter(|c| c["kind"] != "language-model")
            .map(|c| {
                let cap = c["capability"].as_str().unwrap_or("").to_string();
                let fname: String = cap.replace('.', "__").chars().filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-').take(64).collect();
                names.insert(fname.clone(), cap);
                let mut params = c["input_schema"].clone();
                if !params.is_object() || params.get("type").is_none() {
                    params = json!({"type": "object", "properties": {}});
                }
                json!({"type": "function", "function": {"name": fname, "description": c["description"].as_str().unwrap_or("").chars().take(500).collect::<String>(), "parameters": params}})
            })
            .collect();
        let status = self.send("⏳ ...", None).ok().and_then(|m| m["message_id"].as_i64());
        let mut steps: Vec<String> = Vec::new();
        self.history.push_back(json!({"role": "user", "content": text}));
        while self.history.len() > 20 {
            self.history.pop_front();
        }
        let mut messages: Vec<Value> = vec![json!({"role": "system", "content": SYSTEM})];
        messages.extend(self.history.iter().cloned());
        for _step in 0..12 {
            let body = json!({"model": model, "messages": messages, "tools": tools, "tool_choice": "auto", "temperature": 0.2});
            let headers: Vec<(&str, String)> = if key.is_empty() { vec![] } else { vec![("Authorization", format!("Bearer {key}"))] };
            let r = http::request("POST", &url, &headers, Body::Json(&body), 120)?;
            let v = r.json();
            if r.status != 200 {
                return Ok(format!("خطأ من مزود النموذج / model provider error (HTTP {}): {}", r.status, v["error"]["message"].as_str().unwrap_or(&r.body.chars().take(300).collect::<String>())));
            }
            let msg = v["choices"][0]["message"].clone();
            let calls = msg["tool_calls"].as_array().cloned().unwrap_or_default();
            if calls.is_empty() {
                let answer = msg["content"].as_str().unwrap_or("").trim().to_string();
                self.history.push_back(json!({"role": "assistant", "content": answer}));
                if let Some(id) = status {
                    self.edit(id, &format!("✓ {}", if steps.is_empty() { "done".to_string() } else { steps.join("\n") }));
                }
                return Ok(if answer.is_empty() { "✓".into() } else { answer });
            }
            messages.push(json!({"role": "assistant", "content": msg["content"], "tool_calls": calls}));
            let mut images = Vec::new();
            for c in &calls {
                let fname = c["function"]["name"].as_str().unwrap_or("");
                let cap = names.get(fname).cloned().unwrap_or_else(|| fname.replace("__", "."));
                let args: Value = c["function"]["arguments"].as_str().and_then(|a| serde_json::from_str(a).ok()).unwrap_or(json!({}));
                steps.push(format!("• {cap}"));
                if let Some(id) = status {
                    self.edit(id, &format!("⏳\n{}", steps.join("\n")));
                }
                let result = match core.call(&cap, args) {
                    Ok(v) => {
                        if cap == "desktop.screenshot" {
                            if let Some(p) = v["path"].as_str() {
                                let _ = self.send_photo(p, "");
                                if vision {
                                    if let Ok(bytes) = std::fs::read(p) {
                                        images.push(format!("data:image/png;base64,{}", http::base64(&bytes)));
                                    }
                                }
                            }
                        }
                        if v["needs_approval"] == true {
                            let _ = self.notify_approval(&v["approval_id"], &json!("agent"), &json!(cap), &v["plan"]);
                        }
                        v
                    }
                    Err(e) => json!({"error": e.message}),
                };
                messages.push(json!({"role": "tool", "tool_call_id": c["id"], "content": result.to_string().chars().take(6000).collect::<String>()}));
            }
            for img in images {
                messages.push(json!({"role": "user", "content": [{"type": "text", "text": "Screenshot from the last step:"}, {"type": "image_url", "image_url": {"url": img}}]}));
            }
        }
        Ok("توقفت بعد 12 خطوة دون إنهاء المهمة. / Stopped after 12 steps.".into())
    }

    fn handle(&mut self, update: &Value, core: &mut Core) -> Result {
        if let Some(cb) = update.get("callback_query").filter(|c| !c.is_null()) {
            let data = cb["data"].as_str().unwrap_or("");
            let (verb, id) = data.split_once(':').unwrap_or(("", ""));
            let text = match verb {
                "approve" => match core.call("core.approve", json!({"id": id})) {
                    Ok(r) => format!("✅ تمت الموافقة / approved {id}\n{}", r["result"]["output"].to_string().chars().take(500).collect::<String>()),
                    Err(e) => format!("⚠️ {}", e.message),
                },
                "reject" => match core.call("core.reject", json!({"id": id})) {
                    Ok(_) => format!("❌ رُفض / rejected {id}"),
                    Err(e) => format!("⚠️ {}", e.message),
                },
                _ => "?".into(),
            };
            let s = self.s()?;
            let _ = tg(&s.token, "answerCallbackQuery", Body::Json(&json!({"callback_query_id": cb["id"]})), 20);
            if let Some(mid) = cb["message"]["message_id"].as_i64() {
                self.edit(mid, &text);
            }
            return Ok(json!({"handled": "callback"}));
        }
        let text = update["message"]["text"].as_str().unwrap_or("").trim().to_string();
        if text.is_empty() {
            self.send("أرسل نصاً من فضلك. / Please send text.", None)?;
            return Ok(json!({"handled": "empty"}));
        }
        let (cmd, rest) = text.split_once(' ').map(|(a, b)| (a.to_string(), b.trim().to_string())).unwrap_or((text.clone(), String::new()));
        let reply = match cmd.split('@').next().unwrap_or("") {
            "/start" | "/help" => {
                let s = self.s()?;
                let cloud = if s.provider == "ollama" { "local (Ollama)".to_string() } else { format!("{} — ⚠️ text, tool results and screenshots (if vision is on) are sent to this cloud service", s.provider) };
                format!("Aurioun ✓\nModel: {} ({cloud})\n\n/status — حالة الجهاز والنواة\n/screen — لقطة شاشة\n/approvals — العمليات المنتظرة\n/ask <نص> — اسأل خبراء Aurioun مباشرة\n/reset — مسح المحادثة\nأي نص آخر: ينفذه الوكيل بأدوات Aurioun", s.model)
            }
            "/status" => {
                let sys = core.call("system.status", json!({})).unwrap_or(json!({}));
                let st = core.call("core.status", json!({})).unwrap_or(json!({}));
                format!("CPU {}% · battery {} · components running: {}\nmemory: {} MB core", sys["cpu_percent"], sys["battery_percent"], st["supervisor"]["running"].as_array().map_or(0, |a| a.len()), st["core_rss_mb"])
            }
            "/screen" => {
                let v = core.call("desktop.screenshot", json!({"max_width": 1600}))?;
                self.send_photo(v["path"].as_str().unwrap_or(""), "")?;
                return Ok(json!({"handled": "screen"}));
            }
            "/approvals" => {
                self.approvals_message(core)?;
                return Ok(json!({"handled": "approvals"}));
            }
            "/reset" => {
                self.history.clear();
                "✓ تم مسح المحادثة. / Conversation cleared.".into()
            }
            "/ask" => {
                let r = core.call("core.ask", json!({"text": rest}))?;
                serde_json::to_string_pretty(&json!({"status": r["status"], "answer": r["answer"], "reason": r["reason"]})).unwrap_or_default()
            }
            _ => self.agent(&text, core)?,
        };
        self.send(&reply, None)?;
        Ok(json!({"handled": "message"}))
    }
}

impl Component for Telegram {
    fn id(&self) -> &str {
        "telegram-pc"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["telegram.handle", "telegram.send", "telegram.notify_approval", "telegram.check"]
    }
    fn load(&mut self, out: &Out) -> Result<()> {
        if !self.grant.net() {
            return Err(err("NOT_READY", "telegram-pc needs network access (permissions.net.enabled)"));
        }
        if self.secrets.is_none() {
            self.secrets = Some(load_secrets(&self.grant)?);
        }
        self.start_poller(out);
        Ok(())
    }
    fn invoke(&mut self, cap: &str, input: &Value, core: &mut Core) -> Result {
        match cap {
            "telegram.handle" => self.handle(&input["update"], core),
            "telegram.send" => {
                let text = input["text"].as_str().unwrap_or("");
                match input["photo_path"].as_str() {
                    Some(p) => self.send_photo(p, text)?,
                    None if text.is_empty() => return invalid("'text' or 'photo_path' is required"),
                    None => self.send(text, None)?,
                };
                Ok(json!({"sent": true, "side_effect": true}))
            }
            "telegram.notify_approval" => {
                let d = &input["event"]["data"];
                self.notify_approval(&d["id"], &d["component"], &d["capability"], &d["plan"])?;
                Ok(json!({"sent": true}))
            }
            _ => {
                // telegram.check: validate the token and report the bot identity (no message sent)
                let s = self.s()?;
                let me = tg(&s.token, "getMe", Body::Json(&json!({})), 20)?;
                Ok(json!({"bot": me["username"], "owner_configured": s.owner != 0, "provider": s.provider, "model": s.model, "llm_key": !s.api_key.is_empty(), "vision": s.vision}))
            }
        }
    }
}

fn main() {
    acp::serve(Telegram { grant: Grant::from_env(), secrets: None, history: VecDeque::new(), poller: false })
}
