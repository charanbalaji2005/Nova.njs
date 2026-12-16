//! NovaPM — the NovaJS package manager.
//!
//! * `nova.toml`  manifest: `[package]`, `[dependencies]`, optional `[scripts]`
//! * `nova.lock`  exact versions, sources and sha256 checksums
//! * dependency sources: registry (REST, see `registry.rs`), git, local path
//! * installed packages live in `nova_modules/<name>` (flat; one version per name)
//!
//! Security properties:
//! * archives are verified against the sha256 recorded in the registry index
//!   and in `nova.lock` before extraction;
//! * extraction refuses absolute paths, `..`, links, devices and oversized
//!   archives (see `safe_extract`);
//! * NovaPM never executes package scripts (`[scripts]` is reported, not run).
//!
//! Limitations (also in docs/STATUS.md): packages share the importer's
//! namespace (no per-package namespaces yet); the resolver chooses one version
//! per package name (highest satisfying all requirements, no backtracking).

use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const MAX_ARCHIVE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_FILES: usize = 20_000;

// ---------------------------------------------------------------- manifest

#[derive(Clone, Debug, PartialEq)]
pub enum DepSource {
    Registry { req: semver::VersionReq, registry: Option<String> },
    Path(PathBuf),
    Git { url: String, reference: GitRef },
}

#[derive(Clone, Debug, PartialEq)]
pub enum GitRef {
    Rev(String),
    Tag(String),
    Branch(String),
    Default,
}

#[derive(Clone, Debug)]
pub struct Manifest {
    pub name: String,
    pub version: semver::Version,
    pub entry: String,
    pub description: String,
    pub license: String,
    pub deps: BTreeMap<String, DepSource>,
    pub scripts: Vec<String>,
    pub registry: Option<String>,
}

pub fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

fn parse_req(s: &str) -> Result<semver::VersionReq, String> {
    let s = s.trim();
    if s == "*" || s.is_empty() {
        return Ok(semver::VersionReq::STAR);
    }
    semver::VersionReq::parse(s).map_err(|e| format!("invalid version requirement `{s}`: {e}"))
}

pub fn parse_manifest(text: &str, dir: &Path) -> Result<Manifest, String> {
    let v: toml::Value = text.parse().map_err(|e: toml::de::Error| format!("nova.toml: {}", e.message()))?;
    let pkg = v.get("package").and_then(|p| p.as_table()).ok_or("nova.toml: missing [package] table")?;
    let gs = |k: &str| pkg.get(k).and_then(|x| x.as_str()).map(str::to_string);
    let name = gs("name").ok_or("nova.toml: [package] needs `name`")?;
    if !valid_name(&name) {
        return Err(format!("nova.toml: invalid package name `{name}` (lowercase letters, digits, `-`, `_`; must start with a letter)"));
    }
    let version = semver::Version::parse(&gs("version").ok_or("nova.toml: [package] needs `version`")?).map_err(|e| format!("nova.toml: invalid version: {e}"))?;
    let mut deps = BTreeMap::new();
    if let Some(t) = v.get("dependencies").and_then(|d| d.as_table()) {
        for (k, d) in t {
            if !valid_name(k) {
                return Err(format!("nova.toml: invalid dependency name `{k}`"));
            }
            let src = match d {
                toml::Value::String(r) => DepSource::Registry { req: parse_req(r)?, registry: None },
                toml::Value::Table(t) => {
                    let g = |k: &str| t.get(k).and_then(|x| x.as_str()).map(str::to_string);
                    if let Some(p) = g("path") {
                        DepSource::Path(dir.join(p))
                    } else if let Some(url) = g("git") {
                        let reference = if let Some(r) = g("rev") {
                            GitRef::Rev(r)
                        } else if let Some(r) = g("tag") {
                            GitRef::Tag(r)
                        } else if let Some(r) = g("branch") {
                            GitRef::Branch(r)
                        } else {
                            GitRef::Default
                        };
                        DepSource::Git { url, reference }
                    } else if let Some(r) = g("version") {
                        DepSource::Registry { req: parse_req(&r)?, registry: g("registry") }
                    } else {
                        return Err(format!("nova.toml: dependency `{k}` needs `version`, `path` or `git`"));
                    }
                }
                _ => return Err(format!("nova.toml: dependency `{k}` must be a version string or a table")),
            };
            deps.insert(k.clone(), src);
        }
    }
    let scripts = v.get("scripts").and_then(|s| s.as_table()).map(|t| t.keys().cloned().collect()).unwrap_or_default();
    let registry = v.get("registry").and_then(|r| r.get("default")).and_then(|x| x.as_str()).map(str::to_string);
    Ok(Manifest {
        name,
        version,
        entry: gs("entry").unwrap_or_else(|| "src/lib.njs".into()),
        description: gs("description").unwrap_or_default(),
        license: gs("license").unwrap_or_default(),
        deps,
        scripts,
        registry,
    })
}

pub fn read_manifest(dir: &Path) -> Result<Manifest, String> {
    let text = std::fs::read_to_string(dir.join("nova.toml")).map_err(|e| format!("cannot read {}: {e}", dir.join("nova.toml").display()))?;
    parse_manifest(&text, dir)
}

