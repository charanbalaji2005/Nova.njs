//! `nova add|remove|install|update|lock|tree|search|vendor|package|publish|login|audit|registry`

use crate::pm::{self, DepSource, Locked, Manifest};
use std::path::PathBuf;

struct Ctx {
    root: PathBuf,
    manifest: Manifest,
    registry_flag: Option<String>,
    offline: bool,
    locked_only: bool,
}

fn flag_value(args: &[String], name: &str) -> Option<String> {
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == name {
            return it.next().cloned();
        }
        if let Some(v) = a.strip_prefix(&format!("{name}=")) {
            return Some(v.to_string());
        }
    }
    None
}

fn positional(args: &[String], with_value: &[&str]) -> Vec<String> {
    let mut out = vec![];
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        if with_value.contains(&a.as_str()) {
            skip = true;
            continue;
        }
        if !a.starts_with('-') {
            out.push(a.clone());
        }
    }
    out
}

const VALUE_FLAGS: &[&str] = &["--registry", "--path", "--git", "--tag", "--rev", "--branch", "--token", "--dir", "--port"];

fn ctx(args: &[String]) -> Result<Ctx, i32> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let Some(root) = pm::project_root(&cwd) else {
        eprintln!("error: no nova.toml found in this directory or any parent\n  help: create a project with `nova new <name>` or `nova init`");
        return Err(1);
    };
    let manifest = pm::read_manifest(&root).map_err(|e| {
        eprintln!("error: {e}");
        1
    })?;
    Ok(Ctx {
        root,
        manifest,
        registry_flag: flag_value(args, "--registry"),
        offline: args.iter().any(|a| a == "--offline"),
        locked_only: args.iter().any(|a| a == "--locked" || a == "--frozen"),
    })
}

fn fail(e: String) -> i32 {
    eprintln!("error: {e}");
    1
}

/// Resolve (preferring `prefer`), write nova.lock, install. Returns exit code.
fn sync(c: &Ctx, prefer: &[Locked], install: bool) -> i32 {
    let reg = pm::registry_url(c.registry_flag.as_deref(), Some(&c.manifest));
    let mut r = pm::Resolver::new(reg, prefer, c.offline);
    let resolved = match r.resolve(&c.manifest) {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    let mut locked: Vec<Locked> = resolved.iter().map(|r| r.locked.clone()).collect();
    locked.sort_by(|a, b| a.name.cmp(&b.name));
    let lock_path = c.root.join("nova.lock");
    let new_lock = pm::write_lock(&locked);
    let old_lock = std::fs::read_to_string(&lock_path).unwrap_or_default();
    if new_lock != old_lock {
        if c.locked_only {
            eprintln!("error: nova.lock is out of date and --locked was given\n  help: run `nova install` without --locked to update it");
            return 1;
        }
        if let Err(e) = std::fs::write(&lock_path, &new_lock) {
            return fail(format!("cannot write nova.lock: {e}"));
        }
        let old: Vec<Locked> = pm::read_lock_text(&old_lock).unwrap_or_default();
        for l in &locked {
            match old.iter().find(|o| o.name == l.name) {
                None => println!("  locking {} {}", l.name, l.version),
                Some(o) if o.version != l.version || o.source != l.source => println!("  updating {} {} -> {}", l.name, o.version, l.version),
                _ => {}
            }
        }
        for o in &old {
            if !locked.iter().any(|l| l.name == o.name) {
                println!("  removing {} {}", o.name, o.version);
            }
        }
    }
    if !install {
        println!("nova.lock: {} package{}", locked.len(), if locked.len() == 1 { "" } else { "s" });
        return 0;
    }
    match pm::install(&c.root, &resolved, c.offline) {
        Ok(rep) => {
            for w in &rep.script_warnings {
                eprintln!("warning: {w}");
            }
            println!("installed {} package{} ({} up to date) into nova_modules/", rep.installed, if rep.installed == 1 { "" } else { "s" }, rep.up_to_date);
            0
        }
        Err(e) => fail(e),
    }
}

fn lock_of(c: &Ctx) -> Vec<Locked> {
    match pm::read_lock(&c.root.join("nova.lock")) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("warning: ignoring unreadable nova.lock: {e}");
            vec![]
        }
    }
}

