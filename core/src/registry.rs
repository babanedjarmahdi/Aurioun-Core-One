//! Component registry: the on-disk layout is the source of truth.
//!
//! ```text
//! <experts_dir>/<id>/<version>/component.json
//! <experts_dir>/<id>/ACTIVE      active version (absent -> highest valid version)
//! <experts_dir>/<id>/DISABLED    present when disabled
//! <experts_dir>/<id>/HISTORY     one previously active version per line (for rollback)
//! ```
//! Every mutation is a small file operation written via temp file + rename, so a crash
//! never leaves a half-written state and a GUI needs no knowledge of component internals.

use crate::config::Config;
use crate::error::{err, CoreError, ErrorCode, Result};
use crate::manifest::{self, Manifest};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Entry {
    pub id: String,
    pub dir: PathBuf,
    pub versions: Vec<String>,
    pub active: Option<String>,
    pub enabled: bool,
    pub manifest: Option<Manifest>,
    pub problems: Vec<String>,
}

impl Entry {
    pub fn version_dir(&self) -> Option<PathBuf> {
        self.active.as_ref().map(|v| self.dir.join(v))
    }

    pub fn usable(&self) -> bool {
        self.enabled && self.manifest.is_some() && self.problems.is_empty()
    }

    pub fn to_json(&self) -> Value {
        let m = self.manifest.as_ref();
        json!({
            "id": self.id,
            "versions": self.versions,
            "active": self.active,
            "enabled": self.enabled,
            "usable": self.usable(),
            "problems": self.problems,
            "kind": m.map(|m| m.kind.clone()),
            "description": m.map(|m| m.description.clone()),
            "runtime": m.map(|m| m.runtime.language.clone()),
            "capabilities": m.map(|m| m.capabilities.iter().map(|c| c.name.clone()).collect::<Vec<_>>()),
            "permissions": m.map(|m| m.permissions.clone()),
            "persistent": m.map(|m| m.persistent),
            "memory": m.map(|m| json!({"idle_mb": m.memory.idle_mb, "loaded_mb": m.memory.loaded_mb, "measured": m.memory.measured})),
        })
    }
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, text)?;
    fs::rename(&tmp, path)?;
    Ok(())
}

fn version_key(v: &str) -> (u64, u64, u64) {
    manifest::parse_version(v).unwrap_or((0, 0, 0))
}

fn valid_entry_id(id: &str) -> bool {
    let mut comps = std::path::Path::new(id).components();
    !id.is_empty()
        && !id.contains(['/', '\\', ':', '\0'])
        && !id.starts_with('.')
        && !id.contains("..")
        && matches!(comps.next(), Some(std::path::Component::Normal(_)))
        && comps.next().is_none()
}

/// Read one component directory.
pub fn read_entry(cfg: &Config, id: &str) -> Result<Entry> {
    if !valid_entry_id(id) {
        return err(ErrorCode::BadRequest, format!("invalid component id '{id}'"));
    }
    let dir = cfg.experts_dir.join(id);
    if !dir.is_dir() {
        return err(ErrorCode::NotFound, format!("component '{id}' is not installed"));
    }
    let mut versions: Vec<String> = fs::read_dir(&dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().join("component.json").is_file())
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|v| manifest::parse_version(v).is_some())
        .collect();
    versions.sort_by_key(|v| version_key(v));
    let pinned = fs::read_to_string(dir.join("ACTIVE")).ok().map(|s| s.trim().to_string());
    let mut problems = Vec::new();
    let active = match pinned {
        Some(v) if versions.contains(&v) => Some(v),
        Some(v) => {
            problems.push(format!("ACTIVE names version '{v}' which is not installed"));
            None
        }
        None => versions.last().cloned(),
    };
    let enabled = !dir.join("DISABLED").exists();
    let mut manifest_out = None;
    if let Some(v) = &active {
        match manifest::load(&dir.join(v)) {
            Ok(m) => {
                if m.id != id || &m.version != v {
                    problems.push(format!("manifest says {}@{}, directory says {id}@{v}", m.id, m.version));
                }
                problems.extend(manifest::compatibility_problems(&m, &dir.join(v), cfg));
                manifest_out = Some(m);
            }
            Err(e) => problems.push(e.message),
        }
    } else if versions.is_empty() {
        problems.push("no valid version installed".into());
    }
    Ok(Entry { id: id.to_string(), dir, versions, active, enabled, manifest: manifest_out, problems })
}