/// Directory containing nova.toml, searching upwards from `start`.
pub fn project_root(start: &Path) -> Option<PathBuf> {
    let mut d = start.canonicalize().ok()?;
    loop {
        if d.join("nova.toml").is_file() {
            return Some(d);
        }
        if !d.pop() {
            return None;
        }
    }
}

/// Edit `[dependencies]` in nova.toml text, preserving the rest of the file.
pub fn set_dependency(text: &str, name: &str, value: Option<&str>) -> String {
    let mut out: Vec<String> = vec![];
    let mut in_deps = false;
    let mut done = false;
    let mut saw_deps = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            if in_deps && !done {
                if let Some(v) = value {
                    // insert before trailing blank lines of the section
                    let mut blanks = 0;
                    while out.last().is_some_and(|l| l.trim().is_empty()) {
                        out.pop();
                        blanks += 1;
                    }
                    out.push(format!("{name} = {v}"));
                    out.extend(std::iter::repeat_n(String::new(), blanks));
                }
                done = true;
            }
            in_deps = t == "[dependencies]";
            saw_deps |= in_deps;
            out.push(line.to_string());
            continue;
        }
        if in_deps {
            let key = t.split('=').next().unwrap_or("").trim().trim_matches('"');
            if key == name && !t.starts_with('#') {
                if let Some(v) = value {
                    out.push(format!("{name} = {v}"));
                }
                done = true;
                continue;
            }
        }
        out.push(line.to_string());
    }
    if !done {
        if let Some(v) = value {
            if !saw_deps {
                if out.last().is_some_and(|l| !l.trim().is_empty()) {
                    out.push(String::new());
                }
                out.push("[dependencies]".into());
            } else {
                while out.last().is_some_and(|l| l.trim().is_empty()) {
                    out.pop();
                }
            }
            out.push(format!("{name} = {v}"));
        }
    }
    let mut s = out.join("\n");
    s.push('\n');
    s
}

// ---------------------------------------------------------------- lock file

#[derive(Clone, Debug, PartialEq)]
pub struct Locked {
    pub name: String,
    pub version: semver::Version,
    /// "registry+URL", "git+URL#COMMIT", "path+PATH"
    pub source: String,
    /// "sha256:..." of the archive (registry) or of the file tree (git/path)
    pub checksum: String,
    pub deps: Vec<String>,
}

pub fn write_lock(pkgs: &[Locked]) -> String {
    let mut s = String::from("# This file is generated by NovaPM. Do not edit by hand.\nversion = 1\n");
    for p in pkgs {
        s.push_str(&format!(
            "\n[[package]]\nname = \"{}\"\nversion = \"{}\"\nsource = \"{}\"\nchecksum = \"{}\"\ndependencies = [{}]\n",
            p.name,
            p.version,
            p.source.replace('\\', "\\\\").replace('"', "\\\""),
            p.checksum,
            p.deps.iter().map(|d| format!("\"{d}\"")).collect::<Vec<_>>().join(", ")
        ));
    }
    s
}

pub fn read_lock(path: &Path) -> Result<Vec<Locked>, String> {
    match std::fs::read_to_string(path) {
        Ok(t) => read_lock_text(&t),
        Err(_) => Ok(vec![]),
    }
}