pub fn install(args: &[String]) -> i32 {
    let c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let lock = lock_of(&c);
    sync(&c, &lock, true)
}

pub fn lock(args: &[String]) -> i32 {
    let c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let lock = lock_of(&c);
    sync(&c, &lock, false)
}

pub fn update(args: &[String]) -> i32 {
    let c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let names = positional(args, VALUE_FLAGS);
    let lock = lock_of(&c);
    let prefer: Vec<Locked> = if names.is_empty() { vec![] } else { lock.into_iter().filter(|l| !names.contains(&l.name)).collect() };
    sync(&c, &prefer, true)
}

pub fn add(args: &[String]) -> i32 {
    let mut c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let pos = positional(args, VALUE_FLAGS);
    let Some(spec) = pos.first() else {
        eprintln!("usage: nova add <name>[@<version-req>] [--path <dir> | --git <url> [--tag t|--rev r|--branch b]] [--registry <url>]");
        return 2;
    };
    let (name, req) = match spec.split_once('@') {
        Some((n, r)) => (n.to_string(), Some(r.to_string())),
        None => (spec.clone(), None),
    };
    if !pm::valid_name(&name) {
        return fail(format!("invalid package name `{name}`"));
    }
    if name == c.manifest.name {
        return fail("a package cannot depend on itself".into());
    }
    let value = if let Some(p) = flag_value(args, "--path") {
        format!("{{ path = \"{}\" }}", p.replace('\\', "/"))
    } else if let Some(g) = flag_value(args, "--git") {
        let r = flag_value(args, "--tag")
            .map(|t| format!(", tag = \"{t}\""))
            .or_else(|| flag_value(args, "--rev").map(|t| format!(", rev = \"{t}\"")))
            .or_else(|| flag_value(args, "--branch").map(|t| format!(", branch = \"{t}\"")))
            .unwrap_or_default();
        format!("{{ git = \"{g}\"{r} }}")
    } else {
        let req = match req {
            Some(r) => {
                if let Err(e) = semver::VersionReq::parse(&r) {
                    return fail(format!("invalid version requirement `{r}`: {e}"));
                }
                r
            }
            None => {
                let Some(reg) = pm::registry_url(c.registry_flag.as_deref(), Some(&c.manifest)) else {
                    return fail("no registry configured\n  help: `nova login --registry <url>`, NOVA_REGISTRY, or --registry <url>".into());
                };
                match pm::fetch_index(&reg, &name) {
                    Ok(idx) => match idx.iter().filter(|v| !v.yanked && v.version.pre.is_empty()).map(|v| &v.version).max() {
                        Some(v) => format!("^{v}"),
                        None => return fail(format!("`{name}` has no published (non-yanked) release")),
                    },
                    Err(e) => return fail(e),
                }
            }
        };
        match flag_value(args, "--registry") {
            Some(r) if c.manifest.registry.as_deref() != Some(r.as_str()) => format!("{{ version = \"{req}\", registry = \"{r}\" }}"),
            _ => format!("\"{req}\""),
        }
    };
    let path = c.root.join("nova.toml");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let new_text = pm::set_dependency(&text, &name, Some(&value));
    match pm::parse_manifest(&new_text, &c.root) {
        Ok(m) => c.manifest = m,
        Err(e) => return fail(e),
    }
    let lock = lock_of(&c);
    // write the manifest only if resolution succeeds
    let lock_path = c.root.join("nova.lock");
    let old_lock = std::fs::read(&lock_path).ok();
    let code = {
        let _ = std::fs::write(&path, &new_text);
        let code = sync(&c, &lock, !args.iter().any(|a| a == "--no-install"));
        if code != 0 {
            let _ = std::fs::write(&path, &text);
            match &old_lock {
                Some(l) => {
                    let _ = std::fs::write(&lock_path, l);
                }
                None => {
                    let _ = std::fs::remove_file(&lock_path);
                }
            }
            eprintln!("note: nova.toml and nova.lock were left unchanged");
        }
        code
    };
    if code == 0 {
        println!("added {name} = {value}");
    }
    code
}

