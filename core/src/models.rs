//! Local language models: the catalog, choosing a model for this machine, downloading and
//! verifying it, and the active-model state the `language-model` component reads.
//!
//! The Core never runs a language model itself. It decides *which* model fits the machine
//! (or uses the one pinned in the configuration), downloads it with its runtime, checks
//! every byte against the catalog's SHA-256, and writes `<models_dir>/active.json`. The
//! `llm-local` component reads that file when it loads, so swapping the model is a
//! configuration change, never a code change.

use crate::config::{Config, LanguageModelConfig};
use crate::error::{err, CoreError, ErrorCode, Result};
use crate::hw;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

// ---- catalog ------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub schema: u32,
    pub runtime: RuntimeSpec,
    pub models: Vec<ModelSpec>,
}

/// The inference runtime, one archive per platform key (`<os>-<arch>`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeSpec {
    pub id: String,
    pub build: String,
    /// File name of the server executable inside the archive (searched recursively).
    pub server: String,
    pub platforms: BTreeMap<String, Artifact>,
    /// Optional GPU/accelerated runtime variants, keyed by `<platform>-cuda`, each holding
    /// one or more archives unpacked into the same runtime directory (server + cudart).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variants: BTreeMap<String, Vec<Artifact>>,
}

/// A downloadable file. `path` (absolute or relative to the project root) is for models you
/// trained or converted yourself: such a file is used where it is and never downloaded.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Artifact {
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelSpec {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub family: String,
    /// Mixture of Experts: only `params_active_b` of `params_total_b` run per token.
    pub moe: bool,
    pub params_total_b: f64,
    pub params_active_b: f64,
    #[serde(default)]
    pub experts: Option<u32>,
    #[serde(default)]
    pub experts_active: Option<u32>,
    #[serde(default)]
    pub quantization: String,
    #[serde(default)]
    pub license: String,
    pub languages: Vec<String>,
    /// Relative answer quality inside this catalog (higher is better); breaks ties.
    pub quality: u32,
    /// Default context window in tokens.
    pub context: u32,
    /// RAM needed with the default context (weights + KV cache + runtime), MB.
    pub ram_mb: f64,
    #[serde(default)]
    pub measured: bool,
    pub file: Artifact,
    /// LoRA adapters that specialise the model; selected per request by id.
    #[serde(default)]
    pub adapters: Vec<AdapterSpec>,
    #[serde(default)]
    pub training: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdapterSpec {
    pub id: String,
    #[serde(default)]
    pub description: String,
    pub file: Artifact,
}

pub fn load_catalog(lm: &LanguageModelConfig) -> Result<Catalog> {
    let text = std::fs::read_to_string(&lm.catalog)
        .map_err(|e| CoreError::new(ErrorCode::NotFound, format!("model catalog {}: {e}", lm.catalog.display())))?;
    let c: Catalog = serde_json::from_str(&text)
        .map_err(|e| CoreError::new(ErrorCode::InvalidInput, format!("model catalog {}: {e}", lm.catalog.display())))?;
    let mut seen = std::collections::HashSet::new();
    for m in &c.models {
        if !seen.insert(m.id.as_str()) {
            return err(ErrorCode::InvalidInput, format!("model catalog: duplicate id '{}'", m.id));
        }
        if m.params_active_b <= 0.0 || m.ram_mb <= 0.0 || m.file.name.is_empty() {
            return err(ErrorCode::InvalidInput, format!("model catalog: '{}' needs params_active_b, ram_mb and file.name", m.id));
        }
        if m.file.path.is_empty() && (m.file.url.is_empty() || m.file.sha256.len() != 64) {
            return err(ErrorCode::InvalidInput, format!("model catalog: '{}' needs file.url and a 64-hex file.sha256, or a local file.path", m.id));
        }
    }
    Ok(c)
}

// ---- the machine ----------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Machine {
    pub ram_total_mb: f64,
    pub ram_available_mb: f64,
    pub logical_cpus: usize,
    pub cpu_features: Vec<String>,
    pub nvidia_gpu: bool,
    pub disk_free_mb: Option<f64>,
    pub platform: String,
}

impl Machine {
    pub fn detect(lm: &LanguageModelConfig) -> Machine {
        let (total, avail) = hw::memory_mb().unwrap_or((0.0, 0.0));
        Machine {
            ram_total_mb: total.round(),
            ram_available_mb: avail.round(),
            logical_cpus: hw::logical_cpus(),
            cpu_features: hw::cpu_features().into_iter().map(String::from).collect(),
            nvidia_gpu: hw::has_nvidia_gpu(),
            disk_free_mb: hw::disk_free_mb(&lm.models_dir).map(f64::round),
            platform: platform(),
        }
    }

