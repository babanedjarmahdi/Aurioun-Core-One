//! fs: files for every component. Read, list, search and compare inside the folders
//! granted for reading; write and edit only inside the folders granted for writing, with
//! approval (when required) and a backup of every changed file; watch folders and emit
//! `fs.changed` events.

mod diff;

use acp::{approved, backup, invalid, needs_approval, str_field, Component, Core, Grant, Out, Result};
use regex::RegexBuilder;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_READ: usize = 2 << 20;
const MAX_SEARCH_FILE: u64 = 8 << 20;

fn secs(t: std::io::Result<SystemTime>) -> Option<u64> {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs())
}

fn glob_match(pat: &str, name: &str) -> bool {
    let (p, n) = (pat.to_lowercase(), name.to_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == n;
    }
    let mut rest = n.as_str();
    for (i, part) in parts.iter().enumerate() {
        if i == 0 {
            match rest.strip_prefix(part) {
                Some(r) => rest = r,
                None => return false,
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(part);
        } else {
            match rest.find(part) {
                Some(at) => rest = &rest[at + part.len()..],
                None => return false,
            }
        }
    }
    true
}

/// Every file under `root` (depth-first, skipping hidden, dependency folders, symlinks and junctions).
fn walk(root: &Path, recursive: bool, glob: Option<&str>, limit: usize, out: &mut Vec<PathBuf>) {
    let Ok(root_meta) = std::fs::symlink_metadata(root) else { return };
    if root_meta.file_type().is_symlink() {
        return;
    }
    let Ok(canon_root) = std::fs::canonicalize(root).map(|c| acp::clean(&c)) else { return };
    let mut visited = std::collections::HashSet::new();
    visited.insert(canon_root.clone());
    walk_inner(&canon_root, &canon_root, recursive, glob, limit, &mut visited, out);
}

fn walk_inner(
    dir: &Path,
    canon_root: &Path,
    recursive: bool,
    glob: Option<&str>,
    limit: usize,
    visited: &mut std::collections::HashSet<PathBuf>,
    out: &mut Vec<PathBuf>,
) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut dirs = Vec::new();
    for e in rd.flatten() {
        if out.len() >= limit {
            return;
        }
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if e.file_type().map_or(true, |ft| ft.is_symlink()) {
            continue;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else { continue };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            if recursive && !name.starts_with('.') && !["node_modules", "target", "__pycache__"].contains(&name.as_str()) {
                if let Ok(canon_dir) = std::fs::canonicalize(&p).map(|c| acp::clean(&c)) {
                    if canon_dir.starts_with(canon_root) && visited.insert(canon_dir.clone()) {
                        dirs.push(canon_dir);
                    }
                }
            }
        } else if meta.is_file() {
            if let Ok(canon_file) = std::fs::canonicalize(&p).map(|c| acp::clean(&c)) {
                if canon_file.starts_with(canon_root) && glob.map_or(true, |g| glob_match(g, &name)) {
                    out.push(canon_file);
                }
            }
        }
    }
    for d in dirs {
        if out.len() >= limit {
            return;
        }
        walk_inner(&d, canon_root, recursive, glob, limit, visited, out);
    }
}

fn ensure_no_symlinks_under_roots(path: &Path, roots: &[PathBuf]) -> Result<()> {
    let clean_path = acp::clean(path);
    let Some(root) = roots
        .iter()
        .map(|r| acp::clean(r))
        .filter(|r| clean_path.starts_with(r))
        .max_by_key(|r| r.as_os_str().len())
    else {
        return invalid(format!("{} is outside the granted folders", clean_path.display()));
    };
    let rel = clean_path.strip_prefix(&root).map_err(|_| acp::Error {
        code: "INVALID_INPUT",
        message: "bad path".into(),
    })?;
    let mut cur = root;
    for comp in rel.components() {
        cur.push(comp);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return invalid(format!("symlinks are not allowed in path: {}", cur.display()));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => break,
            Err(e) => return Err(acp::Error { code: "INVALID_INPUT", message: format!("{}: {e}", cur.display()) }),
        }
    }
    Ok(())
}

