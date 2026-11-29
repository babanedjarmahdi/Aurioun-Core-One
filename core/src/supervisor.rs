//! Supervisor and scheduler for out-of-process components.
//!
//! - one OS process per running component, started lazily on first use;
//! - single-flight per component (manifest `concurrency` is 1 for every current Expert);
//! - a global concurrency limit across components;
//! - admission against a memory budget: least recently used idle components are stopped
//!   to make room, and the same happens when free system RAM drops below a floor;
//! - per-call deadlines: a hung component is killed (whole process tree) and reported as
//!   TIMEOUT; a dead one as CRASHED; after `max_restarts` consecutive failures the circuit
//!   opens (UNAVAILABLE) for a cool-down period instead of restarting forever.

use crate::config::Config;
use crate::error::{err, CoreError, ErrorCode, Result};
use crate::hw;
use crate::manifest::{self, Manifest};
use crate::osproc::Isolation;
use crate::registry::Entry;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const CIRCUIT_COOLDOWN: Duration = Duration::from_secs(30);
/// Calls from a component back into the Core may nest this deep.
pub const MAX_CALL_DEPTH: u32 = 3;

/// Runs a capability on behalf of a component: (capability, input, calling component, depth, call stack).
pub type CallHook = dyn Fn(&str, &Value, &str, u32, &[String]) -> Result<Value> + Send + Sync;
const SHUTDOWN_GRACE: Duration = Duration::from_millis(1500);

fn epoch_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

struct Proc {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<String>,
    next_id: u64,
    iso: Option<Isolation>,
    started: Instant,
    component: String,
    hook: Option<Arc<CallHook>>,
    /// Call depth of the request being served (0 = from a user, API or rule).
    depth: u32,
    /// Active component invocation chain currently awaiting completion on this process.
    call_stack: Vec<String>,
}

impl Proc {
    fn request(&mut self, op: &str, fields: Value, timeout: Duration) -> Result<Value> {
        self.next_id += 1;
        let id = self.next_id;
        let mut msg = json!({"id": id, "op": op});
        if let (Some(m), Some(f)) = (msg.as_object_mut(), fields.as_object()) {
            for (k, v) in f {
                m.insert(k.clone(), v.clone());
            }
        }
        let mut line = serde_json::to_string(&msg)?;
        line.push('\n');
        if self.stdin.write_all(line.as_bytes()).and_then(|_| self.stdin.flush()).is_err() {
            return err(ErrorCode::Crashed, "component closed its input");
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(text) => {
                    let Ok(resp) = serde_json::from_str::<Value>(&text) else {
                        return err(ErrorCode::Internal, "component wrote a line that is not JSON");
                    };
                    if let Some(call) = resp.get("call") {
                        // The component asks the Core to run a capability for it.
                        let reply = self.serve_call(call.clone(), &resp);
                        let mut line = serde_json::to_string(&reply)?;
                        line.push('\n');
                        if self.stdin.write_all(line.as_bytes()).and_then(|_| self.stdin.flush()).is_err() {
                            return err(ErrorCode::Crashed, "component closed its input");
                        }
                        continue;
                    }
                    if resp.get("id").and_then(Value::as_u64) != Some(id) {
                        continue; // late answer to an earlier, timed-out request
                    }
                    if resp.get("ok") == Some(&Value::Bool(true)) {
                        return Ok(resp.get("result").cloned().unwrap_or(Value::Null));
                    }
                    let e = resp.get("error").cloned().unwrap_or(Value::Null);
                    let code = e.get("code").and_then(Value::as_str).unwrap_or("INTERNAL");
                    let message = e.get("message").and_then(Value::as_str).unwrap_or("component error");
                    return Err(CoreError::new(ErrorCode::from_wire(code), message));
                }
                Err(RecvTimeoutError::Timeout) => {
                    return err(ErrorCode::Timeout, format!("no answer to '{op}' within {} ms", timeout.as_millis()))
                }
                Err(RecvTimeoutError::Disconnected) => return err(ErrorCode::Crashed, "component exited"),
            }
        }
    }

    fn serve_call(&self, call: Value, req: &Value) -> Value {
        let cap = req.get("capability").and_then(Value::as_str).unwrap_or("");
        let input = req.get("input").cloned().unwrap_or(Value::Null);
        let res = match &self.hook {
            None => err(ErrorCode::NotReady, "this Core does not accept calls from components"),
            Some(_) if self.depth + 1 > MAX_CALL_DEPTH => err(ErrorCode::BadRequest, format!("calls nested deeper than {MAX_CALL_DEPTH}")),
            Some(h) => h(cap, &input, &self.component, self.depth + 1, &self.call_stack),
        };
        match res {
            Ok(v) => json!({"call": call, "ok": true, "result": v}),
            Err(e) => json!({"call": call, "ok": false, "error": e.to_json()}),
        }
    }

    fn kill(&mut self) {
        if let Some(iso) = &self.iso {
            iso.kill_tree();
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    fn stop(mut self) {
        let _ = self.request("shutdown", json!({}), SHUTDOWN_GRACE);
        let t0 = Instant::now();
        while t0.elapsed() < SHUTDOWN_GRACE {
            if let Ok(Some(_)) = self.child.try_wait() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.kill();
    }

    fn tree_rss_mb(&self) -> Option<f64> {
        self.iso.as_ref().and_then(|i| i.tree_rss_mb()).or_else(|| crate::osproc::tree_rss_mb(self.child.id()))
    }
}

#[derive(Default)]
struct SlotState {
    proc: Option<Proc>,
    loaded: bool,
    disabled: bool,
    consecutive_failures: u32,
    circuit_open_until: Option<Instant>,
    starts: u64,
    calls: u64,
    failures: u64,
    last_error: Option<String>,
}

struct Slot {
    id: String,
    version: String,
    dir: PathBuf,
    manifest: Manifest,
    state: Mutex<SlotState>,
    last_used: Mutex<Instant>,
    running: AtomicBool,
    loaded: AtomicBool,
    reserved_loaded: AtomicBool,
    disabled: AtomicBool,
    active_calls: AtomicU32,
    root_pid: AtomicU32,
    started_secs: AtomicU64,
    starts: AtomicU64,
    calls: AtomicU64,
    failures: AtomicU64,
}

struct CallGuard<'a>(&'a Slot);

impl<'a> CallGuard<'a> {
    fn enter(slot: &'a Slot) -> Self {
        slot.active_calls.fetch_add(1, Ordering::Relaxed);
        Self(slot)
    }
}

impl Drop for CallGuard<'_> {
    fn drop(&mut self) {
        self.0.active_calls.fetch_sub(1, Ordering::Relaxed);
    }
}