    fn has(&self, f: &str) -> bool {
        self.cpu_features.iter().any(|x| x == f)
    }

    /// Physical cores, approximated as logical / 2 (SMT), at least 1.
    pub fn cores(&self) -> usize {
        (self.logical_cpus / 2).max(1)
    }
}

pub fn platform() -> String {
    format!("{}-{}", hw::os(), hw::arch())
}

pub const DEFAULT_CUDA_GPU_LAYERS: u32 = 99;

pub fn cuda_variant_key() -> String {
    format!("{}-cuda", platform())
}

/// Pure decision: select `"cuda"` or `"cpu"` runtime variant from config, hardware, and catalog.
pub fn select_runtime_variant(gpu_cfg: &str, has_gpu: bool, has_cuda_catalog: bool) -> &'static str {
    if gpu_cfg.trim().eq_ignore_ascii_case("off") {
        return "cpu";
    }
    if has_gpu && has_cuda_catalog {
        "cuda"
    } else {
        "cpu"
    }
}

/// Pure decision: number of GPU layers (`-ngl`) to pass for the selected runtime variant.
pub fn gpu_layers_for_variant(variant: &str, gpu_cfg: &str) -> u32 {
    if gpu_cfg.trim().eq_ignore_ascii_case("off") {
        return 0;
    }
    if variant == "cuda" {
        DEFAULT_CUDA_GPU_LAYERS
    } else {
        0
    }
}

/// RAM the model may use on this machine.
pub fn ram_allowance_mb(lm: &LanguageModelConfig, m: &Machine) -> f64 {
    if lm.max_ram_mb > 0.0 {
        lm.max_ram_mb
    } else {
        (m.ram_total_mb * 0.5).round()
    }
}

/// Rough generation speed (tokens/s). Decoding on a CPU is bound by memory bandwidth over
/// the *active* weights, so it scales with 1 / active parameters; the per-class constants
/// are conservative figures for 4-bit weights (AVX2 desktop/laptop, AVX-only Sandy/Ivy
/// Bridge with DDR3, SSE-only). It ranks models; it is not a benchmark.
pub fn estimate_tokens_per_s(spec: &ModelSpec, m: &Machine) -> f64 {
    let per_b_active = if m.has("avx2") && m.has("fma") {
        12.0
    } else if m.has("avx") {
        2.0
    } else {
        1.2
    };
    let cores = (m.cores().min(4) as f64 / 4.0).max(0.25) * 2.0; // 2 cores = 1x, 4 cores = 2x
    let tps = per_b_active * cores.min(2.0) / spec.params_active_b.max(0.05);
    (tps * 10.0).round() / 10.0
}

// ---- choosing ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Assessment {
    pub id: String,
    pub name: String,
    pub moe: bool,
    pub params: String,
    pub quality: u32,
    pub ram_mb: f64,
    pub size_mb: f64,
    pub est_tokens_per_s: f64,
    pub installed: bool,
    pub fits: bool,
    pub problems: Vec<String>,
}

pub fn assess(spec: &ModelSpec, lm: &LanguageModelConfig, m: &Machine) -> Assessment {
    let mut problems = Vec::new();
    let allowance = ram_allowance_mb(lm, m);
    let ram = ram_needed_mb(spec, lm);
    if ram > allowance {
        problems.push(format!("needs {ram:.0} MB RAM, allowance is {allowance:.0} MB"));
    }
    let tps = estimate_tokens_per_s(spec, m);
    if tps < lm.min_tokens_per_s {
        problems.push(format!("estimated {tps} tokens/s, minimum is {}", lm.min_tokens_per_s));
    }
    let missing: Vec<&str> = lm.languages.iter().filter(|l| !spec.languages.contains(l)).map(String::as_str).collect();
    if !missing.is_empty() {
        problems.push(format!("does not support {}", missing.join(", ")));
    }
    let installed = model_installed(lm, spec);
    let size_mb = spec.file.size as f64 / 1048576.0;
    if !installed {
        if let Some(free) = m.disk_free_mb {
            if size_mb * 1.05 > free {
                problems.push(format!("needs {size_mb:.0} MB disk, {free:.0} MB free"));
            }
        }
    }
    let params = if spec.moe {
        format!("{}B total / {}B active", spec.params_total_b, spec.params_active_b)
    } else {
        format!("{}B dense", spec.params_total_b)
    };
    Assessment {
        id: spec.id.clone(),
        name: spec.name.clone(),
        moe: spec.moe,
        params,
        quality: spec.quality,
        ram_mb: ram,
        size_mb: size_mb.round(),
        est_tokens_per_s: tps,
        installed,
        fits: problems.is_empty(),
        problems,
    }
}

