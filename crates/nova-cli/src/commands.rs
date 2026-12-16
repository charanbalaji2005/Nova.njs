//! Command implementations for the `nova` CLI.

use crate::driver::{self, BuildOpts};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

const HELP: &str = "NovaJS — Write simply. Run natively. Accelerate intelligently.

USAGE: nova <command> [options] | nova <file.njs>

Core commands:
  run [file] [-- args]        compile (cached) and run a program
      --explain-acceleration    print the accelerate planner report at exit
      --timings                 print compiler phase timings
      --gc=auto|stress|off      garbage collector mode (stress: collect very often)
      --gc-stats                print collector statistics at exit
      --memory-limit=512MB      abort if the live heap exceeds this size
      -O0..-O3, -Os, -Oz        optimisation level (default -O2)
      --target=wasm             build to WebAssembly and run it under Node.js
  build [file] [-o out]       compile a program (alias: compile)
                              Windows and macOS default to wasm (-o <dir>), Linux to native
      --release                 -O3; --native-cpu tunes for this CPU
      --target=native|wasm32|web  wasm32: .wasm + JS/TS bindings; web: adds index.html
      --overflow=wrap           wrapping instead of checked integer arithmetic
  check [file]                type-check without generating code
  serve --wasm [dir] [--port=N]  static server for a `--target=web` build
  test [dir]                  run *.njs tests (expected output in .out files)
  bench [dir] [--runs N]      run benchmarks, write CSV/JSON results
  fmt [files] [--check]       format source files
  lint [file]                 report suspicious code (unused variables, ...)
  repl                        interactive session (re-runs the session program)
  lsp                         language server over stdio (diagnostics, formatting)

Optimisation:
  build --pgo-gen | --pgo-use=f.profdata   profile-guided optimisation (manual)
  trace [file]                run with planner decisions, GC stats and phase timings
  pgo [file] [-o out] [--runs=N] [-- args] instrument, train, merge, rebuild (-O3)
  build --lto                 cross-language LTO with a bitcode runtime (needs clang >= rustc's LLVM)

Debugging & profiling:
  build --debug | -g          DWARF debug info (-O0); works with gdb and lldb
  debug [file] [--break=f]    debug in gdb (pretty-printers + panic breakpoints); --lldb
  dap                         Debug Adapter Protocol server (used by the VS Code extension)
  profile [--memory|--cpu]    memory: GC statistics; cpu: Linux perf report

Inspection:
  inspect ast|hir|llvm|ir|assembly [file]
  explain optimization [file] LLVM optimisation remarks mapped to NovaJS names
  explain acceleration [file] run and show the planner's decisions

Project & environment:
  new <name> | init           create a project (nova.toml, src/main.njs, tests/)
  doctor                      check the toolchain
  gpu info                    hardware / accelerator detection
  clean                       remove the build cache
  version                     print version information

Packages (NovaPM):
  add <name>[@req]            add a dependency (--path <dir> | --git <url> [--tag|--rev|--branch])
  remove <name>               remove a dependency
  install [--locked] [--offline]  install nova.lock'd packages into nova_modules/
  update [name...]            re-resolve to the newest allowed versions
  lock | tree                 write nova.lock without installing | show the dependency tree
  search <text>               search the registry
  vendor                      copy dependencies into vendor/ for offline builds
  package [--list]            build target/package/<name>-<version>.tar.gz
  publish [--dry-run]         upload to the registry (--registry <url>)
  login --registry <url>      store a registry token (~/.nova/credentials.toml, 0600)
  audit                       checksums, declared scripts and registry advisories
  registry serve|add-user     run a self-hosted registry (--dir, --port)
  NovaPM never runs package scripts. Registry: --registry, NOVA_REGISTRY,
  [registry] default in nova.toml, or the `nova login` default.";

pub fn dispatch(args: &[String]) -> i32 {
    let Some(cmd) = args.first() else {
        println!("{HELP}");
        return 0;
    };
    let rest = &args[1..];
    match cmd.as_str() {
        "help" | "--help" | "-h" => {
            println!("{HELP}");
            0
        }
        "version" | "--version" | "-V" => {
            version();
            0
        }
        "run" => run(rest),
        "build" | "compile" => build(rest),
        name if name.ends_with(".njs") => run(args),
        "check" => check(rest),
        "serve" => serve(rest),
        "add" => crate::pmcmd::add(rest),
        "remove" | "rm" => crate::pmcmd::remove(rest),
        "install" | "i" => crate::pmcmd::install(rest),
        "update" => crate::pmcmd::update(rest),
        "lock" => crate::pmcmd::lock(rest),
        "tree" => crate::pmcmd::tree(rest),
        "search" => crate::pmcmd::search(rest),
        "vendor" => crate::pmcmd::vendor(rest),
        "package" => crate::pmcmd::package(rest),
        "publish" => crate::pmcmd::publish(rest),
        "login" => crate::pmcmd::login(rest),
        "audit" => crate::pmcmd::audit(rest),
        "registry" => crate::pmcmd::registry(rest),
        "inspect" => inspect(rest),
        "explain" => explain(rest),
        "fmt" => fmt(rest),
        "lint" => lint(rest),
        "test" => test(rest),
        "bench" => bench(rest),
        "doctor" => doctor(),
        "gpu" => gpu(rest),
        "new" => new_project(rest, false),
        "init" => new_project(rest, true),
        "clean" => clean(),
        "repl" => repl(),
        "lsp" => crate::lsp::serve(),
        "debug" => debug(rest),
        "dap" => crate::dap::serve(),
        "trace" => {
            // summary trace: planner decisions, GC statistics, compile/run phase timings
            let mut a: Vec<String> = vec!["--explain-plan".into(), "--gc-stats".into(), "--timings".into()];
            a.extend(rest.iter().cloned());
            run(&a)
        }
        "profile" => profile(rest),
        "pgo" => pgo(rest),
        other if other.ends_with(".njs") => run(args),
        other => {
            eprintln!("error: unknown command `{other}`\n\n{HELP}");
            2
        }
    }
}

fn debug(args: &[String]) -> i32 {
    let mut breaks = vec![];
    let mut file = None;
    let mut lldb = false;
    let mut prog_args = vec![];
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--" {
            prog_args = args[i + 1..].to_vec();
            break;
        } else if let Some(b) = a.strip_prefix("--break=") {
            breaks.push(b.to_string());
        } else if a == "--lldb" {
            lldb = true;
        } else if file.is_none() {
            file = Some(PathBuf::from(a));
        }
        i += 1;
    }
    let f = match entry(file) {
        Ok(f) => f,
        Err(c) => return c,
    };
    crate::dap::debug_cli(&f, &breaks, lldb, &prog_args)
}