pub fn read_lock_text(text: &str) -> Result<Vec<Locked>, String> {
    let v: toml::Value = text.parse().map_err(|e: toml::de::Error| format!("nova.lock: {}", e.message()))?;
    let mut out = vec![];
    for p in v.get("package").and_then(|p| p.as_array()).cloned().unwrap_or_default() {
        let g = |k: &str| p.get(k).and_then(|x| x.as_str()).map(str::to_string).ok_or(format!("nova.lock: package entry without `{k}`"));
        out.push(Locked {
            name: g("name")?,
            version: semver::Version::parse(&g("version")?).map_err(|e| format!("nova.lock: {e}"))?,
            source: g("source")?,
            checksum: g("checksum")?,
            deps: p.get("dependencies").and_then(|d| d.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------- hashing & archives

pub fn sha256_hex(data: &[u8]) -> String {
    let h = Sha256::digest(data);
    h.iter().map(|b| format!("{b:02x}")).collect()
}

fn excluded(rel: &Path) -> bool {
    rel.components().any(|c| {
        let s = c.as_os_str().to_string_lossy();
        s.starts_with('.') || s == "nova_modules" || s == "target" || s == "build" || s == "vendor"
    })
}

/// Package files (regular files only), sorted, relative to `dir`.
pub fn package_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let rd = std::fs::read_dir(&d).map_err(|e| format!("cannot read {}: {e}", d.display()))?;
        for e in rd.flatten() {
            let p = e.path();
            let rel = p.strip_prefix(dir).unwrap().to_path_buf();
            if excluded(&rel) {
                continue;
            }
            let ft = e.file_type().map_err(|e| e.to_string())?;
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                out.push(rel);
            }
        }
    }
    out.sort();
    if out.len() > MAX_FILES {
        return Err(format!("package has too many files ({} > {MAX_FILES})", out.len()));
    }
    Ok(out)
}

/// Deterministic hash of a directory tree (git and path dependencies).
pub fn tree_hash(dir: &Path) -> Result<String, String> {
    let mut h = Sha256::new();
    for rel in package_files(dir)? {
        let data = std::fs::read(dir.join(&rel)).map_err(|e| e.to_string())?;
        h.update(rel.to_string_lossy().replace('\\', "/").as_bytes());
        h.update([0]);
        h.update((data.len() as u64).to_le_bytes());
        h.update(&data);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Build a reproducible `.tar.gz` of a package directory (fixed mtimes/owners).
pub fn pack(dir: &Path) -> Result<(Vec<u8>, Vec<PathBuf>), String> {
    let files = package_files(dir)?;
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tb = tar::Builder::new(gz);
    tb.mode(tar::HeaderMode::Deterministic);
    for rel in &files {
        let data = std::fs::read(dir.join(rel)).map_err(|e| e.to_string())?;
        let mut hd = tar::Header::new_gnu();
        hd.set_size(data.len() as u64);
        hd.set_mode(0o644);
        hd.set_mtime(0);
        hd.set_entry_type(tar::EntryType::Regular);
        tb.append_data(&mut hd, rel, data.as_slice()).map_err(|e| e.to_string())?;
    }
    let gz = tb.into_inner().map_err(|e| e.to_string())?;
    let bytes = gz.finish().map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(format!("package archive is too large ({} bytes > {MAX_ARCHIVE_BYTES})", bytes.len()));
    }
    Ok((bytes, files))
}

/// Read one file out of an archive without extracting (used by the registry).
pub fn read_from_archive(archive: &[u8], name: &str) -> Result<Option<Vec<u8>>, String> {
    let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        if e.path().map_err(|e| e.to_string())?.as_os_str() == name {
            let mut v = vec![];
            e.by_ref().take(1 << 20).read_to_end(&mut v).map_err(|e| e.to_string())?;
            return Ok(Some(v));
        }
    }
    Ok(None)
}

/// Extract a package archive into `dest`, refusing anything that could escape
/// `dest` or that is not a plain file/directory. `dest` must not exist yet.
pub fn safe_extract(archive: &[u8], dest: &Path) -> Result<(), String> {
    if archive.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err("archive too large".into());
    }
    let tmp = dest.with_extension("partial");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let r = (|| {
        let mut ar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
        let mut total = 0u64;
        let mut count = 0usize;
        for e in ar.entries().map_err(|e| format!("corrupt archive: {e}"))? {
            let mut e = e.map_err(|e| format!("corrupt archive: {e}"))?;
            count += 1;
            if count > MAX_FILES {
                return Err("archive has too many entries".to_string());
            }
            let path = e.path().map_err(|e| format!("bad path in archive: {e}"))?.to_path_buf();
            let mut clean = PathBuf::new();
            for c in path.components() {
                match c {
                    std::path::Component::Normal(s) => clean.push(s),
                    std::path::Component::CurDir => {}
                    _ => return Err(format!("refusing archive entry with unsafe path `{}`", path.display())),
                }
            }
            if clean.as_os_str().is_empty() {
                continue;
            }
            let kind = e.header().entry_type();
            match kind {
                tar::EntryType::Directory => {
                    std::fs::create_dir_all(tmp.join(&clean)).map_err(|e| e.to_string())?;
                }
                tar::EntryType::Regular | tar::EntryType::Continuous => {
                    let size = e.header().size().map_err(|e| e.to_string())?;
                    total += size;
                    if total > MAX_UNPACKED_BYTES {
                        return Err("archive expands to too much data".to_string());
                    }
                    let out = tmp.join(&clean);
                    if let Some(p) = out.parent() {
                        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                    }
                    // parents were created by us from Normal components only, but
                    // refuse to write through anything that is not a plain directory
                    let mut probe = out.parent();
                    while let Some(p) = probe {
                        if p == tmp {
                            break;
                        }
                        if std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
                            return Err("refusing to write through a symbolic link".to_string());
                        }
                        probe = p.parent();
                    }
                    let mut data = vec![];
                    e.by_ref().take(size).read_to_end(&mut data).map_err(|e| e.to_string())?;
                    std::fs::write(&out, data).map_err(|e| e.to_string())?;
                }
                tar::EntryType::XGlobalHeader | tar::EntryType::XHeader | tar::EntryType::GNULongName => {}
                other => return Err(format!("refusing archive entry `{}` of type {other:?} (only files and directories are allowed)", path.display())),
            }
        }
        Ok(())
    })();
    match r {
        Ok(()) => {
            let _ = std::fs::remove_dir_all(dest);
            std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            Err(e)
        }
    }
}

// ---------------------------------------------------------------- configuration

pub fn nova_home() -> PathBuf {
    if let Ok(h) = std::env::var("NOVA_HOME") {
        return PathBuf::from(h);
    }
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".nova")
}