/// RAM for a model at the configured context: catalog figure, plus the KV cache growth
/// beyond the catalog context (approximated as 0.12 MB per token per billion active params).
pub fn ram_needed_mb(spec: &ModelSpec, lm: &LanguageModelConfig) -> f64 {
    let ctx = effective_context(spec, lm) as f64;
    let extra = ((ctx - spec.context as f64) * 0.12 * spec.params_active_b.max(0.3)).max(0.0);
    (spec.ram_mb + extra).round()
}

pub fn effective_context(spec: &ModelSpec, lm: &LanguageModelConfig) -> u32 {
    if lm.context > 0 { lm.context } else { spec.context }
}

#[derive(Debug, Clone, Serialize)]
pub struct Choice {
    pub id: String,
    /// `auto` or `config`.
    pub selected_by: String,
    pub reason: String,
    pub warnings: Vec<String>,
}

/// The model this machine should run: the pinned one, or the best fitting one.
/// `Ok(None)` = language model turned off (`"none"`).
pub fn choose(cat: &Catalog, lm: &LanguageModelConfig, m: &Machine) -> Result<Option<Choice>> {
    choose_among(cat, lm, m, false)
}

/// `auto` restricted to models already downloaded: what runs while the recommended model
/// is still missing.
pub fn choose_installed(cat: &Catalog, lm: &LanguageModelConfig, m: &Machine) -> Option<Choice> {
    choose_among(cat, &LanguageModelConfig { model: "auto".into(), ..lm.clone() }, m, true).ok().flatten()
}

fn choose_among(cat: &Catalog, lm: &LanguageModelConfig, m: &Machine, installed_only: bool) -> Result<Option<Choice>> {
    let want = lm.model.trim();
    if want.eq_ignore_ascii_case("none") || want.is_empty() {
        return Ok(None);
    }
    if !want.eq_ignore_ascii_case("auto") {
        let Some(spec) = cat.models.iter().find(|s| s.id == want) else {
            return err(ErrorCode::NotFound, format!("language_model.model '{want}' is not in the catalog"));
        };
        let a = assess(spec, lm, m);
        return Ok(Some(Choice { id: spec.id.clone(), selected_by: "config".into(), reason: "pinned in configuration".into(), warnings: a.problems }));
    }
    let mut fits: Vec<(&ModelSpec, Assessment)> =
        cat.models.iter().map(|s| (s, assess(s, lm, m))).filter(|(_, a)| a.fits && (!installed_only || a.installed)).collect();
    if fits.is_empty() {
        let why: Vec<String> = cat.models.iter().map(|s| format!("{}: {}", s.id, assess(s, lm, m).problems.join("; "))).collect();
        return err(ErrorCode::ResourceExhausted, format!("no catalog model fits this machine ({})", why.join(" | ")));
    }
    // Preference: MoE (if asked), then quality, then speed.
    fits.sort_by(|(a, x), (b, y)| {
        let moe = |s: &ModelSpec| lm.prefer_moe && s.moe;
        moe(b)
            .cmp(&moe(a))
            .then(b.quality.cmp(&a.quality))
            .then(y.est_tokens_per_s.partial_cmp(&x.est_tokens_per_s).unwrap_or(std::cmp::Ordering::Equal))
    });
    let (spec, a) = &fits[0];
    let reason = format!(
        "best fitting{} model: {} RAM of {:.0} MB allowed, ~{} tokens/s estimated",
        if lm.prefer_moe && spec.moe { " MoE" } else { "" },
        format!("{:.0} MB", a.ram_mb),
        ram_allowance_mb(lm, m),
        a.est_tokens_per_s
    );
    Ok(Some(Choice { id: spec.id.clone(), selected_by: "auto".into(), reason, warnings: vec![] }))
}

// ---- files on disk ----------------------------------------------------------------------

fn root_of(lm: &LanguageModelConfig) -> PathBuf {
    // The catalog lives in <root>/config/, so its grandparent is the project root.
    lm.catalog.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default()
}

pub fn model_path(lm: &LanguageModelConfig, spec: &ModelSpec) -> PathBuf {
    local_or(lm, &spec.file, lm.models_dir.join(&spec.id).join(&spec.file.name))
}

fn adapter_path(lm: &LanguageModelConfig, spec: &ModelSpec, a: &AdapterSpec) -> PathBuf {
    local_or(lm, &a.file, lm.models_dir.join(&spec.id).join("adapters").join(&a.file.name))
}

fn local_or(lm: &LanguageModelConfig, art: &Artifact, default: PathBuf) -> PathBuf {
    if art.path.is_empty() {
        return default;
    }
    let p = PathBuf::from(&art.path);
    if p.is_absolute() { p } else { root_of(lm).join(p) }
}

