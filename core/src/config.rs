//! Runtime configuration (`config/aurioun.json`). Every field has a default, so the Core
//! starts with no config file at all.

use crate::error::{err, ErrorCode, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A configured API token shorter than this is refused at startup: there is no attempt
/// throttling on the loopback API, so a guessable token is worse than a clear error.
pub const MIN_API_TOKEN_LEN: usize = 16;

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
    /// Optional bearer token protecting HTTP API routes when set (or via AURIOUN_API_TOKEN).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_token: Option<String>,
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
    /// Hosts allowed for `api.call` and watchers; empty = nothing allowed (search and
    /// fetch stay GET-only for any public host).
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
    /// GPU offloading: `"auto"` (use CUDA when an NVIDIA GPU is present) or `"off"`.
    pub gpu: String,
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
            gpu: "auto".into(),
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
            api_token: None,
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
    /// Active bearer token (trimmed, non-empty), or `None` when unauthenticated loopback is used.
    pub fn effective_api_token(&self) -> Option<&str> {
        self.api_token.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }

    fn apply_api_token_env(&mut self, env_token: Option<&str>) {
        if let Some(tok) = env_token.map(str::trim).filter(|t| !t.is_empty()) {
            self.api_token = Some(tok.to_string());
        }
        self.api_token = self.effective_api_token().map(str::to_string);
    }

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
        let gpu = cfg.language_model.gpu.trim().to_ascii_lowercase();
        if !["auto", "off"].contains(&gpu.as_str()) {
            return err(ErrorCode::BadRequest, "language_model.gpu must be \"auto\" or \"off\"");
        }
        cfg.language_model.gpu = gpu;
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
        cfg.apply_api_token_env(std::env::var("AURIOUN_API_TOKEN").ok().as_deref());
        // A short token is brute-forceable over loopback (no attempt throttling); refuse it at
        // startup rather than silently protecting the API with something guessable.
        if let Some(token) = cfg.effective_api_token() {
            if token.chars().count() < MIN_API_TOKEN_LEN {
                return err(ErrorCode::BadRequest, format!("api_token must be at least {MIN_API_TOKEN_LEN} characters"));
            }
        }
        Ok(cfg)
    }
}

fn valid_edition(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Startup warnings for `permissions.net` (emitted once at Core startup).
pub fn net_warnings(net: &NetGrant) -> Vec<String> {
    if net.enabled && net.hosts.is_empty() {
        vec![
            "warning: permissions.net.enabled is true with empty permissions.net.hosts; api.call and url.watch will refuse every host (add allowed hosts to permissions.net.hosts; web.search and web.fetch remain GET-only for public hosts)".to_string(),
        ]
    } else {
        Vec::new()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_token_defaults_env_and_example_config() {
        let def = Config::default();
        assert_eq!(def.api_token, None);
        assert_eq!(def.effective_api_token(), None);
        let serialized = serde_json::to_value(&def).unwrap();
        assert!(serialized.get("api_token").is_none());

        let mut cfg = Config::default();
        cfg.api_token = Some("  ".into());
        cfg.apply_api_token_env(None);
        assert_eq!(cfg.api_token, None);

        cfg.api_token = Some(" from-file ".into());
        cfg.apply_api_token_env(Some("  "));
        assert_eq!(cfg.effective_api_token(), Some("from-file"));

        cfg.apply_api_token_env(Some(" from-env "));
        assert_eq!(cfg.effective_api_token(), Some("from-env"));

        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf();
        let ex_path = root.join("config").join("aurioun.example.json");
        let ex = Config::load(&root, Some(&ex_path)).unwrap();
        assert_eq!(ex.edition, "universal");
        assert!(!ex.permissions.exec.enabled);
        assert!(!ex.permissions.desktop.enabled);
        assert!(!ex.permissions.net.enabled);
        assert!(!ex.permissions.db.enabled);
        assert_eq!(ex.permissions.approval, "required");

        // A configured token shorter than MIN_API_TOKEN_LEN is refused at startup.
        let short = std::env::temp_dir().join(format!("aco-cfg-short-token-{}", std::process::id()));
        std::fs::create_dir_all(short.join("config")).unwrap();
        std::fs::write(short.join("config").join("aurioun.json"), r#"{"api_token": "short"}"#).unwrap();
        let refused = Config::load(&short, None).unwrap_err();
        assert!(refused.message.contains("api_token must be at least"), "{refused:?}");
        let _ = std::fs::remove_dir_all(&short);
    }

    #[test]
    fn net_warnings_warns_only_when_enabled_with_empty_hosts() {
        let warn_case = NetGrant { enabled: true, hosts: vec![] };
        let warnings = net_warnings(&warn_case);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("permissions.net.hosts"));
        assert!(warnings[0].contains("api.call"));
        assert!(warnings[0].contains("url.watch"));

        let listed_case = NetGrant { enabled: true, hosts: vec!["example.com".into()] };
        assert!(net_warnings(&listed_case).is_empty());

        let disabled_case = NetGrant { enabled: false, hosts: vec![] };
        assert!(net_warnings(&disabled_case).is_empty());
    }

    #[test]
    fn language_model_gpu_defaults_to_auto_and_validates() {
        let old: LanguageModelConfig = serde_json::from_str(r#"{"model": "auto"}"#).unwrap();
        assert_eq!(old.gpu, "auto");

        let off: LanguageModelConfig = serde_json::from_str(r#"{"gpu": "off"}"#).unwrap();
        assert_eq!(off.gpu, "off");

        let tmp = std::env::temp_dir().join(format!("aco-cfg-bad-gpu-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("config")).unwrap();
        std::fs::write(tmp.join("config").join("aurioun.json"), r#"{"language_model": {"gpu": "vulkan"}}"#).unwrap();
        let e = Config::load(&tmp, None).unwrap_err();
        assert!(e.message.contains("language_model.gpu"), "{e:?}");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