fn lifecycle_state(running: bool, loaded: bool, active: bool) -> &'static str {
    if !running {
        "installed"
    } else if active {
        "active"
    } else if loaded {
        "loaded"
    } else {
        "started_idle"
    }
}

/// Counting semaphore for the global concurrency limit.
struct Gate {
    free: Mutex<usize>,
    cv: Condvar,
}

struct Permit<'a>(&'a Gate);

impl Gate {
    fn acquire(&self) -> Permit<'_> {
        let mut free = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *free == 0 {
            free = self.cv.wait(free).unwrap_or_else(|e| e.into_inner());
        }
        *free -= 1;
        Permit(self)
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.cv.notify_one();
    }
}

/// Metadata returned with each call, for reporting and benchmarks.
#[derive(Debug, Clone)]
pub struct CallInfo {
    pub component: String,
    pub version: String,
    pub cold_start: bool,
    pub latency_ms: f64,
}

pub struct Supervisor {
    cfg: Config,
    hook: std::sync::OnceLock<Arc<CallHook>>,
    events: std::sync::OnceLock<mpsc::Sender<Value>>,
    slots: Mutex<HashMap<String, Arc<Slot>>>,
    gate: Gate,
    /// Serialises cold starts so budget checks and process starts are atomic together.
    admission: Mutex<()>,
    stop: AtomicBool,
    evictions: AtomicU64,
}