/// Every installed component, sorted by id. Records missing/unusable `dependencies.components`.
pub fn scan(cfg: &Config) -> Result<Vec<Entry>> {
    if !cfg.experts_dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut ids: Vec<String> = fs::read_dir(&cfg.experts_dir)?
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .collect();
    ids.sort();
    let mut entries: Vec<Entry> = ids.into_iter().filter(|id| valid_entry_id(id)).map(|id| read_entry(cfg, &id)).collect::<Result<Vec<_>>>()?;
    loop {
        let mut changed = false;
        let snapshot: std::collections::HashMap<String, bool> = entries.iter().map(|e| (e.id.clone(), e.usable())).collect();
        for e in &mut entries {
            let Some(m) = &e.manifest else { continue };
            for dep in &m.dependencies.components {
                let msg = match snapshot.get(dep) {
                    None => Some(format!("missing component dependency '{dep}'")),
                    Some(false) => Some(format!("dependency '{dep}' is not usable")),
                    Some(true) => None,
                };
                if let Some(prob) = msg {
                    if !e.problems.contains(&prob) {
                        e.problems.push(prob);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }
    Ok(entries)
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let target = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            if e.file_name() == "__pycache__" || e.file_name() == "node_modules" {
                continue;
            }
            copy_dir(&e.path(), &target)?;
        } else {
            fs::copy(e.path(), target)?;
        }
    }
    Ok(())
}

/// Install a component version from a directory containing `component.json`.
/// The first installed version of a component becomes active automatically.
pub fn install(cfg: &Config, src: &Path, activate_now: bool) -> Result<Value> {
    let m = manifest::load(src)?;
    let target = cfg.experts_dir.join(&m.id).join(&m.version);
    if target.exists() {
        return err(ErrorCode::Conflict, format!("{}@{} is already installed", m.id, m.version));
    }
    let staging = cfg.experts_dir.join(&m.id).join(format!(".staging-{}", m.version));
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    copy_dir(src, &staging)?;
    let compat = manifest::compatibility_problems(&m, &staging, cfg);
    fs::rename(&staging, &target)?;
    let first = read_entry(cfg, &m.id)?.versions.len() == 1;
    if first || activate_now {
        activate(cfg, &m.id, &m.version)?;
    }
    Ok(json!({"installed": format!("{}@{}", m.id, m.version), "active": first || activate_now, "compatibility_problems": compat}))
}

/// Make `version` active. Refuses a version that is structurally invalid or incompatible.
pub fn activate(cfg: &Config, id: &str, version: &str) -> Result<Value> {
    let entry = read_entry(cfg, id)?;
    if !entry.versions.iter().any(|v| v == version) {
        return err(ErrorCode::NotFound, format!("{id}@{version} is not installed"));
    }
    let dir = entry.dir.join(version);
    let m = manifest::load(&dir)?;
    let problems = manifest::compatibility_problems(&m, &dir, cfg);
    if !problems.is_empty() {
        return err(ErrorCode::Incompatible, problems.join("; "));
    }
    let pinned = entry.dir.join("ACTIVE").exists();
    if entry.active.as_deref() == Some(version) && pinned {
        return Ok(json!({"id": id, "active": version, "changed": false}));
    }
    if entry.active.as_deref() == Some(version) {
        // Implicitly active (highest version, no pin). Pin it, so installing a newer version
        // later does not silently change what runs.
        write_atomic(&entry.dir.join("ACTIVE"), version)?;
        return Ok(json!({"id": id, "active": version, "changed": false, "pinned": true}));
    }
    if let Some(prev) = &entry.active {
        let hist = entry.dir.join("HISTORY");
        let mut text = fs::read_to_string(&hist).unwrap_or_default();
        text.push_str(prev);
        text.push('\n');
        write_atomic(&hist, &text)?;
    }
    write_atomic(&entry.dir.join("ACTIVE"), version)?;
    Ok(json!({"id": id, "active": version, "previous": entry.active, "changed": true}))
}

/// Re-activate the most recent previously active version that is still installed.
pub fn rollback(cfg: &Config, id: &str) -> Result<Value> {
    let entry = read_entry(cfg, id)?;
    let hist_path = entry.dir.join("HISTORY");
    let mut hist: Vec<String> = fs::read_to_string(&hist_path)
        .unwrap_or_default()
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    while let Some(prev) = hist.pop() {
        if Some(&prev) == entry.active.as_ref() || !entry.versions.contains(&prev) {
            continue;
        }
        let dir = entry.dir.join(&prev);
        let m = manifest::load(&dir)?;
        let problems = manifest::compatibility_problems(&m, &dir, cfg);
        if !problems.is_empty() {
            return err(ErrorCode::Incompatible, format!("cannot roll back to {prev}: {}", problems.join("; ")));
        }
        write_atomic(&entry.dir.join("ACTIVE"), &prev)?;
        let mut rest = hist.join("\n");
        if !rest.is_empty() {
            rest.push('\n');
        }
        write_atomic(&hist_path, &rest)?;
        return Ok(json!({"id": id, "active": prev, "previous": entry.active}));
    }
    err(ErrorCode::NotFound, format!("no earlier version of '{id}' to roll back to"))
}

/// Delete an installed version. The active version cannot be removed.
pub fn remove(cfg: &Config, id: &str, version: &str) -> Result<Value> {
    let entry = read_entry(cfg, id)?;
    if !entry.versions.iter().any(|v| v == version) {
        return err(ErrorCode::NotFound, format!("{id}@{version} is not installed"));
    }
    if entry.active.as_deref() == Some(version) {
        return err(ErrorCode::Conflict, format!("{id}@{version} is active; activate another version first"));
    }
    fs::remove_dir_all(entry.dir.join(version))?;
    Ok(json!({"removed": format!("{id}@{version}")}))
}

pub fn set_enabled(cfg: &Config, id: &str, enabled: bool) -> Result<Value> {
    let entry = read_entry(cfg, id)?;
    let flag = entry.dir.join("DISABLED");
    if enabled {
        if flag.exists() {
            fs::remove_file(flag)?;
        }
    } else {
        write_atomic(&flag, "disabled\n")?;
    }
    Ok(json!({"id": id, "enabled": enabled}))
}

/// Usable components offering `capability`, in id order.
pub fn providers<'a>(entries: &'a [Entry], capability: &str) -> Vec<&'a Entry> {
    entries
        .iter()
        .filter(|e| e.usable())
        .filter(|e| e.manifest.as_ref().map_or(false, |m| m.capabilities.iter().any(|c| c.name == capability)))
        .collect()
}

