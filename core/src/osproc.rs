//! OS process control for component isolation.
//!
//! Windows: every component runs in a Job Object with KILL_ON_JOB_CLOSE (stopping a
//! component kills its whole tree, including interpreter launchers that spawn the real
//! interpreter as a grandchild), DIE_ON_UNHANDLED_EXCEPTION (a crash never blocks on an
//! error dialog) and an optional hard memory ceiling. Memory is measured over the whole
//! process tree.
//! Unix: children are placed in their own process group via `process_group(0)` so
//! termination kills the whole process group cleanly without external C crates, and
//! `/proc` descendant RSS is summed where available.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    type Handle = isize;

    #[repr(C)]
    struct BasicLimit {
        per_process_user_time: i64,
        per_job_user_time: i64,
        limit_flags: u32,
        min_ws: usize,
        max_ws: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    struct IoCounters {
        v: [u64; 6],
    }

    #[repr(C)]
    struct ExtendedLimit {
        basic: BasicLimit,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory: usize,
        peak_job_memory: usize,
    }

    #[repr(C)]
    struct ProcessEntry {
        size: u32,
        usage: u32,
        pid: u32,
        heap_id: usize,
        module_id: u32,
        threads: u32,
        parent_pid: u32,
        pri_base: i32,
        flags: u32,
        exe: [u16; 260],
    }

    #[repr(C)]
    struct MemCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set: usize,
        working_set: usize,
        rest: [usize; 6],
    }

    const EXTENDED_LIMIT_CLASS: i32 = 9;
    const KILL_ON_CLOSE: u32 = 0x2000;
    const DIE_ON_UNHANDLED: u32 = 0x400;
    const JOB_MEMORY: u32 = 0x200;
    const SNAP_PROCESS: u32 = 0x2;
    const QUERY_LIMITED: u32 = 0x1000;
    const VM_READ: u32 = 0x0010;
    const TERMINATE: u32 = 0x0001;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateJobObjectW(attrs: *mut c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *mut c_void, len: u32) -> i32;
        fn QueryInformationJobObject(job: Handle, class: i32, info: *mut c_void, len: u32, ret: *mut u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn TerminateJobObject(job: Handle, code: u32) -> i32;
        fn CloseHandle(h: Handle) -> i32;
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Process32FirstW(snap: Handle, entry: *mut ProcessEntry) -> i32;
        fn Process32NextW(snap: Handle, entry: *mut ProcessEntry) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn TerminateProcess(h: Handle, code: u32) -> i32;
        fn K32GetProcessMemoryInfo(h: Handle, c: *mut MemCounters, cb: u32) -> i32;
    }

    /// Job object owning one component's process tree.
    pub struct Isolation {
        job: Handle,
        root_pid: u32,
    }

    pub fn configure_command(cmd: &mut std::process::Command) {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }

    // SAFETY: the job handle is an owned kernel handle; Windows handles are usable from any thread.
    unsafe impl Send for Isolation {}
    unsafe impl Sync for Isolation {}

    fn zeroed_limit() -> ExtendedLimit {
        // SAFETY: plain-old-data struct of integers.
        unsafe { std::mem::zeroed() }
    }

    impl Isolation {
        pub fn attach(child: &Child, memory_limit_mb: Option<f64>) -> std::io::Result<Isolation> {
            // SAFETY: FFI calls with valid arguments; every handle we open is closed in Drop.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null_mut(), std::ptr::null());
                if job == 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let mut info = zeroed_limit();
                info.basic.limit_flags = KILL_ON_CLOSE | DIE_ON_UNHANDLED;
                if let Some(mb) = memory_limit_mb {
                    info.basic.limit_flags |= JOB_MEMORY;
                    info.job_memory_limit = (mb * 1048576.0) as usize;
                }
                let ok = SetInformationJobObject(
                    job,
                    EXTENDED_LIMIT_CLASS,
                    &mut info as *mut _ as *mut c_void,
                    std::mem::size_of::<ExtendedLimit>() as u32,
                );
                if ok == 0 {
                    let e = std::io::Error::last_os_error();
                    CloseHandle(job);
                    return Err(e);
                }
                if AssignProcessToJobObject(job, child.as_raw_handle() as Handle) == 0 {
                    let e = std::io::Error::last_os_error();
                    CloseHandle(job);
                    return Err(e);
                }
                Ok(Isolation { job, root_pid: child.id() })
            }
        }

        /// Kill every process in the tree (job members plus any descendant that escaped).
        pub fn kill_tree(&self) {
            let pids = descendants(self.root_pid);
            // SAFETY: valid job handle; TerminateProcess on handles we just opened and close.
            unsafe {
                TerminateJobObject(self.job, 1);
                for pid in pids {
                    let h = OpenProcess(TERMINATE, 0, pid);
                    if h != 0 {
                        TerminateProcess(h, 1);
                        CloseHandle(h);
                    }
                }
            }
        }

        /// Peak committed memory of the whole job, in MB.
        pub fn peak_mb(&self) -> Option<f64> {
            let mut info = zeroed_limit();
            let mut ret = 0u32;
            // SAFETY: correctly sized output buffer.
            let ok = unsafe {
                QueryInformationJobObject(
                    self.job,
                    EXTENDED_LIMIT_CLASS,
                    &mut info as *mut _ as *mut c_void,
                    std::mem::size_of::<ExtendedLimit>() as u32,
                    &mut ret,
                )
            };
            (ok != 0).then(|| info.peak_job_memory as f64 / 1048576.0)
        }

        pub fn tree_rss_mb(&self) -> Option<f64> {
            tree_rss_mb(self.root_pid)
        }
    }

    impl Drop for Isolation {
        fn drop(&mut self) {
            // SAFETY: we own the handle; closing it kills remaining members (KILL_ON_CLOSE).
            unsafe {
                CloseHandle(self.job);
            }
        }
    }

    fn snapshot() -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        // SAFETY: standard Toolhelp32 enumeration with a correctly sized entry.
        unsafe {
            let snap = CreateToolhelp32Snapshot(SNAP_PROCESS, 0);
            if snap == -1 || snap == 0 {
                return out;
            }
            let mut e: ProcessEntry = std::mem::zeroed();
            e.size = std::mem::size_of::<ProcessEntry>() as u32;
            if Process32FirstW(snap, &mut e) != 0 {
                loop {
                    out.push((e.pid, e.parent_pid));
                    if Process32NextW(snap, &mut e) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snap);
        }
        out
    }

    /// `root` and all its descendants.
    pub fn descendants(root: u32) -> Vec<u32> {
        let procs = snapshot();
        let mut tree = vec![root];
        let mut i = 0;
        while i < tree.len() {
            let parent = tree[i];
            for &(pid, ppid) in &procs {
                if ppid == parent && pid != parent && !tree.contains(&pid) {
                    tree.push(pid);
                }
            }
            i += 1;
        }
        if !procs.iter().any(|&(p, _)| p == root) {
            tree.remove(0);
        }
        tree
    }

    pub fn pid_rss_mb(pid: u32) -> Option<f64> {
        // SAFETY: handle opened and closed here; sized counters struct.
        unsafe {
            let h = OpenProcess(QUERY_LIMITED | VM_READ, 0, pid);
            if h == 0 {
                return None;
            }
            let mut c: MemCounters = std::mem::zeroed();
            c.cb = std::mem::size_of::<MemCounters>() as u32;
            let ok = K32GetProcessMemoryInfo(h, &mut c, c.cb);
            CloseHandle(h);
            (ok != 0).then(|| c.working_set as f64 / 1048576.0)
        }
    }

    pub fn tree_rss_mb(root: u32) -> Option<f64> {
        let pids = descendants(root);
        if pids.is_empty() {
            return None;
        }
        Some(pids.iter().filter_map(|&p| pid_rss_mb(p)).sum())
    }
}