impl Supervisor {
    pub fn new(cfg: Config) -> Arc<Supervisor> {
        let n = cfg.max_concurrency.max(1);
        Arc::new(Supervisor {
            cfg,
            hook: std::sync::OnceLock::new(),
            events: std::sync::OnceLock::new(),
            slots: Mutex::new(HashMap::new()),
            gate: Gate { free: Mutex::new(n), cv: Condvar::new() },
            admission: Mutex::new(()),
            stop: AtomicBool::new(false),
            evictions: AtomicU64::new(0),
        })
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// Install the function that serves calls from components (set once by the Engine).
    pub fn set_call_hook(&self, hook: Arc<CallHook>) {
        let _ = self.hook.set(hook);
    }

    /// Where events emitted by components go (set once by the Engine).
    pub fn set_event_sink(&self, tx: mpsc::Sender<Value>) {
        let _ = self.events.set(tx);
    }

    /// Put an event on the bus from inside the Core.
    pub fn emit(&self, ev: Value) {
        if let Some(tx) = self.events.get() {
            let _ = tx.send(ev);
        }
    }

    /// Ids of running components.
    pub fn running(&self) -> Vec<String> {
        self.slot_list().iter().filter(|s| s.running.load(Ordering::Relaxed)).map(|s| s.id.clone()).collect()
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.slots
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(id)
            .is_some_and(|s| s.running.load(Ordering::Relaxed))
    }

    /// True if `id`'s circuit breaker is currently open or disabled (checked non-blocking).
    pub fn is_circuit_open(&self, id: &str) -> bool {
        // The map guard is held only for the lookup, and `try_lock` never waits, so this cannot
        // block behind a component's call or deadlock against the per-slot state locks.
        let slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        let Some(slot) = slots.get(id) else { return false };
        // Bound to a local so the state guard drops before the map guard it borrows from.
        let Ok(st) = slot.state.try_lock() else { return false };
        st.disabled || st.circuit_open_until.is_some_and(|u| Instant::now() < u)
    }

    /// Background thread: stop idle components and relieve memory pressure.
    pub fn start_sweeper(self: &Arc<Self>) {
        let me = Arc::clone(self);
        std::thread::Builder::new()
            .name("aurioun-sweeper".into())
            .spawn(move || {
                let interval = Duration::from_secs(me.cfg.sweep_interval_s.max(1));
                while !me.stop.load(Ordering::Relaxed) {
                    std::thread::sleep(interval);
                    me.sweep();
                }
            })
            .expect("spawn sweeper");
    }

    /// One sweep: idle soft-unloads / stops, then the free-RAM floor. Returns the ids stopped.
    pub fn sweep(&self) -> Vec<String> {
        let mut stopped = Vec::new();
        for slot in self.slot_list() {
            let idle = slot.manifest.health.idle_unload_s;
            let elapsed = slot.last_used.lock().unwrap_or_else(|e| e.into_inner()).elapsed().as_secs();
            if idle > 0 && !slot.manifest.persistent && slot.running.load(Ordering::Relaxed) && elapsed >= idle {
                if slot.loaded.load(Ordering::Relaxed) && self.try_unload_slot(&slot) {
                    continue;
                }
                if self.try_stop_slot(&slot) {
                    stopped.push(slot.id.clone());
                }
            }
        }
        while let Some((_, avail)) = hw::memory_mb() {
            if avail >= self.cfg.min_free_ram_mb {
                break;
            }
            match self.evict_lru(None) {
                Some(id) => stopped.push(id),
                None => break,
            }
        }
        stopped
    }

    fn slot_list(&self) -> Vec<Arc<Slot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect()
    }

    fn slot_for(&self, entry: &Entry) -> Result<Arc<Slot>> {
        let (Some(m), Some(version)) = (entry.manifest.clone(), entry.active.clone()) else {
            return err(ErrorCode::NotReady, format!("'{}' has no usable active version", entry.id));
        };
        let mut slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = slots.get(&entry.id) {
            if s.version == version {
                return Ok(Arc::clone(s));
            }
            // Active version changed: retire the old process before using the new one.
            let old = Arc::clone(s);
            drop(slots);
            self.stop_slot(&old);
            slots = self.slots.lock().unwrap_or_else(|e| e.into_inner());
        }
        let slot = Arc::new(Slot {
            id: entry.id.clone(),
            dir: entry.dir.join(&version),
            version,
            manifest: m,
            state: Mutex::new(SlotState::default()),
            last_used: Mutex::new(Instant::now()),
            running: AtomicBool::new(false),
            loaded: AtomicBool::new(false),
            reserved_loaded: AtomicBool::new(false),
            disabled: AtomicBool::new(false),
            active_calls: AtomicU32::new(0),
            root_pid: AtomicU32::new(0),
            started_secs: AtomicU64::new(0),
            starts: AtomicU64::new(0),
            calls: AtomicU64::new(0),
            failures: AtomicU64::new(0),
        });
        slots.insert(entry.id.clone(), Arc::clone(&slot));
        Ok(slot)
    }

    /// Memory a component needs when loaded. A `language-model` component's need depends
    /// on the model chosen for this machine (`models/active.json`), not on its manifest.
    fn need_mb(&self, m: &Manifest) -> f64 {
        if m.kind == "language-model" {
            if let Some(mb) = crate::models::active_ram_mb(&self.cfg.language_model) {
                return mb.max(m.memory.loaded_mb);
            }
        }
        m.memory.loaded_mb
    }