fn check_readable(grant: &Grant, p: &str) -> Result<PathBuf> {
    if p.contains('\0') {
        return invalid("invalid null byte in path");
    }
    let resolved = grant.readable(p)?;
    ensure_no_symlinks_under_roots(&resolved, &grant.read)?;
    Ok(resolved)
}

fn check_writable(grant: &Grant, p: &str) -> Result<PathBuf> {
    if p.contains('\0') {
        return invalid("invalid null byte in path");
    }
    let resolved = grant.writable(p)?;
    ensure_no_symlinks_under_roots(&resolved, &grant.write)?;
    Ok(resolved)
}

fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "missing parent directory")
    })?;
    std::fs::create_dir_all(parent)?;
    let base = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{base}.tmp.{}.{seq}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

fn read_text(p: &Path) -> Result<String> {
    let bytes = std::fs::read(p).map_err(|e| acp::Error { code: "INVALID_INPUT", message: format!("{}: {e}", p.display()) })?;
    if bytes.len() > MAX_READ * 8 {
        return invalid(format!("{} is larger than 16 MB", p.display()));
    }
    if bytes.iter().take(4096).any(|b| *b == 0) {
        return invalid(format!("{} is a binary file", p.display()));
    }
    Ok(String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&bytes)).to_string())
}

// ---- watching -------------------------------------------------------------------------------

#[derive(Clone)]
struct Watch {
    id: String,
    root: PathBuf,
    glob: Option<String>,
}

fn snapshot(w: &Watch) -> std::collections::HashMap<PathBuf, (u64, u64)> {
    let mut files = Vec::new();
    walk(&w.root, true, w.glob.as_deref(), 50_000, &mut files);
    files.into_iter().filter_map(|p| std::fs::metadata(&p).ok().map(|m| (p, (m.len(), secs(m.modified()).unwrap_or(0))))).collect()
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
            // The worker checks `stop` only between polls, and one poll can be a 50k-entry walk
            // (or a stat on a network share) that we cannot interrupt. Wait briefly for it to
            // reach that check, then detach: the Core's unload deadline (1.5 s idle sweep, 5 s
            // otherwise) is shorter than such a call, and a detached worker still exits on the
            // next check because each start has its own stop flag.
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

fn watch_loop<E>(
    watches: Arc<Mutex<Vec<Watch>>>,
    stop: Arc<AtomicBool>,
    poll_interval: Duration,
    emit: E,
) where
    E: Fn(&str, Value),
{
    let mut last: std::collections::HashMap<String, std::collections::HashMap<PathBuf, (u64, u64)>> =
        Default::default();
    while !stop.load(Ordering::Acquire) {
        let ws: Vec<Watch> = watches.lock().unwrap_or_else(|e| e.into_inner()).clone();
        last.retain(|id, _| ws.iter().any(|w| &w.id == id));
        for w in ws {
            if stop.load(Ordering::Acquire) {
                return;
            }
            let now = snapshot(&w);
            if stop.load(Ordering::Acquire) {
                return;
            }
            if let Some(before) = last.get(&w.id) {
                for (p, sig) in &now {
                    match before.get(p) {
                        None => emit("fs.changed", json!({"watch": w.id, "path": p, "change": "created"})),
                        Some(b) if b != sig => emit("fs.changed", json!({"watch": w.id, "path": p, "change": "modified"})),
                        _ => {}
                    }
                }
                for p in before.keys().filter(|p| !now.contains_key(*p)) {
                    emit("fs.changed", json!({"watch": w.id, "path": p, "change": "deleted"}));
                }
            }
            last.insert(w.id.clone(), now);
        }
        sleep_interruptible(&stop, poll_interval);
    }
}

struct Fs {
    grant: Grant,
    watches: Arc<Mutex<Vec<Watch>>>,
    watcher: WatcherThread,
}

impl Drop for Fs {
    fn drop(&mut self) {
        self.watcher.stop_and_join();
    }
}

impl Fs {
    fn watches_file(&self) -> Option<PathBuf> {
        self.grant.data_dir().map(|d| d.join("watches").join("fs.json"))
    }
    fn save_watches(&self) {
        if let Some(f) = self.watches_file() {
            let v: Vec<Value> = self.watches.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|w| json!({"id": w.id, "path": w.root, "glob": w.glob})).collect();
            let payload = serde_json::to_string_pretty(&v).unwrap_or_default();
            let _ = atomic_write(&f, payload.as_bytes());
        }
    }
    fn load_saved_watches(&self) {
        if let Some(t) = self.watches_file().and_then(|f| std::fs::read_to_string(f).ok()) {
            let saved: Vec<Value> = serde_json::from_str(&t).unwrap_or_default();
            let mut ws = self.watches.lock().unwrap_or_else(|e| e.into_inner());
            for w in saved {
                if let (Some(id), Some(p)) = (w["id"].as_str(), w["path"].as_str()) {
                    if let Ok(canon) = check_readable(&self.grant, p) {
                        if !ws.iter().any(|existing| existing.id == id) {
                            ws.push(Watch { id: id.into(), root: canon, glob: w["glob"].as_str().map(String::from) });
                        }
                    }
                }
            }
        }
    }
    fn start_watcher_with<E>(&mut self, poll_interval: Duration, emit: E)
    where
        E: Fn(&str, Value) + Send + 'static,
    {
        if self.watcher.is_running() {
            return;
        }
        self.load_saved_watches();
        let watches = Arc::clone(&self.watches);
        self.watcher.start(move |stop| watch_loop(watches, stop, poll_interval, emit));
    }
    fn start_watcher(&mut self, out: &Out) {
        let out = out.clone();
        self.start_watcher_with(Duration::from_secs(2), move |kind, data| {
            out.event(kind, data);
        });
    }
}

