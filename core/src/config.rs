//! Runtime configuration (`config/aurioun.json`). Every field has a default, so the Core
//! starts with no config file at all.

use crate::error::{err, ErrorCode, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Edition identifier (`"universal"` by default, or e.g. `"terraflow"`).
    pub edition: String,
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
    /// The optional local language model (see `docs/LANGUAGE_MODELS.md`).
    pub language_model: LanguageModelConfig,
    /// What components with side effects may do (see `docs/TOOLS_AND_EXPERTS.md`).
    pub permissions: Permissions,
    /// Rules run when a component emits an event.
    pub events: EventsConfig,
    /// The file this configuration was read from, or would be written to (not a key).
    #[serde(skip)]
    pub source: PathBuf,
}

/// Grants for components that declare permissions in their manifest. Paths are resolved
/// against the project root. Nothing is granted by default except reading and writing
/// inside `data/files`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    pub fs_read: Vec<PathBuf>,
    pub fs_write: Vec<PathBuf>,
    pub net: NetGrant,
    pub db: DbGrant,
    pub exec: ExecGrant,
    /// Mouse, keyboard, screen, windows and starting applications on this PC.
    pub desktop: DesktopGrant,
    /// Components allowed to approve or reject pending actions (core.approve), e.g. the
    /// Telegram Expert relaying your button press. Users (CLI, API) always can.
    pub approvers: Vec<String>,
    /// "required": writing actions return a plan and run only after `aurioun approve <id>`;
    /// "none": they run at once (still backed up and audited).
    pub approval: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NetGrant {
    pub enabled: bool,
    /// Hosts allowed for `api.call` and watchers; empty = any host (search and fetch are
    /// always limited to GET).
    pub hosts: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DbGrant {
    pub enabled: bool,
    /// name -> connection: "sqlite:<path>" or "postgres://user:pass@host/db".
    pub connections: BTreeMap<String, String>,
    pub allow_writes: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DesktopGrant {
    pub enabled: bool,
    /// Applications that may be started (names or full paths); empty = any found on PATH
    /// or registered with Windows.
    pub apps: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ExecGrant {
    pub enabled: bool,
    /// Program names allowed to run (exact), e.g. ["git", "notepad.exe"].
    pub commands: Vec<String>,
}

impl Default for Permissions {
    fn default() -> Self {
        Permissions {
            fs_read: vec!["data/files".into()],
            fs_write: vec!["data/files".into()],
            net: NetGrant::default(),
            db: DbGrant::default(),
            exec: ExecGrant::default(),
            desktop: DesktopGrant::default(),
            approvers: vec![],
            approval: "required".into(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventsConfig {
    pub rules: Vec<EventRule>,
}

/// When an event matches `on`, invoke `do`. `$data.<key>` in the input is replaced by the
/// event's data.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventRule {
    pub on: EventMatch,
    #[serde(rename = "do")]
    pub action: EventAction,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EventMatch {
    #[serde(rename = "type")]
    pub kind: String,
    pub source: String,
    /// data key -> glob ("*" wildcard).
    #[serde(rename = "match")]
    pub matches: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventAction {
    pub capability: String,
    #[serde(default)]
    pub input: serde_json::Value,
}

/// Which language model runs on this machine, and the limits used to choose one.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LanguageModelConfig {
    /// `"auto"` = the Core picks the best catalog model this machine can run; a catalog id
    /// pins that model; `"none"` turns the language model off.
    pub model: String,
    /// Model catalog (relative to the project root).
    pub catalog: PathBuf,
    /// Where downloaded models and runtimes are kept.
    pub models_dir: PathBuf,
    /// Languages the model must support; catalog models lacking one are not chosen by
    /// `auto` (a pinned model is used anyway, with a warning).
    pub languages: Vec<String>,
    /// Prefer Mixture-of-Experts models when several fit.
    pub prefer_moe: bool,
    /// RAM the model may use. 0 = half of the machine's physical RAM.
    pub max_ram_mb: f64,
    /// Models whose estimated generation speed is below this are not chosen by `auto`.
    pub min_tokens_per_s: f64,
    /// Context window in tokens. 0 = the catalog value for the model.
    pub context: u32,
    /// Generation threads. 0 = physical cores (logical / 2), at least 1.
    pub threads: u32,
    /// Answer requests nothing else understands with the language model (marked
    /// unverified) instead of abstaining.
    pub fallback: bool,
}

impl Default for LanguageModelConfig {
    fn default() -> Self {
        LanguageModelConfig {
            model: "auto".into(),
            catalog: "config/models.json".into(),
            models_dir: "data/models".into(),
            languages: vec!["ar".into(), "fr".into(), "en".into()],
            prefer_moe: true,
            max_ram_mb: 0.0,
            min_tokens_per_s: 3.0,
            context: 0,
            threads: 0,
            fallback: true,
        }
    }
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
            edition: "universal".into(),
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
            language_model: LanguageModelConfig::default(),
            permissions: Permissions::default(),
            events: EventsConfig::default(),
            source: PathBuf::from("config/aurioun.json"),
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
        cfg.source = file.clone();
        cfg.data_dir = resolve(root, &cfg.data_dir);
        cfg.language_model.catalog = resolve(root, &cfg.language_model.catalog);
        cfg.language_model.models_dir = resolve(root, &cfg.language_model.models_dir);
        for p in cfg.permissions.fs_read.iter_mut().chain(cfg.permissions.fs_write.iter_mut()) {
            *p = resolve(root, p);
        }
        if !["required", "none"].contains(&cfg.permissions.approval.as_str()) {
            return err(ErrorCode::BadRequest, "permissions.approval must be \"required\" or \"none\"");
        }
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
        if !valid_edition(&cfg.edition) {
            return err(ErrorCode::BadRequest, format!("invalid edition '{}': use ASCII letters, digits, '-' or '_'", cfg.edition));
        }
        if cfg.memory_budget_mb <= 0.0 {
            return err(ErrorCode::BadRequest, "memory_budget_mb must be positive");
        }
        Ok(cfg)
    }
}

fn valid_edition(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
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