    fn slot_estimated_mb(&self, s: &Slot) -> f64 {
        if !s.running.load(Ordering::Relaxed) {
            0.0
        } else if s.loaded.load(Ordering::Relaxed) {
            self.need_mb(&s.manifest)
        } else {
            s.manifest.memory.idle_mb
        }
    }

    /// Memory held against `memory_budget_mb`. The language model is not counted: its size
    /// is bounded by `language_model.max_ram_mb` when it is chosen, and its admission checks
    /// free RAM instead (see `admit`).
    fn committed_mb(&self, except: &str) -> f64 {
        self.slot_list()
            .iter()
            .filter(|s| s.id != except && s.running.load(Ordering::Relaxed) && s.manifest.kind != "language-model")
            .map(|s| {
                if s.loaded.load(Ordering::Relaxed) || s.reserved_loaded.load(Ordering::Relaxed) {
                    s.manifest.memory.loaded_mb
                } else {
                    s.manifest.memory.idle_mb
                }
            })
            .sum()
    }

    fn has_evictable_running(&self, except: &str) -> bool {
        self.slot_list()
            .iter()
            .any(|s| s.id != except && s.running.load(Ordering::Relaxed) && s.manifest.kind != "language-model" && !s.manifest.persistent)
    }

    /// Stop the least recently used running component that is not busy (preferring already-unloaded `started_idle` slots first).
    fn evict_lru(&self, except: Option<&str>) -> Option<String> {
        let mut candidates: Vec<Arc<Slot>> = self
            .slot_list()
            .into_iter()
            .filter(|s| Some(s.id.as_str()) != except && s.running.load(Ordering::Relaxed) && !s.manifest.persistent)
            .collect();
        candidates.sort_by_key(|s| (s.loaded.load(Ordering::Relaxed), *s.last_used.lock().unwrap_or_else(|e| e.into_inner())));
        for s in candidates {
            if self.try_stop_slot(&s) {
                self.evictions.fetch_add(1, Ordering::Relaxed);
                return Some(s.id.clone());
            }
        }
        None
    }

    fn try_unload_slot(&self, slot: &Slot) -> bool {
        let Ok(mut st) = slot.state.try_lock() else { return false };
        if !st.loaded {
            return false;
        }
        let Some(p) = st.proc.as_mut() else { return false };
        let timeout = Duration::from_millis(slot.manifest.health.invoke_timeout_ms.min(SHUTDOWN_GRACE.as_millis() as u64));
        if p.request("unload", json!({}), timeout).is_ok() {
            st.loaded = false;
            slot.loaded.store(false, Ordering::Relaxed);
            slot.reserved_loaded.store(false, Ordering::Relaxed);
            if let Ok(mut lu) = slot.last_used.lock() {
                *lu = Instant::now();
            }
            true
        } else {
            false
        }
    }

    fn try_stop_slot(&self, slot: &Slot) -> bool {
        let Ok(mut st) = slot.state.try_lock() else { return false }; // busy: leave it
        match st.proc.take() {
            Some(p) => {
                p.stop();
                st.loaded = false;
                slot.loaded.store(false, Ordering::Relaxed);
                slot.reserved_loaded.store(false, Ordering::Relaxed);
                slot.running.store(false, Ordering::Relaxed);
                slot.root_pid.store(0, Ordering::Relaxed);
                slot.started_secs.store(0, Ordering::Relaxed);
                true
            }
            None => false,
        }
    }

    fn stop_slot(&self, slot: &Slot) {
        let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = st.proc.take() {
            p.stop();
        }
        st.loaded = false;
        st.disabled = false;
        st.circuit_open_until = None;
        slot.loaded.store(false, Ordering::Relaxed);
        slot.reserved_loaded.store(false, Ordering::Relaxed);
        slot.disabled.store(false, Ordering::Relaxed);
        slot.running.store(false, Ordering::Relaxed);
        slot.root_pid.store(0, Ordering::Relaxed);
        slot.started_secs.store(0, Ordering::Relaxed);
    }