/// `nova profile [--memory|--cpu] file.njs`
fn profile(args: &[String]) -> i32 {
    let cpu = args.iter().any(|a| a == "--cpu");
    let rest: Vec<String> = args.iter().filter(|a| *a != "--cpu" && *a != "--memory").cloned().collect();
    if cpu {
        let have_perf = Command::new("perf").arg("--version").output().is_ok_and(|o| o.status.success());
        if !have_perf {
            eprintln!("error: CPU profiling uses Linux `perf`, which is not installed.\n  help: install `linux-tools` (perf), then run `nova profile --cpu file.njs`.");
            return 2;
        }
        let p = match parse_args(&rest, true) {
            Ok(p) => p,
            Err(c) => return c,
        };
        let f = match entry(p.file) {
            Ok(f) => f,
            Err(c) => return c,
        };
        let opts = BuildOpts { debug: true, opt: "2".into(), ..BuildOpts::default() };
        let exe = match driver::build(&f, None, &opts) {
            Ok(b) => b.exe,
            Err(c) => return c,
        };
        let st = Command::new("perf").args(["record", "-g", "-o", "/tmp/nova-perf.data"]).arg(&exe).status();
        if st.is_err() {
            return 1;
        }
        return Command::new("perf").args(["report", "-i", "/tmp/nova-perf.data", "--stdio"]).status().map(|s| s.code().unwrap_or(1)).unwrap_or(1);
    }
    // memory (default): run with collector statistics and timings
    let mut a = vec!["--gc-stats".to_string(), "--timings".to_string()];
    a.extend(rest);
    run(&a)
}

fn version() {
    let clang = driver::find_clang()
        .and_then(|c| Command::new(c).arg("--version").output().ok())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string())
        .unwrap_or_else(|| "not found".into());
    println!("nova {} (NovaJS compiler)\nbackend: LLVM via {clang}\nhost: {}-{}", driver::VERSION, std::env::consts::ARCH, std::env::consts::OS);
}

struct Parsed {
    file: Option<PathBuf>,
    opts: BuildOpts,
    out: Option<PathBuf>,
    flags: Vec<String>,
    prog_args: Vec<String>,
}

fn parse_args(args: &[String], for_run: bool) -> Result<Parsed, i32> {
    let mut p = Parsed { file: None, opts: BuildOpts::default(), out: None, flags: vec![], prog_args: vec![] };
    #[cfg(any(windows, target_os = "macos"))]
    {
        p.opts.target = "wasm32".into();
    }
    if !for_run {
        p.opts.native_cpu = false;
    }
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        match a.as_str() {
            "--" => {
                p.prog_args = args[i + 1..].to_vec();
                break;
            }
            "-o" => {
                i += 1;
                p.out = args.get(i).map(PathBuf::from);
            }
            "--target" => {
                i += 1;
                p.opts.target = args.get(i).cloned().unwrap_or_default();
            }
            "--release" => p.opts.opt = "3".into(),
            "--debug" | "-g" => {
                p.opts.debug = true;
                p.opts.opt = "0".into();
            }
            "--native-cpu" => p.opts.native_cpu = true,
            "--lto" => p.opts.lto = true,
            "--pgo-gen" => p.opts.pgo_gen = true,
            s if s.starts_with("--pgo-use=") => p.opts.pgo_use = Some(PathBuf::from(&s["--pgo-use=".len()..])),
            "--overflow=wrap" => p.opts.checked_arith = false,
            "--overflow=check" => p.opts.checked_arith = true,
            "-v" | "--verbose" => p.opts.verbose = true,
            s if s.starts_with("-O") => {
                let lvl = &s[2..];
                if !["0", "1", "2", "3", "s", "z"].contains(&lvl) {
                    eprintln!("error: unknown optimisation level `{s}` (use -O0..-O3, -Os, -Oz)");
                    return Err(2);
                }
                p.opts.opt = lvl.to_string();
            }
            s if s.starts_with("--target=") => p.opts.target = s["--target=".len()..].to_string(),
            s if s.starts_with('-') => p.flags.push(s.to_string()),
            s => {
                if p.file.is_none() {
                    p.file = Some(PathBuf::from(s));
                } else if for_run {
                    p.prog_args = args[i..].to_vec();
                    break;
                } else {
                    eprintln!("error: unexpected argument `{s}`");
                    return Err(2);
                }
            }
        }
        i += 1;
    }
    Ok(p)
}

/// Resolve the entry file: explicit, or `entry` from nova.toml.
fn entry(file: Option<PathBuf>) -> Result<PathBuf, i32> {
    if let Some(f) = file {
        if !f.exists() {
            eprintln!("error: file not found: {}", f.display());
            return Err(1);
        }
        return Ok(f);
    }
    if let Ok(toml) = std::fs::read_to_string("nova.toml") {
        for line in toml.lines() {
            if let Some(v) = line.trim().strip_prefix("entry") {
                let v = v.trim().trim_start_matches('=').trim().trim_matches('"');
                return Ok(PathBuf::from(v));
            }
        }
        return Ok(PathBuf::from("src/main.njs"));
    }
    eprintln!("error: no input file\n  help: pass a file (`nova run main.njs`) or run inside a project created with `nova new`");
    Err(2)
}

