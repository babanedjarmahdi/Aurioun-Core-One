//! db: databases for every component. Connections are named in configuration
//! (permissions.db.connections), so no component ever sees or chooses a password.
//!
//! - db.tables   tables and columns
//! - db.query    SQL with $1..$n parameters; inside a READ ONLY transaction unless
//!               permissions.db.allow_writes is set, and then writes need approval
//! - db.watch    run a query every every_s seconds, emit db.changed when its result changes
//!
//! PostgreSQL through a pure-Rust driver. SQLite needs a C compiler on the build machine
//! (none here); `sqlite:` connections answer NOT_READY until it is added.

use acp::{approved, invalid, needs_approval, str_field, Component, Core, Grant, Out, Result};
use serde_json::{json, Value};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

fn err(code: &'static str, m: impl Into<String>) -> acp::Error {
    acp::Error { code, message: m.into() }
}

fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut field, mut q) = (Vec::new(), Vec::new(), String::new(), false);
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '"' if q && it.peek() == Some(&'"') => {
                field.push('"');
                it.next();
            }
            '"' => q = !q,
            ',' if !q => row.push(std::mem::take(&mut field)),
            '\r' if !q => {}
            '\n' if !q => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpanKind {
    Code,
    Literal,
    Ident,
    Comment,
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 0x80
}

fn is_ident_prev(b: &[u8], i: usize) -> bool {
    i > 0 && is_ident_byte(b[i - 1])
}

fn match_dollar_tag(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    if b.first() != Some(&b'$') {
        return None;
    }
    if b.get(1) == Some(&b'$') {
        return Some(&s[..2]);
    }
    let mut it = s[1..].char_indices();
    let (_, first) = it.next()?;
    if !(first.is_ascii_alphabetic() || first == '_' || !first.is_ascii()) {
        return None;
    }
    for (rel, c) in it {
        if c == '$' {
            return Some(&s[..1 + rel + 1]);
        }
        if !(c.is_ascii_alphanumeric() || c == '_' || !c.is_ascii()) {
            return None;
        }
    }
    None
}