#[cfg(not(windows))]
mod imp {
    use std::process::{Child, Command};

    pub struct Isolation {
        root_pid: u32,
    }

    #[cfg(unix)]
    pub fn configure_command(cmd: &mut Command) {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    #[cfg(not(unix))]
    pub fn configure_command(_cmd: &mut Command) {}

    impl Isolation {
        pub fn attach(child: &Child, _memory_limit_mb: Option<f64>) -> std::io::Result<Isolation> {
            Ok(Isolation { root_pid: child.id() })
        }
        pub fn kill_tree(&self) {
            if self.root_pid == 0 {
                return;
            }
            // Negative pid targets the entire process group created via `process_group(0)`.
            let pgid = format!("-{}", self.root_pid);
            let _ = Command::new("kill").args(["-TERM", &pgid]).status();
            std::thread::sleep(std::time::Duration::from_millis(50));
            let _ = Command::new("kill").args(["-KILL", &pgid]).status();
            let _ = Command::new("kill").args(["-9", &self.root_pid.to_string()]).status();
        }
        pub fn peak_mb(&self) -> Option<f64> {
            None
        }
        pub fn tree_rss_mb(&self) -> Option<f64> {
            tree_rss_mb(self.root_pid)
        }
    }

    pub fn descendants(root: u32) -> Vec<u32> {
        let mut pairs = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(Ok(pid)) = name.to_str().map(str::parse::<u32>) else { continue };
                let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
                // `/proc/<pid>/stat`: pid (comm with spaces) state ppid ...
                if let Some(rparen) = stat.rfind(')') {
                    let mut fields = stat[rparen + 1..].split_whitespace();
                    let _state = fields.next();
                    if let Some(Ok(ppid)) = fields.next().map(str::parse::<u32>) {
                        pairs.push((pid, ppid));
                    }
                }
            }
        }
        let mut seen = vec![root];
        let mut i = 0;
        while i < seen.len() {
            let cur = seen[i];
            i += 1;
            for &(pid, ppid) in &pairs {
                if ppid == cur && !seen.contains(&pid) {
                    seen.push(pid);
                }
            }
        }
        seen
    }

    pub fn pid_rss_mb(pid: u32) -> Option<f64> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        text.lines()
            .find(|l| l.starts_with("VmRSS:"))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|v| v.parse::<f64>().ok())
            .map(|kb| kb / 1024.0)
    }

    pub fn tree_rss_mb(root: u32) -> Option<f64> {
        let mut any = false;
        let mut sum = 0.0;
        for pid in descendants(root) {
            if let Some(mb) = pid_rss_mb(pid) {
                any = true;
                sum += mb;
            }
        }
        any.then_some(sum)
    }
}

pub use imp::*;