fn run(args: &[String]) -> i32 {
    let p = match parse_args(args, true) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let f = match entry(p.file) {
        Ok(f) => f,
        Err(c) => return c,
    };
    if is_wasm(&p.opts.target) {
        let dir = driver::cache_root().join("wasm-run").join(f.file_stem().and_then(|s| s.to_str()).unwrap_or("program"));
        return match crate::wasm::build(&f, &dir, &p.opts, false) {
            Ok(o) => crate::wasm::run_node(&o.js, &p.prog_args),
            Err(c) => c,
        };
    }
    let built = match driver::build(&f, None, &p.opts) {
        Ok(b) => b,
        Err(c) => return c,
    };
    if p.flags.iter().any(|f| f == "--timings") {
        for (name, ms) in &built.timings.phases {
            eprintln!("[nova] {name:<32} {ms:>9.2} ms");
        }
    }
    let mut cmd = Command::new(&built.exe);
    cmd.args(&p.prog_args);
    if p.flags.iter().any(|f| f == "--explain-acceleration" || f == "--explain-plan") {
        cmd.env("NOVA_EXPLAIN_ACCEL", "1");
    }
    for f in &p.flags {
        if let Some(m) = f.strip_prefix("--gc=") {
            if !["auto", "stress", "off"].contains(&m) {
                eprintln!("error: --gc must be auto, stress or off");
                return 2;
            }
            cmd.env("NOVA_GC", m);
        } else if f == "--gc-stats" {
            cmd.env("NOVA_GC_STATS", "1");
        } else if let Some(v) = f.strip_prefix("--memory-limit=") {
            match parse_size(v) {
                Some(b) => {
                    cmd.env("NOVA_MEMORY_LIMIT", b.to_string());
                }
                None => {
                    eprintln!("error: invalid --memory-limit `{v}` (examples: 512MB, 2GB, 1048576)");
                    return 2;
                }
            }
        }
    }
    match cmd.status() {
        Ok(s) => s.code().unwrap_or_else(|| {
            #[cfg(unix)]
            {
                use std::os::unix::process::ExitStatusExt;
                if let Some(sig) = s.signal() {
                    eprintln!("error: program terminated by signal {sig}{}", if sig == 11 { " (segmentation fault — please report this as a compiler bug)" } else { "" });
                }
            }
            1
        }),
        Err(e) => {
            eprintln!("error: cannot execute program: {e}");
            1
        }
    }
}

