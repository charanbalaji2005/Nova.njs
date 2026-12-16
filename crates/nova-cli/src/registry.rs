//! A small self-hostable NovaPM registry (`nova registry serve`).
//!
//! REST API (JSON unless noted):
//!   GET    /api/v1/packages/{name}                     index: versions, sha256, dependencies, yanked
//!   GET    /api/v1/packages/{name}/{version}/download  package archive (application/gzip)
//!   PUT    /api/v1/packages/new                        publish (Bearer token; body = .tar.gz)
//!   DELETE /api/v1/packages/{name}/{version}/yank      yank (owner only)
//!   GET    /api/v1/search?q=text                       search names and descriptions
//!   GET    /api/v1/advisories                          security advisories (advisories.json)
//!   GET    /api/v1/me                                  user for the Bearer token
//!
//! Storage layout under `--dir`: `index/{name}.json`, `archives/{name}/{version}.tar.gz`,
//! `users.json` (sha256(token) → user; tokens themselves are never stored),
//! `advisories.json` (maintained by the operator).
//!
//! Plain HTTP only: put it behind a TLS-terminating proxy for anything but
//! local or trusted-network use.

use crate::pm;
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

struct Reg {
    dir: PathBuf,
}

fn respond_json(rq: tiny_http::Request, code: u16, v: Value) {
    let h = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap();
    let _ = rq.respond(tiny_http::Response::from_string(v.to_string()).with_status_code(code).with_header(h));
}

fn err(rq: tiny_http::Request, code: u16, msg: &str) {
    respond_json(rq, code, json!({ "error": msg }));
}

