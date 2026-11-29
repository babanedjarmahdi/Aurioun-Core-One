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
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

const MAX_NOTIFIED_APPROVALS: usize = 512;
const POLL_LONG_TIMEOUT_S: u64 = 1;
const POLL_HTTP_TIMEOUT_S: u64 = 4;
const POLL_ERR_BACKOFF: Duration = Duration::from_secs(10);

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
        owner: v["allowed_user_id"].as_i64().or_else(|| v["allowed_user_id"].as_str().and_then(|s| s.parse().ok())).filter(|&id| id > 0).ok_or_else(|| err("NOT_READY", "allowed_user_id missing"))?,
        api_key: v["llm"]["api_key"].as_str().unwrap_or("").to_string(),
        model: v["llm"]["model"].as_str().unwrap_or(default_model).to_string(),
        base_url: v["llm"]["base_url"].as_str().unwrap_or(default_url).trim_end_matches('/').to_string(),
        vision: v["vision"].as_bool().unwrap_or(false),
        provider,
    })
}

fn is_authorized_update(owner: i64, u: &Value) -> bool {
    if owner <= 0 {
        return false;
    }
    if let Some(cb) = u.get("callback_query").filter(|c| !c.is_null()) {
        if !cb.is_object() || cb["from"]["id"].as_i64() != Some(owner) {
            return false;
        }
        if let Some(m) = cb.get("message").filter(|m| !m.is_null()) {
            let private = m["chat"]["type"].as_str().map_or(true, |t| t == "private");
            let same_chat = m["chat"]["id"].as_i64().map_or(true, |id| id == owner);
            return private && same_chat;
        }
        return true;
    }
    if let Some(msg) = u.get("message").filter(|m| !m.is_null()) {
        if !msg.is_object() || msg["from"]["id"].as_i64() != Some(owner) {
            return false;
        }
        let private = msg["chat"]["type"].as_str().map_or(true, |t| t == "private");
        let same_chat = msg["chat"]["id"].as_i64().map_or(true, |id| id == owner);
        return private && same_chat;
    }
    false
}

fn build_tool_map(caps: &Value) -> (Vec<Value>, HashMap<String, String>) {
    let mut names = HashMap::new();
    let mut tools = Vec::new();
    for c in caps["capabilities"].as_array().into_iter().flatten() {
        let cap = c["capability"].as_str().unwrap_or("");
        if cap.is_empty()
            || cap.starts_with("telegram.")
            || c["kind"] == "language-model"
            || matches!(cap, "core.approve" | "core.reject" | "core.approvals" | "core.status" | "core.events")
        {
            continue;
        }
        let fname: String = cap
            .replace('.', "__")
            .chars()
            .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '_' || *ch == '-')
            .take(64)
            .collect();
        if fname.is_empty() || names.contains_key(&fname) {
            continue;
        }
        names.insert(fname.clone(), cap.to_string());
        let mut params = c["input_schema"].clone();
        if !params.is_object() || params.get("type").is_none() {
            params = json!({"type": "object", "properties": {}});
        }
        tools.push(json!({
            "type": "function",
            "function": {
                "name": fname,
                "description": c["description"].as_str().unwrap_or("").chars().take(500).collect::<String>(),
                "parameters": params
            }
        }));
    }
    (tools, names)
}

fn resolve_tool_capability(names: &HashMap<String, String>, fname: &str) -> Result<String> {
    names
        .get(fname)
        .cloned()
        .ok_or_else(|| err("INVALID_INPUT", format!("unknown or disallowed tool '{fname}'")))
}