/// "512MB" / "2GB" / "64KiB" / plain bytes → bytes
pub fn parse_size(v: &str) -> Option<u64> {
    let v = v.trim();
    let i = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
    let n: f64 = v[..i].parse().ok()?;
    let mul: f64 = match v[i..].to_ascii_lowercase().as_str() {
        "" | "b" => 1.0,
        "k" | "kb" | "kib" => 1024.0,
        "m" | "mb" | "mib" => 1024.0 * 1024.0,
        "g" | "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some((n * mul) as u64)
}

fn build(args: &[String]) -> i32 {
    let p = match parse_args(args, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let f = match entry(p.file) {
        Ok(f) => f,
        Err(c) => return c,
    };
    if p.flags.iter().any(|f| f == "--emit-llvm") {
        let Some((_, prog)) = driver::check(&f, false) else { return 1 };
        let ir = driver::gen_ir(&prog, &p.opts);
        let out = p.out.unwrap_or_else(|| f.with_extension("ll"));
        if let Err(e) = std::fs::write(&out, ir) {
            eprintln!("error: {e}");
            return 1;
        }
        println!("wrote {}", out.display());
        return 0;
    }
    if is_wasm(&p.opts.target) {
        let web = p.opts.target == "web";
        let dir = p.out.clone().unwrap_or_else(|| PathBuf::from(if web { "web" } else { "wasm" }));
        let t = Instant::now();
        return match crate::wasm::build(&f, &dir, &p.opts, web) {
            Ok(o) => {
                let wasm = o.js.with_extension("wasm");
                let size = std::fs::metadata(&wasm).map(|m| m.len()).unwrap_or(0);
                println!(
                    "built {} ({:.1} KiB) + {} + .d.ts{} ({:.0} ms)",
                    wasm.display(),
                    size as f64 / 1024.0,
                    o.js.display(),
                    if web { " + index.html" } else { "" },
                    t.elapsed().as_secs_f64() * 1000.0
                );
                if web {
                    println!("  serve it with: nova serve --wasm {}", dir.display());
                }
                0
            }
            Err(c) => c,
        };
    }
    let out = p.out.unwrap_or_else(|| {
        let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("program");
        PathBuf::from(if cfg!(windows) { format!("{stem}.exe") } else { stem.to_string() })
    });
    let t = Instant::now();
    match driver::build(&f, Some(&out), &p.opts) {
        Ok(b) => {
            if p.opts.verbose {
                eprintln!("[nova] LLVM IR: {}", b.ir_path.display());
            }
            let size = std::fs::metadata(&b.exe).map(|m| m.len()).unwrap_or(0);
            println!(
                "built {} ({:.1} KiB, -O{}, {:.0} ms{})",
                out.display(),
                size as f64 / 1024.0,
                p.opts.opt,
                t.elapsed().as_secs_f64() * 1000.0,
                if b.cached { ", cached" } else { "" }
            );
            0
        }
        Err(c) => c,
    }
}

/// `nova pgo <file> [-o out] [--runs N] [-- training args]`:
/// instrumented build -> training runs -> merged profile -> optimised build.
fn pgo(args: &[String]) -> i32 {
    let p = match parse_args(args, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let f = match entry(p.file) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let runs: usize = p.flags.iter().find_map(|f| f.strip_prefix("--runs=")).and_then(|v| v.parse().ok()).unwrap_or(1).max(1);
    let Some(clang) = driver::find_clang() else {
        eprintln!("error: clang not found");
        return 1;
    };
    let Some(profdata) = driver::find_profdata(&clang) else {
        eprintln!("error: llvm-profdata (matching {clang}) not found; install the LLVM tools for your clang version");
        return 1;
    };
    let stem = f.file_stem().and_then(|s| s.to_str()).unwrap_or("program").to_string();
    let work = driver::cache_root().join("pgo").join(&stem);
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::create_dir_all(&work);
    // 1. instrumented build
    let mut gen = p.opts.clone();
    gen.pgo_gen = true;
    gen.opt = "2".into();
    let built = match driver::build(&f, None, &gen) {
        Ok(b) => b,
        Err(c) => {
            eprintln!("note: instrumented builds need clang's profile runtime (e.g. `apt install libclang-rt-18-dev`)");
            return c;
        }
    };
    // 2. training runs
    for i in 0..runs {
        let st = Command::new(&built.exe).args(&p.prog_args).env("LLVM_PROFILE_FILE", work.join("run-%p.profraw")).stdout(std::process::Stdio::null()).status();
        match st {
            Ok(s) if s.success() => {}
            Ok(s) => {
                eprintln!("error: training run {} exited with {s}", i + 1);
                return 1;
            }
            Err(e) => {
                eprintln!("error: {e}");
                return 1;
            }
        }
    }
    // 3. merge
    let raws: Vec<PathBuf> =
        std::fs::read_dir(&work).map(|r| r.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "profraw")).collect()).unwrap_or_default();
    if raws.is_empty() {
        eprintln!("error: the training run produced no profile");
        return 1;
    }
    let prof = work.join(format!("{stem}.profdata"));
    let o = Command::new(&profdata).arg("merge").arg("-o").arg(&prof).args(&raws).output();
    if !o.as_ref().is_ok_and(|o| o.status.success()) {
        eprintln!("error: llvm-profdata merge failed: {}", o.map(|o| String::from_utf8_lossy(&o.stderr).to_string()).unwrap_or_default());
        return 1;
    }
    // 4. optimised build
    let mut opt = p.opts.clone();
    opt.pgo_use = Some(prof.clone());
    if opt.opt == "2" {
        opt.opt = "3".into();
    }
    let out = p.out.unwrap_or_else(|| PathBuf::from(&stem));
    match driver::build(&f, Some(&out), &opt) {
        Ok(_) => {
            println!(
                "built {} with profile-guided optimisation (-O{}, {runs} training run{}, profile {})",
                out.display(),
                opt.opt,
                if runs == 1 { "" } else { "s" },
                prof.display()
            );
            0
        }
        Err(c) => c,
    }
}

fn is_wasm(t: &str) -> bool {
    matches!(t, "wasm" | "wasm32" | "wasm32-unknown-unknown" | "web")
}

fn serve(args: &[String]) -> i32 {
    let mut dir = PathBuf::from("web");
    let mut port = 8080u16;
    let mut wasm = false;
    for a in args {
        if a == "--wasm" {
            wasm = true;
        } else if let Some(p) = a.strip_prefix("--port=") {
            match p.parse() {
                Ok(p) => port = p,
                Err(_) => {
                    eprintln!("error: invalid port `{p}`");
                    return 2;
                }
            }
        } else if !a.starts_with('-') {
            dir = PathBuf::from(a);
        }
    }
    if !wasm {
        eprintln!("error: `nova serve` currently serves WebAssembly builds only; use `nova serve --wasm [dir]`");
        return 2;
    }
    if !dir.join("index.html").exists() {
        eprintln!("error: {} has no index.html\n  help: build first with `nova build --target=web <file> -o {}`", dir.display(), dir.display());
        return 1;
    }
    crate::wasm::serve(&dir, port)
}

fn check(args: &[String]) -> i32 {
    let p = match parse_args(args, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let f = match entry(p.file) {
        Ok(f) => f,
        Err(c) => return c,
    };
    match driver::check(&f, false) {
        Some((_, prog)) => {
            println!("ok: {} ({} functions, {} structs)", f.display(), prog.funcs.len(), prog.structs.iter().filter(|s| !s.anonymous).count());
            0
        }
        None => 1,
    }
}

fn clang_on(ir_path: &Path, extra: &[&str]) -> Result<std::process::Output, i32> {
    let clang = driver::find_clang().ok_or_else(|| {
        eprintln!("error: clang not found (run `nova doctor`)");
        1
    })?;
    Command::new(clang).arg("-x").arg("ir").arg(ir_path).arg("-Wno-override-module").args(extra).output().map_err(|e| {
        eprintln!("error: {e}");
        1
    })
}

fn name_map(prog: &nova_sema::hir::Program) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = prog.funcs.iter().enumerate().map(|(i, f)| (format!("f{i}"), f.name.clone())).collect();
    // replace longest ids first so f12 is not clobbered by f1
    v.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(b.0.cmp(&a.0)));
    v
}

fn demangle(text: &str, map: &[(String, String)]) -> String {
    let mut out = String::with_capacity(text.len());
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        // match `f<digits>` that is not part of a longer identifier
        if b[i] == b'f' && (i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b'.')) {
            let mut j = i + 1;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > i + 1 && (j == b.len() || !(b[j].is_ascii_alphanumeric() || b[j] == b'_')) {
                let id = &text[i..j];
                if let Some((_, name)) = map.iter().find(|(k, _)| k == id) {
                    out.push_str(name);
                    i = j;
                    continue;
                }
            }
        }
        out.push(b[i] as char);
        i += 1;
    }
    out
}