    /// Make room for `slot` within the memory budget. Must be called with `admission` held,
    /// so two cold starts can never both see the same free space.
    fn admit(&self, slot: &Slot) -> Result<()> {
        let need = self.need_mb(&slot.manifest);
        let deadline = Instant::now() + Duration::from_millis(slot.manifest.health.startup_timeout_ms.max(1000));
        let budgeted = slot.manifest.kind != "language-model";
        while budgeted && self.committed_mb(&slot.id) + need > self.cfg.memory_budget_mb {
            if self.evict_lru(Some(&slot.id)).is_some() {
                continue;
            }
            // If no non-persistent component is running to evict (all remaining memory is
            // held by persistent components or `need > memory_budget_mb`), fail immediately.
            if !self.has_evictable_running(&slot.id) || Instant::now() >= deadline {
                return err(
                    ErrorCode::ResourceExhausted,
                    format!(
                        "starting '{}' needs {need} MB; {} MB of the {} MB budget is held",
                        slot.id,
                        self.committed_mb(&slot.id),
                        self.cfg.memory_budget_mb
                    ),
                );
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        if self.cfg.min_free_ram_mb > 0.0 {
            while let Some((_, avail)) = hw::memory_mb() {
                if avail >= self.cfg.min_free_ram_mb + need {
                    break;
                }
                if self.evict_lru(Some(&slot.id)).is_none() {
                    return err(
                        ErrorCode::ResourceExhausted,
                        format!(
                            "starting '{}' needs {need:.1} MB; only {avail:.1} MB RAM free (min_free_ram_mb {:.1} MB)",
                            slot.id, self.cfg.min_free_ram_mb
                        ),
                    );
                }
            }
        }
        Ok(())
    }

    fn spawn(&self, slot: &Slot) -> Result<Proc> {
        let m = &slot.manifest;
        let grant = crate::permissions::grant_for(&self.cfg, m)?;
        let exe = manifest::resolve_command(m, &slot.dir, &self.cfg)?;
        let logs = self.cfg.data_dir.join("logs");
        std::fs::create_dir_all(&logs)?;
        let log = std::fs::OpenOptions::new().create(true).append(true).open(logs.join(format!("{}.log", slot.id)))?;
        let mut cmd = Command::new(&exe);
        cmd.args(&m.entrypoint.args)
            .current_dir(&slot.dir)
            .envs(&m.entrypoint.env)
            .env_remove("AURIOUN_API_TOKEN")
            .env("AURIOUN_DATA_DIR", &self.cfg.data_dir)
            .env("AURIOUN_MODEL_STATE", crate::models::state_path(&self.cfg.language_model))
            .env("AURIOUN_PERMISSIONS", grant.to_string())
            .envs(self.cfg.runtimes.iter().map(|(k, v)| (format!("AURIOUN_RUNTIME_{}", k.to_uppercase()), v)))
            .env("PYTHONUTF8", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::from(log));
        crate::osproc::configure_command(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| CoreError::new(ErrorCode::NotReady, format!("cannot start {}: {e}", exe.display())))?;
        // Hard ceiling on committed memory. Generous on purpose: it exists to stop runaway
        // leaks, not to police normal use.
        let limit = (self.cfg.hard_memory_factor > 0.0).then(|| (self.need_mb(m) * self.cfg.hard_memory_factor).max(128.0));
        let iso = Isolation::attach(&child, limit).ok();
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();
        let events = self.events.get().cloned();
        let source = slot.id.clone();
        std::thread::Builder::new()
            .name(format!("acp-{}", slot.id))
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = String::new();
                loop {
                    line.clear();
                    match reader.read_line(&mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            let text = line.trim_end();
                            // Events are not answers: they go to the Core's event bus.
                            if let Ok(v) = serde_json::from_str::<Value>(text) {
                                if let Some(ev_val) = v.get("event").filter(|x| !x.is_null()) {
                                    if let Some(ev) = &events {
                                        let mut e = ev_val.clone();
                                        if let Some(obj) = e.as_object_mut() {
                                            obj.insert("source".to_string(), json!(source));
                                        }
                                        let _ = ev.send(e);
                                    }
                                    continue;
                                }
                            }
                            if tx.send(text.to_string()).is_err() {
                                break;
                            }
                        }
                    }
                }
            })?;
        let mut p = Proc {
            child,
            stdin,
            rx,
            next_id: 0,
            iso,
            started: Instant::now(),
            component: slot.id.clone(),
            hook: self.hook.get().cloned(),
            depth: 0,
            call_stack: Vec::new(),
        };
        let timeout = Duration::from_millis(m.health.startup_timeout_ms);
        match p.request("hello", json!({"protocol": crate::PROTOCOL_VERSION}), timeout) {
            Ok(h) => {
                let ok_id = h.get("component").and_then(Value::as_str) == Some(m.id.as_str())
                    && h.get("version").and_then(Value::as_str) == Some(m.version.as_str());
                let ok_proto = h.get("protocol").and_then(Value::as_u64) == Some(crate::PROTOCOL_VERSION);
                if !ok_id || !ok_proto {
                    p.kill();
                    return err(ErrorCode::Incompatible, format!("hello response {h} incompatible with {}@{} (protocol {})", m.id, m.version, crate::PROTOCOL_VERSION));
                }
                Ok(p)
            }
            Err(e) => {
                p.kill();
                Err(e)
            }
        }
    }

    /// Invoke `capability` on the active version of `entry`.
    pub fn invoke(&self, entry: &Entry, capability: &str, input: &Value, deadline_ms: Option<u64>) -> Result<(Value, CallInfo)> {
        self.invoke_with_stack(entry, capability, input, deadline_ms, 0, &[])
    }

    /// `depth` > 0: a call made by a component while it serves a request. It does not take
    /// a concurrency permit (its caller holds one), so nested calls cannot deadlock.
    pub fn invoke_at(&self, entry: &Entry, capability: &str, input: &Value, deadline_ms: Option<u64>, depth: u32) -> Result<(Value, CallInfo)> {
        self.invoke_with_stack(entry, capability, input, deadline_ms, depth, &[])
    }

    pub fn invoke_with_stack(&self, entry: &Entry, capability: &str, input: &Value, deadline_ms: Option<u64>, depth: u32, stack: &[String]) -> Result<(Value, CallInfo)> {
        if !entry.usable() {
            return err(ErrorCode::NotReady, format!("'{}' is not usable: {}", entry.id, entry.problems.join("; ")));
        }
        if stack.iter().any(|c| c == &entry.id) {
            return err(ErrorCode::BadRequest, format!("re-entrant call cycle involving '{}' (call stack: {})", entry.id, stack.join(" -> ")));
        }
        let slot = self.slot_for(entry)?;
        let _permit = (depth == 0).then(|| self.gate.acquire());
        let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.disabled {
            return err(ErrorCode::Unavailable, format!("'{}' is disabled after failing (errors.on_crash = disable)", slot.id));
        }
        if let Some(until) = st.circuit_open_until {
            if Instant::now() < until {
                return err(ErrorCode::Unavailable, format!("'{}' failed repeatedly; retrying after cool-down", slot.id));
            }
            st.circuit_open_until = None; // half-open: allow one attempt
        }
        let t0 = Instant::now();
        let mut cold = false;
        if st.proc.is_none() || !st.loaded {
            drop(st); // never wait for admission while holding this component's lock
            let admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            self.admit(&slot)?;
            st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            slot.reserved_loaded.store(true, Ordering::Relaxed);
            if st.proc.is_none() {
                cold = true;
                st.starts += 1;
                slot.starts.fetch_add(1, Ordering::Relaxed);
                match self.spawn(&slot) {
                    Ok(p) => {
                        slot.root_pid.store(p.child.id(), Ordering::Relaxed);
                        slot.started_secs.store(epoch_secs(), Ordering::Relaxed);
                        slot.running.store(true, Ordering::Relaxed); // counted before admission is released
                        st.proc = Some(p);
                    }
                    Err(e) => {
                        slot.reserved_loaded.store(false, Ordering::Relaxed);
                        return Err(self.record_failure(&slot, &mut st, e));
                    }
                }
            }
            drop(admission);
        }
        let timeout = Duration::from_millis(deadline_ms.unwrap_or(slot.manifest.health.invoke_timeout_ms).min(slot.manifest.health.invoke_timeout_ms));
        st.calls += 1;
        slot.calls.fetch_add(1, Ordering::Relaxed);
        let mut next_stack = stack.to_vec();
        next_stack.push(slot.id.clone());
        let _active = CallGuard::enter(&slot);
        let proc = st.proc.as_mut().expect("process present");
        proc.depth = depth;
        proc.call_stack = next_stack;
        let result = proc.request("invoke", json!({"capability": capability, "input": input, "deadline_ms": timeout.as_millis() as u64}), timeout);
        drop(_active);
        if let Some(p) = st.proc.as_mut() {
            p.depth = 0;
            p.call_stack.clear();
        }
        if let Ok(mut lu) = slot.last_used.lock() {
            *lu = Instant::now();
        }
        match result {
            Ok(v) => {
                st.consecutive_failures = 0;
                st.loaded = true;
                slot.loaded.store(true, Ordering::Relaxed);
                Ok((v, CallInfo { component: slot.id.clone(), version: slot.version.clone(), cold_start: cold, latency_ms: t0.elapsed().as_secs_f64() * 1000.0 }))
            }
            Err(e) if matches!(e.code, ErrorCode::Timeout | ErrorCode::Crashed | ErrorCode::Internal) => {
                if matches!(e.code, ErrorCode::Timeout | ErrorCode::Crashed) {
                    if let Some(mut p) = st.proc.take() {
                        p.kill();
                    }
                    st.loaded = false;
                    slot.loaded.store(false, Ordering::Relaxed);
                    slot.reserved_loaded.store(false, Ordering::Relaxed);
                    slot.running.store(false, Ordering::Relaxed);
                    slot.root_pid.store(0, Ordering::Relaxed);
                    slot.started_secs.store(0, Ordering::Relaxed);
                }
                Err(self.record_failure(&slot, &mut st, e))
            }
            Err(e) => Err(e), // a correct refusal (bad input etc.) is not a component failure
        }
    }

    fn record_failure(&self, slot: &Slot, st: &mut SlotState, e: CoreError) -> CoreError {
        st.failures += 1;
        slot.failures.fetch_add(1, Ordering::Relaxed);
        st.consecutive_failures += 1;
        st.last_error = Some(e.to_string());
        if slot.manifest.errors.on_crash == "disable" {
            st.disabled = true;
            slot.disabled.store(true, Ordering::Relaxed);
            st.circuit_open_until = Some(Instant::now() + CIRCUIT_COOLDOWN);
        } else if st.consecutive_failures > slot.manifest.errors.max_restarts {
            st.circuit_open_until = Some(Instant::now() + CIRCUIT_COOLDOWN);
        }
        e
    }

    /// Soft unload: ask a running component to release its loaded model / watchers while keeping the process warm (`started_idle`).
    pub fn soft_unload(&self, id: &str) -> Result<bool> {
        let slot = self.slots.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
        let Some(slot) = slot else { return Ok(false); };
        let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(p) = st.proc.as_mut() else { return Ok(false); };
        let timeout = Duration::from_millis(slot.manifest.health.invoke_timeout_ms.min(5000));
        match p.request("unload", json!({}), timeout) {
            Ok(_) => {
                st.loaded = false;
                slot.loaded.store(false, Ordering::Relaxed);
                slot.reserved_loaded.store(false, Ordering::Relaxed);
                Ok(true)
            }
            Err(e) => Err(e),
        }
    }

    /// Explicit stop (management API "unload").
    pub fn stop(&self, id: &str) -> bool {
        let slot = self.slots.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned();
        match slot {
            Some(s) => {
                let was = s.running.load(Ordering::Relaxed);
                self.stop_slot(&s);
                was
            }
            None => false,
        }
    }

    /// Start a component and load its model without invoking it.
    pub fn preload(&self, entry: &Entry) -> Result<Value> {
        if !entry.usable() {
            return err(ErrorCode::NotReady, format!("'{}' is not usable: {}", entry.id, entry.problems.join("; ")));
        }
        let slot = self.slot_for(entry)?;
        let _permit = self.gate.acquire();
        let mut st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.disabled {
            return err(ErrorCode::Unavailable, format!("'{}' is disabled after failing (errors.on_crash = disable)", slot.id));
        }
        if let Some(until) = st.circuit_open_until {
            if Instant::now() < until {
                return err(ErrorCode::Unavailable, format!("'{}' failed repeatedly; retrying after cool-down", slot.id));
            }
            st.circuit_open_until = None;
        }
        let mut spawned_fresh = false;
        if st.proc.is_none() || !st.loaded {
            drop(st);
            let admission = self.admission.lock().unwrap_or_else(|e| e.into_inner());
            self.admit(&slot)?;
            st = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            slot.reserved_loaded.store(true, Ordering::Relaxed);
            if st.proc.is_none() {
                spawned_fresh = true;
                st.starts += 1;
                slot.starts.fetch_add(1, Ordering::Relaxed);
                match self.spawn(&slot) {
                    Ok(p) => {
                        slot.root_pid.store(p.child.id(), Ordering::Relaxed);
                        slot.started_secs.store(epoch_secs(), Ordering::Relaxed);
                        slot.running.store(true, Ordering::Relaxed);
                        st.proc = Some(p);
                    }
                    Err(e) => {
                        slot.reserved_loaded.store(false, Ordering::Relaxed);
                        return Err(self.record_failure(&slot, &mut st, e));
                    }
                }
            }
            drop(admission);
        }
        let timeout = Duration::from_millis(slot.manifest.health.invoke_timeout_ms);
        let _active = CallGuard::enter(&slot);
        let res = st.proc.as_mut().expect("process present").request("load", json!({}), timeout);
        drop(_active);
        if let Ok(mut lu) = slot.last_used.lock() {
            *lu = Instant::now();
        }
        match res {
            Ok(r) => {
                st.consecutive_failures = 0;
                st.loaded = true;
                slot.loaded.store(true, Ordering::Relaxed);
                Ok(r)
            }
            Err(e) => {
                if spawned_fresh || matches!(e.code, ErrorCode::Timeout | ErrorCode::Crashed | ErrorCode::Internal) {
                    if let Some(mut p) = st.proc.take() {
                        p.kill();
                    }
                    st.loaded = false;
                    slot.loaded.store(false, Ordering::Relaxed);
                    slot.reserved_loaded.store(false, Ordering::Relaxed);
                    slot.running.store(false, Ordering::Relaxed);
                    slot.root_pid.store(0, Ordering::Relaxed);
                    slot.started_secs.store(0, Ordering::Relaxed);
                    return Err(self.record_failure(&slot, &mut st, e));
                }
                Err(e)
            }
        }
    }

    pub fn stop_all(&self) {
        self.stop.store(true, Ordering::Relaxed);
        for s in self.slot_list() {
            self.stop_slot(&s);
        }
    }

    /// Live status of every component the supervisor has seen, with whole-tree memory.
    /// Never blocks on a component currently serving an invocation (uses `try_lock` + atomics).
    pub fn status(&self) -> Value {
        let mut out = Vec::new();
        let mut total = 0.0;
        for s in self.slot_list() {
            let (running, loaded, busy, disabled, rss, peak, uptime, starts, calls, failures, last_error, circuit) = match s.state.try_lock() {
                Ok(st) => {
                    let run = st.proc.is_some();
                    (
                        run,
                        run && st.loaded,
                        s.active_calls.load(Ordering::Relaxed) > 0,
                        st.disabled,
                        st.proc.as_ref().and_then(|p| p.tree_rss_mb()),
                        st.proc.as_ref().and_then(|p| p.iso.as_ref().and_then(|i| i.peak_mb())),
                        st.proc.as_ref().map(|p| p.started.elapsed().as_secs()),
                        st.starts,
                        st.calls,
                        st.failures,
                        st.last_error.clone(),
                        st.disabled || st.circuit_open_until.is_some_and(|u| Instant::now() < u),
                    )
                }
                Err(std::sync::TryLockError::WouldBlock) => {
                    let run = s.running.load(Ordering::Relaxed);
                    let pid = s.root_pid.load(Ordering::Relaxed);
                    let started = s.started_secs.load(Ordering::Relaxed);
                    let dis = s.disabled.load(Ordering::Relaxed);
                    (
                        run,
                        run && s.loaded.load(Ordering::Relaxed),
                        true,
                        dis,
                        (run && pid > 0).then(|| crate::osproc::tree_rss_mb(pid)).flatten(),
                        None,
                        (run && started > 0).then(|| epoch_secs().saturating_sub(started)),
                        s.starts.load(Ordering::Relaxed),
                        s.calls.load(Ordering::Relaxed),
                        s.failures.load(Ordering::Relaxed),
                        None,
                        dis,
                    )
                }
                Err(std::sync::TryLockError::Poisoned(_)) => (false, false, false, false, None, None, None, 0, 0, 0, Some("state poisoned".into()), true),
            };
            total += rss.unwrap_or(0.0);
            let est = self.slot_estimated_mb(&s);
            out.push(json!({
                "id": s.id,
                "version": s.version,
                "lifecycle": lifecycle_state(running, loaded, busy),
                "running": running,
                "loaded": loaded,
                "busy": busy,
                "disabled": disabled,
                "estimated_mb": (est * 10.0).round() / 10.0,
                "tree_rss_mb": rss.map(|r| (r * 10.0).round() / 10.0),
                "peak_commit_mb": peak.map(|r| (r * 10.0).round() / 10.0),
                "uptime_s": uptime,
                "starts": starts,
                "calls": calls,
                "failures": failures,
                "last_error": last_error,
                "circuit_open": circuit,
                "idle_s": s.last_used.try_lock().map(|t| t.elapsed().as_secs()).unwrap_or(0),
            }));
        }
        let core = hw::self_rss_mb().unwrap_or(0.0);
        json!({
            "core_rss_mb": (core * 10.0).round() / 10.0,
            "components_rss_mb": (total * 10.0).round() / 10.0,
            "total_rss_mb": ((core + total) * 10.0).round() / 10.0,
            "memory_budget_mb": self.cfg.memory_budget_mb,
            "committed_mb": self.committed_mb(""),
            "max_concurrency": self.cfg.max_concurrency,
            "evictions": self.evictions.load(Ordering::Relaxed),
            "components": out,
        })
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop_all();
    }
}