fn send_tg_raw(token: &str, owner: i64, text: &str, buttons: Option<Value>) -> Result<Value> {
    let mut last = Value::Null;
    let parts = chunks(text, 3900);
    let n = parts.len();
    for (i, part) in parts.into_iter().enumerate() {
        let mut body = json!({"chat_id": owner, "text": part, "disable_web_page_preview": true});
        if i + 1 == n {
            if let Some(b) = &buttons {
                body["reply_markup"] = json!({"inline_keyboard": b});
            }
        }
        last = tg(token, "sendMessage", Body::Json(&body), 30)?;
    }
    Ok(last)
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

fn sleep_interruptible(stop: &AtomicBool, total: Duration) {
    const STEP: Duration = Duration::from_millis(100);
    let mut elapsed = Duration::ZERO;
    while elapsed < total && !stop.load(Ordering::Acquire) {
        let chunk = (total - elapsed).min(STEP);
        std::thread::sleep(chunk);
        elapsed += chunk;
    }
}

#[derive(Default)]
struct PollerThread {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl PollerThread {
    fn is_running(&self) -> bool {
        self.handle.is_some()
    }

    #[cfg(test)]
    fn stop_flag(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }

    fn start<F>(&mut self, f: F)
    where
        F: FnOnce(Arc<AtomicBool>) + Send + 'static,
    {
        if self.handle.is_some() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        self.stop = stop;
        self.handle = Some(std::thread::spawn(move || f(thread_stop)));
    }

    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.handle.take() {
            // A poll in flight can take up to POLL_HTTP_TIMEOUT_S and cannot be interrupted;
            // wait briefly for the worker to reach its stop check, then detach (the Core's
            // unload deadline is 1.5 s on the idle sweep).
            let deadline = std::time::Instant::now() + Duration::from_millis(800);
            while !handle.is_finished() {
                if std::time::Instant::now() >= deadline {
                    return;
                }
                std::thread::sleep(Duration::from_millis(15));
            }
            let _ = handle.join();
        }
    }
}

impl Drop for PollerThread {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

fn poller_loop<F, E>(
    owner: i64,
    offset_file: Option<PathBuf>,
    stop: Arc<AtomicBool>,
    err_backoff: Duration,
    poll: F,
    emit: E,
) where
    F: Fn(&Value) -> Result<Value>,
    E: Fn(&str, Value),
{
    let mut offset: i64 = offset_file
        .as_ref()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    while !stop.load(Ordering::Acquire) {
        let body = json!({
            "offset": offset,
            "timeout": POLL_LONG_TIMEOUT_S,
            "allowed_updates": ["message", "callback_query"]
        });
        let res = poll(&body);
        if stop.load(Ordering::Acquire) {
            break;
        }
        match res {
            Ok(updates) => {
                let prev_offset = offset;
                for u in updates.as_array().into_iter().flatten() {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    offset = offset.max(u["update_id"].as_i64().unwrap_or(0) + 1);
                    if is_authorized_update(owner, u) {
                        emit("invoke.request", json!({"capability": "telegram.handle", "input": {"update": u}}));
                    }
                }
                if offset != prev_offset {
                    if let Some(f) = &offset_file {
                        let _ = std::fs::write(f, offset.to_string());
                    }
                }
            }
            Err(_) => sleep_interruptible(&stop, err_backoff),
        }
    }
}

struct Telegram {
    grant: Grant,
    secrets: Option<Secrets>,
    history: VecDeque<Value>,
    notified_approvals: VecDeque<String>,
    poller: PollerThread,
}

impl Drop for Telegram {
    fn drop(&mut self) {
        self.poller.stop_and_join();
    }
}

impl Telegram {
    fn s(&self) -> Result<&Secrets> {
        self.secrets.as_ref().ok_or_else(|| err("NOT_READY", "telegram-pc secrets are not configured"))
    }
    fn authorize_update(&self, update: &Value) -> Result<()> {
        let owner = self.s()?.owner;
        if !is_authorized_update(owner, update) {
            return Err(err("INVALID_INPUT", "unauthorized Telegram sender or chat"));
        }
        Ok(())
    }
    fn check_photo_path(&self, path: &str) -> Result<PathBuf> {
        let safe = self.grant.readable(path)?;
        if !safe.is_file() {
            return invalid(format!("{} is not a regular file", safe.display()));
        }
        Ok(safe)
    }
    fn send(&self, text: &str, buttons: Option<Value>) -> Result<Value> {
        let s = self.s()?;
        send_tg_raw(&s.token, s.owner, text, buttons)
    }
    fn send_photo(&self, path: &str, caption: &str) -> Result<Value> {
        let safe = self.check_photo_path(path)?;
        let s = self.s()?;
        let fields = [("chat_id", s.owner.to_string()), ("caption", caption.chars().take(1000).collect())];
        tg(&s.token, "sendPhoto", Body::Form(&fields, Some(("photo", &safe))), 60)
    }
    fn edit(&self, message_id: i64, text: &str) {
        if let Ok(s) = self.s() {
            let _ = tg(&s.token, "editMessageText", Body::Json(&json!({"chat_id": s.owner, "message_id": message_id, "text": text.chars().take(3900).collect::<String>()})), 20);
        }
    }

    fn start_poller_with<F, E>(&mut self, owner: i64, err_backoff: Duration, poll: F, emit: E)
    where
        F: Fn(&Value) -> Result<Value> + Send + 'static,
        E: Fn(&str, Value) + Send + 'static,
    {
        if self.poller.is_running() {
            return;
        }
        let offset_file = self.grant.data_dir().map(|d| d.join("telegram-offset.txt"));
        self.poller.start(move |stop| {
            poller_loop(owner, offset_file, stop, err_backoff, poll, emit);
        });
    }

    fn start_poller(&mut self, out: &Out) {
        if self.poller.is_running() {
            return;
        }
        let Ok((token, owner)) = self.s().map(|s| (s.token.clone(), s.owner)) else { return };
        let out = out.clone();
        self.start_poller_with(
            owner,
            POLL_ERR_BACKOFF,
            move |body| tg(&token, "getUpdates", Body::Json(body), POLL_HTTP_TIMEOUT_S),
            move |kind, data| out.event(kind, data),
        );
    }

    fn is_approval_notified(&self, id: &str) -> bool {
        self.notified_approvals.iter().any(|x| x == id)
    }

    fn record_approval_notification(&mut self, id: &str) {
        if id.is_empty() || self.is_approval_notified(id) {
            return;
        }
        if self.notified_approvals.len() >= MAX_NOTIFIED_APPROVALS {
            self.notified_approvals.pop_front();
        }
        self.notified_approvals.push_back(id.to_string());
    }

    fn send_approval_with<F>(
        &mut self,
        id: &Value,
        component: &Value,
        capability: &Value,
        plan: &Value,
        dedup: bool,
        mut sender: F,
    ) -> Result<Value>
    where
        F: FnMut(&str, Value) -> Result<Value>,
    {
        let id_str = id.as_str().unwrap_or("").trim();
        if id_str.is_empty() {
            return invalid("approval 'id' is required");
        }
        if dedup && self.is_approval_notified(id_str) {
            return Ok(json!({"sent": false, "deduplicated": true, "id": id_str}));
        }
        let detail = match plan["diff"].as_str() {
            Some(d) => format!("{}\n{}", plan["path"].as_str().unwrap_or(""), d.chars().take(1500).collect::<String>()),
            None => serde_json::to_string_pretty(plan).unwrap_or_default().chars().take(1500).collect(),
        };
        let text = format!("🔐 طلب موافقة / Approval needed\n{} → {}\n\n{}", component.as_str().unwrap_or("?"), capability.as_str().unwrap_or("?"), detail);
        let buttons = json!([[{"text": "✅ موافقة", "callback_data": format!("approve:{id_str}")}, {"text": "❌ رفض", "callback_data": format!("reject:{id_str}")}]]);
        let res = sender(&text, buttons)?;
        if dedup {
            self.record_approval_notification(id_str);
        }
        Ok(res)
    }

    fn approvals_message<F>(&mut self, core_call: &mut F) -> Result<()>
    where
        F: FnMut(&str, Value) -> Result,
    {
        let v = core_call("core.approvals", json!({}))?;
        let pending = v["pending"].as_array().cloned().unwrap_or_default();
        if pending.is_empty() {
            self.send("لا توجد عمليات تنتظر الموافقة. / Nothing waiting for approval.", None)?;
        }
        let (token, owner) = {
            let s = self.s()?;
            (s.token.clone(), s.owner)
        };
        for p in pending {
            self.send_approval_with(&p["id"], &p["component"], &p["capability"], &p["plan"], false, |text, buttons| {
                send_tg_raw(&token, owner, text, Some(buttons))
            })?;
        }
        Ok(())
    }

    fn notify_approval(&mut self, id: &Value, component: &Value, capability: &Value, plan: &Value) -> Result<Value> {
        let (token, owner) = {
            let s = self.s()?;
            (s.token.clone(), s.owner)
        };
        self.send_approval_with(id, component, capability, plan, true, |text, buttons| {
            send_tg_raw(&token, owner, text, Some(buttons))
        })
    }

    /// Agent loop: the model decides, Aurioun's capabilities act.
    fn agent_with<F>(&mut self, text: &str, core_call: &mut F) -> Result<String>
    where
        F: FnMut(&str, Value) -> Result,
    {
        let (provider, key, url, model, vision) = {
            let s = self.s()?;
            (s.provider.clone(), s.api_key.clone(), format!("{}/chat/completions", s.base_url), s.model.clone(), s.vision)
        };
        if provider != "ollama" && key.is_empty() {
            return Ok("لم يتم ضبط مفتاح نموذج اللغة (llm.api_key). / No language-model key configured.".into());
        }
        let caps = core_call("core.capabilities", json!({}))?;
        let (tools, names) = build_tool_map(&caps);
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
                let result = match resolve_tool_capability(&names, fname) {
                    Ok(cap) => {
                        let args: Value = match c["function"]["arguments"].as_str() {
                            Some(a) if !a.trim().is_empty() => serde_json::from_str(a).unwrap_or(json!({})),
                            _ => json!({}),
                        };
                        steps.push(format!("• {cap}"));
                        if let Some(id) = status {
                            self.edit(id, &format!("⏳\n{}", steps.join("\n")));
                        }
                        match core_call(&cap, args) {
                            Ok(v) => {
                                if cap == "desktop.screenshot" {
                                    if let Some(p) = v["path"].as_str() {
                                        if let Ok(safe) = self.check_photo_path(p) {
                                            let _ = self.send_photo(&safe.to_string_lossy(), "");
                                            if vision {
                                                if let Ok(bytes) = std::fs::read(&safe) {
                                                    images.push(format!("data:image/png;base64,{}", http::base64(&bytes)));
                                                }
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
                        }
                    }
                    Err(e) => {
                        steps.push(format!("• !{fname}"));
                        json!({"error": e.message, "code": e.code})
                    }
                };
                messages.push(json!({"role": "tool", "tool_call_id": c["id"], "content": result.to_string().chars().take(6000).collect::<String>()}));
            }
            for img in images {
                messages.push(json!({"role": "user", "content": [{"type": "text", "text": "Screenshot from the last step:"}, {"type": "image_url", "image_url": {"url": img}}]}));
            }
        }
        Ok("توقفت بعد 12 خطوة دون إنهاء المهمة. / Stopped after 12 steps.".into())
    }

    fn handle_with<F>(&mut self, update: &Value, core_call: &mut F) -> Result
    where
        F: FnMut(&str, Value) -> Result,
    {
        self.authorize_update(update)?;
        if let Some(cb) = update.get("callback_query").filter(|c| !c.is_null()) {
            let data = cb["data"].as_str().unwrap_or("");
            let (verb, id) = data.split_once(':').unwrap_or(("", ""));
            let text = match verb {
                "approve" => match core_call("core.approve", json!({"id": id})) {
                    Ok(r) => format!("✅ تمت الموافقة / approved {id}\n{}", r["result"]["output"].to_string().chars().take(500).collect::<String>()),
                    Err(e) => format!("⚠️ {}", e.message),
                },
                "reject" => match core_call("core.reject", json!({"id": id})) {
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
                let sys = core_call("system.status", json!({})).unwrap_or(json!({}));
                let st = core_call("core.status", json!({})).unwrap_or(json!({}));
                format!("CPU {}% · battery {} · components running: {}\nmemory: {} MB core", sys["cpu_percent"], sys["battery_percent"], st["supervisor"]["running"].as_array().map_or(0, |a| a.len()), st["core_rss_mb"])
            }
            "/screen" => {
                let v = core_call("desktop.screenshot", json!({"max_width": 1600}))?;
                self.send_photo(v["path"].as_str().unwrap_or(""), "")?;
                return Ok(json!({"handled": "screen"}));
            }
            "/approvals" => {
                self.approvals_message(core_call)?;
                return Ok(json!({"handled": "approvals"}));
            }
            "/reset" => {
                self.history.clear();
                "✓ تم مسح المحادثة. / Conversation cleared.".into()
            }
            "/ask" => {
                let r = core_call("core.ask", json!({"text": rest}))?;
                serde_json::to_string_pretty(&json!({"status": r["status"], "answer": r["answer"], "reason": r["reason"]})).unwrap_or_default()
            }
            _ => self.agent_with(&text, core_call)?,
        };
        self.send(&reply, None)?;
        Ok(json!({"handled": "message"}))
    }

    fn call_with<F>(&mut self, cap: &str, input: &Value, mut core_call: F) -> Result
    where
        F: FnMut(&str, Value) -> Result,
    {
        match cap {
            "telegram.handle" => self.handle_with(&input["update"], &mut core_call),
            "telegram.send" => {
                let text = input["text"].as_str().unwrap_or("");
                match input.get("photo_path") {
                    Some(v) if !v.is_null() => {
                        let p = v.as_str().ok_or_else(|| err("INVALID_INPUT", "'photo_path' must be a string"))?;
                        self.send_photo(p, text)?;
                    }
                    _ if text.is_empty() => return invalid("'text' or 'photo_path' is required"),
                    _ => {
                        self.send(text, None)?;
                    }
                };
                Ok(json!({"sent": true, "side_effect": true}))
            }
            "telegram.notify_approval" => {
                let d = &input["event"]["data"];
                let r = self.notify_approval(&d["id"], &d["component"], &d["capability"], &d["plan"])?;
                if r.get("deduplicated") == Some(&Value::Bool(true)) {
                    Ok(r)
                } else {
                    Ok(json!({"sent": true}))
                }
            }
            "telegram.check" => {
                let s = self.s()?;
                let me = tg(&s.token, "getMe", Body::Json(&json!({})), 20)?;
                Ok(json!({"bot": me["username"], "owner_configured": s.owner != 0, "provider": s.provider, "model": s.model, "llm_key": !s.api_key.is_empty(), "vision": s.vision}))
            }
            other => Err(err("UNKNOWN_CAPABILITY", format!("unknown capability '{other}'"))),
        }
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
    fn unload(&mut self) {
        self.poller.stop_and_join();
    }
    fn invoke(&mut self, cap: &str, input: &Value, core: &mut Core) -> Result {
        self.call_with(cap, input, |c, a| core.call(c, a))
    }
}

fn main() {
    acp::serve(Telegram {
        grant: Grant::from_env(),
        secrets: None,
        history: VecDeque::new(),
        notified_approvals: VecDeque::new(),
        poller: PollerThread::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_secrets(owner: i64) -> Secrets {
        Secrets {
            token: "123456:TEST_TOKEN".into(),
            owner,
            provider: "ollama".into(),
            api_key: String::new(),
            model: "qwen2.5:3b".into(),
            base_url: "http://localhost:11434/v1".into(),
            vision: false,
        }
    }

    fn test_telegram(owner: i64, read_roots: Vec<PathBuf>) -> Telegram {
        Telegram {
            grant: Grant {
                raw: json!({"approval": "required", "net": {"hosts": []}}),
                read: read_roots,
                write: Vec::new(),
            },
            secrets: Some(test_secrets(owner)),
            history: VecDeque::new(),
            notified_approvals: VecDeque::new(),
            poller: PollerThread::default(),
        }
    }

    fn temp_test_dir(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("aco-telegram-test-{tag}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn owner_enforced_inside_handle() {
        let mut tg_comp = test_telegram(4242, Vec::new());

        // Forged callback_query from non-owner must NEVER invoke core.approve
        let forged_cb = json!({
            "update": {
                "callback_query": {
                    "id": "cb1",
                    "from": {"id": 9999},
                    "data": "approve:a1"
                }
            }
        });
        let e = tg_comp.call_with("telegram.handle", &forged_cb, |cap, _| {
            panic!("unauthorized callback invoked core capability '{cap}'");
        }).unwrap_err();
        assert_eq!(e.code, "INVALID_INPUT");

        // Forged message from non-owner rejected before core or network
        let forged_msg = json!({
            "update": {
                "message": {
                    "from": {"id": 9999},
                    "chat": {"id": 9999, "type": "private"},
                    "text": "/status"
                }
            }
        });
        let e = tg_comp.call_with("telegram.handle", &forged_msg, |cap, _| {
            panic!("unauthorized message invoked core capability '{cap}'");
        }).unwrap_err();
        assert_eq!(e.code, "INVALID_INPUT");

        // Spoofed mixed update (owner message + attacker callback_query) must be rejected
        let mixed = json!({
            "update": {
                "message": {"from": {"id": 4242}, "chat": {"id": 4242, "type": "private"}, "text": "hi"},
                "callback_query": {"id": "cb2", "from": {"id": 7777}, "data": "approve:a1"}
            }
        });
        assert_eq!(
            tg_comp.call_with("telegram.handle", &mixed, |_, _| panic!("must not call core")).unwrap_err().code,
            "INVALID_INPUT"
        );

        // Group chat from owner is rejected
        let group_msg = json!({
            "update": {
                "message": {"from": {"id": 4242}, "chat": {"id": -1001, "type": "group"}, "text": "/approvals"}
            }
        });
        assert_eq!(
            tg_comp.call_with("telegram.handle", &group_msg, |_, _| panic!("must not call core")).unwrap_err().code,
            "INVALID_INPUT"
        );

        // Authorized owner private message passes authorization check (reaches core.ask)
        let owner_ask = json!({
            "update": {
                "message": {"from": {"id": 4242}, "chat": {"id": 4242, "type": "private"}, "text": "/ask ping"}
            }
        });
        let mut saw_ask = false;
        let _ = tg_comp.call_with("telegram.handle", &owner_ask, |cap, _| {
            assert_eq!(cap, "core.ask");
            saw_ask = true;
            Err(err("UNAVAILABLE", "stop after auth check"))
        });
        assert!(saw_ask);
    }

    #[test]
    fn tool_resolution_has_no_double_underscore_bypass() {
        let caps = json!({
            "capabilities": [
                {"capability": "desktop.windows", "kind": "expert", "description": "list windows", "input_schema": {"type": "object"}},
                {"capability": "telegram.send", "kind": "expert", "description": "hidden", "input_schema": {"type": "object"}},
                {"capability": "core.approve", "kind": "core", "description": "must never expose", "input_schema": {"type": "object"}},
                {"capability": "llm.gen", "kind": "language-model", "description": "filtered", "input_schema": {"type": "object"}}
            ]
        });
        let (tools, names) = build_tool_map(&caps);
        assert_eq!(tools.len(), 1);
        assert_eq!(resolve_tool_capability(&names, "desktop__windows").unwrap(), "desktop.windows");

        // Any attempt to invoke unregistered / hidden tools via __ -> . fails with INVALID_INPUT
        for bypass in ["core__approve", "core__reject", "telegram__send", "llm__gen", "fs__read", "unknown__cap"] {
            let e = resolve_tool_capability(&names, bypass).unwrap_err();
            assert_eq!(e.code, "INVALID_INPUT", "bypass '{bypass}' should be rejected");
        }
    }

    #[test]
    fn unknown_capability_returns_unknown_capability_not_ready() {
        // Even with unconfigured secrets and no net grant, unknown capabilities return UNKNOWN_CAPABILITY!
        let mut unready = Telegram {
            grant: Grant::default(),
            secrets: None,
            history: VecDeque::new(),
            notified_approvals: VecDeque::new(),
            poller: PollerThread::default(),
        };
        let e = unready.call_with("no.such.capability", &json!({}), |_, _| unreachable!()).unwrap_err();
        assert_eq!(e.code, "UNKNOWN_CAPABILITY");

        // Configured instance also returns UNKNOWN_CAPABILITY (does not fall through to telegram.check)
        let mut ready = test_telegram(4242, Vec::new());
        let e2 = ready.call_with("telegram.unknown", &json!({}), |_, _| unreachable!()).unwrap_err();
        assert_eq!(e2.code, "UNKNOWN_CAPABILITY");
    }

    #[test]
    fn photo_path_requires_grant_readable() {
        let root = temp_test_dir("photo");
        let allowed_dir = root.join("allowed");
        let secret_dir = root.join("secret");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&secret_dir).unwrap();
        let allowed_file = allowed_dir.join("ok.png");
        let secret_file = secret_dir.join("bot-secret.txt");
        std::fs::write(&allowed_file, b"png").unwrap();
        std::fs::write(&secret_file, b"secret").unwrap();

        let allowed_canon = acp::clean(&allowed_dir.canonicalize().unwrap());

        // Without fs_read grant: rejected with NOT_READY before any network call
        let mut no_read = test_telegram(4242, Vec::new());
        let e = no_read.call_with("telegram.send", &json!({"photo_path": allowed_file}), |_, _| unreachable!()).unwrap_err();
        assert_eq!(e.code, "NOT_READY");

        // With fs_read grant: outside path rejected with INVALID_INPUT
        let mut with_read = test_telegram(4242, vec![allowed_canon.clone()]);
        let e2 = with_read.call_with("telegram.send", &json!({"photo_path": secret_file}), |_, _| unreachable!()).unwrap_err();
        assert_eq!(e2.code, "INVALID_INPUT");

        // Directory inside fs_read rejected as non-file
        let e3 = with_read.check_photo_path(&allowed_dir.to_string_lossy()).unwrap_err();
        assert_eq!(e3.code, "INVALID_INPUT");

        // Regular file inside fs_read passes check_photo_path
        let safe = with_read.check_photo_path(&allowed_file.to_string_lossy()).unwrap();
        assert!(safe.starts_with(&allowed_canon));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn notify_approval_deduplicates_by_approval_id() {
        let mut tg_comp = test_telegram(4242, Vec::new());
        let mut deliveries = 0usize;

        // First notification for a100 delivers once
        let first = tg_comp.send_approval_with(
            &json!("a100"),
            &json!("fs"),
            &json!("fs.write"),
            &json!({"path": "data/files/x.txt"}),
            true,
            |text, buttons| {
                deliveries += 1;
                assert!(text.contains("fs.write"));
                assert_eq!(buttons[0][0]["callback_data"], "approve:a100");
                Ok(json!({"message_id": 1}))
            },
        ).unwrap();
        assert_eq!(first["message_id"], 1);
        assert_eq!(deliveries, 1);

        // Second notification for the same a100 (e.g. event bus vs agent() race) is deduplicated
        let dup = tg_comp.send_approval_with(
            &json!("a100"),
            &json!("agent"),
            &json!("fs.write"),
            &json!({"path": "data/files/x.txt"}),
            true,
            |_, _| panic!("duplicate notification must not send"),
        ).unwrap();
        assert_eq!(dup["sent"], false);
        assert_eq!(dup["deduplicated"], true);
        assert_eq!(deliveries, 1);

        // Distinct approval ID a101 delivers normally
        tg_comp.send_approval_with(
            &json!("a101"),
            &json!("desktop"),
            &json!("desktop.click"),
            &json!({"x": 10, "y": 20}),
            true,
            |_, _| {
                deliveries += 1;
                Ok(json!({"message_id": 2}))
            },
        ).unwrap();
        assert_eq!(deliveries, 2);

        // Empty approval ID is rejected cleanly
        assert_eq!(
            tg_comp.send_approval_with(&json!(""), &json!("fs"), &json!("fs.write"), &json!({}), true, |_, _| unreachable!()).unwrap_err().code,
            "INVALID_INPUT"
        );
    }

    #[test]
    fn poller_start_unload_restart_is_clean_and_persists_offset() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Mutex;

        let data_dir = temp_test_dir("poller-lifecycle");
        let mut tg_comp = Telegram {
            grant: Grant {
                raw: json!({"approval": "required", "net": {"enabled": true, "hosts": []}, "data": data_dir}),
                read: Vec::new(),
                write: Vec::new(),
            },
            secrets: Some(test_secrets(4242)),
            history: VecDeque::new(),
            notified_approvals: VecDeque::new(),
            poller: PollerThread::default(),
        };

        let emitted = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let emitted_sink = Arc::clone(&emitted);
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);

        tg_comp.start_poller_with(
            4242,
            Duration::from_millis(50),
            move |body| {
                assert!(body["timeout"].as_u64().is_some_and(|t| t <= 5));
                if calls_ref.fetch_add(1, Ordering::Relaxed) == 0 {
                    Ok(json!([
                        {"update_id": 10, "message": {"from": {"id": 9999}, "chat": {"id": 9999, "type": "private"}, "text": "spoof"}},
                        {"update_id": 11, "message": {"from": {"id": 4242}, "chat": {"id": 4242, "type": "private"}, "text": "/status"}}
                    ]))
                } else {
                    std::thread::sleep(Duration::from_millis(20));
                    Ok(json!([]))
                }
            },
            move |kind, data| {
                emitted_sink.lock().unwrap().push((kind.to_string(), data));
            },
        );
        assert!(tg_comp.poller.is_running());
        let first_flag = tg_comp.poller.stop_flag();
        assert!(!first_flag.load(Ordering::Acquire));

        // Duplicate start does not replace running poller thread.
        tg_comp.start_poller_with(4242, Duration::from_millis(50), |_| Ok(json!([])), |_, _| {});
        assert!(Arc::ptr_eq(&first_flag, &tg_comp.poller.stop_flag()));

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while emitted.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(emitted.lock().unwrap().len(), 1);
        assert_eq!(emitted.lock().unwrap()[0].0, "invoke.request");

        let t0 = std::time::Instant::now();
        tg_comp.unload();
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert!(!tg_comp.poller.is_running());
        assert!(first_flag.load(Ordering::Acquire));

        // Idempotent second unload must not panic or block.
        tg_comp.unload();
        assert!(!tg_comp.poller.is_running());

        // Offset persisted at 12; restart picks up offset == 12 with a fresh running flag.
        let seen_offsets = Arc::new(Mutex::new(Vec::<i64>::new()));
        let seen_offsets_ref = Arc::clone(&seen_offsets);
        tg_comp.start_poller_with(
            4242,
            Duration::from_millis(50),
            move |body| {
                seen_offsets_ref.lock().unwrap().push(body["offset"].as_i64().unwrap_or(-1));
                std::thread::sleep(Duration::from_millis(20));
                Ok(json!([]))
            },
            |_, _| {},
        );
        assert!(tg_comp.poller.is_running());
        let second_flag = tg_comp.poller.stop_flag();
        assert!(!second_flag.load(Ordering::Acquire));
        assert!(!Arc::ptr_eq(&first_flag, &second_flag));

        let deadline2 = std::time::Instant::now() + Duration::from_secs(2);
        while seen_offsets.lock().unwrap().is_empty() && std::time::Instant::now() < deadline2 {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(seen_offsets.lock().unwrap()[0], 12);

        tg_comp.unload();
        assert!(!tg_comp.poller.is_running());
        assert!(second_flag.load(Ordering::Acquire));

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn poller_error_backoff_wakes_promptly_on_drop_and_idle_unload_is_safe() {
        struct ExitGuard(Arc<AtomicBool>);
        impl Drop for ExitGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        // Unloading while idle or unconfigured never panics.
        let mut unready = Telegram {
            grant: Grant::default(),
            secrets: None,
            history: VecDeque::new(),
            notified_approvals: VecDeque::new(),
            poller: PollerThread::default(),
        };
        unready.unload();
        drop(unready);

        // Long error backoff cancels immediately when Telegram is dropped.
        let mut active = test_telegram(4242, Vec::new());
        active.unload();
        active.start_poller_with(
            4242,
            Duration::from_secs(30),
            |_| Err(err("UNAVAILABLE", "network down")),
            |_, _| {},
        );
        assert!(active.poller.is_running());
        let flag = active.poller.stop_flag();
        std::thread::sleep(Duration::from_millis(50));
        let drop_t0 = std::time::Instant::now();
        drop(active);
        assert!(drop_t0.elapsed() < Duration::from_secs(1));
        assert!(flag.load(Ordering::Acquire));

        // PollerThread::drop joins before returning.
        let exited = Arc::new(AtomicBool::new(false));
        let exited_worker = Arc::clone(&exited);
        let mut pt = PollerThread::default();
        pt.start(move |stop| {
            let _guard = ExitGuard(exited_worker);
            while !stop.load(Ordering::Acquire) {
                sleep_interruptible(&stop, Duration::from_secs(30));
            }
        });
        let pt_t0 = std::time::Instant::now();
        drop(pt);
        assert!(pt_t0.elapsed() < Duration::from_secs(1));
        assert!(exited.load(Ordering::Acquire));
    }
}
