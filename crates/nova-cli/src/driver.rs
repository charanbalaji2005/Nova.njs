//! Compilation pipeline: source → AST → HIR → LLVM IR → native executable.

use nova_sema::hir::Program;
use nova_syntax::ast::{Item, Module};
use nova_syntax::{Diagnostic, Level, SourceMap};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub struct BuildOpts {
    pub opt: String,
    pub checked_arith: bool,
    pub target: String,
    pub verbose: bool,
    /// tune for the host CPU (-march=native); off for distributable builds
    pub native_cpu: bool,
    /// emit DWARF debug info (-g)
    pub debug: bool,
    /// PGO: instrumented build (writes .profraw files when run)
    pub pgo_gen: bool,
    /// PGO: optimise with this merged profile (.profdata)
    pub pgo_use: Option<PathBuf>,
    /// cross-language LTO with a bitcode runtime (needs matching LLVM versions)
    pub lto: bool,
}

impl Default for BuildOpts {
    fn default() -> Self {
        BuildOpts { opt: "2".into(), checked_arith: true, target: "native".into(), verbose: false, native_cpu: true, debug: false, pgo_gen: false, pgo_use: None, lto: false }
    }
}

pub struct Frontend {
    pub sm: SourceMap,
    pub module: Module,
    pub diags: Vec<Diagnostic>,
}

pub struct Timings {
    pub phases: Vec<(&'static str, f64)>,
}

impl Timings {
    fn new() -> Timings {
        Timings { phases: vec![] }
    }
    fn add(&mut self, name: &'static str, t: Instant) {
        self.phases.push((name, t.elapsed().as_secs_f64() * 1000.0));
    }
}

/// Parse the entry file and every local file it imports (`import "./x.njs"`).
pub fn parse_program(entry: &Path) -> Result<Frontend, String> {
    parse_program_with(entry, None)
}

/// Like `parse_program`, but the entry file's text may be supplied in memory
/// (used by the language server for unsaved buffers).
pub fn parse_program_with(entry: &Path, entry_text: Option<&str>) -> Result<Frontend, String> {
    let mut sm = SourceMap::default();
    let mut diags = vec![];
    let mut items = vec![];
    let mut next_id = 0u32;
    let mut seen = std::collections::HashSet::new();
    let mut stack = vec![entry.to_path_buf()];
    let mut order: Vec<(PathBuf, Vec<Item>)> = vec![];
    while let Some(path) = stack.pop() {
        let is_entry = path == entry;
        let canon = if is_entry && entry_text.is_some() { path.clone() } else { path.canonicalize().map_err(|e| format!("cannot open {}: {e}", path.display()))? };
        if !seen.insert(canon.clone()) {
            continue;
        }
        let text = match (is_entry, entry_text) {
            (true, Some(t)) => t.to_string(),
            _ => std::fs::read_to_string(&canon).map_err(|e| format!("cannot read {}: {e}", path.display()))?,
        };
        let fid = sm.add(path.display().to_string(), text.clone());
        let (mut m, d) = nova_syntax::parser::parse(&text, fid, &mut next_id);
        diags.extend(d);
        let base = canon.parent().filter(|b| !b.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
        for it in &mut m.items {
            if let Item::Import(p, _, _) = it {
                if p.ends_with(".njs") {
                    stack.push(base.join(&*p));
                } else if !nova_sema::check::STD_MODULES.contains(&p.trim_start_matches("std/").trim_start_matches("std.")) {
                    // package import: nova_modules/<name> (or vendor/<name>)
                    if let Some(entry) = crate::pm::resolve_import(p, &base) {
                        *p = entry.display().to_string();
                        stack.push(entry);
                    }
                }
            }
        }
        order.push((canon, m.items));
    }
    // imported files first so their top-level code runs before the importer
    for (_, its) in order.into_iter().rev() {
        items.extend(its);
    }
    Ok(Frontend { sm, module: Module { items }, diags })
}

pub fn has_errors(d: &[Diagnostic]) -> bool {
    d.iter().any(|d| d.level == Level::Error)
}

pub fn print_diags(sm: &SourceMap, d: &[Diagnostic]) {
    use std::io::IsTerminal;
    let color = std::io::stderr().is_terminal() && std::env::var("NO_COLOR").is_err();
    let mut d: Vec<&Diagnostic> = d.iter().collect();
    d.sort_by_key(|d| (d.span.file, d.span.start));
    for x in &d {
        eprint!("{}", x.render(sm, color));
    }
    let errs = d.iter().filter(|x| x.level == Level::Error).count();
    let warns = d.iter().filter(|x| x.level == Level::Warning).count();
    if errs > 0 {
        eprintln!(
            "error: could not compile due to {errs} error{}{}",
            if errs == 1 { "" } else { "s" },
            if warns > 0 { format!("; {warns} warning(s) emitted") } else { String::new() }
        );
    }
}

/// Front end + type check. Prints diagnostics; returns None on error.
pub fn check(entry: &Path, quiet_warnings: bool) -> Option<(Frontend, Program)> {
    let fe = match parse_program(entry) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: {e}");
            return None;
        }
    };
    if has_errors(&fe.diags) {
        print_diags(&fe.sm, &fe.diags);
        return None;
    }
    let (prog, mut d) = nova_sema::check(&fe.module);
    if quiet_warnings {
        d.retain(|x| x.level == Level::Error);
    }
    if !d.is_empty() {
        print_diags(&fe.sm, &d);
    }
    if has_errors(&d) {
        return None;
    }
    Some((fe, prog))
}