pub fn runtime_dir(lm: &LanguageModelConfig, rt: &RuntimeSpec) -> PathBuf {
    lm.models_dir.join("runtime").join(format!("{}-{}", rt.id, rt.build))
}

pub fn runtime_dir_for(lm: &LanguageModelConfig, rt: &RuntimeSpec, variant: &str) -> PathBuf {
    if variant == "cuda" {
        lm.models_dir.join("runtime").join(format!("{}-{}-cuda", rt.id, rt.build))
    } else {
        runtime_dir(lm, rt)
    }
}

pub fn state_path(lm: &LanguageModelConfig) -> PathBuf {
    lm.models_dir.join("active.json")
}

/// A model counts as installed when its file exists with the catalog size (the SHA-256
/// was checked when it was downloaded; `pull` re-checks it).
pub fn model_installed(lm: &LanguageModelConfig, spec: &ModelSpec) -> bool {
    file_ok(&model_path(lm, spec), &spec.file)
}

fn file_ok(p: &Path, art: &Artifact) -> bool {
    match std::fs::metadata(p) {
        Ok(md) => md.is_file() && (art.size == 0 || md.len() == art.size),
        Err(_) => false,
    }
}

pub fn find_server(dir: &Path, name: &str) -> Option<PathBuf> {
    let rd = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            subdirs.push(p);
        } else if p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name)) {
            return Some(p);
        }
    }
    subdirs.into_iter().find_map(|d| find_server(&d, name))
}

/// Download `art` to `dest` with resume, then check size and SHA-256. Existing verified
/// files are kept. Progress goes to stderr (curl's bar).
pub fn fetch(art: &Artifact, dest: &Path, log: &mut dyn FnMut(&str)) -> Result<bool> {
    let marker = dest.with_extension(format!("{}.sha256", dest.extension().map(|e| e.to_string_lossy()).unwrap_or_default()));
    if file_ok(dest, art) && std::fs::read_to_string(&marker).map(|s| s.trim() == art.sha256).unwrap_or(false) {
        return Ok(false);
    }
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d)?;
    }
    let part = dest.with_extension("part");
    if file_ok(dest, art) {
        std::fs::rename(dest, &part)?; // re-verify below
    } else {
        log(&format!("downloading {} ({:.0} MB) from {}", art.name, art.size as f64 / 1048576.0, art.url));
        let curl = if cfg!(windows) { "curl.exe" } else { "curl" };
        let status = Command::new(curl)
            .args(["-L", "--fail", "--retry", "3", "--retry-delay", "2", "-C", "-", "--progress-bar", "-o"])
            .arg(&part)
            .arg(&art.url)
            .status()
            .map_err(|e| CoreError::new(ErrorCode::NotReady, format!("cannot run {curl}: {e}")))?;
        if !status.success() {
            return err(ErrorCode::Unavailable, format!("download of {} failed ({status}); run the command again to resume", art.url));
        }
    }
    let len = std::fs::metadata(&part)?.len();
    if art.size > 0 && len != art.size {
        let _ = std::fs::remove_file(&part);
        return err(ErrorCode::Internal, format!("{}: {len} bytes, catalog says {}; file removed", art.name, art.size));
    }
    log(&format!("verifying SHA-256 of {}", art.name));
    let got = crate::sha256::file_hex(&part)?;
    if !got.eq_ignore_ascii_case(&art.sha256) {
        let _ = std::fs::remove_file(&part);
        return err(ErrorCode::Internal, format!("{}: SHA-256 {got} does not match the catalog ({}); file removed", art.name, art.sha256));
    }
    std::fs::rename(&part, dest)?;
    std::fs::write(&marker, &art.sha256)?;
    Ok(true)
}

fn unpack_archive(archive: &Path, dir: &Path, log: &mut dyn FnMut(&str)) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    log(&format!("unpacking {} into {}", archive.file_name().unwrap_or_default().to_string_lossy(), dir.display()));
    let tar = if cfg!(windows) { "tar.exe" } else { "tar" };
    let ok = Command::new(tar).arg("-xf").arg(archive).arg("-C").arg(dir).status().map(|s| s.success()).unwrap_or(false);
    if !ok {
        return err(ErrorCode::Internal, format!("could not unpack {}", archive.display()));
    }
    Ok(())
}