pub fn remove(args: &[String]) -> i32 {
    let mut c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let names = positional(args, VALUE_FLAGS);
    if names.is_empty() {
        eprintln!("usage: nova remove <name>...");
        return 2;
    }
    let path = c.root.join("nova.toml");
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    for n in &names {
        if !c.manifest.deps.contains_key(n) {
            return fail(format!("`{n}` is not a dependency of {}", c.manifest.name));
        }
        text = pm::set_dependency(&text, n, None);
    }
    match pm::parse_manifest(&text, &c.root) {
        Ok(m) => c.manifest = m,
        Err(e) => return fail(e),
    }
    if let Err(e) = std::fs::write(&path, &text) {
        return fail(e.to_string());
    }
    println!("removed {}", names.join(", "));
    let lock = lock_of(&c);
    sync(&c, &lock, true)
}

pub fn tree(args: &[String]) -> i32 {
    let c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let lock = lock_of(&c);
    if lock.is_empty() && !c.manifest.deps.is_empty() {
        return fail("nova.lock is missing; run `nova install` or `nova lock` first".into());
    }
    println!("{} {}", c.manifest.name, c.manifest.version);
    fn show(name: &str, lock: &[Locked], prefix: &str, last: bool, seen: &mut Vec<String>) {
        let l = lock.iter().find(|l| l.name == name);
        let label = match l {
            Some(l) => {
                let src = if l.source.starts_with("registry+") {
                    String::new()
                } else if let Some(g) = l.source.strip_prefix("git+") {
                    format!(" (git {})", g[g.rfind('#').map(|i| i + 1).unwrap_or(0)..].chars().take(10).collect::<String>())
                } else {
                    " (path)".to_string()
                };
                format!("{} {}{src}", l.name, l.version)
            }
            None => format!("{name} (not locked)"),
        };
        let dup = seen.contains(&name.to_string());
        println!("{prefix}{}{label}{}", if last { "└── " } else { "├── " }, if dup { " (*)" } else { "" });
        if dup {
            return;
        }
        seen.push(name.to_string());
        if let Some(l) = l {
            let p = format!("{prefix}{}", if last { "    " } else { "│   " });
            for (i, d) in l.deps.iter().enumerate() {
                show(d, lock, &p, i + 1 == l.deps.len(), seen);
            }
        }
        seen.pop();
    }
    let deps: Vec<&String> = c.manifest.deps.keys().collect();
    for (i, d) in deps.iter().enumerate() {
        show(d, &lock, "", i + 1 == deps.len(), &mut vec![]);
    }
    0
}

pub fn search(args: &[String]) -> i32 {
    let manifest = pm::project_root(&std::env::current_dir().unwrap_or_default()).and_then(|r| pm::read_manifest(&r).ok());
    let Some(reg) = pm::registry_url(flag_value(args, "--registry").as_deref(), manifest.as_ref()) else {
        return fail("no registry configured (use --registry <url> or `nova login`)".into());
    };
    let q = positional(args, VALUE_FLAGS).join(" ");
    match pm::search(&reg, &q) {
        Ok(v) => {
            let ps = v["packages"].as_array().cloned().unwrap_or_default();
            if ps.is_empty() {
                println!("no packages match `{q}`");
            }
            for p in ps {
                println!("{:<24} {:<10} {}", p["name"].as_str().unwrap_or(""), p["latest"].as_str().unwrap_or("-"), p["description"].as_str().unwrap_or(""));
            }
            0
        }
        Err(e) => fail(e),
    }
}