/// credentials: registry URL → token (stored with 0600 permissions)
pub fn read_credentials() -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    if let Ok(t) = std::fs::read_to_string(nova_home().join("credentials.toml")) {
        if let Ok(v) = t.parse::<toml::Value>() {
            if let Some(tab) = v.get("registries").and_then(|r| r.as_table()) {
                for (k, v) in tab {
                    if let Some(tok) = v.get("token").and_then(|t| t.as_str()) {
                        m.insert(k.clone(), tok.to_string());
                    }
                }
            }
        }
    }
    m
}

pub fn write_credentials(m: &BTreeMap<String, String>, default: Option<&str>) -> Result<(), String> {
    let dir = nova_home();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut s = String::from("# NovaPM registry credentials. Keep this file private.\n");
    if let Some(d) = default {
        s.push_str(&format!("default = \"{d}\"\n"));
    } else if let Some(d) = default_registry_from_file() {
        s.push_str(&format!("default = \"{d}\"\n"));
    }
    for (k, v) in m {
        s.push_str(&format!("\n[registries.\"{k}\"]\ntoken = \"{v}\"\n"));
    }
    let path = dir.join("credentials.toml");
    std::fs::write(&path, s).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn default_registry_from_file() -> Option<String> {
    let t = std::fs::read_to_string(nova_home().join("credentials.toml")).ok()?;
    let v: toml::Value = t.parse().ok()?;
    v.get("default").and_then(|d| d.as_str()).map(str::to_string)
}

/// Registry URL: --registry flag > NOVA_REGISTRY > nova.toml [registry] default > `nova login` default.
pub fn registry_url(flag: Option<&str>, manifest: Option<&Manifest>) -> Option<String> {
    flag.map(str::to_string)
        .or_else(|| std::env::var("NOVA_REGISTRY").ok().filter(|s| !s.is_empty()))
        .or_else(|| manifest.and_then(|m| m.registry.clone()))
        .or_else(default_registry_from_file)
        .map(|s| s.trim_end_matches('/').to_string())
}

// ---------------------------------------------------------------- registry client

#[derive(Clone, Debug)]
pub struct IndexVersion {
    pub version: semver::Version,
    pub sha256: String,
    pub deps: BTreeMap<String, String>,
    pub yanked: bool,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(std::time::Duration::from_secs(60)).build()
}

fn http_err(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, r) => {
            let body = r.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string)).unwrap_or(body);
            format!("registry returned HTTP {code}: {msg}")
        }
        ureq::Error::Transport(t) => format!("cannot reach registry: {t}"),
    }
}

pub fn fetch_index(reg: &str, name: &str) -> Result<Vec<IndexVersion>, String> {
    let r = agent().get(&format!("{reg}/api/v1/packages/{name}")).call();
    let v: serde_json::Value = match r {
        Ok(r) => r.into_json().map_err(|e| format!("bad registry response: {e}"))?,
        Err(ureq::Error::Status(404, _)) => return Err(format!("package `{name}` not found in registry {reg}")),
        Err(e) => return Err(http_err(e)),
    };
    let mut out = vec![];
    for x in v.get("versions").and_then(|a| a.as_array()).cloned().unwrap_or_default() {
        let version = semver::Version::parse(x.get("version").and_then(|s| s.as_str()).unwrap_or("")).map_err(|e| format!("bad version in registry index: {e}"))?;
        let deps =
            x.get("dependencies").and_then(|d| d.as_object()).map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("*").to_string())).collect()).unwrap_or_default();
        out.push(IndexVersion {
            version,
            sha256: x.get("sha256").and_then(|s| s.as_str()).unwrap_or("").to_string(),
            deps,
            yanked: x.get("yanked").and_then(|b| b.as_bool()).unwrap_or(false),
        });
    }
    Ok(out)
}

pub fn download(reg: &str, name: &str, version: &semver::Version) -> Result<Vec<u8>, String> {
    let r = agent().get(&format!("{reg}/api/v1/packages/{name}/{version}/download")).call().map_err(http_err)?;
    let mut v = vec![];
    r.into_reader().take(MAX_ARCHIVE_BYTES + 1).read_to_end(&mut v).map_err(|e| e.to_string())?;
    if v.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err("download exceeds the maximum archive size".into());
    }
    Ok(v)
}

pub fn publish(reg: &str, token: &str, archive: &[u8]) -> Result<serde_json::Value, String> {
    agent()
        .put(&format!("{reg}/api/v1/packages/new"))
        .set("Authorization", &format!("Bearer {token}"))
        .set("Content-Type", "application/gzip")
        .send_bytes(archive)
        .map_err(http_err)?
        .into_json()
        .map_err(|e| e.to_string())
}

pub fn search(reg: &str, q: &str) -> Result<serde_json::Value, String> {
    agent().get(&format!("{reg}/api/v1/search")).query("q", q).call().map_err(http_err)?.into_json().map_err(|e| e.to_string())
}

pub fn advisories(reg: &str) -> Result<serde_json::Value, String> {
    agent().get(&format!("{reg}/api/v1/advisories")).call().map_err(http_err)?.into_json().map_err(|e| e.to_string())
}

pub fn whoami(reg: &str, token: &str) -> Result<String, String> {
    let v: serde_json::Value =
        agent().get(&format!("{reg}/api/v1/me")).set("Authorization", &format!("Bearer {token}")).call().map_err(http_err)?.into_json().map_err(|e| e.to_string())?;
    Ok(v.get("user").and_then(|u| u.as_str()).unwrap_or("?").to_string())
}

