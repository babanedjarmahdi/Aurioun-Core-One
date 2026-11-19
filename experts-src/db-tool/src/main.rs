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
use std::sync::{Arc, Mutex};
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

/// "$1" … "$n" -> psql variables :'p1' … (psql quotes them as literals: no injection).
fn bind(sql: &str, n: usize) -> String {
    let mut out = sql.to_string();
    for i in (1..=n).rev() {
        out = out.replace(&format!("${i}"), &format!(":'p{i}'"));
    }
    out
}

fn is_write(sql: &str) -> bool {
    let s = sql.trim_start().to_lowercase();
    !(s.starts_with("select") || s.starts_with("with") || s.starts_with("show") || s.starts_with("explain") || s.starts_with("values") || s.starts_with("table"))
}

struct Db {
    grant: Grant,
    watches: Arc<Mutex<Vec<(String, String, String, u64)>>>, // id, connection, sql, every_s
    started: bool,
}

impl Db {
    fn conn_str(&self, name: &str) -> Result<String> {
        if self.grant.raw["db"].is_null() {
            return Err(err("NOT_READY", "database access is not granted (permissions.db.enabled)"));
        }
        let c = self.grant.raw["db"]["connections"][name].as_str().ok_or_else(|| err("INVALID_INPUT", format!("no connection named '{name}' in permissions.db.connections")))?;
        if !c.starts_with("postgres://") && !c.starts_with("postgresql://") {
            return Err(err("NOT_READY", "only postgres:// connections are supported in this build"));
        }
        Ok(c.to_string())
    }
    fn psql(&self) -> String {
        std::env::var("AURIOUN_RUNTIME_PSQL").ok().filter(|p| !p.is_empty()).unwrap_or_else(|| "psql".into())
    }
    fn run(&self, name: &str, sql: &str, params: &[Value], limit: usize, writable: bool) -> Result {
        let conn = self.conn_str(name)?;
        let body = sql.trim().trim_end_matches(';');
        if body.contains(';') {
            return invalid("one statement per query");
        }
        let script = if writable { format!("BEGIN; {}; COMMIT;", bind(body, params.len())) } else { format!("BEGIN READ ONLY; {}; ROLLBACK;", bind(body, params.len())) };
        let mut cmd = Command::new(self.psql());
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
        let mut child = cmd.spawn().map_err(|e| err("NOT_READY", format!("psql not available ({}): {e}; set runtimes.psql in config/aurioun.json", self.psql())))?;
        {
            use std::io::Write;
            let _ = child.stdin.take().unwrap().write_all(format!("{script}
").as_bytes());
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
}

impl Component for Db {
    fn id(&self) -> &str {
        "db"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["db.tables", "db.query", "db.watch", "db.unwatch", "db.watches"]
    }
    fn load(&mut self, out: &Out) -> Result<()> {
        if self.started || self.grant.raw["db"].is_null() {
            return Ok(());
        }
        self.started = true;
        if let Some(t) = self.grant.data_dir().and_then(|d| std::fs::read_to_string(d.join("watches").join("db.json")).ok()) {
            for w in serde_json::from_str::<Vec<Value>>(&t).unwrap_or_default() {
                if let (Some(id), Some(c), Some(q)) = (w["id"].as_str(), w["connection"].as_str(), w["sql"].as_str()) {
                    self.watches.lock().unwrap().push((id.into(), c.into(), q.into(), w["every_s"].as_u64().unwrap_or(60)));
                }
            }
        }
        let (ws, out, grant) = (Arc::clone(&self.watches), out.clone(), self.grant.clone());
        std::thread::spawn(move || {
            let me = Db { grant, watches: Arc::default(), started: true };
            let mut state: std::collections::HashMap<String, (String, std::time::Instant)> = Default::default();
            loop {
                for (id, conn, sql, every) in ws.lock().unwrap().clone() {
                    if state.get(&id).is_some_and(|(_, t)| t.elapsed().as_secs() < every) {
                        continue;
                    }
                    let sig = me.run(&conn, &sql, &[], 10_000, false).map(|v| v["rows"].to_string()).unwrap_or_default();
                    if let Some((before, _)) = state.get(&id) {
                        if *before != sig {
                            out.event("db.changed", json!({"watch": id, "connection": conn}));
                        }
                    }
                    state.insert(id, (sig, std::time::Instant::now()));
                }
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        Ok(())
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
    acp::serve(Db { grant: Grant::from_env(), watches: Arc::default(), started: false })
}

#[cfg(test)]
mod tests {
    #[test]
    fn write_detection() {
        assert!(!super::is_write("  SELECT 1"));
        assert!(!super::is_write("with x as (select 1) select * from x"));
        assert!(super::is_write("update t set a = 1"));
        assert!(super::is_write("drop table t"));
    }
}