pub fn vendor(args: &[String]) -> i32 {
    let code = install(args);
    if code != 0 {
        return code;
    }
    let c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let vendor = c.root.join("vendor");
    let _ = std::fs::remove_dir_all(&vendor);
    let lock = lock_of(&c);
    for l in &lock {
        let src = c.root.join("nova_modules").join(&l.name);
        let src = src.canonicalize().unwrap_or(src);
        let dest = vendor.join(&l.name);
        let files = match pm::package_files(&src) {
            Ok(f) => f,
            Err(e) => return fail(e),
        };
        for rel in files {
            let to = dest.join(&rel);
            let _ = std::fs::create_dir_all(to.parent().unwrap());
            if let Err(e) = std::fs::copy(src.join(&rel), &to) {
                return fail(e.to_string());
            }
        }
    }
    println!("vendored {} package{} into vendor/ (imports fall back to vendor/ when nova_modules/ is absent)", lock.len(), if lock.len() == 1 { "" } else { "s" });
    0
}

fn package_archive(c: &Ctx) -> Result<(Vec<u8>, Vec<PathBuf>), String> {
    if !c.root.join(&c.manifest.entry).is_file() {
        return Err(format!("entry file `{}` does not exist (set `entry` in [package])", c.manifest.entry));
    }
    pm::pack(&c.root)
}

pub fn package(args: &[String]) -> i32 {
    let c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    match package_archive(&c) {
        Ok((bytes, files)) => {
            let out = c.root.join("target").join("package").join(format!("{}-{}.tar.gz", c.manifest.name, c.manifest.version));
            let _ = std::fs::create_dir_all(out.parent().unwrap());
            if let Err(e) = std::fs::write(&out, &bytes) {
                return fail(e.to_string());
            }
            if args.iter().any(|a| a == "--list") {
                for f in &files {
                    println!("  {}", f.display());
                }
            }
            println!("packaged {} ({} files, {} bytes)\n  sha256:{}", out.strip_prefix(&c.root).unwrap_or(&out).display(), files.len(), bytes.len(), pm::sha256_hex(&bytes));
            0
        }
        Err(e) => fail(e),
    }
}

pub fn publish(args: &[String]) -> i32 {
    let c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    for (n, d) in &c.manifest.deps {
        if !matches!(d, DepSource::Registry { registry: None, .. }) {
            return fail(format!("dependency `{n}` uses a path, git or foreign-registry source; published packages may only depend on packages in the same registry"));
        }
    }
    let Some(reg) = pm::registry_url(c.registry_flag.as_deref(), Some(&c.manifest)) else {
        return fail("no registry configured (use --registry <url> or `nova login`)".into());
    };
    let (bytes, files) = match package_archive(&c) {
        Ok(x) => x,
        Err(e) => return fail(e),
    };
    if args.iter().any(|a| a == "--dry-run") {
        println!("dry run: would publish {} {} to {reg} ({} files, {} bytes, sha256:{})", c.manifest.name, c.manifest.version, files.len(), bytes.len(), pm::sha256_hex(&bytes));
        return 0;
    }
    let creds = pm::read_credentials();
    let Some(token) = std::env::var("NOVA_REGISTRY_TOKEN").ok().or_else(|| creds.get(&reg).cloned()) else {
        return fail(format!("not logged in to {reg}\n  help: run `nova login --registry {reg}`"));
    };
    match pm::publish(&reg, &token, &bytes) {
        Ok(v) => {
            println!("published {} {} to {reg}\n  sha256:{}", c.manifest.name, c.manifest.version, v["sha256"].as_str().unwrap_or("?"));
            0
        }
        Err(e) => fail(e),
    }
}

pub fn login(args: &[String]) -> i32 {
    let Some(reg) = flag_value(args, "--registry").or_else(|| std::env::var("NOVA_REGISTRY").ok()) else {
        eprintln!("usage: nova login --registry <url> [--token <token>]   (the token is read from stdin if omitted)");
        return 2;
    };
    let reg = reg.trim_end_matches('/').to_string();
    let token = match flag_value(args, "--token") {
        Some(t) => t,
        None => {
            eprint!("token for {reg}: ");
            let mut s = String::new();
            if std::io::stdin().read_line(&mut s).is_err() {
                return fail("cannot read token".into());
            }
            s.trim().to_string()
        }
    };
    match pm::whoami(&reg, &token) {
        Ok(user) => {
            let mut creds = pm::read_credentials();
            creds.insert(reg.clone(), token);
            if let Err(e) = pm::write_credentials(&creds, Some(&reg)) {
                return fail(e);
            }
            println!("logged in to {reg} as `{user}` (credentials saved in {}, mode 0600)", pm::nova_home().join("credentials.toml").display());
            0
        }
        Err(e) => fail(e),
    }
}