pub fn gen_ir(prog: &Program, opts: &BuildOpts) -> String {
    gen_ir_with(prog, opts, None)
}

pub fn gen_ir_with(prog: &Program, opts: &BuildOpts, sm: Option<&SourceMap>) -> String {
    let debug = match (opts.debug, sm) {
        (true, Some(sm)) => {
            let dir = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_else(|_| ".".into());
            Some(nova_llvm::DebugSources { sm: sm.clone(), dir })
        }
        _ => None,
    };
    nova_llvm::generate(prog, nova_llvm::Options { checked_arith: opts.checked_arith, debug, wasm: false })
}

pub fn find_clang() -> Option<String> {
    if let Ok(c) = std::env::var("NOVA_CLANG") {
        return Some(c);
    }
    for c in ["clang", "clang-18", "clang-17", "clang-19", "clang-16", "clang-15"] {
        if Command::new(c).arg("--version").output().is_ok_and(|o| o.status.success()) {
            return Some(c.to_string());
        }
    }
    None
}

/// LLVM major version of a clang binary.
pub fn clang_llvm_major(clang: &str) -> Option<u32> {
    let o = Command::new(clang).arg("--version").output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout).to_string();
    let v = s.split("version ").nth(1)?;
    v.split('.').next()?.trim().parse().ok()
}

/// The bitcode runtime for cross-language LTO. The runtime's bitcode is made
/// by rustc's LLVM, which clang can read only if its LLVM is not older.
fn lto_runtime(clang: &str, rt: &Path) -> Result<PathBuf, String> {
    let rustc_llvm = env!("NOVA_RUSTC_LLVM");
    let rmajor: Option<u32> = rustc_llvm.split('.').next().and_then(|v| v.parse().ok());
    let cmajor = clang_llvm_major(clang);
    match (rmajor, cmajor) {
        (Some(r), Some(c)) if c >= r => {}
        (r, c) => {
            return Err(format!(
                "the runtime is compiled by rustc with LLVM {rustc_llvm}, but {clang} is LLVM {}; clang cannot read newer LLVM bitcode. Use a clang >= {} (set NOVA_CLANG)",
                c.map(|c| c.to_string()).unwrap_or("?".into()),
                r.map(|r| r.to_string()).unwrap_or("?".into())
            ))
        }
    }
    let cand = std::env::var("NOVA_RUNTIME_LTO").map(PathBuf::from).unwrap_or_else(|_| rt.with_file_name("libnova_runtime_lto.a"));
    if !cand.exists() {
        return Err(format!("bitcode runtime {} not found; build it with scripts/build_lto_runtime.sh", cand.display()));
    }
    Ok(cand)
}

/// llvm-profdata matching `clang`.
pub fn find_profdata(clang: &str) -> Option<String> {
    let mut c = vec![];
    if let Some(dir) = which(clang).and_then(|p| p.canonicalize().ok()).and_then(|p| p.parent().map(|d| d.to_path_buf())) {
        c.push(dir.join("llvm-profdata").display().to_string());
    }
    if let Some(m) = clang_llvm_major(clang) {
        c.push(format!("llvm-profdata-{m}"));
        c.push(format!("/usr/lib/llvm-{m}/bin/llvm-profdata"));
    }
    c.push("llvm-profdata".into());
    c.into_iter().find(|t| Command::new(t).arg("--version").output().is_ok_and(|o| o.status.success()))
}

fn which(cmd: &str) -> Option<PathBuf> {
    if cmd.contains('/') {
        return Some(PathBuf::from(cmd));
    }
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(cmd)).find(|f| f.is_file()))
}

pub fn find_runtime() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("NOVA_RUNTIME") {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let mut cands = vec![dir.join("libnova_runtime.a"), dir.join("../lib/libnova_runtime.a"), dir.join("../lib/nova/libnova_runtime.a")];
    // during development, prefer the release runtime (it is optimised)
    if let Some(target) = dir.parent() {
        cands.insert(0, target.join("release/libnova_runtime.a"));
    }
    cands.into_iter().find(|p| p.exists())
}

