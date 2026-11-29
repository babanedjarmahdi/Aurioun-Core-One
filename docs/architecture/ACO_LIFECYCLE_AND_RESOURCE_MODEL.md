# ACO Lifecycle & Resource Management Model

**Modules:** [`core/src/supervisor.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/supervisor.rs), [`core/src/osproc.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/osproc.rs), [`core/src/engine.rs`](file:///e:/New%20folder%20(3)/TRF%20Project/Aurioun Core One/core/src/engine.rs), watcher/poller components (`fs`, `web`, `db`, `telegram-pc`)

---

## 1. Per-Slot Lifecycle State Machine

```mermaid
stateDiagram-v2
    [*] --> installed
    installed --> loaded : preload() or cold invoke()
    loaded --> active : request running (CallGuard active_calls > 0)
    active --> loaded : invoke finishes
    loaded --> started_idle : soft_unload() / idle sweep ACP unload
    started_idle --> loaded : preload() or warm invoke() (re-runs admit)
    started_idle --> installed : stop() / LRU eviction / second idle sweep
    active --> installed : timeout / crash (kill_tree + record_failure)
```

- **State Exposure (`Supervisor::status()`):** Reports `lifecycle` (`"installed"`, `"started_idle"`, `"loaded"`, `"active"`), `running`, `loaded`, `busy`, `disabled`, `estimated_mb` (`idle_mb` when `started_idle`, `loaded_mb` / `need_mb` when `loaded`), live `tree_rss_mb`, and `circuit_open`.
- **Graceful Two-Stage Idle Sweep (`sweep()`):** Non-persistent slots idle `>= idle_unload_s` first receive ACP `unload` (releasing heavy model buffers/threads while staying warm at `idle_mb`), and if idle for a second `idle_unload_s` cycle (or selected under LRU pressure) receive `shutdown` + `kill_tree`.
- **Cancellable Watcher/Poller Threads:** `fs-tool`, `web-tool`, `db-tool`, and `telegram-pc` hold `WatcherThread`/`PollerThread` (`Arc<AtomicBool>` stop flag + `Option<JoinHandle<()>>` joined in `Component::unload` and `Drop`) using interruptible <=`100 ms` sleep slices cleanly within `SHUTDOWN_GRACE`.

---

## 2. Admission, Concurrency & Reliability Fixes

- **Atomic Budget Accounting (`reserved_loaded`):** `admit()` counts a spawned/reloading slot's `loaded_mb` via `reserved_loaded` before releasing `self.admission`, preventing concurrent cold starts from overshooting `memory_budget_mb`.
- **Fast Exhaustion & RAM Floor:** When `committed_mb + need > memory_budget_mb` and `has_evictable_running` is `false` (all remaining memory held by `persistent` slots or `need > budget`), `admit()` returns `RESOURCE_EXHAUSTED` immediately instead of busy-waiting until `startup_timeout_ms`. Enforces `min_free_ram_mb + need` when eviction cannot free sufficient physical RAM.
- **Deadlock Freedom:**
  - `invoke_with_stack` propagates full call `stack` across `core.ask` and `Core::call`, rejecting cycles (`A -> B -> A`) immediately.
  - Nested calls (`depth > 0`) reuse caller concurrency without re-acquiring `Gate`.
  - `Supervisor::status()` uses `state.try_lock()` + Slot atomics, eliminating `/status` self-deadlock on busy components (`telegram-pc`).
- **Lifecycle Correctness:** `preload()` checks usability, `Gate`, circuit/`disabled`, and cleans up `st.proc` + records failure on `load` error; `errors.on_crash == "disable"` sets persistent `disabled` state; `Engine::diagnose()` preserves already-running persistent components; `start_persistent()` skips components lacking permission grants (`skipped: true`) without tripping crash failure counters. Mutex waits recover poisoned guards instead of panicking.
- **OS Isolation (`osproc.rs`):** Windows Job Objects (`KILL_ON_JOB_CLOSE`, `DIE_ON_UNHANDLED_EXCEPTION`, hard memory limit); Unix `process_group(0)` + negative-PID `kill -TERM`/`kill -KILL` + `/proc` descendant tree RSS (POSIX path unverified at runtime on Linux/macOS host).