impl From<serde_json::Error> for CoreError {
    fn from(e: serde_json::Error) -> Self {
        CoreError::new(ErrorCode::BadRequest, format!("json: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_entry_blocks_traversal_ids() {
        let mut cfg = Config::default();
        cfg.experts_dir = std::env::temp_dir().join("aco-reg-trav").join("experts");
        for bad in ["..", ".", "..\\data", "../data", "a/b", "C:x", ".hidden", ""] {
            let err = read_entry(&cfg, bad).unwrap_err();
            assert_eq!(err.code, ErrorCode::BadRequest, "bad id {bad:?}");
        }
    }

    #[test]
    fn scan_flags_missing_and_disabled_component_dependencies() {
        let base = std::env::temp_dir().join(format!("aco-reg-deps-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let mut cfg = Config::default();
        cfg.experts_dir = base.join("experts");
        let comp = |id: &str, deps: &[&str]| {
            let dir = cfg.experts_dir.join(id).join("1.0.0");
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("component.json"),
                serde_json::to_string_pretty(&json!({
                    "id": id, "version": "1.0.0", "kind": "expert", "protocol": 1,
                    "entrypoint": {"command": std::env::current_exe().unwrap(), "args": []},
                    "capabilities": [{"name": format!("{id}.run"), "description": "d", "input_schema": {}, "output_schema": {}}],
                    "dependencies": {"components": deps, "packages": []},
                    "runtime": {"language": "rust", "requires": "native"},
                    "hardware": {"cpu_features": [], "gpu": "none"},
                    "memory": {"idle_mb": 1, "loaded_mb": 1},
                    "execution_modes": ["process"],
                    "compatibility": {"core": "*", "os": ["windows", "linux", "macos"]},
                    "health": {"startup_timeout_ms": 1, "invoke_timeout_ms": 1},
                    "errors": {"on_crash": "restart", "max_restarts": 1}
                }))
                .unwrap(),
            )
            .unwrap();
        };
        comp("child", &["parent"]);
        let es = scan(&cfg).unwrap();
        assert!(!es[0].usable());
        assert!(es[0].problems.iter().any(|p| p.contains("missing component dependency 'parent'")));

        comp("parent", &[]);
        let es2 = scan(&cfg).unwrap();
        assert!(es2.iter().all(|e| e.usable()));

        set_enabled(&cfg, "parent", false).unwrap();
        let es3 = scan(&cfg).unwrap();
        let child = es3.iter().find(|e| e.id == "child").unwrap();
        assert!(!child.usable());
        assert!(child.problems.iter().any(|p| p.contains("dependency 'parent' is not usable")));
        let _ = fs::remove_dir_all(&base);
    }
}