/// Make sure the requested runtime variant (`"cpu"` or `"cuda"`) is unpacked; returns the server executable.
pub fn ensure_runtime_variant(lm: &LanguageModelConfig, rt: &RuntimeSpec, variant: &str, log: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    let dir = runtime_dir_for(lm, rt, variant);
    if let Some(p) = find_server(&dir, &rt.server) {
        return Ok(p);
    }
    if variant == "cuda" {
        let key = cuda_variant_key();
        let Some(arts) = rt.variants.get(&key).filter(|v| !v.is_empty()) else {
            return err(ErrorCode::Incompatible, format!("the catalog has no {} CUDA runtime for {}", rt.id, key));
        };
        for art in arts {
            let archive = lm.models_dir.join("runtime").join(&art.name);
            fetch(art, &archive, log)?;
            unpack_archive(&archive, &dir, log)?;
        }
        return find_server(&dir, &rt.server).ok_or_else(|| CoreError::new(ErrorCode::Internal, format!("{} not found in {key}", rt.server)));
    }
    let Some(art) = rt.platforms.get(&platform()) else {
        return err(ErrorCode::Incompatible, format!("the catalog has no {} runtime for {}", rt.id, platform()));
    };
    let archive = lm.models_dir.join("runtime").join(&art.name);
    fetch(art, &archive, log)?;
    unpack_archive(&archive, &dir, log)?;
    find_server(&dir, &rt.server).ok_or_else(|| CoreError::new(ErrorCode::Internal, format!("{} not found in {}", rt.server, art.name)))
}

/// Make sure the CPU runtime for this platform is unpacked; returns the server executable.
pub fn ensure_runtime(lm: &LanguageModelConfig, rt: &RuntimeSpec, log: &mut dyn FnMut(&str)) -> Result<PathBuf> {
    ensure_runtime_variant(lm, rt, "cpu", log)
}

/// Download the model `id` (and the runtime), verify both, and make it active when it is
/// the configured choice.
pub fn pull(cfg: &Config, id: &str, log: &mut dyn FnMut(&str)) -> Result<Value> {
    let lm = &cfg.language_model;
    let cat = load_catalog(lm)?;
    let m = Machine::detect(lm);
    let id = if id.eq_ignore_ascii_case("auto") || id.is_empty() {
        match choose(&cat, &LanguageModelConfig { model: "auto".into(), ..lm.clone() }, &m)? {
            Some(c) => c.id,
            None => return err(ErrorCode::BadRequest, "no model chosen"),
        }
    } else {
        id.to_string()
    };
    let Some(spec) = cat.models.iter().find(|s| s.id == id) else {
        return err(ErrorCode::NotFound, format!("'{id}' is not in the model catalog"));
    };
    let a = assess(spec, lm, &m);
    let has_cuda_catalog = cat.runtime.variants.get(&cuda_variant_key()).is_some_and(|v| !v.is_empty());
    let variant = select_runtime_variant(&lm.gpu, m.nvidia_gpu, has_cuda_catalog);
    let server = ensure_runtime_variant(lm, &cat.runtime, variant, log)?;
    let model_file = model_path(lm, spec);
    let downloaded = if spec.file.path.is_empty() {
        fetch(&spec.file, &model_file, log)?
    } else if model_file.is_file() {
        false
    } else {
        return err(ErrorCode::NotFound, format!("local model file {} does not exist", model_file.display()));
    };
    for ad in &spec.adapters {
        if ad.file.path.is_empty() {
            fetch(&ad.file, &adapter_path(lm, spec, ad), log)?;
        }
    }
    let state = sync(cfg)?;
    Ok(json!({"model": id, "downloaded": downloaded, "path": model_file, "server": server,
              "fits": a.fits, "problems": a.problems, "active": state}))
}

/// Delete a downloaded model (never the active one).
pub fn remove(cfg: &Config, id: &str) -> Result<Value> {
    let lm = &cfg.language_model;
    let cat = load_catalog(lm)?;
    let Some(spec) = cat.models.iter().find(|s| s.id == id) else {
        return err(ErrorCode::NotFound, format!("'{id}' is not in the model catalog"));
    };
    if read_state(lm).and_then(|s| s.get("model").and_then(Value::as_str).map(String::from)).as_deref() == Some(id) {
        return err(ErrorCode::Conflict, format!("'{id}' is the active model; choose another one first (models use <id>)"));
    }
    if !spec.file.path.is_empty() {
        return err(ErrorCode::BadRequest, format!("'{id}' is a local file you provided ({}); delete it yourself", spec.file.path));
    }
    let dir = lm.models_dir.join(&spec.id);
    let existed = dir.exists();
    if existed {
        std::fs::remove_dir_all(&dir)?;
    }
    Ok(json!({"model": id, "removed": existed}))
}

pub fn read_state(lm: &LanguageModelConfig) -> Option<Value> {
    std::fs::read_to_string(state_path(lm)).ok().and_then(|t| serde_json::from_str(&t).ok())
}

/// RAM the active model needs, for the supervisor's admission and memory ceiling.
pub fn active_ram_mb(lm: &LanguageModelConfig) -> Option<f64> {
    read_state(lm)?.get("ram_mb")?.as_f64()
}