pub fn cache_root() -> PathBuf {
    if let Ok(d) = std::env::var("NOVA_BUILD_CACHE") {
        return PathBuf::from(d);
    }
    let base = std::env::var("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| ".".into())).join(".cache"));
    base.join("novajs").join("build")
}

fn fnv(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in data {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub struct Built {
    pub exe: PathBuf,
    pub cached: bool,
    pub timings: Timings,
    pub ir_path: PathBuf,
}

/// Compile to a native executable. When `out` is None the content-addressed
/// build cache is used (keyed on the generated IR, options and runtime).
pub fn build(entry: &Path, out: Option<&Path>, opts: &BuildOpts) -> Result<Built, i32> {
    let mut tm = Timings::new();
    if opts.target != "native" && opts.target != std::env::consts::ARCH {
        eprintln!(
            "error: target `{}` is not supported by this build\n  help: supported targets: native ({}). wasm32 (`--target=wasm32` or `--target=web`)",
            opts.target,
            std::env::consts::ARCH
        );
        return Err(1);
    }
    let t = Instant::now();
    let Some((fe, prog)) = check(entry, false) else { return Err(1) };
    tm.add("parse + check", t);
    let t = Instant::now();
    let ir = gen_ir_with(&prog, opts, Some(&fe.sm));
    tm.add("llvm ir generation", t);
    let Some(clang) = find_clang() else {
        eprintln!("error: clang was not found\n  help: install clang/LLVM (15 or newer) or set NOVA_CLANG; run `nova doctor`");
        return Err(1);
    };
    let Some(rt) = find_runtime() else {
        eprintln!("error: the NovaJS runtime library (libnova_runtime.a) was not found\n  help: build it with `cargo build --release` or set NOVA_RUNTIME; run `nova doctor`");
        return Err(1);
    };
    let rt = if opts.lto {
        match lto_runtime(&clang, &rt) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("error: --lto is unavailable: {e}");
                return Err(2);
            }
        }
    } else {
        rt
    };
    let rt_meta = std::fs::metadata(&rt).ok().and_then(|m| m.modified().ok()).map(|t| format!("{t:?}")).unwrap_or_default();
    let prof_meta = opts.pgo_use.as_ref().map(|p| format!("{}:{:?}", p.display(), std::fs::metadata(p).ok().and_then(|m| m.modified().ok()))).unwrap_or_default();
    let key =
        fnv(format!("{VERSION}|{}|{}|{}|{}|{rt_meta}|{}|{prof_meta}|{}|{ir}", opts.opt, opts.checked_arith, opts.native_cpu, rt.display(), opts.pgo_gen, opts.lto).as_bytes());
    let dir = cache_root().join(format!("{key:016x}"));
    let _ = std::fs::create_dir_all(&dir);
    let cached_exe = dir.join("program");
    let ir_path = dir.join("program.ll");
    let _ = std::fs::write(&ir_path, &ir);
    let cached = cached_exe.exists();
    if !cached {
        let t = Instant::now();
        let tmp_exe = dir.join(format!("program.tmp{}", std::process::id()));
        let mut cmd = Command::new(&clang);
        cmd.arg(format!("-O{}", opts.opt)).arg("-x").arg("ir").arg(&ir_path).arg("-x").arg("none").arg(&rt);
        cmd.args(["-lm", "-lpthread", "-ldl", "-o"]).arg(&tmp_exe);
        cmd.arg("-Wno-override-module");
        if opts.debug {
            cmd.arg("-g");
        }
        if opts.native_cpu && opts.opt != "0" {
            cmd.arg("-march=native");
        }
        if opts.pgo_gen {
            cmd.arg("-fprofile-instr-generate");
        }
        if let Some(p) = &opts.pgo_use {
            cmd.arg(format!("-fprofile-instr-use={}", p.display())).args(["-Wno-profile-instr-unprofiled", "-Wno-profile-instr-out-of-date", "-Wno-backend-plugin"]);
        }
        if opts.lto {
            cmd.args(["-flto=full", "-fuse-ld=lld"]);
        }
        if opts.verbose {
            eprintln!("[nova] {cmd:?}");
        }
        let o = cmd.output().map_err(|e| {
            eprintln!("error: failed to run {clang}: {e}");
            1
        })?;
        if !o.status.success() {
            eprintln!("internal compiler error: LLVM rejected the generated code\n{}", String::from_utf8_lossy(&o.stderr));
            eprintln!("note: the generated IR was kept at {}", ir_path.display());
            return Err(3);
        }
        std::fs::rename(&tmp_exe, &cached_exe).map_err(|e| {
            eprintln!("error: {e}");
            1
        })?;
        tm.add("llvm optimise + link", t);
    } else {
        tm.phases.push(("llvm optimise + link (cached)", 0.0));
    }
    let exe = match out {
        Some(o) => {
            std::fs::copy(&cached_exe, o).map_err(|e| {
                eprintln!("error: cannot write {}: {e}", o.display());
                1
            })?;
            o.to_path_buf()
        }
        None => cached_exe,
    };
    Ok(Built { exe, cached, timings: tm, ir_path })
}
