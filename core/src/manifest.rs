//! Component manifests (`component.json`): parsing, structural validation and
//! compatibility with the machine and configuration the Core is running on.

use crate::config::Config;
use crate::error::{err, CoreError, ErrorCode, Result};
use crate::hw;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const KINDS: &[&str] = &[
    "expert", "tool", "language-model", "inference-engine", "knowledge-provider", "memory-provider",
    "training-backend", "execution-provider", "core-module",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub version: String,
    pub kind: String,
    #[serde(default)]
    pub description: String,
    pub protocol: u64,
    pub entrypoint: Entrypoint,
    pub capabilities: Vec<Capability>,
    pub dependencies: Dependencies,
    pub runtime: Runtime,
    pub hardware: Hardware,
    pub memory: Memory,
    pub execution_modes: Vec<String>,
    #[serde(default = "one")]
    pub concurrency: u32,
    pub compatibility: Compatibility,
    pub health: Health,
    pub errors: ErrorPolicy,
    /// Side effects the component needs: "fs.read", "fs.write", "net", "db", "exec".
    #[serde(default)]
    pub permissions: Vec<String>,
    /// Started with `serve` and never stopped for being idle (event sources: watchers,
    /// the Telegram agent).
    #[serde(default)]
    pub persistent: bool,
    /// Calculations on a result of this component that a later request may ask for
    /// ("price per m²"): the planner learns them from here, not from the Core.
    #[serde(default)]
    pub derived: Vec<Derived>,
    /// Words that name a field of this component's results, in any language
    /// ("السعر" -> "price_in_million"), for requests such as "price * 1.1".
    #[serde(default)]
    pub field_words: BTreeMap<String, String>,
    /// Phrases referring to an earlier result or follow-up item from this component.
    #[serde(default)]
    pub follow_phrases: Vec<String>,
    /// Head word -> following words that form compound phrases rather than split verbs.
    #[serde(default)]
    pub non_starter_compounds: BTreeMap<String, Vec<String>>,
    /// Optional JSON pointer extracting the primary fields map when chaining steps.
    #[serde(default)]
    pub fields_pointer: String,
    /// Placeholder text values denoting an unspecified field when forwarding step facts.
    #[serde(default)]
    pub empty_markers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Derived {
    pub name: String,
    /// Phrases that ask for it (matched on word boundaries, normalised).
    pub phrases: Vec<String>,
    /// Arithmetic over result field names, e.g. "price_in_million * 10000 / area_m2".
    pub expression: String,
    #[serde(default)]
    pub unit: String,
}

pub const PERMISSIONS: &[&str] = &["fs.read", "fs.write", "net", "db", "exec", "desktop"];

fn one() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entrypoint {
    pub command: String,
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capability {
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub languages: Vec<String>,
    pub input_schema: Value,
    pub output_schema: Value,
    #[serde(default)]
    pub routing: Option<Routing>,
    /// Measured per-field accuracy of this capability's answers. When two Experts disagree
    /// on a field and both declare its accuracy, the Core takes the value of the clearly more
    /// accurate one (see orchestrator::RESOLVE_MARGIN) and reports the field as "resolved".
    #[serde(default)]
    pub accuracy: Option<Accuracy>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Accuracy {
    /// Where the numbers come from (data set, size, date); shown in reports.
    pub measured_on: String,
    /// Field name -> share of correct answers (0..1) on that data.
    pub fields: BTreeMap<String, f64>,
}

/// How the Core may route free text to a capability. Lives in the manifest so the Core
/// holds no domain vocabulary of its own.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Routing {
    /// Normalised phrases that indicate this capability (matched on word boundaries).
    #[serde(default)]
    pub keywords: Vec<String>,
    /// Example requests (any language) that this capability answers. With a text encoder
    /// installed, the Core routes requests to the capability whose examples are closest in
    /// meaning, so a new capability needs no retraining of the Core.
    #[serde(default)]
    pub examples: Vec<String>,
    #[serde(default = "one_usize")]
    pub min_hits: usize,
    /// Regular expressions on the normalised request (lower case, Arabic letters folded):
    /// any match routes the request here.
    #[serde(default)]
    pub patterns: Vec<String>,
    /// Labels of the intent model that mean this capability (e.g. "property.search").
    #[serde(default)]
    pub intents: Vec<String>,
    /// The capability takes the whole request and its output is the answer, returned as it
    /// is (no field reconciliation). Checked before keyword routing and the planner.
    #[serde(default)]
    pub exclusive: bool,
    /// A fallback reader: its fields are used only where no other Expert gives that field,
    /// so it fills gaps and never causes a conflict.
    #[serde(default)]
    pub fallback: bool,
    /// Input to send; the string "$TEXT" anywhere inside is replaced by the request text.
    pub input_template: Value,
    /// JSON pointer to the single-text answer inside the output, e.g. "/predictions/0".
    pub output_path: String,
    /// When true, `intents` declared on this capability represent statements, never questions.
    #[serde(default)]
    pub statement_only: bool,
    /// Exact unit tokens following numbers that signal strong domain evidence.
    #[serde(default)]
    pub quantity_units: Vec<String>,
    /// Unit prefixes following numbers that signal strong domain evidence.
    #[serde(default)]
    pub quantity_prefixes: Vec<String>,
    /// Regex patterns identifying structured multi-line/contact records for this capability.
    #[serde(default)]
    pub record_patterns: Vec<String>,
}

fn one_usize() -> usize {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dependencies {
    pub components: Vec<String>,
    pub packages: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runtime {
    pub language: String,
    pub requires: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hardware {
    #[serde(default)]
    pub arch: Vec<String>,
    pub cpu_features: Vec<String>,
    pub gpu: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Memory {
    pub idle_mb: f64,
    pub loaded_mb: f64,
    #[serde(default)]
    pub measured: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Compatibility {
    pub core: String,
    pub os: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Health {
    pub startup_timeout_ms: u64,
    pub invoke_timeout_ms: u64,
    #[serde(default)]
    pub idle_unload_s: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorPolicy {
    pub on_crash: String,
    pub max_restarts: u32,
}

/// Parse `<dir>/component.json` and check every structural rule of the schema.
pub fn load(dir: &Path) -> Result<Manifest> {
    let path = dir.join("component.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| CoreError::new(ErrorCode::NotFound, format!("{}: {e}", path.display())))?;
    let m: Manifest = serde_json::from_str(&text)
        .map_err(|e| CoreError::new(ErrorCode::InvalidInput, format!("{}: {e}", path.display())))?;
    let problems = structural_problems(&m);
    if !problems.is_empty() {
        return err(ErrorCode::InvalidInput, format!("{}: {}", path.display(), problems.join("; ")));
    }
    Ok(m)
}

fn valid_id(s: &str) -> bool {
    let b = s.as_bytes();
    (2..=63).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn valid_cap_name(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2
        && b[0].is_ascii_lowercase()
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.-".contains(c))
}

pub fn structural_problems(m: &Manifest) -> Vec<String> {
    let mut p = Vec::new();
    if !valid_id(&m.id) {
        p.push(format!("invalid id '{}'", m.id));
    }
    if parse_version(&m.version).is_none() {
        p.push(format!("invalid version '{}'", m.version));
    }
    if !KINDS.contains(&m.kind.as_str()) {
        p.push(format!("unknown kind '{}'", m.kind));
    }
    if m.protocol != crate::PROTOCOL_VERSION {
        p.push(format!("unsupported protocol {}", m.protocol));
    }
    if m.capabilities.is_empty() {
        p.push("no capabilities".into());
    }
    let mut seen = std::collections::HashSet::new();
    for c in &m.capabilities {
        if !valid_cap_name(&c.name) {
            p.push(format!("invalid capability name '{}'", c.name));
        }
        if !seen.insert(&c.name) {
            p.push(format!("duplicate capability '{}'", c.name));
        }
        if !c.input_schema.is_object() || !c.output_schema.is_object() {
            p.push(format!("capability '{}' needs object input/output schemas", c.name));
        }
        if let Some(r) = &c.routing {
            if (r.keywords.is_empty() && r.examples.is_empty() && r.patterns.is_empty() && r.intents.is_empty()) || r.min_hits == 0 {
                p.push(format!("capability '{}': routing needs keywords, examples, patterns or intents, and min_hits >= 1", c.name));
            }
            for pat in &r.patterns {
                if let Err(e) = regex::Regex::new(pat) {
                    p.push(format!("capability '{}': bad routing pattern: {e}", c.name));
                }
            }
            for pat in &r.record_patterns {
                if let Err(e) = regex::Regex::new(pat) {
                    p.push(format!("capability '{}': bad record_patterns regex: {e}", c.name));
                }
            }
            if !r.output_path.is_empty() && !r.output_path.starts_with('/') {
                p.push(format!("capability '{}': output_path must be a JSON pointer", c.name));
            }
        }
    }
    if !["none", "optional", "required"].contains(&m.hardware.gpu.as_str()) {
        p.push(format!("hardware.gpu must be none/optional/required, got '{}'", m.hardware.gpu));
    }
    if m.execution_modes.is_empty() {
        p.push("no execution_modes".into());
    }
    if m.health.startup_timeout_ms == 0 || m.health.invoke_timeout_ms == 0 {
        p.push("health timeouts must be positive".into());
    }
    if !["restart", "disable"].contains(&m.errors.on_crash.as_str()) {
        p.push(format!("errors.on_crash must be restart/disable, got '{}'", m.errors.on_crash));
    }
    if m.memory.idle_mb < 0.0 || m.memory.loaded_mb < 0.0 {
        p.push("memory figures must be non-negative".into());
    }
    for perm in &m.permissions {
        if !PERMISSIONS.contains(&perm.as_str()) {
            p.push(format!("unknown permission '{perm}' (known: {})", PERMISSIONS.join(", ")));
        }
    }
    if m.kind == "tool" && m.capabilities.iter().any(|c| c.routing.is_some()) {
        p.push("a tool is never routed free text; routing belongs to Experts".into());
    }
    if m.concurrency == 0 {
        p.push("concurrency must be >= 1".into());
    }
    p
}

pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut it = v.trim().split('.');
    let a = it.next()?.parse().ok()?;
    let b = it.next().unwrap_or("0").parse().ok()?;
    let c = it.next().unwrap_or("0").parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    Some((a, b, c))
}

/// `req` is a comma-separated list of `>=`, `>`, `<=`, `<`, `=` constraints, or `*`.
pub fn version_satisfies(version: &str, req: &str) -> bool {
    let Some(v) = parse_version(version) else { return false };
    req.split(',').map(str::trim).filter(|c| !c.is_empty()).all(|c| {
        if c == "*" {
            return true;
        }
        let (op, rest) = ["<=", ">=", "<", ">", "="]
            .iter()
            .find_map(|op| c.strip_prefix(op).map(|r| (*op, r)))
            .unwrap_or(("=", c));
        match parse_version(rest) {
            None => false,
            Some(target) => match op {
                ">=" => v >= target,
                ">" => v > target,
                "<=" => v <= target,
                "<" => v < target,
                _ => v == target,
            },
        }
    })
}

/// Resolve the executable for `command`, substituting `${dir}` and `${<runtime>}`.
pub fn resolve_command(m: &Manifest, dir: &Path, cfg: &Config) -> Result<PathBuf> {
    let mut cmd = m.entrypoint.command.replace("${dir}", &dir.to_string_lossy());
    for (name, path) in &cfg.runtimes {
        cmd = cmd.replace(&format!("${{{name}}}"), path);
    }
    if let Some(start) = cmd.find("${") {
        return err(ErrorCode::NotReady, format!("no runtime configured for {}", &cmd[start..]));
    }
    let p = PathBuf::from(&cmd);
    if cmd.contains('/') || cmd.contains('\\') {
        let p = if p.is_absolute() { p } else { dir.join(p) };
        let p = if p.exists() || cfg!(not(windows)) { p } else { p.with_extension("exe") };
        return if p.exists() { Ok(p) } else { err(ErrorCode::NotReady, format!("executable not found: {}", p.display())) };
    }
    which(&cmd).ok_or_else(|| CoreError::new(ErrorCode::NotReady, format!("'{cmd}' not found on PATH")))
}

fn which(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into()).split(';').map(|e| e.to_lowercase()).collect()
    } else {
        vec![String::new()]
    };
    for dir in std::env::split_paths(&paths) {
        for ext in std::iter::once(String::new()).chain(exts.iter().cloned()) {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Everything that prevents this manifest from running here. Empty = compatible.
pub fn compatibility_problems(m: &Manifest, dir: &Path, cfg: &Config) -> Vec<String> {
    let mut p = Vec::new();
    if !version_satisfies(crate::CORE_VERSION, &m.compatibility.core) {
        p.push(format!("needs core {}, this is {}", m.compatibility.core, crate::CORE_VERSION));
    }
    if !m.compatibility.os.iter().any(|o| o == hw::os()) {
        p.push(format!("supports os {:?}, this is {}", m.compatibility.os, hw::os()));
    }
    if !m.hardware.arch.is_empty() && !m.hardware.arch.iter().any(|a| a == hw::arch()) {
        p.push(format!("supports arch {:?}, this is {}", m.hardware.arch, hw::arch()));
    }
    for f in &m.hardware.cpu_features {
        if !hw::has_feature(f) {
            p.push(format!("CPU lacks required feature {f}"));
        }
    }
    if m.hardware.gpu == "required" {
        p.push("requires a GPU; this Core schedules CPU execution only".into());
    }
    if !m.execution_modes.iter().any(|e| e == "process") {
        p.push("no 'process' execution mode (the only mode this Core runs)".into());
    }
    if let Err(e) = resolve_command(m, dir, cfg) {
        p.push(e.message);
    }
    if m.memory.loaded_mb > cfg.memory_budget_mb {
        p.push(format!("needs {} MB, budget is {} MB", m.memory.loaded_mb, cfg.memory_budget_mb));
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.1"), Some((0, 1, 0)));
        assert_eq!(parse_version("1.x"), None);
        assert_eq!(parse_version("1.2.3.4"), None);
        assert!(version_satisfies("0.1.0", ">=0.1"));
        assert!(version_satisfies("0.1.0", ">=0.1, <1"));
        assert!(!version_satisfies("1.0.0", ">=0.1, <1"));
        assert!(version_satisfies("2.0.0", "*"));
        assert!(version_satisfies("1.2.0", "1.2"));
        assert!(!version_satisfies("bad", "*"));
    }

    #[test]
    fn ids() {
        assert!(valid_id("listing-rules"));
        assert!(!valid_id("Listing"));
        assert!(!valid_id("x"));
        assert!(!valid_id("9abc"));
        assert!(valid_cap_name("listing.classify"));
        assert!(!valid_cap_name("Listing"));
    }
}