/// Resolve the configured choice and, when its files are present, write `active.json`.
/// When the choice is not downloaded yet, the previous active model stays in use.
/// Cheap (no hashing): safe to call at every start.
pub fn sync(cfg: &Config) -> Result<Value> {
    let lm = &cfg.language_model;
    let cat = load_catalog(lm)?;
    let m = Machine::detect(lm);
    let Some(mut choice) = choose(&cat, lm, &m)? else {
        let _ = std::fs::remove_file(state_path(lm));
        return Ok(json!({"model": null, "reason": "language_model.model is \"none\""}));
    };
    let has_cuda_catalog = cat.runtime.variants.get(&cuda_variant_key()).is_some_and(|v| !v.is_empty());
    let variant = select_runtime_variant(&lm.gpu, m.nvidia_gpu, has_cuda_catalog);
    let gpu_layers = gpu_layers_for_variant(variant, &lm.gpu);
    let server = find_server(&runtime_dir_for(lm, &cat.runtime, variant), &cat.runtime.server);
    let cpu_server = if variant == "cuda" {
        find_server(&runtime_dir(lm, &cat.runtime), &cat.runtime.server)
    } else {
        None
    };
    let mut pending = None;
    let wanted = cat.models.iter().find(|s| s.id == choice.id).expect("chosen from catalog");
    if !model_installed(lm, wanted) || server.is_none() {
        let hint = format!("{} is chosen but not downloaded; run: aurioun models pull {}", choice.id, choice.id);
        // auto: run the best model that is already here until the recommended one arrives.
        let interim = (choice.selected_by == "auto" && server.is_some()).then(|| choose_installed(&cat, lm, &m)).flatten();
        match interim {
            Some(c) => {
                pending = Some(json!({"model": choice.id, "reason": hint}));
                choice = Choice { reason: format!("{} (interim: the recommended model is not downloaded)", c.reason), ..c };
            }
            None => {
                let prev = read_state(lm);
                return Ok(json!({"model": prev.as_ref().and_then(|s| s.get("model")).cloned().unwrap_or(Value::Null),
                                 "pending": choice.id, "selected_by": choice.selected_by, "reason": hint}));
            }
        }
    }
    let spec = cat.models.iter().find(|s| s.id == choice.id).expect("chosen from catalog");
    let threads = if lm.threads > 0 { lm.threads as usize } else { m.cores() };
    let adapters: Vec<Value> = spec
        .adapters
        .iter()
        .map(|a| (a, adapter_path(lm, spec, a)))
        .filter(|(_, p)| p.is_file())
        .map(|(a, p)| json!({"id": a.id, "path": p, "description": a.description}))
        .collect();
    let mut state = json!({
        "model": spec.id,
        "name": spec.name,
        "moe": spec.moe,
        "params_active_b": spec.params_active_b,
        "path": model_path(lm, spec),
        "server": server,
        "runtime": format!("{}-{}", cat.runtime.id, cat.runtime.build),
        "runtime_variant": variant,
        "gpu_layers": gpu_layers,
        "context": effective_context(spec, lm),
        "threads": threads,
        "ram_mb": ram_needed_mb(spec, lm),
        "adapters": adapters,
        "selected_by": choice.selected_by,
        "reason": choice.reason,
        "warnings": choice.warnings,
        "pending": pending,
    });
    if let Some(cpu) = cpu_server {
        state["cpu_server"] = json!(cpu);
    }
    let path = state_path(lm);
    std::fs::create_dir_all(&lm.models_dir)?;
    let text = serde_json::to_string_pretty(&state)?;
    if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, &text)?;
        std::fs::rename(&tmp, &path)?;
    }
    Ok(state)
}

/// Everything about language models on this machine: what fits, what is installed,
/// what is chosen and what is active.
pub fn overview(cfg: &Config) -> Result<Value> {
    let lm = &cfg.language_model;
    let cat = load_catalog(lm)?;
    let m = Machine::detect(lm);
    let choice = choose(&cat, lm, &m);
    let auto = choose(&cat, &LanguageModelConfig { model: "auto".into(), ..lm.clone() }, &m);
    let models: Vec<Assessment> = cat.models.iter().map(|s| assess(s, lm, &m)).collect();
    let has_cuda_catalog = cat.runtime.variants.get(&cuda_variant_key()).is_some_and(|v| !v.is_empty());
    let variant = select_runtime_variant(&lm.gpu, m.nvidia_gpu, has_cuda_catalog);
    Ok(json!({
        "configured": lm.model,
        "chosen": match choice { Ok(c) => serde_json::to_value(c)?, Err(e) => json!({"error": e.to_json()}) },
        "recommended": match auto { Ok(c) => serde_json::to_value(c)?, Err(e) => json!({"error": e.to_json()}) },
        "active": read_state(lm),
        "machine": m,
        "ram_allowance_mb": ram_allowance_mb(lm, &m),
        "runtime": {"id": cat.runtime.id, "build": cat.runtime.build,
                    "variant": variant,
                    "installed": find_server(&runtime_dir_for(lm, &cat.runtime, variant), &cat.runtime.server).is_some()},
        "models": models,
    }))
}

