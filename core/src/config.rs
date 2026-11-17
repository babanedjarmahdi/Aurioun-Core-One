//! Runtime configuration (`config/aurioun.json`). Every field has a default, so the Core
//! starts with no config file at all.

use crate::error::{err, ErrorCode, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Directory holding `<id>/<version>/component.json`.
    pub experts_dir: PathBuf,
    /// Directory for memory, logs and other mutable state.
    pub data_dir: PathBuf,
    /// Interpreters substituted for `${name}` in manifest entrypoints.
    pub runtimes: BTreeMap<String, String>,
    /// Sum of `memory.loaded_mb` of running components may not exceed this.
    pub memory_budget_mb: f64,
    /// Keep at least this much physical RAM free; least recently used components are
    /// stopped when the machine drops below it.
    pub min_free_ram_mb: f64,
    /// Maximum Expert calls executing at the same time (0 = derive from CPU count).
    pub max_concurrency: usize,
    /// Management API port on 127.0.0.1.
    pub api_port: u16,
    /// Seconds between idle / memory-pressure sweeps.
    pub sweep_interval_s: u64,
    /// Below this confidence an Expert answer is reported as uncertain.
    pub min_confidence: f64,
    /// Hard per-component memory ceiling = this factor x manifest `loaded_mb` (at least
    /// 128 MB). Enforced by the OS on committed memory (Windows Job Object). 0 disables.
    pub hard_memory_factor: f64,
}

impl Default for Config {
    fn default() -> Self {
        let mut runtimes = BTreeMap::new();
        runtimes.insert(
            "python".into(),
            if cfg!(windows) { ".venv-experts/Scripts/python.exe" } else { ".venv-experts/bin/python" }.into(),
        );
        runtimes.insert("node".into(), "node".into());
        Config {
            experts_dir: "experts".into(),
            data_dir: "data".into(),
            runtimes,
            memory_budget_mb: 1024.0,
            min_free_ram_mb: 256.0,
            max_concurrency: 0,
            api_port: 7311,
            sweep_interval_s: 5,
            min_confidence: 0.6,
            hard_memory_factor: 3.0,
        }
    }
}

impl Config {
    /// Load `path` if it exists, resolve relative paths against `root`.
    pub fn load(root: &Path, path: Option<&Path>) -> Result<Config> {
        let file = path.map(PathBuf::from).unwrap_or_else(|| root.join("config").join("aurioun.json"));
        let mut cfg = if file.exists() {
            let text = std::fs::read_to_string(&file)?;
            serde_json::from_str::<Config>(&text).map_err(|e| {
                crate::CoreError::new(ErrorCode::BadRequest, format!("{}: {e}", file.display()))
            })?
        } else if path.is_some() {
            return err(ErrorCode::NotFound, format!("config file not found: {}", file.display()));
        } else {
            Config::default()
        };
        cfg.experts_dir = resolve(root, &cfg.experts_dir);
        cfg.data_dir = resolve(root, &cfg.data_dir);
        for v in cfg.runtimes.values_mut() {
            if v.contains('/') || v.contains('\\') {
                *v = resolve(root, Path::new(v)).to_string_lossy().into_owned();
            }
        }
        if cfg.max_concurrency == 0 {
            let logical = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
            // Logical / 2 approximates physical cores on SMT machines; cap it so a 2-core
            // laptop never runs more than 2 Experts at once.
            cfg.max_concurrency = (logical / 2).clamp(1, 4);
        }
        if cfg.memory_budget_mb <= 0.0 {
            return err(ErrorCode::BadRequest, "memory_budget_mb must be positive");
        }
        Ok(cfg)
    }
}

fn resolve(root: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

/// Find the project root: the nearest ancestor of `start` holding `spec/PROTOCOL.md`.
pub fn find_root(start: &Path) -> Option<PathBuf> {
    let mut dir = Some(start);
    while let Some(d) = dir {
        if d.join("spec").join("PROTOCOL.md").exists() {
            return Some(d.to_path_buf());
        }
        dir = d.parent();
    }
    None
}