impl Reg {
    fn index_path(&self, name: &str) -> PathBuf {
        self.dir.join("index").join(format!("{name}.json"))
    }
    fn load_index(&self, name: &str) -> Option<Value> {
        serde_json::from_str(&std::fs::read_to_string(self.index_path(name)).ok()?).ok()
    }
    fn save_index(&self, name: &str, v: &Value) -> std::io::Result<()> {
        let p = self.index_path(name);
        std::fs::create_dir_all(p.parent().unwrap())?;
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(v).unwrap())?;
        std::fs::rename(tmp, p)
    }
    fn user_for(&self, rq: &tiny_http::Request) -> Option<String> {
        let auth = rq.headers().iter().find(|h| h.field.equiv("Authorization"))?.value.as_str().to_string();
        let tok = auth.strip_prefix("Bearer ")?.trim();
        let users: Value = serde_json::from_str(&std::fs::read_to_string(self.dir.join("users.json")).ok()?).ok()?;
        users.get(pm::sha256_hex(tok.as_bytes())).and_then(|u| u.as_str()).map(str::to_string)
    }

    fn handle(&self, mut rq: tiny_http::Request) {
        let url = rq.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
        let method = rq.method().clone();
        use tiny_http::Method::*;
        match (method, parts.as_slice()) {
            (Get, ["api", "v1", "packages", name]) => match self.load_index(name) {
                Some(v) if pm::valid_name(name) => respond_json(rq, 200, v),
                _ => err(rq, 404, &format!("package `{name}` not found")),
            },
            (Get, ["api", "v1", "packages", name, version, "download"]) => {
                if !pm::valid_name(name) || semver::Version::parse(version).is_err() {
                    return err(rq, 400, "bad package name or version");
                }
                match std::fs::read(self.dir.join("archives").join(name).join(format!("{version}.tar.gz"))) {
                    Ok(d) => {
                        let h = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/gzip"[..]).unwrap();
                        let _ = rq.respond(tiny_http::Response::from_data(d).with_header(h));
                    }
                    Err(_) => err(rq, 404, "version not found"),
                }
            }
            (Put, ["api", "v1", "packages", "new"]) => {
                let Some(user) = self.user_for(&rq) else { return err(rq, 401, "missing or invalid token (run `nova login`)") };
                let mut body = vec![];
                if rq.as_reader().take(pm::MAX_ARCHIVE_BYTES + 1).read_to_end(&mut body).is_err() || body.len() as u64 > pm::MAX_ARCHIVE_BYTES {
                    return err(rq, 413, "archive too large");
                }
                match self.publish(&user, &body) {
                    Ok(v) => respond_json(rq, 200, v),
                    Err((code, m)) => err(rq, code, &m),
                }
            }
            (Delete, ["api", "v1", "packages", name, version, "yank"]) => {
                let Some(user) = self.user_for(&rq) else { return err(rq, 401, "missing or invalid token") };
                let Some(mut idx) = self.load_index(name) else { return err(rq, 404, "package not found") };
                if idx["owner"].as_str() != Some(user.as_str()) {
                    return err(rq, 403, "only the owner can yank versions");
                }
                let mut found = false;
                if let Some(vs) = idx["versions"].as_array_mut() {
                    for v in vs.iter_mut() {
                        if v["version"].as_str() == Some(version) {
                            v["yanked"] = json!(true);
                            found = true;
                        }
                    }
                }
                if !found {
                    return err(rq, 404, "version not found");
                }
                let _ = self.save_index(name, &idx);
                respond_json(rq, 200, json!({"ok": true}));
            }
            (Get, ["api", "v1", "search"]) => {
                let q = query.split('&').find_map(|kv| kv.strip_prefix("q=")).map(|s| s.replace('+', " ")).unwrap_or_default();
                let q = percent_decode(&q).to_lowercase();
                let mut hits = vec![];
                if let Ok(rd) = std::fs::read_dir(self.dir.join("index")) {
                    for e in rd.flatten() {
                        if let Ok(v) = serde_json::from_str::<Value>(&std::fs::read_to_string(e.path()).unwrap_or_default()) {
                            let name = v["name"].as_str().unwrap_or("").to_string();
                            let desc = v["description"].as_str().unwrap_or("").to_string();
                            if name.contains(&q) || desc.to_lowercase().contains(&q) {
                                let latest = v["versions"].as_array().and_then(|a| {
                                    a.iter().filter(|x| !x["yanked"].as_bool().unwrap_or(false)).filter_map(|x| semver::Version::parse(x["version"].as_str()?).ok()).max()
                                });
                                hits.push(json!({"name": name, "description": desc, "latest": latest.map(|v| v.to_string())}));
                            }
                        }
                    }
                }
                hits.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                respond_json(rq, 200, json!({ "packages": hits }));
            }
            (Get, ["api", "v1", "advisories"]) => {
                let v: Value = std::fs::read_to_string(self.dir.join("advisories.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!([]));
                respond_json(rq, 200, json!({ "advisories": v }));
            }
            (Get, ["api", "v1", "me"]) => match self.user_for(&rq) {
                Some(u) => respond_json(rq, 200, json!({ "user": u })),
                None => err(rq, 401, "invalid token"),
            },
            _ => err(rq, 404, "no such endpoint"),
        }
    }

    fn publish(&self, user: &str, archive: &[u8]) -> Result<Value, (u16, String)> {
        let bad = |m: String| (400u16, m);
        let toml_bytes =
            pm::read_from_archive(archive, "nova.toml").map_err(|e| bad(format!("invalid archive: {e}")))?.ok_or_else(|| bad("archive has no nova.toml at its root".into()))?;
        let m = pm::parse_manifest(&String::from_utf8_lossy(&toml_bytes), Path::new(".")).map_err(bad)?;
        // the archive must also pass the client's safe extraction rules
        let probe = std::env::temp_dir().join(format!("nova-registry-probe-{}-{}", std::process::id(), m.name));
        pm::safe_extract(archive, &probe).map_err(|e| bad(format!("archive rejected: {e}")))?;
        let entry_ok = probe.join(&m.entry).is_file();
        let _ = std::fs::remove_dir_all(&probe);
        if !entry_ok {
            return Err(bad(format!("entry file `{}` is missing from the archive", m.entry)));
        }
        let mut deps = serde_json::Map::new();
        for (n, d) in &m.deps {
            match d {
                pm::DepSource::Registry { req, registry: None } => {
                    deps.insert(n.clone(), json!(req.to_string()));
                }
                _ => return Err(bad(format!("dependency `{n}` is not a registry dependency; published packages may only depend on registry packages"))),
            }
        }
        let mut idx = self.load_index(&m.name).unwrap_or(json!({ "name": m.name, "owner": user, "versions": [] }));
        if idx["owner"].as_str() != Some(user) {
            return Err((403, format!("package `{}` is owned by another user", m.name)));
        }
        let ver = m.version.to_string();
        if idx["versions"].as_array().unwrap().iter().any(|v| v["version"].as_str() == Some(&ver)) {
            return Err((409, format!("{} {} already exists; versions are immutable", m.name, ver)));
        }
        let sha = pm::sha256_hex(archive);
        let ad = self.dir.join("archives").join(&m.name);
        std::fs::create_dir_all(&ad).map_err(|e| (500, e.to_string()))?;
        std::fs::write(ad.join(format!("{ver}.tar.gz")), archive).map_err(|e| (500, e.to_string()))?;
        idx["description"] = json!(m.description);
        idx["license"] = json!(m.license);
        idx["versions"].as_array_mut().unwrap().push(json!({
            "version": ver, "sha256": sha, "dependencies": deps, "yanked": false,
            "published_by": user,
            "published_at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        }));
        self.save_index(&m.name, &idx).map_err(|e| (500, e.to_string()))?;
        Ok(json!({ "ok": true, "name": m.name, "version": ver, "sha256": sha }))
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}

pub fn serve(dir: &Path, port: u16) -> i32 {
    let _ = std::fs::create_dir_all(dir.join("index"));
    let server = match tiny_http::Server::http(("127.0.0.1", port)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot listen on port {port}: {e}");
            return 1;
        }
    };
    println!("NovaPM registry at http://localhost:{port}/ (storage: {})", dir.display());
    let reg = Reg { dir: dir.to_path_buf() };
    for rq in server.incoming_requests() {
        reg.handle(rq);
    }
    0
}

/// Create a user and print a new random token (only its hash is stored).
pub fn add_user(dir: &Path, user: &str) -> i32 {
    let mut raw = [0u8; 32];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut raw)).is_err() {
        // fallback entropy: time and addresses (non-unix)
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        raw[..16].copy_from_slice(&t.to_le_bytes());
    }
    let token = format!("nova_{}", raw.iter().map(|b| format!("{b:02x}")).collect::<String>());
    let path = dir.join("users.json");
    let _ = std::fs::create_dir_all(dir);
    let mut users: Value = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(json!({}));
    users[pm::sha256_hex(token.as_bytes())] = json!(user);
    if let Err(e) = std::fs::write(&path, serde_json::to_string_pretty(&users).unwrap()) {
        eprintln!("error: {e}");
        return 1;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    println!("{token}");
    eprintln!("created user `{user}`; the token above is shown once (only its hash is stored)");
    0
}