/// Set `language_model.model` in the configuration file (created if missing), then sync.
pub fn set_configured(cfg: &Config, model: &str) -> Result<Value> {
    let lm = &cfg.language_model;
    let cat = load_catalog(lm)?;
    let want = model.trim();
    if !["auto", "none"].contains(&want) && !cat.models.iter().any(|s| s.id == want) {
        return err(ErrorCode::NotFound, format!("'{want}' is not in the model catalog (or use auto / none)"));
    }
    let mut doc: Value = match std::fs::read_to_string(&cfg.source) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| CoreError::new(ErrorCode::InvalidInput, format!("{}: {e}", cfg.source.display())))?,
        Err(_) => json!({}),
    };
    if !doc.is_object() {
        return err(ErrorCode::InvalidInput, format!("{} is not a JSON object", cfg.source.display()));
    }
    if !doc.get("language_model").is_some_and(Value::is_object) {
        doc["language_model"] = json!({});
    }
    doc["language_model"]["model"] = json!(want);
    if let Some(d) = cfg.source.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&cfg.source, serde_json::to_string_pretty(&doc)? + "\n")?;
    let mut next = cfg.clone();
    next.language_model.model = want.to_string();
    let state = sync(&next)?;
    Ok(json!({"configured": want, "config_file": cfg.source, "active": state}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(id: &str, moe: bool, active: f64, ram: f64, quality: u32, langs: &[&str]) -> ModelSpec {
        ModelSpec {
            id: id.into(),
            name: id.into(),
            family: String::new(),
            moe,
            params_total_b: active * 4.0,
            params_active_b: active,
            experts: None,
            experts_active: None,
            quantization: "Q4_K_M".into(),
            license: String::new(),
            languages: langs.iter().map(|s| s.to_string()).collect(),
            quality,
            context: 4096,
            ram_mb: ram,
            measured: false,
            file: Artifact { name: format!("{id}.gguf"), url: "https://example.invalid/x".into(), sha256: "0".repeat(64), size: (ram * 0.7 * 1048576.0) as u64, path: String::new() },
            adapters: vec![],
            training: String::new(),
            notes: String::new(),
        }
    }

    fn catalog() -> Catalog {
        Catalog {
            schema: 1,
            runtime: RuntimeSpec { id: "llama.cpp".into(), build: "b1".into(), server: "llama-server.exe".into(), platforms: BTreeMap::new(), variants: BTreeMap::new() },
            models: vec![
                spec("tiny-moe", true, 0.4, 1200.0, 1, &["ar", "fr", "en"]),
                spec("small-moe", true, 0.8, 2400.0, 2, &["ar", "fr", "en"]),
                spec("big-moe", true, 1.0, 4800.0, 4, &["ar", "fr", "en"]),
                spec("english-moe", true, 1.0, 4700.0, 3, &["en"]),
                spec("dense", false, 1.0, 1500.0, 5, &["ar", "fr", "en"]),
            ],
        }
    }

    fn machine(ram: f64, feats: &[&str], logical: usize) -> Machine {
        Machine {
            ram_total_mb: ram,
            ram_available_mb: ram / 2.0,
            logical_cpus: logical,
            cpu_features: feats.iter().map(|s| s.to_string()).collect(),
            nvidia_gpu: false,
            disk_free_mb: Some(100_000.0),
            platform: "windows-x86_64".into(),
        }
    }

    fn lm() -> LanguageModelConfig {
        LanguageModelConfig { models_dir: std::env::temp_dir().join("aurioun-models-test-none"), ..Default::default() }
    }

    const MODERN: &[&str] = &["sse2", "avx", "avx2", "fma"];
    const SANDY: &[&str] = &["sse2", "avx"];

    #[test]
    fn modern_16gb_gets_the_best_moe() {
        let c = choose(&catalog(), &lm(), &machine(16_000.0, MODERN, 12)).unwrap().unwrap();
        assert_eq!(c.id, "big-moe");
        assert_eq!(c.selected_by, "auto");
    }

    #[test]
    fn languages_exclude_english_only_models() {
        let mut l = lm();
        l.languages = vec!["en".into()];
        let c = choose(&catalog(), &l, &machine(16_000.0, MODERN, 12)).unwrap().unwrap();
        assert_eq!(c.id, "big-moe", "quality 4 beats the English-only quality 3");
        l.languages = vec!["ar".into()];
        let m = machine(16_000.0, MODERN, 12);
        assert!(!assess(&catalog().models[3], &l, &m).fits);
    }

    #[test]
    fn small_ram_falls_back_to_smaller_moe() {
        let c = choose(&catalog(), &lm(), &machine(8_000.0, MODERN, 4)).unwrap().unwrap();
        assert_eq!(c.id, "small-moe");
        let c = choose(&catalog(), &lm(), &machine(4_000.0, MODERN, 4)).unwrap().unwrap();
        assert_eq!(c.id, "tiny-moe");
    }

    #[test]
    fn old_cpu_is_limited_by_speed() {
        // 2-core AVX-only i3: 2 tok/s per active billion -> only the 0.4B-active model reaches 3 tok/s.
        let c = choose(&catalog(), &lm(), &machine(8_000.0, SANDY, 4)).unwrap().unwrap();
        assert_eq!(c.id, "tiny-moe");
    }

    #[test]
    fn prefer_moe_off_lets_quality_decide() {
        let mut l = lm();
        l.prefer_moe = false;
        let c = choose(&catalog(), &l, &machine(16_000.0, MODERN, 12)).unwrap().unwrap();
        assert_eq!(c.id, "dense");
    }

    #[test]
    fn pinned_and_none() {
        let mut l = lm();
        l.model = "big-moe".into();
        let c = choose(&catalog(), &l, &machine(4_000.0, SANDY, 4)).unwrap().unwrap();
        assert_eq!((c.id.as_str(), c.selected_by.as_str()), ("big-moe", "config"));
        assert!(!c.warnings.is_empty(), "a pinned model that does not fit is used with warnings");
        l.model = "none".into();
        assert!(choose(&catalog(), &l, &machine(16_000.0, MODERN, 12)).unwrap().is_none());
        l.model = "missing".into();
        assert!(choose(&catalog(), &l, &machine(16_000.0, MODERN, 12)).is_err());
    }

    #[test]
    fn nothing_fits_is_an_error_with_reasons() {
        let e = choose(&catalog(), &lm(), &machine(1_000.0, MODERN, 4)).unwrap_err();
        assert_eq!(e.code, ErrorCode::ResourceExhausted);
        assert!(e.message.contains("tiny-moe"));
    }

    #[test]
    fn explicit_ram_cap_and_context_growth() {
        let mut l = lm();
        l.max_ram_mb = 1300.0;
        let c = choose(&catalog(), &l, &machine(64_000.0, MODERN, 16)).unwrap().unwrap();
        assert_eq!(c.id, "tiny-moe");
        l.context = 8192;
        assert!(ram_needed_mb(&catalog().models[0], &l) > 1200.0);
    }

    #[test]
    fn shipped_catalog_parses() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let l = LanguageModelConfig { catalog: root.join("config/models.json"), ..lm() };
        let c = load_catalog(&l).expect("config/models.json");
        assert!(c.models.iter().any(|m| m.moe));
        assert!(c.runtime.platforms.contains_key("windows-x86_64"));
        let cuda = c.runtime.variants.get("windows-x86_64-cuda").expect("windows-x86_64-cuda variant");
        assert_eq!(cuda.len(), 2);
        assert!(cuda.iter().all(|a| a.sha256.len() == 64 && a.size > 0));
    }

    #[test]
    fn runtime_variant_and_gpu_layers_selection() {
        assert_eq!(select_runtime_variant("auto", true, true), "cuda");
        assert_eq!(select_runtime_variant("auto", false, true), "cpu");
        assert_eq!(select_runtime_variant("auto", true, false), "cpu");
        assert_eq!(select_runtime_variant("off", true, true), "cpu");
        assert_eq!(select_runtime_variant("OFF", true, true), "cpu");

        assert_eq!(gpu_layers_for_variant("cuda", "auto"), DEFAULT_CUDA_GPU_LAYERS);
        assert_eq!(gpu_layers_for_variant("cpu", "auto"), 0);
        assert_eq!(gpu_layers_for_variant("cuda", "off"), 0);
    }

    #[test]
    fn old_catalog_without_variants_still_loads() {
        let legacy = json!({
            "schema": 1,
            "runtime": {
                "id": "llama.cpp",
                "build": "b12521",
                "server": "llama-server.exe",
                "platforms": {
                    "windows-x86_64": {
                        "name": "llama-b12521-bin-win-cpu-x64.zip",
                        "url": "https://example.invalid/cpu.zip",
                        "sha256": "0".repeat(64),
                        "size": 100
                    }
                }
            },
            "models": []
        });
        let cat: Catalog = serde_json::from_value(legacy).unwrap();
        assert!(cat.runtime.variants.is_empty());
        assert_eq!(select_runtime_variant("auto", true, !cat.runtime.variants.is_empty()), "cpu");
    }
}
