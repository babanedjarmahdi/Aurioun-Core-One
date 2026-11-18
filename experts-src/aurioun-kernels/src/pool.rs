//! A small persistent thread pool for splitting one computation into chunks (standard
//! library only).
//!
//! An encoder sentence is ~80 parallel sections of 0.05-1 ms each, so starting threads per
//! section, or depending on the OS to wake sleeping ones in time, would cost as much as the
//! work. Two rules keep latency bounded:
//!
//! - chunks are claimed dynamically: the calling thread starts at once and every thread takes
//!   the next unclaimed chunk, so a worker that wakes late (or is pre-empted by another
//!   Expert on a 2-core laptop) only does less of the work instead of holding everyone up;
//! - workers spin briefly after each section, ready for the next one, and then sleep (an idle
//!   Expert uses no CPU).

use std::cell::UnsafeCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How long a worker keeps spinning for new work before it sleeps.
const SPIN: Duration = Duration::from_micros(300);

type Job = *const (dyn Fn(usize) + Sync);

struct Shared {
    generation: AtomicU64,
    job: UnsafeCell<Option<Job>>,
    chunks: AtomicUsize,  // chunks in the current section
    next: AtomicUsize,    // next unclaimed chunk
    finished: AtomicUsize, // chunks done
    active: AtomicUsize,  // workers inside the current section
    closed: AtomicBool,   // the section is over: workers must not start it any more
    panicked: AtomicBool,
    shutdown: AtomicBool,
    lock: Mutex<()>,
    wake: Condvar,
}

// SAFETY: `job` is written by `run` only while no worker is inside a section (`active == 0`
// after `closed` was set), and read by a worker only after it registered in `active` and saw
// `closed == false` (SeqCst on both sides, so `run` either sees the worker or the worker
// sees `closed`).
unsafe impl Sync for Shared {}
unsafe impl Send for Shared {}

pub struct Pool {
    shared: Arc<Shared>,
    handles: Vec<JoinHandle<()>>,
    run_lock: Mutex<()>,
}

impl Pool {
    /// A pool of `threads` threads: the calling thread plus `threads - 1` workers.
    pub fn new(threads: usize) -> Pool {
        let threads = threads.max(1);
        let shared = Arc::new(Shared {
            generation: AtomicU64::new(0),
            job: UnsafeCell::new(None),
            chunks: AtomicUsize::new(0),
            next: AtomicUsize::new(0),
            finished: AtomicUsize::new(0),
            active: AtomicUsize::new(0),
            closed: AtomicBool::new(true),
            panicked: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            lock: Mutex::new(()),
            wake: Condvar::new(),
        });
        let handles = (1..threads)
            .map(|i| {
                let s = Arc::clone(&shared);
                std::thread::Builder::new().name(format!("aurioun-worker-{i}")).spawn(move || worker(s)).expect("spawn worker")
            })
            .collect();
        Pool { shared, handles, run_lock: Mutex::new(()) }
    }

    /// Threads from `AURIOUN_THREADS`, else the logical CPU count capped at 4 (more threads
    /// gain little on one sentence and would compete with the other Experts).
    pub fn default_threads() -> usize {
        std::env::var("AURIOUN_THREADS")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&n| n >= 1)
            .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(4))
    }

    pub fn threads(&self) -> usize {
        self.handles.len() + 1
    }

    /// Call `f(chunk)` for every chunk in `0..chunks`, spread over the pool's threads, and
    /// return when all have finished. Panics if any chunk panicked.
    pub fn run(&self, chunks: usize, f: &(dyn Fn(usize) + Sync)) {
        if self.handles.is_empty() || chunks <= 1 {
            return (0..chunks).for_each(f);
        }
        let _one_at_a_time = self.run_lock.lock().unwrap_or_else(|e| e.into_inner());
        let s = &*self.shared;
        // SAFETY: lifetime erased; no worker uses `f` after this function returns (see
        // `Shared`): the section is closed and `active` drained before returning.
        let job: Job = unsafe { std::mem::transmute::<&(dyn Fn(usize) + Sync), &'static (dyn Fn(usize) + Sync)>(f) };
        unsafe { *s.job.get() = Some(job) };
        s.chunks.store(chunks, Relaxed);
        s.next.store(0, Relaxed);
        s.finished.store(0, Relaxed);
        s.closed.store(false, SeqCst);
        {
            let _g = s.lock.lock().unwrap_or_else(|e| e.into_inner());
            s.generation.fetch_add(1, SeqCst);
            s.wake.notify_all();
        }
        let mine = catch_unwind(AssertUnwindSafe(|| claim(s, f)));
        while s.finished.load(Acquire) < chunks {
            std::hint::spin_loop();
        }
        s.closed.store(true, SeqCst);
        while s.active.load(SeqCst) != 0 {
            std::hint::spin_loop();
        }
        unsafe { *s.job.get() = None };
        if mine.is_err() || s.panicked.swap(false, Relaxed) {
            panic!("a pool task panicked");
        }
    }
}