fn inspect(args: &[String]) -> i32 {
    let (what, rest) = match args.first().map(|s| s.trim_start_matches("--")) {
        Some(w @ ("ast" | "hir" | "ir" | "llvm" | "assembly" | "asm")) => (w.to_string(), &args[1..]),
        _ => {
            eprintln!("usage: nova inspect ast|hir|llvm|ir|assembly <file>");
            return 2;
        }
    };
    let p = match parse_args(rest, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let f = match entry(p.file) {
        Ok(f) => f,
        Err(c) => return c,
    };
    if what == "ast" {
        let fe = match driver::parse_program(&f) {
            Ok(fe) => fe,
            Err(e) => {
                eprintln!("error: {e}");
                return 1;
            }
        };
        if driver::has_errors(&fe.diags) {
            driver::print_diags(&fe.sm, &fe.diags);
            return 1;
        }
        print!("{}", nova_syntax::printer::dump_module(&fe.module));
        return 0;
    }
    let Some((_, prog)) = driver::check(&f, true) else { return 1 };
    match what.as_str() {
        "hir" => {
            print!("{}", nova_sema::print::dump(&prog));
            0
        }
        "llvm" => {
            print!("{}", driver::gen_ir(&prog, &p.opts));
            0
        }
        "ir" | "assembly" | "asm" => {
            let ir = driver::gen_ir(&prog, &p.opts);
            let tmp = std::env::temp_dir().join(format!("nova-inspect-{}.ll", std::process::id()));
            let _ = std::fs::write(&tmp, ir);
            let ol = format!("-O{}", p.opts.opt);
            let extra: Vec<&str> = if what == "ir" { vec![ol.as_str(), "-S", "-emit-llvm", "-o", "-"] } else { vec![ol.as_str(), "-S", "-o", "-"] };
            let r = clang_on(&tmp, &extra);
            let _ = std::fs::remove_file(&tmp);
            match r {
                Ok(o) if o.status.success() => {
                    let map = name_map(&prog);
                    print!("; function names: f<N> = NovaJS function (see `nova inspect hir`)\n{}", demangle(&String::from_utf8_lossy(&o.stdout), &map));
                    0
                }
                Ok(o) => {
                    eprintln!("{}", String::from_utf8_lossy(&o.stderr));
                    3
                }
                Err(c) => c,
            }
        }
        _ => 2,
    }
}

fn explain(args: &[String]) -> i32 {
    match args.first().map(|s| s.trim_start_matches("--")) {
        Some("acceleration") => {
            let mut a: Vec<String> = args[1..].to_vec();
            a.insert(0, "--explain-acceleration".into());
            run(&a)
        }
        Some("optimization" | "optimisation") => explain_opt(&args[1..]),
        _ => {
            eprintln!("usage: nova explain optimization|acceleration <file>");
            2
        }
    }
}

fn explain_opt(args: &[String]) -> i32 {
    let p = match parse_args(args, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let f = match entry(p.file) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let Some((_, prog)) = driver::check(&f, true) else { return 1 };
    let ir = driver::gen_ir(&prog, &p.opts);
    let tmp = std::env::temp_dir().join(format!("nova-explain-{}.ll", std::process::id()));
    let _ = std::fs::write(&tmp, &ir);
    let ol = format!("-O{}", p.opts.opt);
    let r = clang_on(&tmp, &[&ol, "-c", "-o", "/dev/null", "-Rpass=.*", "-Rpass-missed=loop-vectorize|inline", "-Rpass-analysis=loop-vectorize"]);
    let _ = std::fs::remove_file(&tmp);
    let o = match r {
        Ok(o) => o,
        Err(c) => return c,
    };
    let map = name_map(&prog);
    let text = demangle(&String::from_utf8_lossy(&o.stderr), &map);
    let mut by_pass: std::collections::BTreeMap<String, (usize, usize, Vec<String>)> = Default::default();
    for line in text.lines() {
        // "<unknown>:0:0: remark: <message> [-Rpass=inline]"
        let Some(pos) = line.find("remark: ") else { continue };
        let msg = &line[pos + 8..];
        let (msg, pass) = match msg.rfind(" [-R") {
            Some(i) => (&msg[..i], msg[i + 2..].trim_end_matches(']').to_string()),
            None => (msg, "-Rpass".to_string()),
        };
        let (kind, name) = pass.split_once('=').unwrap_or(("Rpass", "?"));
        let e = by_pass.entry(name.to_string()).or_default();
        if kind.ends_with("missed") || kind.ends_with("analysis") {
            e.1 += 1;
        } else {
            e.0 += 1;
        }
        if e.2.len() < 12 {
            e.2.push(format!(
                "{}{}",
                if kind.ends_with("missed") {
                    "missed: "
                } else if kind.ends_with("analysis") {
                    "analysis: "
                } else {
                    ""
                },
                msg
            ));
        }
    }
    println!("== optimisation report for {} (-O{}) ==", f.display(), p.opts.opt);
    println!(
        "NovaJS front end: semantic lowering to typed HIR; integer overflow checks {}, array bounds checks on (LLVM may hoist or remove them when provably redundant).",
        if p.opts.checked_arith { "on" } else { "off (--overflow=wrap)" }
    );
    println!(
        "pure functions (eligible for parallel offload): {}",
        prog.funcs.iter().filter(|f| f.pure_ && !f.name.starts_with('$') && f.name != "__nova_main").map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")
    );
    println!("\nLLVM transformations (applied / missed), with examples:");
    if by_pass.is_empty() {
        println!("  (no remarks: the program may be too small for these passes to apply)");
    }
    for (pass, (ok, missed, ex)) in &by_pass {
        println!("  {pass:<20} applied {ok:>4}  missed {missed:>4}");
        for e in ex {
            println!("      - {e}");
        }
    }
    0
}

fn collect_njs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for p in entries {
        if p.is_dir() {
            collect_njs(&p, out);
        } else if p.extension().is_some_and(|e| e == "njs") {
            out.push(p);
        }
    }
}

fn fmt(args: &[String]) -> i32 {
    let check_only = args.iter().any(|a| a == "--check");
    let mut files: Vec<PathBuf> = args.iter().filter(|a| !a.starts_with("--")).map(PathBuf::from).collect();
    if files.is_empty() {
        collect_njs(Path::new("."), &mut files);
    }
    let mut changed = 0;
    let mut failed = 0;
    for f in &files {
        let Ok(src) = std::fs::read_to_string(f) else {
            eprintln!("error: cannot read {}", f.display());
            failed += 1;
            continue;
        };
        match nova_syntax::printer::format_source(&src) {
            Some(out) if out != src => {
                changed += 1;
                if check_only {
                    println!("would reformat {}", f.display());
                } else if std::fs::write(f, out).is_ok() {
                    println!("formatted {}", f.display());
                }
            }
            Some(_) => {}
            None => {
                eprintln!("error: {} has syntax errors; not formatted", f.display());
                failed += 1;
            }
        }
    }
    if failed > 0 || (check_only && changed > 0) {
        1
    } else {
        if changed == 0 {
            println!("{} file(s) already formatted", files.len());
        }
        0
    }
}

fn lint(args: &[String]) -> i32 {
    let p = match parse_args(args, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let f = match entry(p.file) {
        Ok(f) => f,
        Err(c) => return c,
    };
    let fe = match driver::parse_program(&f) {
        Ok(fe) => fe,
        Err(e) => {
            eprintln!("error: {e}");
            return 1;
        }
    };
    if driver::has_errors(&fe.diags) {
        driver::print_diags(&fe.sm, &fe.diags);
        return 1;
    }
    let (_, mut d) = nova_sema::check(&fe.module);
    if driver::has_errors(&d) {
        driver::print_diags(&fe.sm, &d);
        return 1;
    }
    d.extend(crate::lint::run(&fe.module));
    if d.is_empty() {
        println!("no lint findings in {}", f.display());
        return 0;
    }
    driver::print_diags(&fe.sm, &d);
    eprintln!("{} finding(s)", d.len());
    0
}

// ------------------------------------------------------------------ tests

struct Expect {
    errors: Vec<String>,
    exit: i32,
    args: Vec<String>,
    env: Vec<(String, String)>,
    stdin: Option<String>,
}

fn expectations(src: &str) -> Expect {
    let mut e = Expect { errors: vec![], exit: 0, args: vec![], env: vec![], stdin: None };
    for line in src.lines() {
        let l = line.trim();
        if let Some(v) = l.strip_prefix("// expect-error:") {
            e.errors.push(v.trim().to_string());
        } else if let Some(v) = l.strip_prefix("// exit:") {
            e.exit = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = l.strip_prefix("// args:") {
            e.args = v.split_whitespace().map(|s| s.to_string()).collect();
        } else if let Some(v) = l.strip_prefix("// env:") {
            if let Some((k, val)) = v.trim().split_once('=') {
                e.env.push((k.to_string(), val.to_string()));
            }
        } else if let Some(v) = l.strip_prefix("// stdin:") {
            e.stdin = Some(v.trim().replace("\\n", "\n"));
        }
    }
    e
}

pub fn run_test_file(f: &Path, opts: &BuildOpts) -> Result<(), String> {
    let src = std::fs::read_to_string(f).map_err(|e| e.to_string())?;
    let exp = expectations(&src);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let opt = format!("-O{}", opts.opt);
    if !exp.errors.is_empty() {
        let o = Command::new(&exe).arg("check").arg(f).env("NO_COLOR", "1").output().map_err(|e| e.to_string())?;
        if o.status.success() {
            return Err("expected a compile error, but the program type-checked".into());
        }
        let err = String::from_utf8_lossy(&o.stderr);
        for want in &exp.errors {
            if !err.contains(want.as_str()) {
                return Err(format!("missing expected error `{want}`; got:\n{err}"));
            }
        }
        return Ok(());
    }
    let mut cmd = Command::new(&exe);
    cmd.arg("run")
        .arg(&opt)
        .arg(if opts.checked_arith { "--overflow=check" } else { "--overflow=wrap" })
        .arg(f)
        .arg("--")
        .args(&exp.args)
        .env("NO_COLOR", "1")
        .env("NOVA_NO_PROFILE_SAVE", "1");
    for (k, v) in &exp.env {
        cmd.env(k, v);
    }
    let o = cmd.output().map_err(|e| e.to_string())?;
    let code = o.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&o.stdout);
    if code != exp.exit {
        return Err(format!("exit code {code}, expected {}\nstderr:\n{}", exp.exit, String::from_utf8_lossy(&o.stderr)));
    }
    let out_file = f.with_extension("out");
    if let Ok(want) = std::fs::read_to_string(&out_file) {
        if stdout != want {
            let mut diff = String::new();
            for (i, (a, b)) in want.lines().zip(stdout.lines()).enumerate() {
                if a != b {
                    diff = format!("first difference at line {}:\n  expected: {a}\n  actual:   {b}", i + 1);
                    break;
                }
            }
            if diff.is_empty() {
                diff = format!("expected {} lines, got {}", want.lines().count(), stdout.lines().count());
            }
            return Err(format!("output mismatch ({})\n{diff}", out_file.display()));
        }
    }
    let err_file = f.with_extension("stderr");
    if let Ok(want) = std::fs::read_to_string(&err_file) {
        let got = String::from_utf8_lossy(&o.stderr);
        for line in want.lines().filter(|l| !l.trim().is_empty()) {
            if !got.contains(line) {
                return Err(format!("stderr does not contain `{line}`; got:\n{got}"));
            }
        }
    }
    Ok(())
}

fn test(args: &[String]) -> i32 {
    let p = match parse_args(args, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let root = p.file.unwrap_or_else(|| PathBuf::from("tests"));
    let mut files = vec![];
    if root.is_file() {
        files.push(root.clone());
    } else {
        collect_njs(&root, &mut files);
    }
    files.retain(|f| !f.to_string_lossy().contains("_lib"));
    if files.is_empty() {
        eprintln!("no tests found under {}", root.display());
        return 1;
    }
    let filter = p.flags.iter().find_map(|f| f.strip_prefix("--filter=")).map(|s| s.to_string());
    let t0 = Instant::now();
    let (mut pass, mut fail, mut skipped) = (0, 0, 0);
    let mut failures = vec![];
    for f in &files {
        if let Some(flt) = &filter {
            if !f.to_string_lossy().contains(flt.as_str()) {
                continue;
            }
        }
        let t = Instant::now();
        if let Some(reason) = std::fs::read_to_string(f).ok().and_then(|s| s.lines().find_map(|l| l.trim().strip_prefix("// test: skip").map(|r| r.trim().to_string()))) {
            skipped += 1;
            println!("SKIP {} {}", f.display(), reason);
            continue;
        }
        match run_test_file(f, &p.opts) {
            Ok(()) => {
                pass += 1;
                println!("PASS {} ({:.0} ms)", f.display(), t.elapsed().as_secs_f64() * 1000.0);
            }
            Err(e) => {
                fail += 1;
                println!("FAIL {}", f.display());
                failures.push((f.clone(), e));
            }
        }
    }
    for (f, e) in &failures {
        println!("\n---- {} ----\n{e}", f.display());
    }
    println!("\ntest result: {}. {pass} passed; {fail} failed; {skipped} skipped; finished in {:.1}s", if fail == 0 { "ok" } else { "FAILED" }, t0.elapsed().as_secs_f64());
    i32::from(fail > 0)
}

// ------------------------------------------------------------------ bench

fn stats(v: &mut [f64]) -> (f64, f64, f64, f64, f64, f64) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len() as f64;
    let mean = v.iter().sum::<f64>() / n;
    let sd = (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0).max(1.0)).sqrt();
    let pct = |p: f64| v[((p * (n - 1.0)).round() as usize).min(v.len() - 1)];
    (pct(0.5), mean, sd, pct(0.95), pct(0.99), v[0])
}

fn bench(args: &[String]) -> i32 {
    let p = match parse_args(args, false) {
        Ok(p) => p,
        Err(c) => return c,
    };
    let runs: usize = p.flags.iter().find_map(|f| f.strip_prefix("--runs=")).and_then(|v| v.parse().ok()).unwrap_or(5);
    let root = p.file.unwrap_or_else(|| PathBuf::from("benchmarks/nova"));
    let mut files = vec![];
    if root.is_file() {
        files.push(root.clone());
    } else {
        collect_njs(&root, &mut files);
    }
    let mut opts = p.opts.clone();
    opts.native_cpu = true;
    let mut rows = vec![];
    println!("{:<28}{:>12}{:>12}{:>12}{:>12}{:>12}{:>10}", "benchmark", "median ms", "mean ms", "stdev ms", "p95 ms", "min ms", "compile");
    for f in &files {
        let t = Instant::now();
        let built = match driver::build(f, None, &opts) {
            Ok(b) => b,
            Err(_) => {
                println!("{:<28} build failed", f.display());
                continue;
            }
        };
        let compile_ms = t.elapsed().as_secs_f64() * 1000.0;
        let mut times = vec![];
        let mut ok = true;
        for _ in 0..runs {
            let t = Instant::now();
            let o = Command::new(&built.exe).env("NOVA_NO_PROFILE_SAVE", "1").output();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            match o {
                Ok(o) if o.status.success() => times.push(ms),
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        let name = f.file_stem().unwrap().to_string_lossy().to_string();
        if !ok || times.is_empty() {
            println!("{name:<28} run failed");
            continue;
        }
        let (med, mean, sd, p95, p99, min) = stats(&mut times);
        println!("{name:<28}{med:>12.2}{mean:>12.2}{sd:>12.2}{p95:>12.2}{min:>12.2}{:>10}", if built.cached { "cached".into() } else { format!("{compile_ms:.0}ms") });
        rows.push((name, med, mean, sd, p95, p99, min, runs));
    }
    let out_dir = PathBuf::from("benchmarks/results");
    let _ = std::fs::create_dir_all(&out_dir);
    let mut csv = String::from("benchmark,median_ms,mean_ms,stdev_ms,p95_ms,p99_ms,min_ms,runs\n");
    let mut json = String::from("[\n");
    for (i, (n, a, b, c, d, e, f, r)) in rows.iter().enumerate() {
        csv.push_str(&format!("{n},{a:.4},{b:.4},{c:.4},{d:.4},{e:.4},{f:.4},{r}\n"));
        json.push_str(&format!(
            "  {{\"benchmark\": \"{n}\", \"median_ms\": {a:.4}, \"mean_ms\": {b:.4}, \"stdev_ms\": {c:.4}, \"p95_ms\": {d:.4}, \"p99_ms\": {e:.4}, \"min_ms\": {f:.4}, \"runs\": {r}}}{}\n",
            if i + 1 < rows.len() { "," } else { "" }
        ));
    }
    json.push_str("]\n");
    let _ = std::fs::write(out_dir.join("nova-bench.csv"), csv);
    let _ = std::fs::write(out_dir.join("nova-bench.json"), json);
    println!("\nwrote benchmarks/results/nova-bench.csv and .json ({runs} runs each, wall-clock time including process start)");
    0
}

// ------------------------------------------------------------------ misc

fn doctor() -> i32 {
    let mut ok = true;
    println!("nova {}", driver::VERSION);
    match driver::find_clang() {
        Some(c) => {
            let v = Command::new(&c).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").to_string()).unwrap_or_default();
            println!("  [ok]   LLVM backend: {c} ({v})");
        }
        None => {
            ok = false;
            println!("  [FAIL] clang not found: install clang/LLVM >= 15 (e.g. `sudo apt install clang`) or set NOVA_CLANG");
        }
    }
    match driver::find_runtime() {
        Some(r) => println!("  [ok]   runtime library: {}", r.display()),
        None => {
            ok = false;
            println!("  [FAIL] runtime library not found: run `cargo build --release` in the NovaJS repository or set NOVA_RUNTIME");
        }
    }
    println!("  [info] build cache: {}", driver::cache_root().display());
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    println!("  [info] cpu: {cores} logical cores, avx2+fma: {}", nova_avx2());
    let nvidia = std::path::Path::new("/proc/driver/nvidia/version").exists() || std::path::Path::new("/usr/lib/wsl/lib/libcuda.so").exists();
    println!(
        "  [info] NVIDIA driver: {} — CUDA backend loads libcuda/cuBLAS/NVRTC at run time; `nova gpu info` initialises and calibrates the device",
        if nvidia { "found" } else { "not found (accelerate stays on the CPU)" }
    );
    println!(
        "  [info] GPUX adapter: {}",
        match std::env::var("NOVA_GPUX_LIB") {
            Ok(p) => format!("NOVA_GPUX_LIB={p}"),
            Err(_) => "not configured (no GPUX adapter is bundled; see docs/GPUX.md)".into(),
        }
    );
    let wasm_ld = ["wasm-ld", "wasm-ld-18", "wasm-ld-19", "wasm-ld-17"].iter().any(|n| Command::new(n).arg("--version").output().is_ok_and(|o| o.status.success()));
    let node = Command::new("node").arg("--version").output().is_ok_and(|o| o.status.success());
    println!(
        "  [info] WebAssembly (wasm32, JavaScript host): wasm-ld {}, node {} — WASI and WebGPU are not implemented",
        if wasm_ld { "found" } else { "not found (install lld)" },
        if node { "found" } else { "not found (needed for `nova run --target=wasm`)" }
    );
    if ok {
        println!("\nall required components found");
        0
    } else {
        1
    }
}

fn nova_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

const GPU_INFO_PROGRAM: &str = "print(gpu.info())\n";

fn gpu(args: &[String]) -> i32 {
    match args.first().map(|s| s.as_str()) {
        Some("info") | None => {
            // run a tiny NovaJS program so the report comes from the runtime itself
            let dir = std::env::temp_dir().join(format!("nova-gpu-{}", std::process::id()));
            let _ = std::fs::create_dir_all(&dir);
            let f = dir.join("info.njs");
            let _ = std::fs::write(&f, GPU_INFO_PROGRAM);
            let code = run(&[f.display().to_string()]);
            let _ = std::fs::remove_dir_all(&dir);
            code
        }
        Some(other) => {
            eprintln!("error: unknown subcommand `nova gpu {other}` (available: info)");
            2
        }
    }
}

fn new_project(args: &[String], here: bool) -> i32 {
    let (dir, name) = if here {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let name = cwd.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "app".into());
        (PathBuf::from("."), name)
    } else {
        match args.first() {
            Some(n) => (PathBuf::from(n), n.clone()),
            None => {
                eprintln!("usage: nova new <name>");
                return 2;
            }
        }
    };
    if dir.join("nova.toml").exists() {
        eprintln!("error: {} already contains a nova.toml", dir.display());
        return 1;
    }
    let files = [
        ("nova.toml", format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/main.njs\"\n\n[dependencies]\n")),
        ("src/main.njs", "func main() {\n    print(\"Hello from NovaJS!\")\n}\n".to_string()),
        ("tests/hello.njs", "print(\"ok\")\n".to_string()),
        ("tests/hello.out", "ok\n".to_string()),
        (".gitignore", "/build\n".to_string()),
    ];
    for (p, c) in files {
        let path = dir.join(p);
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(&path, c) {
            eprintln!("error: cannot write {}: {e}", path.display());
            return 1;
        }
    }
    println!(
        "created project `{name}` in {}\n  run it:   {}nova run\n  test it:  nova test",
        dir.display(),
        if here { String::new() } else { format!("cd {} && ", dir.display()) }
    );
    0
}

fn clean() -> i32 {
    let root = driver::cache_root();
    match std::fs::remove_dir_all(&root) {
        Ok(()) => println!("removed {}", root.display()),
        Err(_) => println!("nothing to clean ({})", root.display()),
    }
    0
}

/// A simple REPL: each accepted line is appended to a session program that
/// is re-compiled and re-run; only new output is shown. Declarations persist.
fn repl() -> i32 {
    use std::io::{BufRead, Write};
    println!("NovaJS {} REPL — statements accumulate; `:quit` to exit, `:reset` to clear, `:show` to list.", driver::VERSION);
    println!("(experimental: the whole session is recompiled and re-run on each input, so side effects repeat)");
    let dir = std::env::temp_dir().join(format!("nova-repl-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("session.njs");
    let mut lines: Vec<String> = vec![];
    let mut shown = 0usize;
    let stdin = std::io::stdin();
    let mut buf = String::new();
    loop {
        print!("{}", if buf.is_empty() { "nova> " } else { "  ... " });
        let _ = std::io::stdout().flush();
        let mut line = String::new();
        if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let t = line.trim_end();
        match t {
            ":quit" | ":q" => break,
            ":reset" => {
                lines.clear();
                shown = 0;
                buf.clear();
                continue;
            }
            ":show" => {
                println!("{}", lines.join("\n"));
                continue;
            }
            _ => {}
        }
        buf.push_str(t);
        buf.push('\n');
        let depth: i32 = buf
            .chars()
            .map(|c| match c {
                '{' | '(' | '[' => 1,
                '}' | ')' | ']' => -1,
                _ => 0,
            })
            .sum();
        if depth > 0 {
            continue;
        }
        let mut candidate = lines.clone();
        // bare expressions are printed
        let entry = buf.trim().to_string();
        buf.clear();
        let is_expr = !entry.contains('\n')
            && !["let ", "const ", "func ", "struct ", "enum ", "interface ", "import ", "for ", "if ", "while ", "print("].iter().any(|k| entry.starts_with(k))
            && !entry.contains(":=")
            && !entry.contains(" = ");
        candidate.push(if is_expr { format!("print({entry})") } else { entry.clone() });
        let _ = std::fs::write(&file, candidate.join("\n") + "\n");
        let opts = BuildOpts { opt: "0".into(), ..BuildOpts::default() };
        match driver::build(&file, None, &opts) {
            Ok(b) => {
                let o = Command::new(&b.exe).output();
                if let Ok(o) = o {
                    let out = String::from_utf8_lossy(&o.stdout).to_string();
                    if out.len() >= shown {
                        print!("{}", &out[shown..]);
                    }
                    eprint!("{}", String::from_utf8_lossy(&o.stderr));
                    if o.status.success() {
                        shown = out.len();
                        lines = candidate;
                    }
                }
            }
            Err(_) => { /* diagnostics already printed; line discarded */ }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    0
}
