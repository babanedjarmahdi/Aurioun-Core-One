//! Hardware detection at runtime. CPU features come from CPUID via the standard library,
//! never from the CPU's name, so a 2nd-generation i3 (AVX, no AVX2) is described exactly.

use serde_json::{json, Value};

pub const KNOWN_FEATURES: &[&str] = &[
    "sse2", "sse3", "ssse3", "sse4.1", "sse4.2", "popcnt", "avx", "f16c", "fma", "avx2", "avx512f",
];

pub fn has_feature(name: &str) -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        match name {
            "sse2" => std::is_x86_feature_detected!("sse2"),
            "sse3" => std::is_x86_feature_detected!("sse3"),
            "ssse3" => std::is_x86_feature_detected!("ssse3"),
            "sse4.1" => std::is_x86_feature_detected!("sse4.1"),
            "sse4.2" => std::is_x86_feature_detected!("sse4.2"),
            "popcnt" => std::is_x86_feature_detected!("popcnt"),
            "avx" => std::is_x86_feature_detected!("avx"),
            "f16c" => std::is_x86_feature_detected!("f16c"),
            "fma" => std::is_x86_feature_detected!("fma"),
            "avx2" => std::is_x86_feature_detected!("avx2"),
            "avx512f" => std::is_x86_feature_detected!("avx512f"),
            _ => false,
        }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let _ = name;
        false
    }
}

pub fn cpu_features() -> Vec<&'static str> {
    KNOWN_FEATURES.iter().copied().filter(|f| has_feature(f)).collect()
}

pub fn arch() -> &'static str {
    std::env::consts::ARCH
}

pub fn os() -> &'static str {
    std::env::consts::OS
}

/// (total_mb, available_mb) of physical memory, if the OS reports it.
pub fn memory_mb() -> Option<(f64, f64)> {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct MemoryStatusEx {
            length: u32,
            memory_load: u32,
            total_phys: u64,
            avail_phys: u64,
            total_page_file: u64,
            avail_page_file: u64,
            total_virtual: u64,
            avail_virtual: u64,
            avail_extended_virtual: u64,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
        }
        let mut s = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        // SAFETY: `s` is a correctly sized, initialised MEMORYSTATUSEX with `length` set.
        let ok = unsafe { GlobalMemoryStatusEx(&mut s) };
        if ok != 0 {
            return Some((s.total_phys as f64 / 1048576.0, s.avail_phys as f64 / 1048576.0));
        }
        None
    }
    #[cfg(not(windows))]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let field = |name: &str| -> Option<f64> {
            text.lines()
                .find(|l| l.starts_with(name))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<f64>().ok())
                .map(|kb| kb / 1024.0)
        };
        Some((field("MemTotal:")?, field("MemAvailable:")?))
    }
}

/// Free space in MB on the volume holding `path` (the nearest existing ancestor is used).
pub fn disk_free_mb(path: &std::path::Path) -> Option<f64> {
    let mut p = path;
    while !p.exists() {
        p = p.parent()?;
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: `wide` is NUL-terminated; the three out-pointers are valid u64s.
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, &mut free) };
        (ok != 0).then(|| avail as f64 / 1048576.0)
    }
    #[cfg(not(windows))]
    {
        let _ = p;
        None
    }
}

/// Resident memory of the current process in MB.
pub fn self_rss_mb() -> Option<f64> {
    crate::osproc::pid_rss_mb(std::process::id())
}

pub fn logical_cpus() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

/// True when an NVIDIA GPU driver (`nvcuda.dll` or `nvidia-smi`) is available on Windows.
pub fn has_nvidia_gpu() -> bool {
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            if std::path::PathBuf::from(root).join("System32").join("nvcuda.dll").is_file() {
                return true;
            }
        }
        std::process::Command::new("nvidia-smi")
            .arg("-L")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn report() -> Value {
    let mem = memory_mb();
    json!({
        "arch": arch(),
        "os": os(),
        "logical_cpus": logical_cpus(),
        "cpu_features": cpu_features(),
        "nvidia_gpu": has_nvidia_gpu(),
        "ram_total_mb": mem.map(|m| m.0.round()),
        "ram_available_mb": mem.map(|m| m.1.round()),
        "core_rss_mb": self_rss_mb().map(|m| (m * 10.0).round() / 10.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x86_64_always_has_sse2() {
        if cfg!(target_arch = "x86_64") {
            assert!(has_feature("sse2"));
            assert!(cpu_features().contains(&"sse2"));
        }
    }

    #[test]
    fn unknown_feature_is_false() {
        assert!(!has_feature("quantum-flux"));
    }

    #[test]
    fn memory_is_reported_and_sane() {
        let (total, avail) = memory_mb().expect("memory info");
        assert!(total > 100.0 && avail > 0.0 && avail <= total);
        assert!(self_rss_mb().unwrap() > 0.1);
    }

    #[test]
    fn report_includes_nvidia_gpu_flag() {
        assert!(report().get("nvidia_gpu").and_then(Value::as_bool).is_some());
    }
}