impl Component for Fs {
    fn id(&self) -> &str {
        "fs"
    }
    fn capabilities(&self) -> Vec<&'static str> {
        vec!["fs.list", "fs.read", "fs.search", "fs.diff", "fs.write", "fs.edit", "fs.watch", "fs.unwatch", "fs.watches"]
    }
    fn load(&mut self, out: &Out) -> Result<()> {
        self.start_watcher(out);
        Ok(())
    }
    fn unload(&mut self) {
        self.watcher.stop_and_join();
    }
    fn invoke(&mut self, cap: &str, input: &Value, core: &mut Core) -> Result {
        let g = &self.grant;
        match cap {
            "fs.list" => {
                let root = check_readable(g, input["path"].as_str().unwrap_or("."))?;
                let limit = input["limit"].as_u64().unwrap_or(500).min(10_000) as usize;
                let mut files = Vec::new();
                walk(&root, input["recursive"].as_bool().unwrap_or(false), input["glob"].as_str(), limit, &mut files);
                let dirs: Vec<String> = std::fs::read_dir(&root)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|e| {
                        let p = e.path();
                        if e.file_type().map_or(true, |ft| ft.is_symlink()) {
                            return false;
                        }
                        let Ok(meta) = std::fs::symlink_metadata(&p) else { return false };
                        if meta.file_type().is_symlink() || !meta.is_dir() {
                            return false;
                        }
                        std::fs::canonicalize(&p).map(|c| acp::clean(&c).starts_with(&root)).unwrap_or(false)
                    })
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .collect();
                let items: Vec<Value> = files.iter().map(|p| {
                    let m = std::fs::metadata(p).ok();
                    json!({"path": p, "size": m.as_ref().map(|m| m.len()), "modified": m.and_then(|m| secs(m.modified()))})
                }).collect();
                Ok(json!({"root": root, "dirs": dirs, "files": items, "truncated": files.len() >= limit}))
            }
            "fs.read" => {
                let p = check_readable(g, str_field(input, "path")?)?;
                let text = read_text(&p)?;
                let lines: Vec<&str> = text.lines().collect();
                let from = input["offset"].as_u64().unwrap_or(1).max(1) as usize - 1;
                let n = input["limit"].as_u64().unwrap_or(2000) as usize;
                let part = lines.iter().skip(from).take(n).cloned().collect::<Vec<_>>().join("\n");
                Ok(json!({"path": p, "text": part, "total_lines": lines.len(), "from_line": from + 1, "truncated": from + n < lines.len()}))
            }
            "fs.search" => {
                let root = check_readable(g, input["path"].as_str().unwrap_or("."))?;
                let pat = str_field(input, "pattern")?;
                let pat = if input["regex"].as_bool().unwrap_or(false) { pat.to_string() } else { regex::escape(pat) };
                let re = RegexBuilder::new(&pat).case_insensitive(!input["case_sensitive"].as_bool().unwrap_or(false)).build().map_err(|e| acp::Error { code: "INVALID_INPUT", message: e.to_string() })?;
                let limit = input["limit"].as_u64().unwrap_or(200).min(5000) as usize;
                let mut files = Vec::new();
                if root.is_file() { files.push(root.clone()) } else { walk(&root, true, input["glob"].as_str(), 200_000, &mut files) }
                let (mut hits, mut scanned) = (Vec::new(), 0);
                'files: for f in files {
                    if std::fs::metadata(&f).map_or(true, |m| m.len() > MAX_SEARCH_FILE) {
                        continue;
                    }
                    let Ok(text) = read_text(&f) else { continue };
                    scanned += 1;
                    for (i, line) in text.lines().enumerate() {
                        if re.is_match(line) {
                            hits.push(json!({"path": f, "line": i + 1, "text": line.chars().take(300).collect::<String>()}));
                            if hits.len() >= limit {
                                break 'files;
                            }
                        }
                    }
                }
                Ok(json!({"matches": hits, "files_scanned": scanned, "truncated": hits.len() >= limit}))
            }
            "fs.diff" => {
                let side = |k: &str| -> Result<String> {
                    match (input.get(format!("{k}_text")).and_then(Value::as_str), input.get(format!("{k}_path")).and_then(Value::as_str)) {
                        (Some(t), _) => Ok(t.to_string()),
                        (None, Some(p)) => read_text(&check_readable(g, p)?),
                        _ => invalid(format!("give {k}_path or {k}_text")),
                    }
                };
                Ok(diff::unified(&side("a")?, &side("b")?, input["context"].as_u64().unwrap_or(2) as usize))
            }
            "fs.write" | "fs.edit" => {
                let p = check_writable(g, str_field(input, "path")?)?;
                let old = if p.exists() { read_text(&p)? } else { String::new() };
                let new = if cap == "fs.write" {
                    let text = str_field(input, "text")?;
                    match input["mode"].as_str().unwrap_or("overwrite") {
                        "create" if p.exists() => return invalid(format!("{} already exists", p.display())),
                        "append" => format!("{old}{text}"),
                        _ => text.to_string(),
                    }
                } else {
                    let (from, to) = (str_field(input, "old")?, str_field(input, "new")?);
                    let n = old.matches(from).count();
                    if n == 0 {
                        return invalid("'old' text not found in the file");
                    }
                    if n > 1 && !input["replace_all"].as_bool().unwrap_or(false) {
                        return invalid(format!("'old' occurs {n} times; make it unique or set replace_all"));
                    }
                    old.replace(from, to)
                };
                let d = diff::unified(&old, &new, 2);
                if g.approval_required() && !approved(input) {
                    return needs_approval(json!({"action": cap, "path": p, "creates": !p.exists(), "diff": d["diff"], "added": d["added"], "removed": d["removed"]}));
                }
                ensure_no_symlinks_under_roots(&p, &g.write)?;
                let b = backup(g, &p)?;
                if let Some(dir) = p.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                std::fs::write(&p, new.as_bytes()).map_err(|e| acp::Error { code: "INTERNAL", message: e.to_string() })?;
                core.out.event("fs.written", json!({"path": p, "backup": b}));
                Ok(json!({"path": p, "written": true, "side_effect": true, "backup": b, "added": d["added"], "removed": d["removed"]}))
            }
            "fs.watch" => {
                let root = check_readable(g, str_field(input, "path")?)?;
                let id = input["id"].as_str().map(String::from).unwrap_or_else(|| format!("w{}", self.watches.lock().unwrap().len() + 1));
                self.watches.lock().unwrap().retain(|w| w.id != id);
                self.watches.lock().unwrap().push(Watch { id: id.clone(), root: root.clone(), glob: input["glob"].as_str().map(String::from) });
                self.save_watches();
                Ok(json!({"watch": id, "path": root, "events": "fs.changed"}))
            }
            "fs.unwatch" => {
                let id = str_field(input, "id")?;
                let before = self.watches.lock().unwrap().len();
                self.watches.lock().unwrap().retain(|w| w.id != id);
                self.save_watches();
                Ok(json!({"removed": before != self.watches.lock().unwrap().len()}))
            }
            "fs.watches" => Ok(json!({"watches": self.watches.lock().unwrap().iter().map(|w| json!({"id": w.id, "path": w.root, "glob": w.glob})).collect::<Vec<_>>()})),
            _ => unreachable!(),
        }
    }
}