pub fn audit(args: &[String]) -> i32 {
    let c = match ctx(args) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let lock = lock_of(&c);
    let mut problems = 0;
    let mut notes = 0;
    // 1. installed files still match the lock checksums (git/path trees) and manifests
    for l in &lock {
        let dir = c.root.join("nova_modules").join(&l.name);
        if !dir.exists() {
            println!("  note: {} {} is locked but not installed (run `nova install`)", l.name, l.version);
            notes += 1;
            continue;
        }
        if l.source.starts_with("git+") {
            match pm::tree_hash(&dir) {
                Ok(h) if format!("sha256:{h}") == l.checksum => {}
                _ => {
                    println!("  MODIFIED: {} {}: installed files differ from the locked checksum", l.name, l.version);
                    problems += 1;
                }
            }
        }
        if let Ok(m) = pm::read_manifest(&dir) {
            if !m.scripts.is_empty() {
                println!("  note: {} declares scripts ({}); NovaPM never runs them", l.name, m.scripts.join(", "));
                notes += 1;
            }
        }
    }
    // 2. advisories from the registry
    let reg = pm::registry_url(c.registry_flag.as_deref(), Some(&c.manifest));
    let mut checked_adv = false;
    if let Some(reg) = &reg {
        if lock.iter().any(|l| l.source == format!("registry+{reg}")) || !lock.is_empty() {
            match pm::advisories(reg) {
                Ok(v) => {
                    checked_adv = true;
                    for a in v["advisories"].as_array().cloned().unwrap_or_default() {
                        let pkg = a["package"].as_str().unwrap_or("");
                        let Ok(req) = semver::VersionReq::parse(a["affected"].as_str().unwrap_or("")) else { continue };
                        for l in lock.iter().filter(|l| l.name == pkg && req.matches(&l.version)) {
                            println!(
                                "  VULNERABLE: {} {} — {} [{}] {}{}",
                                l.name,
                                l.version,
                                a["id"].as_str().unwrap_or("?"),
                                a["severity"].as_str().unwrap_or("unknown"),
                                a["summary"].as_str().unwrap_or(""),
                                a["patched"].as_str().map(|p| format!(" (fixed in {p})")).unwrap_or_default()
                            );
                            problems += 1;
                        }
                    }
                }
                Err(e) => println!("  warning: could not fetch advisories from {reg}: {e}"),
            }
        }
    }
    println!(
        "audit: {} package{} checked, {problems} problem{}, {notes} note{}{}",
        lock.len(),
        if lock.len() == 1 { "" } else { "s" },
        if problems == 1 { "" } else { "s" },
        if notes == 1 { "" } else { "s" },
        if checked_adv { "" } else { " (advisory database not consulted: no registry reachable)" }
    );
    if problems > 0 {
        1
    } else {
        0
    }
}

pub fn registry(args: &[String]) -> i32 {
    let dir = flag_value(args, "--dir").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("nova-registry"));
    match args.first().map(String::as_str) {
        Some("serve") => {
            let port = flag_value(args, "--port").and_then(|p| p.parse().ok()).unwrap_or(7878);
            crate::registry::serve(&dir, port)
        }
        Some("add-user") => match positional(&args[1..], VALUE_FLAGS).first() {
            Some(u) => crate::registry::add_user(&dir, u),
            None => {
                eprintln!("usage: nova registry add-user <name> [--dir <storage>]");
                2
            }
        },
        _ => {
            eprintln!("usage: nova registry serve [--dir <storage>] [--port 7878]\n       nova registry add-user <name> [--dir <storage>]");
            2
        }
    }
}