// ---------------------------------------------------------------- git

fn git(args: &[&str], dir: Option<&Path>) -> Result<String, String> {
    let mut c = Command::new("git");
    if let Some(d) = dir {
        c.current_dir(d);
    }
    // never run hooks or prompt for credentials
    c.env("GIT_TERMINAL_PROMPT", "0").args(["-c", "core.hooksPath=/dev/null", "-c", "protocol.file.allow=always"]).args(args);
    let o = c.output().map_err(|e| format!("git is required for git dependencies: {e}"))?;
    if !o.status.success() {
        return Err(format!("git {} failed: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Clone/fetch into the cache and check out `reference` (or exact `commit`).
/// Returns (checkout dir, commit).
pub fn git_checkout(url: &str, reference: &GitRef, commit: Option<&str>) -> Result<(PathBuf, String), String> {
    let key = &sha256_hex(url.as_bytes())[..16];
    let dir = nova_home().join("git").join(key);
    if !dir.join(".git").exists() {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.parent().unwrap()).map_err(|e| e.to_string())?;
        git(&["clone", "--quiet", "--no-checkout", url, dir.to_str().unwrap()], None)?;
    } else {
        git(&["fetch", "--quiet", "--tags", "--force", "origin"], Some(&dir))?;
    }
    let target = match (commit, reference) {
        (Some(c), _) => c.to_string(),
        (None, GitRef::Rev(r)) => r.clone(),
        (None, GitRef::Tag(t)) => format!("refs/tags/{t}"),
        (None, GitRef::Branch(b)) => format!("origin/{b}"),
        (None, GitRef::Default) => "origin/HEAD".to_string(),
    };
    let commit = git(&["rev-parse", "--verify", &format!("{target}^{{commit}}")], Some(&dir))?;
    git(&["checkout", "--quiet", "--force", &commit], Some(&dir))?;
    git(&["clean", "-fdxq"], Some(&dir))?;
    Ok((dir, commit))
}

fn copy_tree(src: &Path, dest: &Path) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(dest);
    for rel in package_files(src)? {
        let to = dest.join(&rel);
        std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::copy(src.join(&rel), &to).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---------------------------------------------------------------- resolver

#[derive(Clone, Debug)]
pub struct Resolved {
    pub locked: Locked,
    /// where the package files come from at install time
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub enum Origin {
    Registry(String),
    Git(PathBuf),
    Path(PathBuf),
}

pub struct Resolver<'a> {
    pub registry: Option<String>,
    /// previously locked packages to prefer (empty for `update`)
    pub prefer: &'a [Locked],
    pub offline: bool,
    index_cache: BTreeMap<(String, String), Vec<IndexVersion>>,
}

impl<'a> Resolver<'a> {
    pub fn new(registry: Option<String>, prefer: &'a [Locked], offline: bool) -> Self {
        Resolver { registry, prefer, offline, index_cache: BTreeMap::new() }
    }

    fn index(&mut self, reg: &str, name: &str) -> Result<Vec<IndexVersion>, String> {
        let k = (reg.to_string(), name.to_string());
        if let Some(v) = self.index_cache.get(&k) {
            return Ok(v.clone());
        }
        if self.offline {
            return Err(format!("`{name}` is not in nova.lock and --offline forbids contacting the registry"));
        }
        let v = fetch_index(reg, name)?;
        self.index_cache.insert(k, v.clone());
        Ok(v)
    }

    /// Resolve the full dependency graph of `root`: repeat {collect the
    /// requirements reachable from the root through the current choices;
    /// choose the best version for each name} until the choices stop changing.
    pub fn resolve(&mut self, root: &Manifest) -> Result<Vec<Resolved>, String> {
        let mut chosen: BTreeMap<String, Resolved> = BTreeMap::new();
        let mut dep_cache: BTreeMap<(String, String), Vec<(String, DepSource)>> = BTreeMap::new();
        for _round in 0..100 {
            let mut reqs: BTreeMap<String, Vec<(DepSource, String)>> = BTreeMap::new();
            let mut queue: Vec<String> = vec![];
            for (n, d) in &root.deps {
                reqs.entry(n.clone()).or_default().push((d.clone(), root.name.clone()));
                queue.push(n.clone());
            }
            let mut seen: BTreeSet<String> = BTreeSet::new();
            while let Some(n) = queue.pop() {
                if !seen.insert(n.clone()) {
                    continue;
                }
                let Some(c) = chosen.get(&n) else { continue };
                let key = (c.locked.name.clone(), format!("{} {}", c.locked.version, c.locked.source));
                if !dep_cache.contains_key(&key) {
                    let d = self.deps_of(c)?;
                    dep_cache.insert(key.clone(), d);
                }
                for (dn, ds) in &dep_cache[&key] {
                    if dn == &root.name {
                        return Err(format!("dependency cycle: `{}` is required by its own dependency `{n}`", root.name));
                    }
                    reqs.entry(dn.clone()).or_default().push((ds.clone(), format!("{n} {}", c.locked.version)));
                    queue.push(dn.clone());
                }
            }
            let mut next: BTreeMap<String, Resolved> = BTreeMap::new();
            for (name, rs) in &reqs {
                let mut r = self.choose(name, rs)?;
                let key = (r.locked.name.clone(), format!("{} {}", r.locked.version, r.locked.source));
                if let Some(d) = dep_cache.get(&key) {
                    r.locked.deps = d.iter().map(|(n, _)| n.clone()).collect();
                }
                next.insert(name.clone(), r);
            }
            let same = next.len() == chosen.len()
                && next
                    .iter()
                    .all(|(k, v)| chosen.get(k).is_some_and(|c| c.locked.version == v.locked.version && c.locked.source == v.locked.source && c.locked.deps == v.locked.deps));
            chosen = next;
            if same {
                return Ok(chosen.into_values().collect());
            }
        }
        Err("dependency resolution did not converge (conflicting requirements?)".into())
    }

    fn choose(&mut self, name: &str, rs: &[(DepSource, String)]) -> Result<Resolved, String> {
        let non_reg: Vec<&(DepSource, String)> = rs.iter().filter(|(d, _)| !matches!(d, DepSource::Registry { .. })).collect();
        if let Some((src, _)) = non_reg.first() {
            // path/git source wins; all such sources must agree
            if non_reg.iter().any(|(d, _)| d != src) {
                return Err(format!("conflicting sources for `{name}`: {}", rs.iter().map(|(d, b)| format!("{} wants {d:?}", b)).collect::<Vec<_>>().join("; ")));
            }
            let r = match src {
                DepSource::Path(p) => {
                    let p = p.canonicalize().map_err(|e| format!("path dependency `{name}` ({}) not found: {e}", p.display()))?;
                    let m = read_manifest(&p)?;
                    if m.name != name {
                        return Err(format!("path dependency `{name}` points to package `{}`", m.name));
                    }
                    Resolved {
                        locked: Locked {
                            name: name.into(),
                            version: m.version.clone(),
                            source: format!("path+{}", p.display()),
                            checksum: format!("sha256:{}", tree_hash(&p)?),
                            deps: vec![],
                        },
                        origin: Origin::Path(p),
                    }
                }
                DepSource::Git { url, reference } => {
                    let pinned =
                        self.prefer.iter().find(|l| l.name == name && l.source.starts_with(&format!("git+{url}#"))).map(|l| l.source.rsplit('#').next().unwrap().to_string());
                    if self.offline && pinned.is_none() {
                        return Err(format!("git dependency `{name}` is not locked and --offline is set"));
                    }
                    let (dir, commit) = git_checkout(url, reference, pinned.as_deref())?;
                    let m = read_manifest(&dir)?;
                    if m.name != name {
                        return Err(format!("git dependency `{name}` contains package `{}`", m.name));
                    }
                    Resolved {
                        locked: Locked {
                            name: name.into(),
                            version: m.version.clone(),
                            source: format!("git+{url}#{commit}"),
                            checksum: format!("sha256:{}", tree_hash(&dir)?),
                            deps: vec![],
                        },
                        origin: Origin::Git(dir),
                    }
                }
                DepSource::Registry { .. } => unreachable!(),
            };
            for (d, by) in rs {
                if let DepSource::Registry { req, .. } = d {
                    if !req.matches(&r.locked.version) {
                        return Err(format!(
                            "`{by}` requires {name} {req}, but the {} source provides {}",
                            if matches!(r.origin, Origin::Path(_)) { "path" } else { "git" },
                            r.locked.version
                        ));
                    }
                }
            }
            return Ok(r);
        }
        // registry: every requirement must agree on the registry URL
        let mut reg: Option<String> = None;
        for (d, _) in rs {
            if let DepSource::Registry { registry, .. } = d {
                let r = registry.clone().or_else(|| self.registry.clone());
                if reg.is_some() && r.is_some() && reg != r {
                    return Err(format!("`{name}` is requested from two different registries"));
                }
                reg = reg.or(r);
            }
        }
        let reg = reg.ok_or_else(|| {
            format!("no registry configured for `{name}`\n  help: run `nova login --registry <url>`, set NOVA_REGISTRY, or add [registry] default = \"<url>\" to nova.toml")
        })?;
        let matches_all = |v: &semver::Version| rs.iter().all(|(d, _)| matches!(d, DepSource::Registry { req, .. } if req.matches(v)));
        // prefer the locked version when it still satisfies everything
        if let Some(l) = self.prefer.iter().find(|l| l.name == name && l.source == format!("registry+{reg}")) {
            if matches_all(&l.version) {
                let r = Resolved { locked: l.clone(), origin: Origin::Registry(reg.clone()) };
                return Ok(r);
            }
        }
        let idx = self.index(&reg, name)?;
        let best = idx.iter().filter(|v| !v.yanked && matches_all(&v.version)).max_by(|a, b| a.version.cmp(&b.version));
        let Some(best) = best else {
            let avail: Vec<String> = idx.iter().filter(|v| !v.yanked).map(|v| v.version.to_string()).collect();
            return Err(format!(
                "no version of `{name}` satisfies {}\n  available: {}",
                rs.iter()
                    .map(|(d, by)| match d {
                        DepSource::Registry { req, .. } => format!("{req} (from {by})"),
                        _ => String::new(),
                    })
                    .collect::<Vec<_>>()
                    .join(" and "),
                if avail.is_empty() { "none".into() } else { avail.join(", ") }
            ));
        };
        Ok(Resolved {
            locked: Locked { name: name.into(), version: best.version.clone(), source: format!("registry+{reg}"), checksum: format!("sha256:{}", best.sha256), deps: vec![] },
            origin: Origin::Registry(reg),
        })
    }

    fn deps_of(&mut self, r: &Resolved) -> Result<Vec<(String, DepSource)>, String> {
        match &r.origin {
            Origin::Path(p) | Origin::Git(p) => Ok(read_manifest(p)?.deps.into_iter().collect()),
            Origin::Registry(reg) => {
                let reg = reg.clone();
                let idx = match self.index(&reg, &r.locked.name) {
                    Ok(i) => i,
                    Err(e) if self.offline => {
                        // offline: dependencies come from the lock file
                        let _ = e;
                        return Ok(self
                            .prefer
                            .iter()
                            .find(|l| l.name == r.locked.name)
                            .map(|l| {
                                l.deps
                                    .iter()
                                    .filter_map(|d| self.prefer.iter().find(|x| &x.name == d))
                                    .map(|x| (x.name.clone(), DepSource::Registry { req: semver::VersionReq::parse(&format!("={}", x.version)).unwrap(), registry: None }))
                                    .collect()
                            })
                            .unwrap_or_default());
                    }
                    Err(e) => return Err(e),
                };
                let v = idx.iter().find(|v| v.version == r.locked.version).ok_or_else(|| format!("{} {} is no longer in the registry", r.locked.name, r.locked.version))?;
                v.deps.iter().map(|(n, req)| Ok((n.clone(), DepSource::Registry { req: parse_req(req)?, registry: Some(reg.clone()) }))).collect()
            }
        }
    }
}

// ---------------------------------------------------------------- install

pub struct InstallReport {
    pub installed: usize,
    pub up_to_date: usize,
    pub script_warnings: Vec<String>,
}

/// Materialise resolved packages into `<root>/nova_modules`, verifying checksums.
pub fn install(root: &Path, pkgs: &[Resolved], offline: bool) -> Result<InstallReport, String> {
    let nm = root.join("nova_modules");
    std::fs::create_dir_all(&nm).map_err(|e| e.to_string())?;
    let stamp = |n: &str| nm.join(format!(".{n}.installed"));
    let mut rep = InstallReport { installed: 0, up_to_date: 0, script_warnings: vec![] };
    for r in pkgs {
        let l = &r.locked;
        let dest = nm.join(&l.name);
        let want_stamp = format!("{} {} {}", l.version, l.source, l.checksum);
        if dest.exists() && std::fs::read_to_string(stamp(&l.name)).ok().as_deref() == Some(want_stamp.as_str()) && !matches!(r.origin, Origin::Path(_)) {
            rep.up_to_date += 1;
            continue;
        }
        match &r.origin {
            Origin::Registry(reg) => {
                let cache = nova_home().join("cache").join(format!("{}-{}.tar.gz", l.name, l.version));
                let expected = l.checksum.trim_start_matches("sha256:");
                let data = match std::fs::read(&cache) {
                    Ok(d) if sha256_hex(&d) == expected => d,
                    _ => {
                        if offline {
                            return Err(format!("{} {} is not in the local cache and --offline is set", l.name, l.version));
                        }
                        let d = download(reg, &l.name, &l.version)?;
                        let _ = std::fs::create_dir_all(cache.parent().unwrap());
                        let _ = std::fs::write(&cache, &d);
                        d
                    }
                };
                let got = sha256_hex(&data);
                if got != expected {
                    return Err(format!(
                        "checksum mismatch for {} {}:\n  expected sha256:{expected}\n  got      sha256:{got}\n  the package may have been tampered with; refusing to install",
                        l.name, l.version
                    ));
                }
                safe_extract(&data, &dest)?;
            }
            Origin::Git(dir) => {
                let h = format!("sha256:{}", tree_hash(dir)?);
                if h != l.checksum {
                    return Err(format!("checksum mismatch for git dependency {} (expected {}, got {h})", l.name, l.checksum));
                }
                copy_tree(dir, &dest)?;
            }
            Origin::Path(p) => {
                let _ = std::fs::remove_dir_all(&dest);
                let _ = std::fs::remove_file(&dest);
                #[cfg(unix)]
                std::os::unix::fs::symlink(p, &dest).map_err(|e| e.to_string())?;
                #[cfg(not(unix))]
                copy_tree(p, &dest)?;
            }
        }
        let m = read_manifest(&dest)?;
        if m.name != l.name || m.version != l.version {
            return Err(format!("package archive for {} {} contains {} {}", l.name, l.version, m.name, m.version));
        }
        if !m.scripts.is_empty() {
            rep.script_warnings.push(format!("{} declares scripts ({}); NovaPM does not run package scripts", l.name, m.scripts.join(", ")));
        }
        let _ = std::fs::write(stamp(&l.name), want_stamp);
        rep.installed += 1;
    }
    // remove packages that are no longer part of the graph
    let keep: BTreeSet<&str> = pkgs.iter().map(|r| r.locked.name.as_str()).collect();
    if let Ok(rd) = std::fs::read_dir(&nm) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            let base = n.trim_start_matches('.').trim_end_matches(".installed").to_string();
            if !keep.contains(base.as_str()) {
                let p = e.path();
                if std::fs::symlink_metadata(&p).map(|m| m.is_dir()).unwrap_or(false) {
                    let _ = std::fs::remove_dir_all(&p);
                } else {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    Ok(rep)
}

/// Entry file of an installed package for `import "<name>"`, searching
/// `nova_modules/` and `vendor/` upwards from `from_dir`.
pub fn resolve_import(name: &str, from_dir: &Path) -> Option<PathBuf> {
    if !valid_name(name) {
        return None;
    }
    let mut d = from_dir.canonicalize().ok()?;
    loop {
        for sub in ["nova_modules", "vendor"] {
            let pkg = d.join(sub).join(name);
            if pkg.join("nova.toml").is_file() {
                let entry = read_manifest(&pkg).map(|m| m.entry).unwrap_or_else(|_| "src/lib.njs".into());
                return Some(pkg.join(entry));
            }
        }
        if !d.pop() {
            return None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_with(entries: &[(&str, tar::EntryType, &[u8], Option<&str>)]) -> Vec<u8> {
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tb = tar::Builder::new(gz);
        for (path, kind, data, link) in entries {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(*kind);
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            // bypass tar-rs path validation to craft malicious names
            let name = h.as_gnu_mut().unwrap();
            name.name[..path.len()].copy_from_slice(path.as_bytes());
            if let Some(l) = link {
                h.set_link_name(l).unwrap();
            }
            h.set_cksum();
            tb.append(&h, *data).unwrap();
        }
        tb.into_inner().unwrap().finish().unwrap()
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("novapm-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn extract_rejects_traversal() {
        let a = tar_with(&[("../evil.txt", tar::EntryType::Regular, b"x", None)]);
        let d = tmp("trav");
        assert!(safe_extract(&a, &d).unwrap_err().contains("unsafe path"));
        assert!(!d.exists());
        let a = tar_with(&[("/abs.txt", tar::EntryType::Regular, b"x", None)]);
        assert!(safe_extract(&a, &d).is_err());
    }

    #[test]
    fn extract_rejects_links() {
        let a = tar_with(&[("link", tar::EntryType::Symlink, b"", Some("/etc/passwd"))]);
        let d = tmp("sym");
        assert!(safe_extract(&a, &d).unwrap_err().contains("only files and directories"));
        let a = tar_with(&[("hard", tar::EntryType::Link, b"", Some("/etc/passwd"))]);
        assert!(safe_extract(&a, &d).is_err());
    }

    #[test]
    fn extract_ok() {
        let a = tar_with(&[
            ("nova.toml", tar::EntryType::Regular, b"[package]\nname=\"a\"\nversion=\"1.0.0\"\n", None),
            ("src/lib.njs", tar::EntryType::Regular, b"let x = 1\n", None),
        ]);
        let d = tmp("ok");
        safe_extract(&a, &d).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("src/lib.njs")).unwrap(), "let x = 1\n");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn manifest_and_deps() {
        let m = parse_manifest(
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nfoo = \"^1.2\"\nbar = { path = \"../bar\" }\nbaz = { git = \"https://x/y.git\", tag = \"v1\" }\n",
            Path::new("/p"),
        )
        .unwrap();
        assert_eq!(m.deps.len(), 3);
        assert!(matches!(&m.deps["bar"], DepSource::Path(p) if p == Path::new("/p/../bar")));
        assert!(matches!(&m.deps["baz"], DepSource::Git { reference: GitRef::Tag(t), .. } if t == "v1"));
        assert!(parse_manifest("[package]\nname = \"Bad\"\nversion = \"1.0.0\"\n", Path::new(".")).is_err());
        let t = set_dependency("[package]\nname = \"a\"\n\n[dependencies]\nx = \"1\"\n\n[scripts]\n", "y", Some("\"^2\""));
        assert!(t.contains("x = \"1\"\ny = \"^2\"\n\n[scripts]"), "{t}");
        let t = set_dependency(&t, "x", None);
        assert!(!t.contains("x = \"1\""));
        let t = set_dependency("[package]\nname = \"a\"\n", "z", Some("\"1\""));
        assert!(t.ends_with("[dependencies]\nz = \"1\"\n"), "{t}");
    }

    #[test]
    fn lock_roundtrip() {
        let l = vec![Locked { name: "a".into(), version: semver::Version::new(1, 2, 3), source: "registry+http://r".into(), checksum: "sha256:ab".into(), deps: vec!["b".into()] }];
        let p = tmp("lock");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("nova.lock"), write_lock(&l)).unwrap();
        assert_eq!(read_lock(&p.join("nova.lock")).unwrap(), l);
        let _ = std::fs::remove_dir_all(&p);
    }
}