fn main() {
    acp::serve(Fs { grant: Grant::from_env(), watches: Arc::default(), watcher: WatcherThread::default() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn unique_temp_dir(label: &str) -> PathBuf {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("aurioun-fs-test-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make_grant(read_roots: Vec<PathBuf>, write_roots: Vec<PathBuf>, data: Option<PathBuf>) -> Grant {
        let mut raw = json!({"approval": "none"});
        if let Some(d) = data {
            raw["data"] = json!(d.to_string_lossy());
        }
        Grant {
            raw,
            read: read_roots.into_iter().map(|p| acp::clean(&p.canonicalize().unwrap())).collect(),
            write: write_roots.into_iter().map(|p| acp::clean(&p.canonicalize().unwrap())).collect(),
        }
    }

    #[test]
    fn traversal_containment_blocks_escapes_and_dangling_symlinks() {
        let base = unique_temp_dir("grant");
        let root = base.join("allowed");
        let outside = base.join("outside");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("ok.txt"), "hello").unwrap();
        std::fs::write(outside.join("secret.txt"), "secret").unwrap();

        let g = make_grant(vec![root.clone()], vec![root.clone()], None);
        assert!(check_readable(&g, "ok.txt").is_ok());
        assert!(check_writable(&g, "sub/new.txt").is_ok());
        assert!(check_readable(&g, "../outside/secret.txt").is_err());
        assert!(check_writable(&g, "../outside/pwn.txt").is_err());
        assert!(check_writable(&g, "nonexistent/../../outside/pwn.txt").is_err());
        assert!(check_readable(&g, "ok.txt\0").is_err());
        assert!(check_writable(&g, "new.txt\0").is_err());

        // Test symlink/junction escape if supported by host OS/permissions
        let link = root.join("link_out");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, &link).is_ok();
        #[cfg(windows)]
        let linked = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&outside)
            .output()
            .is_ok_and(|o| o.status.success());

        if linked {
            assert!(check_readable(&g, "link_out/secret.txt").is_err());
            assert!(check_writable(&g, "link_out/new.txt").is_err());
            let _ = std::fs::remove_dir(&link);
        }

        // Dangling junction escape test on Windows (works without admin/Developer Mode)
        #[cfg(windows)]
        {
            let dangling_junc = root.join("dangling_junc");
            let junc_ok = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&dangling_junc)
                .arg(outside.join("missing_dir"))
                .output()
                .is_ok_and(|o| o.status.success());
            if junc_ok {
                assert!(check_writable(&g, "dangling_junc/pwn.txt").is_err());
                let _ = std::fs::remove_dir(&dangling_junc);
            }
        }

        // Dangling symlink escape test (Unix symlink or Windows symlink if Developer Mode enabled)
        let dangling = root.join("dangling_link");
        let dangling_target = outside.join("should_not_exist.txt");
        #[cfg(unix)]
        let dangling_ok = std::os::unix::fs::symlink(&dangling_target, &dangling).is_ok();
        #[cfg(windows)]
        let dangling_ok = std::os::windows::fs::symlink_file(&dangling_target, &dangling).is_ok();
        if dangling_ok {
            assert!(check_writable(&g, "dangling_link").is_err());
            let _ = std::fs::remove_file(&dangling);
        }

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn walk_avoids_symlinks_and_junctions_and_stays_inside_root() {
        let base = unique_temp_dir("walk");
        let root = base.join("root");
        let sub = root.join("sub");
        let outside = base.join("outside");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(root.join("a.txt"), "1").unwrap();
        std::fs::write(sub.join("b.txt"), "2").unwrap();
        std::fs::write(outside.join("leak.txt"), "secret").unwrap();

        let dir_link = root.join("escape_dir");
        #[cfg(unix)]
        let dir_linked = std::os::unix::fs::symlink(&outside, &dir_link).is_ok();
        #[cfg(windows)]
        let dir_linked = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&dir_link)
            .arg(&outside)
            .output()
            .is_ok_and(|o| o.status.success());

        let file_link = root.join("escape_file.txt");
        #[cfg(unix)]
        let file_linked = std::os::unix::fs::symlink(outside.join("leak.txt"), &file_link).is_ok();
        #[cfg(windows)]
        let file_linked = std::os::windows::fs::symlink_file(outside.join("leak.txt"), &file_link).is_ok();

        let mut found = Vec::new();
        walk(&root, true, None, 100, &mut found);
        let canon_root = acp::clean(&root.canonicalize().unwrap());
        assert!(found.iter().all(|p| p.starts_with(&canon_root)));
        assert!(!found.iter().any(|p| p.ends_with("leak.txt") || p.ends_with("escape_file.txt")));
        assert_eq!(found.len(), 2);

        if dir_linked {
            let _ = std::fs::remove_dir(&dir_link);
        }
        if file_linked {
            let _ = std::fs::remove_file(&file_link);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn watch_config_atomic_save_leaves_no_temp_files() {
        let base = unique_temp_dir("atomic");
        let root = base.join("watched");
        let data = base.join("data");
        std::fs::create_dir_all(&root).unwrap();
        let g = make_grant(vec![root.clone()], vec![], Some(data.clone()));

        let fs_comp = Fs {
            grant: g,
            watches: Arc::new(Mutex::new(vec![Watch {
                id: "w1".into(),
                root: root.clone(),
                glob: Some("*.txt".into()),
            }])),
            watcher: WatcherThread::default(),
        };
        fs_comp.save_watches();
        let cfg = data.join("watches").join("fs.json");
        let first: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["id"], "w1");

        // Overwrite with updated watch list
        fs_comp.watches.lock().unwrap().push(Watch {
            id: "w2".into(),
            root: root.clone(),
            glob: None,
        });
        fs_comp.save_watches();
        let second: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(&cfg).unwrap()).unwrap();
        assert_eq!(second.len(), 2);

        let entries: Vec<String> = std::fs::read_dir(data.join("watches"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(entries, vec!["fs.json"]);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn watcher_start_unload_restart_is_clean_and_idempotent() {
        let base = unique_temp_dir("lifecycle");
        let root = base.join("watched");
        let data = base.join("data");
        std::fs::create_dir_all(&root).unwrap();
        let g = make_grant(vec![root.clone()], vec![], Some(data));
        let mut fs_comp = Fs {
            grant: g,
            watches: Arc::new(Mutex::new(vec![Watch {
                id: "w1".into(),
                root: root.clone(),
                glob: None,
            }])),
            watcher: WatcherThread::default(),
        };
        fs_comp.save_watches();
        fs_comp.watches.lock().unwrap().clear();

        let events = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let events_sink = Arc::clone(&events);
        fs_comp.start_watcher_with(Duration::from_millis(20), move |kind, data| {
            events_sink.lock().unwrap().push((kind.to_string(), data));
        });
        assert!(fs_comp.watcher.is_running());
        let first_flag = fs_comp.watcher.stop_flag();
        assert!(!first_flag.load(Ordering::Acquire));

        // Duplicate start does not replace the active watcher thread.
        fs_comp.start_watcher_with(Duration::from_millis(20), |_, _| {});
        assert!(Arc::ptr_eq(&first_flag, &fs_comp.watcher.stop_flag()));
        assert_eq!(fs_comp.watches.lock().unwrap().len(), 1);

        std::thread::sleep(Duration::from_millis(100));
        std::fs::write(root.join("new.txt"), "hello").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut seq = 0u32;
        while events.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(30));
            seq += 1;
            if seq == 5 {
                std::fs::write(root.join("new2.txt"), "hello2").unwrap();
            }
        }
        assert!(!events.lock().unwrap().is_empty(), "expected watcher to emit fs.changed");

        let t0 = std::time::Instant::now();
        fs_comp.unload();
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert!(!fs_comp.watcher.is_running());
        assert!(first_flag.load(Ordering::Acquire));

        // Idempotent second unload must not panic or block.
        fs_comp.unload();
        assert!(!fs_comp.watcher.is_running());

        // Restarting after unload allocates a fresh running flag and avoids duplicate watches.
        let events2 = Arc::new(Mutex::new(Vec::<(String, Value)>::new()));
        let events2_sink = Arc::clone(&events2);
        fs_comp.start_watcher_with(Duration::from_millis(20), move |kind, data| {
            events2_sink.lock().unwrap().push((kind.to_string(), data));
        });
        assert!(fs_comp.watcher.is_running());
        let second_flag = fs_comp.watcher.stop_flag();
        assert!(!second_flag.load(Ordering::Acquire));
        assert!(!Arc::ptr_eq(&first_flag, &second_flag));
        assert_eq!(fs_comp.watches.lock().unwrap().len(), 1);

        fs_comp.unload();
        assert!(!fs_comp.watcher.is_running());
        assert!(second_flag.load(Ordering::Acquire));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn watcher_drop_and_idle_unload_join_cleanly() {
        struct ExitGuard(Arc<AtomicBool>);
        impl Drop for ExitGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }

        // Idle unload before any start must be harmless and leave restartable state.
        let mut idle_fs = Fs {
            grant: Grant::default(),
            watches: Arc::default(),
            watcher: WatcherThread::default(),
        };
        idle_fs.unload();
        assert!(!idle_fs.watcher.is_running());
        idle_fs.start_watcher_with(Duration::from_secs(10), |_, _| {});
        assert!(idle_fs.watcher.is_running());
        let running_flag = idle_fs.watcher.stop_flag();
        assert!(!running_flag.load(Ordering::Acquire));
        let drop_t0 = std::time::Instant::now();
        drop(idle_fs);
        assert!(drop_t0.elapsed() < Duration::from_secs(1));
        assert!(running_flag.load(Ordering::Acquire));

        // Dropping WatcherThread explicitly waits for thread exit even during a long sleep.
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