/// Take and run chunks until none are left.
fn claim(s: &Shared, f: &(dyn Fn(usize) + Sync)) {
    let n = s.chunks.load(Relaxed);
    loop {
        let i = s.next.fetch_add(1, Relaxed);
        if i >= n {
            return;
        }
        let r = catch_unwind(AssertUnwindSafe(|| f(i)));
        if r.is_err() {
            s.panicked.store(true, Relaxed);
        }
        s.finished.fetch_add(1, Release);
    }
}

fn worker(s: Arc<Shared>) {
    let mut seen = 0u64;
    loop {
        // wait for a new section: spin first, then sleep
        let start = Instant::now();
        let mut n = 0u32;
        loop {
            if s.shutdown.load(Relaxed) {
                return;
            }
            let g = s.generation.load(SeqCst);
            if g != seen {
                seen = g;
                break;
            }
            n = n.wrapping_add(1);
            if n % 64 != 0 || start.elapsed() < SPIN {
                std::hint::spin_loop();
                continue;
            }
            // `run` and `drop` change the generation / shutdown flag with the lock held and
            // then notify, so checking under the lock cannot miss a wake-up: sleep untimed.
            let guard = s.lock.lock().unwrap_or_else(|e| e.into_inner());
            if s.generation.load(SeqCst) == seen && !s.shutdown.load(Relaxed) {
                drop(s.wake.wait(guard));
            }
        }
        s.active.fetch_add(1, SeqCst);
        if !s.closed.load(SeqCst) {
            // SAFETY: registered in `active` and the section is open: `job` stays valid until
            // this worker leaves (see `Shared`).
            if let Some(job) = unsafe { *s.job.get() } {
                claim(&s, unsafe { &*job });
            }
        }
        s.active.fetch_sub(1, SeqCst);
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        {
            let _g = self.shared.lock.lock().unwrap_or_else(|e| e.into_inner());
            self.shared.shutdown.store(true, Relaxed);
            self.shared.wake.notify_all();
        }
        for h in self.handles.drain(..) {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_chunk_runs_exactly_once() {
        let pool = Pool::new(4);
        for chunks in [0, 1, 2, 3, 4, 5, 12, 97] {
            for _ in 0..200 {
                let hits: Vec<AtomicUsize> = (0..chunks).map(|_| AtomicUsize::new(0)).collect();
                pool.run(chunks, &|c| {
                    hits[c].fetch_add(1, Relaxed);
                });
                assert!(hits.iter().all(|h| h.load(Relaxed) == 1), "chunks={chunks}");
            }
        }
    }

    #[test]
    fn sleeping_workers_wake_up_and_late_workers_are_harmless() {
        let pool = Pool::new(3);
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(2)); // past the spin window
            let n = AtomicUsize::new(0);
            pool.run(9, &|_| {
                n.fetch_add(1, Relaxed);
            });
            assert_eq!(n.load(Relaxed), 9);
        }
    }

    #[test]
    fn a_slow_worker_does_not_hold_the_others() {
        // one chunk is slow; the other 15 are taken by whoever is free
        let pool = Pool::new(4);
        let n = AtomicUsize::new(0);
        pool.run(16, &|c| {
            if c == 0 {
                std::thread::sleep(Duration::from_millis(5));
            }
            n.fetch_add(1, Relaxed);
        });
        assert_eq!(n.load(Relaxed), 16);
    }

    #[test]
    fn a_panicking_chunk_is_reported_and_the_pool_survives() {
        let pool = Pool::new(2);
        let r = catch_unwind(AssertUnwindSafe(|| pool.run(8, &|c| assert!(c != 5, "boom"))));
        assert!(r.is_err());
        let n = AtomicUsize::new(0);
        pool.run(8, &|_| {
            n.fetch_add(1, Relaxed);
        });
        assert_eq!(n.load(Relaxed), 8);
    }

    #[test]
    fn single_thread_pool_runs_inline() {
        let pool = Pool::new(1);
        let n = AtomicUsize::new(0);
        pool.run(5, &|_| {
            n.fetch_add(1, Relaxed);
        });
        assert_eq!(n.load(Relaxed), 5);
    }
}