/// Split PostgreSQL SQL into lexical spans (code, string/dollar literals, quoted identifiers, comments).
fn scan_spans(sql: &str) -> std::result::Result<Vec<(SpanKind, &str)>, &'static str> {
    let b = sql.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'-' && b.get(i + 1) == Some(&b'-') {
            let mut j = i + 2;
            while j < b.len() && b[j] != b'\n' && b[j] != b'\r' {
                j += 1;
            }
            spans.push((SpanKind::Comment, &sql[i..j]));
            i = j;
        } else if b[i] == b'/' && b.get(i + 1) == Some(&b'*') {
            let mut depth = 1usize;
            let mut j = i + 2;
            while j < b.len() && depth > 0 {
                if b[j] == b'/' && b.get(j + 1) == Some(&b'*') {
                    depth += 1;
                    j += 2;
                } else if b[j] == b'*' && b.get(j + 1) == Some(&b'/') {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            if depth != 0 {
                return Err("unclosed block comment");
            }
            spans.push((SpanKind::Comment, &sql[i..j]));
            i = j;
        } else if b[i] == b'\'' || ((b[i] == b'e' || b[i] == b'E') && b.get(i + 1) == Some(&b'\'') && !is_ident_prev(b, i)) {
            let is_escape = b[i] != b'\'';
            let mut j = if is_escape { i + 2 } else { i + 1 };
            let mut closed = false;
            while j < b.len() {
                if is_escape && b[j] == b'\\' {
                    j += 1;
                    if j >= b.len() {
                        return Err("unclosed string literal");
                    }
                    j += sql[j..].chars().next().map_or(1, char::len_utf8);
                } else if b[j] == b'\'' {
                    if b.get(j + 1) == Some(&b'\'') {
                        j += 2;
                    } else {
                        j += 1;
                        closed = true;
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            if !closed {
                return Err("unclosed string literal");
            }
            spans.push((SpanKind::Literal, &sql[i..j]));
            i = j;
        } else if b[i] == b'"' {
            let mut j = i + 1;
            let mut closed = false;
            while j < b.len() {
                if b[j] == b'"' {
                    if b.get(j + 1) == Some(&b'"') {
                        j += 2;
                    } else {
                        j += 1;
                        closed = true;
                        break;
                    }
                } else {
                    j += 1;
                }
            }
            if !closed {
                return Err("unclosed quoted identifier");
            }
            spans.push((SpanKind::Ident, &sql[i..j]));
            i = j;
        } else if b[i] == b'$' && !is_ident_prev(b, i) {
            if let Some(tag) = match_dollar_tag(&sql[i..]) {
                let start = i + tag.len();
                let Some(rel) = sql[start..].find(tag) else {
                    return Err("unclosed dollar-quoted string");
                };
                let end = start + rel + tag.len();
                spans.push((SpanKind::Literal, &sql[i..end]));
                i = end;
            } else {
                let mut j = i + 1;
                while j < b.len() && b[j] != b'-' && b[j] != b'/' && b[j] != b'\'' && b[j] != b'"' && b[j] != b'$' && !((b[j] == b'e' || b[j] == b'E') && b.get(j + 1) == Some(&b'\'') && !is_ident_prev(b, j)) {
                    j += 1;
                }
                spans.push((SpanKind::Code, &sql[i..j]));
                i = j;
            }
        } else {
            let mut j = i + 1;
            while j < b.len() {
                if (b[j] == b'-' && b.get(j + 1) == Some(&b'-'))
                    || (b[j] == b'/' && b.get(j + 1) == Some(&b'*'))
                    || b[j] == b'\''
                    || b[j] == b'"'
                    || ((b[j] == b'e' || b[j] == b'E') && b.get(j + 1) == Some(&b'\'') && !is_ident_prev(b, j))
                    || (b[j] == b'$' && !is_ident_prev(b, j) && match_dollar_tag(&sql[j..]).is_some())
                {
                    break;
                }
                j += 1;
            }
            spans.push((SpanKind::Code, &sql[i..j]));
            i = j;
        }
    }
    Ok(spans)
}

fn has_psql_var_smuggling(sql: &str, span_start: usize, code: &str) -> bool {
    let b = sql.as_bytes();
    let cb = code.as_bytes();
    for (k, &ch) in cb.iter().enumerate() {
        if ch != b':' {
            continue;
        }
        let abs = span_start + k;
        if (abs > 0 && b[abs - 1] == b':') || b.get(abs + 1) == Some(&b':') {
            continue;
        }
        match b.get(abs + 1) {
            Some(b'\'') | Some(b'"') => return true,
            Some(b'p') | Some(b'P') if b.get(abs + 2).is_some_and(u8::is_ascii_digit) => return true,
            _ => {}
        }
    }
    false
}

/// Reject psql meta-commands, variable smuggling, unclosed quotes/comments, and multi-statement SQL.
/// Returns a single statement body with any single trailing semicolon removed.
fn validate_sql(sql: &str) -> Result<String> {
    let spans = scan_spans(sql).map_err(|m| err("INVALID_INPUT", m))?;
    let mut out = String::with_capacity(sql.len());
    let mut seen_semi = false;
    let mut has_tokens = false;
    let mut offset = 0usize;
    for (kind, s) in spans {
        match kind {
            SpanKind::Code => {
                if s.contains('\\') {
                    return invalid("psql meta-commands are not allowed");
                }
                if has_psql_var_smuggling(sql, offset, s) {
                    return invalid("psql variable syntax is not allowed");
                }
                if let Some(semi_idx) = s.find(';') {
                    if seen_semi {
                        return invalid("one statement per query");
                    }
                    let before = &s[..semi_idx];
                    let after = &s[semi_idx + 1..];
                    if after.contains(';') || !after.trim().is_empty() {
                        return invalid("one statement per query");
                    }
                    if !before.trim().is_empty() {
                        has_tokens = true;
                    }
                    seen_semi = true;
                    out.push_str(before);
                    out.push(' ');
                    out.push_str(after);
                } else {
                    if seen_semi && !s.trim().is_empty() {
                        return invalid("one statement per query");
                    }
                    if !s.trim().is_empty() {
                        has_tokens = true;
                    }
                    out.push_str(s);
                }
            }
            SpanKind::Literal | SpanKind::Ident => {
                if seen_semi {
                    return invalid("one statement per query");
                }
                has_tokens = true;
                out.push_str(s);
            }
            SpanKind::Comment => {
                out.push_str(s);
            }
        }
        offset += s.len();
    }
    if !has_tokens {
        return invalid("empty SQL statement");
    }
    Ok(out)
}

/// "$1" … "$n" -> psql variables :'p1' … (psql quotes them as literals: no injection).
/// Scans SQL in a single pass outside comments, string literals, dollar-quoted strings, and quoted identifiers.
fn bind(sql: &str, n: usize) -> String {
    if n == 0 {
        return sql.to_string();
    }
    let Ok(spans) = scan_spans(sql) else {
        return sql.to_string();
    };
    let mut out = String::with_capacity(sql.len());
    for (kind, s) in spans {
        if kind != SpanKind::Code {
            out.push_str(s);
            continue;
        }
        let b = s.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'$' && !is_ident_prev(b, i) && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                let digits = &s[i + 1..j];
                if !digits.starts_with('0') {
                    if let Ok(idx) = digits.parse::<usize>() {
                        if (1..=n).contains(&idx) {
                            out.push_str(&format!(":'p{idx}'"));
                            i = j;
                            continue;
                        }
                    }
                }
                out.push_str(&s[i..j]);
                i = j;
            } else {
                let step = s[i..].chars().next().map_or(1, char::len_utf8);
                let next_dollar = s[i + step..].find('$').map_or(b.len(), |d| i + step + d);
                out.push_str(&s[i..next_dollar]);
                i = next_dollar;
            }
        }
    }
    out
}

fn is_write(sql: &str) -> bool {
    let Ok(spans) = scan_spans(sql) else {
        return true;
    };
    let mut stripped = String::with_capacity(sql.len());
    for (kind, s) in spans {
        match kind {
            SpanKind::Comment => stripped.push(' '),
            SpanKind::Literal => stripped.push_str(" _STR_ "),
            SpanKind::Ident => stripped.push_str(" _IDENT_ "),
            SpanKind::Code => stripped.push_str(s),
        }
    }
    let mut words: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in stripped.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' {
            cur.push(ch.to_ascii_uppercase());
        } else if !cur.is_empty() {
            words.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let Some(first) = words.first() else {
        return true;
    };
    if !matches!(first.as_str(), "SELECT" | "WITH" | "SHOW" | "EXPLAIN" | "VALUES" | "TABLE") {
        return true;
    }
    const WRITE_WORDS: &[&str] = &[
        "INSERT", "UPDATE", "DELETE", "MERGE",
        "CREATE", "ALTER", "DROP", "TRUNCATE",
        "GRANT", "REVOKE", "COPY", "DO", "CALL",
        "VACUUM", "REINDEX", "CLUSTER", "COMMENT", "LOCK",
    ];
    let mut seen_select = false;
    for (i, w) in words.iter().enumerate() {
        if WRITE_WORDS.contains(&w.as_str()) {
            return true;
        }
        if w == "SET" {
            let next1 = words.get(i + 1).map(String::as_str);
            let next2 = words.get(i + 2).map(String::as_str);
            if matches!(next1, Some("ROLE" | "AUTHORIZATION"))
                || (matches!(next1, Some("LOCAL" | "SESSION")) && matches!(next2, Some("ROLE" | "AUTHORIZATION")))
            {
                return true;
            }
        }
        if w == "RESET" && words.get(i + 1).map(String::as_str) == Some("ROLE") {
            return true;
        }
        if w == "SELECT" {
            seen_select = true;
        } else if w == "INTO" && seen_select {
            return true;
        }
    }
    false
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
struct WatcherThread {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl WatcherThread {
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
            // A poll can be a live database query we cannot interrupt; wait briefly for the
            // worker to reach its stop check, then detach (the Core's unload deadline is
            // 1.5 s on the idle sweep).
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

impl Drop for WatcherThread {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

fn db_watch_loop<F, E>(
    ws: Arc<Mutex<Vec<(String, String, String, u64)>>>,
    stop: Arc<AtomicBool>,
    poll_interval: Duration,
    query: F,
    emit: E,
) where
    F: Fn(&str, &str) -> String,
    E: Fn(&str, Value),
{
    let mut state: std::collections::HashMap<String, (String, std::time::Instant)> = Default::default();
    while !stop.load(Ordering::Acquire) {
        let current_ws = ws.lock().unwrap_or_else(|e| e.into_inner()).clone();
        state.retain(|id, _| current_ws.iter().any(|w| &w.0 == id));
        for (id, conn, sql, every) in current_ws {
            if stop.load(Ordering::Acquire) {
                return;
            }
            if state.get(&id).is_some_and(|(_, t)| t.elapsed().as_secs() < every) {
                continue;
            }
            let sig = query(&conn, &sql);
            if stop.load(Ordering::Acquire) {
                return;
            }
            if let Some((before, _)) = state.get(&id) {
                if *before != sig {
                    emit("db.changed", json!({"watch": id, "connection": conn}));
                }
            }
            state.insert(id, (sig, std::time::Instant::now()));
        }
        sleep_interruptible(&stop, poll_interval);
    }
}

fn conn_str_for(grant: &Grant, name: &str) -> Result<String> {
    if grant.raw["db"].is_null() {
        return Err(err("NOT_READY", "database access is not granted (permissions.db.enabled)"));
    }
    let c = grant.raw["db"]["connections"][name].as_str().ok_or_else(|| err("INVALID_INPUT", format!("no connection named '{name}' in permissions.db.connections")))?;
    if !c.starts_with("postgres://") && !c.starts_with("postgresql://") {
        return Err(err("NOT_READY", "only postgres:// connections are supported in this build"));
    }
    Ok(c.to_string())
}

fn psql_bin() -> String {
    std::env::var("AURIOUN_RUNTIME_PSQL").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "psql".into())
}

fn run_query(grant: &Grant, name: &str, sql: &str, params: &[Value], limit: usize, writable: bool) -> Result {
    let conn = conn_str_for(grant, name)?;
    let body = validate_sql(sql)?;
    let script = if writable {
        format!("BEGIN;\n{};\nCOMMIT;", bind(&body, params.len()))
    } else {
        format!("BEGIN READ ONLY;\n{};\nROLLBACK;", bind(&body, params.len()))
    };
    let psql = psql_bin();
    let mut cmd = Command::new(&psql);
    cmd.args(["-X", "-q", "--csv", "-v", "ON_ERROR_STOP=1"]);
    for (i, p) in params.iter().enumerate() {
        let v = match p {
            Value::String(s) => s.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        };
        cmd.arg("-v").arg(format!("p{}={v}", i + 1));
    }
    // The script goes on stdin: psql substitutes :'pN' there (not in -c).
    cmd.arg("-f").arg("-").arg("-d").arg(&conn).env("PGCONNECT_TIMEOUT", "5")
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| err("NOT_READY", format!("psql not available ({psql}): {e}; set runtimes.psql in config/aurioun.json")))?;
    {
        use std::io::Write;
        let _ = child.stdin.take().unwrap().write_all(format!("{script}\n").as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| err("INTERNAL", e.to_string()))?;
    if !out.status.success() {
        return Err(err("INVALID_INPUT", String::from_utf8_lossy(&out.stderr).trim().to_string()));
    }
    let mut rows = parse_csv(&String::from_utf8_lossy(&out.stdout));
    let columns = if rows.is_empty() { vec![] } else { rows.remove(0) };
    let total = rows.len();
    let objs: Vec<Value> = rows.into_iter().take(limit).map(|r| Value::Object(columns.iter().cloned().zip(r.into_iter().map(Value::String)).collect())).collect();
    Ok(json!({"columns": columns, "rows": objs, "row_count": total, "truncated": total > limit, "side_effect": writable}))
}

struct Db {
    grant: Grant,
    watches: Arc<Mutex<Vec<(String, String, String, u64)>>>, // id, connection, sql, every_s
    watcher: WatcherThread,
}

impl Drop for Db {
    fn drop(&mut self) {
        self.watcher.stop_and_join();
    }
}

impl Db {
    fn conn_str(&self, name: &str) -> Result<String> {
        conn_str_for(&self.grant, name)
    }
    fn run(&self, name: &str, sql: &str, params: &[Value], limit: usize, writable: bool) -> Result {
        run_query(&self.grant, name, sql, params, limit, writable)
    }
    fn load_saved_watches(&self) {
        if let Some(t) = self.grant.data_dir().and_then(|d| std::fs::read_to_string(d.join("watches").join("db.json")).ok()) {
            let mut ws = self.watches.lock().unwrap_or_else(|e| e.into_inner());
            for w in serde_json::from_str::<Vec<Value>>(&t).unwrap_or_default() {
                if let (Some(id), Some(c), Some(q)) = (w["id"].as_str(), w["connection"].as_str(), w["sql"].as_str()) {
                    if validate_sql(q).is_ok() && !is_write(q) && !ws.iter().any(|existing| existing.0 == id) {
                        ws.push((id.into(), c.into(), q.into(), w["every_s"].as_u64().unwrap_or(60)));
                    }
                }
            }
        }
    }
    fn start_watcher_with<F, E>(&mut self, poll_interval: Duration, query: F, emit: E)
    where
        F: Fn(&str, &str) -> String + Send + 'static,
        E: Fn(&str, Value) + Send + 'static,
    {
        if self.watcher.is_running() || self.grant.raw["db"].is_null() {
            return;
        }
        self.load_saved_watches();
        let ws = Arc::clone(&self.watches);
        self.watcher.start(move |stop| db_watch_loop(ws, stop, poll_interval, query, emit));
    }
}

impl Component for Db {
    fn id(&self) -> &str {
        "db"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["db.tables", "db.query", "db.watch", "db.unwatch", "db.watches"]
    }
    fn load(&mut self, out: &Out) -> Result<()> {
        let grant = self.grant.clone();
        let out = out.clone();
        self.start_watcher_with(
            Duration::from_secs(5),
            move |conn, sql| {
                run_query(&grant, conn, sql, &[], 10_000, false)
                    .map(|v| v["rows"].to_string())
                    .unwrap_or_default()
            },
            move |kind, data| out.event(kind, data),
        );
        Ok(())
    }
    fn unload(&mut self) {
        self.watcher.stop_and_join();
    }
    fn invoke(&mut self, cap: &str, input: &Value, _core: &mut Core) -> Result {
        match cap {
            "db.tables" => {
                let name = str_field(input, "connection")?;
                self.run(name, "select table_schema || '.' || table_name as table_name, string_agg(column_name || ' ' || data_type, ', ' order by ordinal_position) as columns from information_schema.columns where table_schema not in ('pg_catalog','information_schema') group by 1 order by 1", &[], 1000, false)
            }
            "db.query" => {
                let name = str_field(input, "connection")?;
                let sql = str_field(input, "sql")?;
                validate_sql(sql)?;
                let params = input["params"].as_array().cloned().unwrap_or_default();
                let limit = input["limit"].as_u64().unwrap_or(500).min(10_000) as usize;
                if is_write(sql) {
                    if !self.grant.raw["db"]["allow_writes"].as_bool().unwrap_or(false) {
                        return invalid("this statement writes; writes are off (permissions.db.allow_writes)");
                    }
                    if self.grant.approval_required() && !approved(input) {
                        return needs_approval(json!({"action": "db.query", "connection": name, "sql": sql, "params": params}));
                    }
                    return self.run(name, sql, &params, limit, true);
                }
                self.run(name, sql, &params, limit, false)
            }
            "db.watch" => {
                let (name, sql) = (str_field(input, "connection")?, str_field(input, "sql")?);
                validate_sql(sql)?;
                if is_write(sql) {
                    return invalid("a watch runs a read query");
                }
                self.conn_str(name)?;
                let id = input["id"].as_str().map(String::from).unwrap_or_else(|| format!("d{}", self.watches.lock().unwrap().len() + 1));
                let every = input["every_s"].as_u64().unwrap_or(60).max(10);
                self.watches.lock().unwrap().retain(|w| w.0 != id);
                self.watches.lock().unwrap().push((id.clone(), name.into(), sql.into(), every));
                self.save();
                Ok(json!({"watch": id, "every_s": every, "events": "db.changed"}))
            }
            "db.unwatch" => {
                let id = str_field(input, "id")?;
                self.watches.lock().unwrap().retain(|w| w.0 != id);
                self.save();
                Ok(json!({"removed": id}))
            }
            _ => Ok(json!({"watches": self.watches.lock().unwrap().iter().map(|w| json!({"id": w.0, "connection": w.1, "sql": w.2, "every_s": w.3})).collect::<Vec<_>>()})),
        }
    }
}

impl Db {
    fn save(&self) {
        if let Some(d) = self.grant.data_dir() {
            let f = d.join("watches").join("db.json");
            let _ = std::fs::create_dir_all(f.parent().unwrap());
            let v: Vec<Value> = self.watches.lock().unwrap().iter().map(|w| json!({"id": w.0, "connection": w.1, "sql": w.2, "every_s": w.3})).collect();
            let _ = std::fs::write(f, serde_json::to_string_pretty(&v).unwrap_or_default());
        }
    }
}

fn main() {
    acp::serve(Db { grant: Grant::from_env(), watches: Arc::default(), watcher: WatcherThread::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_detection() {
        assert!(!is_write("  SELECT 1"));
        assert!(!is_write("with x as (select 1) select * from x"));
        assert!(is_write("update t set a = 1"));
        assert!(is_write("drop table t"));
    }

    #[test]
    fn write_detection_bypasses_and_comments() {
        // CTE write bypasses
        assert!(is_write("WITH c AS (DELETE FROM t RETURNING *) SELECT * FROM c"));
        assert!(is_write("WITH c AS (INSERT INTO t VALUES (1) RETURNING *) SELECT * FROM c"));
        assert!(is_write("WITH c AS (UPDATE t SET a = 2 RETURNING *) SELECT * FROM c"));
        assert!(is_write("WITH c AS (MERGE INTO t USING s ON t.id = s.id WHEN MATCHED THEN DELETE) SELECT 1"));
        // Leading comments before write
        assert!(is_write("/* read only? */ DELETE FROM t"));
        assert!(is_write("-- comment\n/* nested /* inner */ */ DROP TABLE t"));
        // All write / DDL / privilege keywords anywhere
        for kw_sql in [
            "SELECT * INTO new_t FROM old_t",
            "WITH a AS (SELECT 1) SELECT * INTO TEMP t2 FROM a",
            "CREATE TABLE t(x int)",
            "ALTER TABLE t ADD COLUMN y int",
            "TRUNCATE t",
            "GRANT ALL ON t TO public",
            "REVOKE ALL ON t FROM public",
            "COPY t TO '/tmp/x'",
            "DO $$ BEGIN PERFORM 1; END $$",
            "CALL proc()",
            "VACUUM t",
            "REINDEX TABLE t",
            "CLUSTER t",
            "COMMENT ON TABLE t IS 'x'",
            "LOCK TABLE t IN ACCESS EXCLUSIVE MODE",
            "SET ROLE postgres",
            "SELECT 1 FROM t; SET LOCAL ROLE admin",
            "EXPLAIN ANALYZE DELETE FROM t",
            "SELECT * FROM t FOR UPDATE",
        ] {
            assert!(is_write(kw_sql), "expected write for: {kw_sql}");
        }
        // Unclosed quotes/comments fail closed
        assert!(is_write("SELECT 'unclosed"));
        assert!(is_write("SELECT /* unclosed"));
        assert!(is_write("SELECT $$unclosed"));
    }

    #[test]
    fn write_detection_legitimate_reads_with_literals_and_comments() {
        assert!(!is_write("SELECT 'DELETE FROM t', 'UPDATE t', 'DROP TABLE x' FROM t"));
        assert!(!is_write("SELECT $$INSERT INTO t$$, $tag$GRANT ALL; SET ROLE x$tag$ FROM t"));
        assert!(!is_write("SELECT /* DELETE FROM t /* DROP */ */ created_at, updated_at, is_deleted, comment_text FROM items -- TRUNCATE t\nWHERE status = 'active'"));
        assert!(!is_write("SELECT \"delete\", \"update\", \"comment\" FROM \"drop\""));
        assert!(!is_write("SELECT E'it\\'s DELETE' FROM logs"));
    }

    #[test]
    fn blocks_psql_metacommands_and_smuggling() {
        for bad in [
            "\\! id",
            "SELECT 1 \\! calc",
            "SELECT 1\n\\i /etc/passwd",
            "SELECT 1\\o /tmp/out",
            "\\copy t TO PROGRAM 'whoami'",
            "\\set x 1",
            "\\\\",
            "SELECT 1; \\! id",
            "SELECT 1 -- comment\r\\! id",
            "SELECT 1 /* ok */ \\g /tmp/pwn",
            "SELECT 'escaped\\' \\! id",
            "SELECT :p1",
            "SELECT :'p1'",
            "SELECT :\"p1\"",
            "SELECT 1; SELECT 2",
            "   -- only comment",
            "SELECT 'unclosed",
            "SELECT /* unclosed /* inner */",
            "SELECT $q$unclosed",
        ] {
            let err = validate_sql(bad).unwrap_err();
            assert_eq!(err.code, "INVALID_INPUT", "expected INVALID_INPUT for: {bad}");
        }

        // Legitimate queries containing backslashes inside literals/comments or single trailing ';'
        assert!(validate_sql("SELECT '\\\\! ok', E'a\\\\b', $$\\copy$$ -- \\!\nFROM t;").is_ok());
        assert!(validate_sql("SELECT 'a;b' FROM t WHERE x = $1; -- trailing comment").is_ok());
        assert!(validate_sql("SELECT a::int, arr[1:2] FROM t").is_ok());
    }

    #[test]
    fn parameter_binding_single_pass_and_literal_safe() {
        assert_eq!(
            bind("SELECT '$1', $$ $1 $$, $tag$$2$tag$, /* $1 */ \"$1\", $1, $2, $10 -- $1", 2),
            "SELECT '$1', $$ $1 $$, $tag$$2$tag$, /* $1 */ \"$1\", :'p1', :'p2', $10 -- $1"
        );
        // Substituting $1 -> :'p1' does not re-interpolate $2 even when param 1 contains "$2"
        assert_eq!(
            bind("SELECT $1, $2 FROM t WHERE note = '$1' AND col$1 = 1", 2),
            "SELECT :'p1', :'p2' FROM t WHERE note = '$1' AND col$1 = 1"
        );
        // Multi-byte UTF-8 around parameters works cleanly without boundary panics
        assert_eq!(
            bind("SELECT 'فيلا', عربي, $1 FROM t WHERE x = $2", 2),
            "SELECT 'فيلا', عربي, :'p1' FROM t WHERE x = :'p2'"
        );
    }

    #[test]
    fn db_watcher_start_unload_restart_is_clean_and_idempotent() {
        use std::sync::atomic::AtomicUsize;

        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let data_dir = std::env::temp_dir().join(format!("aurioun-db-test-{}-{stamp}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data_dir);
        std::fs::create_dir_all(&data_dir).unwrap();

        let mut db = Db {
            grant: Grant {
                raw: json!({
                    "db": {"connections": {"main": "postgres://localhost/test"}},
                    "data": data_dir
                }),
                read: vec![],
                write: vec![],
            },
            watches: Arc::new(Mutex::new(vec![(
                "d1".into(),
                "main".into(),
                "SELECT 1".into(),
                0,
            )])),
            watcher: WatcherThread::default(),
        };
        db.save();
        db.watches.lock().unwrap().clear();

        let events = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let events_sink = Arc::clone(&events);
        let queries = Arc::new(AtomicUsize::new(0));
        let queries_ref = Arc::clone(&queries);
        db.start_watcher_with(
            Duration::from_millis(20),
            move |_, _| {
                let n = queries_ref.fetch_add(1, Ordering::Relaxed);
                format!("[{n}]")
            },
            move |kind, data| {
                events_sink.lock().unwrap().push((kind.to_string(), data));
            },
        );
        assert!(db.watcher.is_running());
        let first_flag = db.watcher.stop_flag();
        assert!(!first_flag.load(Ordering::Acquire));

        // Duplicate start does not spawn another thread.
        db.start_watcher_with(Duration::from_millis(20), |_, _| String::new(), |_, _| {});
        assert!(Arc::ptr_eq(&first_flag, &db.watcher.stop_flag()));
        assert_eq!(db.watches.lock().unwrap().len(), 1);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while events.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(!events.lock().unwrap().is_empty(), "expected db.changed event");

        let t0 = std::time::Instant::now();
        db.unload();
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert!(!db.watcher.is_running());
        assert!(first_flag.load(Ordering::Acquire));

        // Idempotent second unload must not panic or block.
        db.unload();
        assert!(!db.watcher.is_running());

        // Restarting after unload allocates a fresh stop flag and avoids duplicating watches.
        db.start_watcher_with(Duration::from_millis(20), |_, _| "[]".into(), |_, _| {});
        assert!(db.watcher.is_running());
        let second_flag = db.watcher.stop_flag();
        assert!(!second_flag.load(Ordering::Acquire));
        assert!(!Arc::ptr_eq(&first_flag, &second_flag));
        assert_eq!(db.watches.lock().unwrap().len(), 1);

        db.unload();
        assert!(!db.watcher.is_running());
        assert!(second_flag.load(Ordering::Acquire));

        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[test]
    fn db_watcher_drop_and_idle_unload_do_not_panic_or_leak() {
        struct ExitGuard(Arc<AtomicBool>);
        impl Drop for ExitGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        // Unloading when db is disabled or idle never panics.
        let mut no_db = Db {
            grant: Grant::default(),
            watches: Arc::default(),
            watcher: WatcherThread::default(),
        };
        no_db.start_watcher_with(Duration::from_secs(5), |_, _| String::new(), |_, _| {});
        assert!(!no_db.watcher.is_running());
        no_db.unload();
        drop(no_db);

        // Dropping an active Db component stops and joins its watcher thread promptly.
        let mut active = Db {
            grant: Grant {
                raw: json!({"db": {"connections": {"main": "postgres://localhost/test"}}}),
                read: vec![],
                write: vec![],
            },
            watches: Arc::default(),
            watcher: WatcherThread::default(),
        };
        active.unload();
        active.start_watcher_with(Duration::from_secs(30), |_, _| String::new(), |_, _| {});
        assert!(active.watcher.is_running());
        let flag = active.watcher.stop_flag();
        let t0 = std::time::Instant::now();
        drop(active);
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert!(flag.load(Ordering::Acquire));

        // WatcherThread::drop explicitly joins before returning.
        let exited = Arc::new(AtomicBool::new(false));
        let exited_worker = Arc::clone(&exited);
        let mut wt = WatcherThread::default();
        wt.start(move |stop| {
            let _guard = ExitGuard(exited_worker);
            while !stop.load(Ordering::Acquire) {
                sleep_interruptible(&stop, Duration::from_secs(30));
            }
        });
        let wt_t0 = std::time::Instant::now();
        drop(wt);
        assert!(wt_t0.elapsed() < Duration::from_secs(1));
        assert!(exited.load(Ordering::Acquire));
    }
}
