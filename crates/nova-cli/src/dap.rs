//! `nova debug` (interactive gdb session) and `nova dap` (Debug Adapter
//! Protocol server driving gdb through its machine interface, GDB/MI).
//!
//! Supported DAP requests: initialize, launch, attach, setBreakpoints
//! (with conditions), setFunctionBreakpoints, setExceptionBreakpoints
//! ("panic" stops on any NovaJS runtime panic), configurationDone, threads,
//! stackTrace, scopes, variables (with structured children via gdb
//! variable objects and the NovaJS pretty-printers), evaluate, continue,
//! next, stepIn, stepOut, pause, disconnect.

use crate::driver::{self, BuildOpts};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

const PRINTERS: &str = include_str!("../assets/nova-gdb.py");
const PANIC_FNS: &[&str] = &["nova_panic", "nova_assert_fail", "nova_bounds_fail", "nova_overflow_fail", "nova_divzero_fail", "nova_unwrap_fail"];

fn printers_path() -> PathBuf {
    let p = driver::cache_root().join("nova-gdb.py");
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    let _ = std::fs::write(&p, PRINTERS);
    p
}

pub fn debug_build(entry: &Path) -> Result<PathBuf, i32> {
    let opts = BuildOpts { opt: "0".into(), debug: true, ..BuildOpts::default() };
    driver::build(entry, None, &opts).map(|b| b.exe)
}

/// `nova debug file.njs [--break=fn|file:line]... [--lldb] [-- args]`
pub fn debug_cli(file: &Path, breaks: &[String], use_lldb: bool, args: &[String]) -> i32 {
    let exe = match debug_build(file) {
        Ok(e) => e,
        Err(c) => return c,
    };
    let mut cmd;
    if use_lldb {
        cmd = Command::new("lldb");
        for b in breaks {
            cmd.arg("-o").arg(if b.contains(':') {
                format!("breakpoint set --file {} --line {}", b.split(':').next().unwrap(), b.split(':').nth(1).unwrap())
            } else {
                format!("breakpoint set --name {b}")
            });
        }
        cmd.arg("-o").arg("breakpoint set --name nova_panic");
        cmd.arg("--").arg(&exe).args(args);
    } else {
        cmd = Command::new("gdb");
        cmd.arg("-q").arg("-x").arg(printers_path());
        for b in breaks {
            cmd.arg("-ex").arg(format!("break {b}"));
        }
        for f in PANIC_FNS {
            cmd.arg("-ex").arg(format!("break {f}"));
        }
        cmd.arg("--args").arg(&exe).args(args);
    }
    eprintln!("[nova] debugging {} with {} (breakpoints on panics are set)", file.display(), if use_lldb { "lldb" } else { "gdb" });
    match cmd.status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("error: cannot start {}: {e}\n  help: install gdb (or lldb with --lldb)", if use_lldb { "lldb" } else { "gdb" });
            1
        }
    }
}

// ------------------------------------------------------------------ GDB/MI parsing

/// Parse a GDB/MI result list (`a="x",b={c="1"},d=[...]`) into JSON.
pub fn parse_mi_results(s: &str) -> Map<String, Value> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut m = Map::new();
    while i < b.len() {
        let (k, v, ni) = parse_pair(b, i);
        m.insert(k, v);
        i = ni;
        if i < b.len() && b[i] == b',' {
            i += 1;
        } else {
            break;
        }
    }
    m
}

fn parse_pair(b: &[u8], mut i: usize) -> (String, Value, usize) {
    let st = i;
    while i < b.len() && b[i] != b'=' {
        i += 1;
    }
    let k = String::from_utf8_lossy(&b[st..i]).to_string();
    let (v, ni) = parse_value(b, i + 1);
    (k, v, ni)
}

fn parse_value(b: &[u8], mut i: usize) -> (Value, usize) {
    if i >= b.len() {
        return (Value::Null, i);
    }
    match b[i] {
        b'"' => {
            i += 1;
            let mut out = Vec::new();
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' && i + 1 < b.len() {
                    i += 1;
                    out.push(match b[i] {
                        b'n' => b'\n',
                        b't' => b'\t',
                        c => c,
                    });
                } else {
                    out.push(b[i]);
                }
                i += 1;
            }
            (Value::String(String::from_utf8_lossy(&out).to_string()), i + 1)
        }
        b'{' => {
            let mut m = Map::new();
            i += 1;
            while i < b.len() && b[i] != b'}' {
                let (k, v, ni) = parse_pair(b, i);
                m.insert(k, v);
                i = ni;
                if i < b.len() && b[i] == b',' {
                    i += 1;
                }
            }
            (Value::Object(m), i + 1)
        }
        b'[' => {
            let mut v = vec![];
            i += 1;
            while i < b.len() && b[i] != b']' {
                // list of values or of name=value pairs
                let is_pair = {
                    let mut j = i;
                    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-' || b[j] == b'_') {
                        j += 1;
                    }
                    j < b.len() && b[j] == b'=' && j > i
                };
                if is_pair {
                    let (k, val, ni) = parse_pair(b, i);
                    let mut m = Map::new();
                    m.insert(k, val);
                    v.push(Value::Object(m));
                    i = ni;
                } else {
                    let (val, ni) = parse_value(b, i);
                    v.push(val);
                    i = ni;
                }
                if i < b.len() && b[i] == b',' {
                    i += 1;
                }
            }
            (Value::Array(v), i + 1)
        }
        _ => (Value::Null, i),
    }
}

// ------------------------------------------------------------------ DAP server

enum Ev {
    Dap(Value),
    Gdb(String),
    DapClosed,
}

struct Gdb {
    child: Child,
    stdin: ChildStdin,
    token: u64,
}

struct Server {
    seq: i64,
    gdb: Option<Gdb>,
    rx: Receiver<Ev>,
    tx: Sender<Ev>,
    /// breakpoint numbers per source path
    bps: HashMap<String, Vec<String>>,
    fn_bps: Vec<String>,
    exc_bps: Vec<String>,
    /// variablesReference → gdb variable object name ("" = frame scope)
    var_refs: HashMap<i64, (String, i64, i64)>,
    next_ref: i64,
    varobjs: Vec<String>,
    stop_on_entry: bool,
    pending_output: Vec<String>,
    exited: bool,
    pending: std::collections::VecDeque<Value>,
}

fn send(v: &Value) {
    let s = v.to_string();
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{s}", s.len());
    let _ = out.flush();
}

fn read_dap(r: &mut impl BufRead) -> Option<Value> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some(v) = l.strip_prefix("Content-Length:") {
            len = v.trim().parse::<usize>().ok();
        }
    }
    let mut buf = vec![0u8; len?];
    r.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}

fn mi_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

impl Server {
    fn event(&mut self, name: &str, body: Value) {
        self.seq += 1;
        send(&json!({"seq": self.seq, "type": "event", "event": name, "body": body}));
    }
    fn respond(&mut self, req: &Value, success: bool, body: Value, message: Option<String>) {
        self.seq += 1;
        let mut r = json!({"seq": self.seq, "type": "response", "request_seq": req["seq"], "command": req["command"], "success": success, "body": body});
        if let Some(m) = message {
            r["message"] = json!(m);
        }
        send(&r);
    }

    /// Send an MI command and wait for its result record; async records seen
    /// meanwhile are handled.
    fn mi(&mut self, cmd: &str) -> Result<Map<String, Value>, String> {
        let Some(g) = self.gdb.as_mut() else { return Err("debugger not started".into()) };
        g.token += 1;
        let tok = g.token;
        let _ = writeln!(g.stdin, "{tok}{cmd}");
        let _ = g.stdin.flush();
        let prefix = tok.to_string();
        loop {
            let ev = self.rx.recv().map_err(|_| "gdb exited".to_string())?;
            match ev {
                Ev::Gdb(line) => {
                    if let Some(rest) = line.strip_prefix(&prefix) {
                        if let Some(r) = rest.strip_prefix("^done").or_else(|| rest.strip_prefix("^running")).or_else(|| rest.strip_prefix("^connected")) {
                            return Ok(parse_mi_results(r.trim_start_matches(',')));
                        }
                        if let Some(r) = rest.strip_prefix("^error,") {
                            let m = parse_mi_results(r);
                            return Err(m.get("msg").and_then(|v| v.as_str()).unwrap_or("gdb error").to_string());
                        }
                        if rest.starts_with("^exit") {
                            return Err("gdb exited".into());
                        }
                    }
                    self.on_gdb_line(&line);
                }
                Ev::Dap(v) => {
                    // a request arrived while waiting: handle it afterwards
                    self.pending.push_back(v);
                }
                Ev::DapClosed => return Err("client disconnected".into()),
            }
        }
    }

    fn on_gdb_line(&mut self, line: &str) {
        let l = line.trim_start_matches(|c: char| c.is_ascii_digit());
        if let Some(r) = l.strip_prefix("*stopped") {
            let m = parse_mi_results(r.trim_start_matches(','));
            let reason = m.get("reason").and_then(|v| v.as_str()).unwrap_or("");
            self.clear_varobjs_later();
            if reason.starts_with("exited") {
                let code = m.get("exit-code").and_then(|v| v.as_str()).and_then(|s| i64::from_str_radix(s, 8).ok()).unwrap_or(0);
                self.exited = true;
                self.event("exited", json!({"exitCode": code}));
                self.event("terminated", json!({}));
                return;
            }
            let func = m.get("frame").and_then(|f| f.get("func")).and_then(|v| v.as_str()).unwrap_or("");
            let dap_reason = if PANIC_FNS.contains(&func) {
                "exception"
            } else {
                match reason {
                    "breakpoint-hit" => "breakpoint",
                    "end-stepping-range" | "function-finished" => "step",
                    "signal-received" => {
                        if m.get("signal-name").and_then(|v| v.as_str()) == Some("SIGINT") {
                            "pause"
                        } else {
                            "exception"
                        }
                    }
                    _ => "pause",
                }
            };
            let tid: i64 = m.get("thread-id").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()).unwrap_or(1);
            let mut body = json!({"reason": dap_reason, "threadId": tid, "allThreadsStopped": true});
            if dap_reason == "exception" {
                body["description"] = json!(if PANIC_FNS.contains(&func) { "NovaJS panic" } else { "signal" });
            }
            self.event("stopped", body);
        } else if let Some(r) = l.strip_prefix("=thread-created,") {
            let m = parse_mi_results(r);
            if let Some(id) = m.get("id").and_then(|v| v.as_str()).and_then(|s| s.parse::<i64>().ok()) {
                self.event("thread", json!({"reason": "started", "threadId": id}));
            }
        } else if let Some(r) = l.strip_prefix("=thread-exited,") {
            let m = parse_mi_results(r);
            if let Some(id) = m.get("id").and_then(|v| v.as_str()).and_then(|s| s.parse::<i64>().ok()) {
                self.event("thread", json!({"reason": "exited", "threadId": id}));
            }
        } else if l.starts_with('~') || l.starts_with('&') || l.starts_with('=') || l.starts_with('^') || l.starts_with("(gdb)") || l.starts_with('*') {
            // console/log noise and other async records
        } else if let Some(r) = l.strip_prefix('@') {
            if let Value::String(s) = parse_value(r.as_bytes(), 0).0 {
                self.event("output", json!({"category": "stdout", "output": s}));
            }
        } else {
            // program output written directly to the shared pipe
            self.pending_output.push(format!("{line}\n"));
            let out = std::mem::take(&mut self.pending_output).concat();
            self.event("output", json!({"category": "stdout", "output": out}));
        }
    }

    fn clear_varobjs_later(&mut self) {
        self.var_refs.clear();
        self.next_ref = 1_000_000;
    }

    fn start_gdb(&mut self, exe: &Path, args: &[String], cwd: Option<&str>) -> Result<(), String> {
        let mut cmd = Command::new("gdb");
        cmd.args(["--interpreter=mi3", "-q", "-nx"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        if let Some(c) = cwd {
            cmd.current_dir(c);
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot start gdb: {e} (install gdb)"))?;
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let r = BufReader::new(stdout);
            for line in r.lines() {
                match line {
                    Ok(l) => {
                        if tx.send(Ev::Gdb(l)).is_err() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        self.gdb = Some(Gdb { child, stdin, token: 0 });
        let pp = printers_path();
        self.mi(&format!("-interpreter-exec console {}", mi_quote(&format!("source {}", pp.display()))))?;
        self.mi("-enable-pretty-printing")?;
        self.mi(&format!("-file-exec-and-symbols {}", mi_quote(&exe.display().to_string())))?;
        if !args.is_empty() {
            self.mi(&format!("-exec-arguments {}", args.iter().map(|a| mi_quote(a)).collect::<Vec<_>>().join(" ")))?;
        }
        Ok(())
    }

    fn frame_ref(thread: i64, level: i64) -> i64 {
        thread * 10_000 + level + 1
    }

    fn handle(&mut self, req: Value) -> bool {
        let cmd = req["command"].as_str().unwrap_or("").to_string();
        let args = req.get("arguments").cloned().unwrap_or(json!({}));
        match cmd.as_str() {
            "initialize" => {
                self.respond(
                    &req,
                    true,
                    json!({
                        "supportsConfigurationDoneRequest": true,
                        "supportsFunctionBreakpoints": true,
                        "supportsConditionalBreakpoints": true,
                        "supportsEvaluateForHovers": true,
                        "supportsTerminateRequest": true,
                        "exceptionBreakpointFilters": [{"filter": "panic", "label": "NovaJS panics", "default": true}]
                    }),
                    None,
                );
            }
            "launch" | "attach" => {
                let res = if cmd == "launch" {
                    let program = args["program"].as_str().unwrap_or("").to_string();
                    let pargs: Vec<String> = args["args"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect()).unwrap_or_default();
                    self.stop_on_entry = args["stopOnEntry"].as_bool().unwrap_or(false);
                    match debug_build(Path::new(&program)) {
                        Ok(exe) => self.start_gdb(&exe, &pargs, args["cwd"].as_str()),
                        Err(_) => Err(format!("compilation of {program} failed (see the NovaJS diagnostics)")),
                    }
                } else {
                    let pid = args["processId"].as_i64().unwrap_or(0);
                    let program = args["program"].as_str().map(PathBuf::from);
                    let r = match program {
                        Some(p) => debug_build(&p).and_then(|exe| self.start_gdb(&exe, &[], None).map_err(|_| 1)).map_err(|_| "build failed".to_string()),
                        None => Err("attach needs `program` (the .njs file the process was built from)".into()),
                    };
                    r.and_then(|_| self.mi(&format!("-target-attach {pid}")).map(|_| ()))
                };
                match res {
                    Ok(()) => {
                        self.respond(&req, true, json!({}), None);
                        self.event("initialized", json!({}));
                    }
                    Err(e) => self.respond(&req, false, json!({}), Some(e)),
                }
            }
            "setBreakpoints" => {
                let path = args["source"]["path"].as_str().unwrap_or("").to_string();
                for n in self.bps.remove(&path).unwrap_or_default() {
                    let _ = self.mi(&format!("-break-delete {n}"));
                }
                let mut out = vec![];
                let mut nums = vec![];
                for bp in args["breakpoints"].as_array().cloned().unwrap_or_default() {
                    let line = bp["line"].as_i64().unwrap_or(1);
                    let cond = bp["condition"].as_str().map(|c| format!("-c {} ", mi_quote(c))).unwrap_or_default();
                    match self.mi(&format!("-break-insert -f {cond}{}", mi_quote(&format!("{path}:{line}")))) {
                        Ok(m) => {
                            let b = &m["bkpt"];
                            nums.push(b["number"].as_str().unwrap_or("").to_string());
                            let l = b["line"].as_str().and_then(|s| s.parse::<i64>().ok()).unwrap_or(line);
                            out.push(json!({"verified": b.get("addr").is_some_and(|a| a != "<PENDING>"), "line": l}));
                        }
                        Err(e) => out.push(json!({"verified": false, "line": line, "message": e})),
                    }
                }
                self.bps.insert(path, nums);
                self.respond(&req, true, json!({"breakpoints": out}), None);
            }
            "setFunctionBreakpoints" => {
                for n in std::mem::take(&mut self.fn_bps) {
                    let _ = self.mi(&format!("-break-delete {n}"));
                }
                let mut out = vec![];
                for bp in args["breakpoints"].as_array().cloned().unwrap_or_default() {
                    let name = bp["name"].as_str().unwrap_or("");
                    match self.mi(&format!("-break-insert -f {}", mi_quote(name))) {
                        Ok(m) => {
                            self.fn_bps.push(m["bkpt"]["number"].as_str().unwrap_or("").to_string());
                            out.push(json!({"verified": true}));
                        }
                        Err(e) => out.push(json!({"verified": false, "message": e})),
                    }
                }
                self.respond(&req, true, json!({"breakpoints": out}), None);
            }
            "setExceptionBreakpoints" => {
                for n in std::mem::take(&mut self.exc_bps) {
                    let _ = self.mi(&format!("-break-delete {n}"));
                }
                let on = args["filters"].as_array().is_some_and(|f| f.iter().any(|x| x == "panic"));
                if on {
                    for f in PANIC_FNS {
                        if let Ok(m) = self.mi(&format!("-break-insert -f {f}")) {
                            self.exc_bps.push(m["bkpt"]["number"].as_str().unwrap_or("").to_string());
                        }
                    }
                }
                self.respond(&req, true, json!({}), None);
            }
            "configurationDone" => {
                self.respond(&req, true, json!({}), None);
                let r = if self.stop_on_entry { self.mi("-exec-run --start") } else { self.mi("-exec-run") };
                if let Err(e) = r {
                    self.event("output", json!({"category": "stderr", "output": format!("cannot run program: {e}\n")}));
                }
            }
            "threads" => {
                let threads = match self.mi("-thread-info") {
                    Ok(m) => m["threads"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .iter()
                        .map(|t| {
                            let id: i64 = t["id"].as_str().and_then(|s| s.parse().ok()).unwrap_or(1);
                            let name = if id == 1 { "main".to_string() } else { format!("task {id} ({})", t["target-id"].as_str().unwrap_or("")) };
                            json!({"id": id, "name": name})
                        })
                        .collect::<Vec<_>>(),
                    Err(_) => vec![json!({"id": 1, "name": "main"})],
                };
                self.respond(&req, true, json!({"threads": threads}), None);
            }
            "stackTrace" => {
                let tid = args["threadId"].as_i64().unwrap_or(1);
                match self.mi(&format!("-stack-list-frames --thread {tid}")) {
                    Ok(m) => {
                        let mut frames = vec![];
                        for f in m["stack"].as_array().cloned().unwrap_or_default() {
                            let f = &f["frame"];
                            let level: i64 = f["level"].as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
                            let name = f["func"].as_str().unwrap_or("??").to_string();
                            let mut fr = json!({"id": Self::frame_ref(tid, level), "name": name, "line": 0, "column": 0});
                            if let (Some(path), Some(line)) = (f["fullname"].as_str(), f["line"].as_str()) {
                                if path.ends_with(".njs") {
                                    fr["source"] = json!({"path": path, "name": Path::new(path).file_name().map(|n| n.to_string_lossy().to_string())});
                                    fr["line"] = json!(line.parse::<i64>().unwrap_or(0));
                                    fr["column"] = json!(1);
                                } else {
                                    fr["presentationHint"] = json!("subtle");
                                }
                            } else {
                                fr["presentationHint"] = json!("subtle");
                            }
                            frames.push(fr);
                        }
                        let n = frames.len();
                        self.respond(&req, true, json!({"stackFrames": frames, "totalFrames": n}), None);
                    }
                    Err(e) => self.respond(&req, false, json!({}), Some(e)),
                }
            }
            "scopes" => {
                let fref = args["frameId"].as_i64().unwrap_or(1);
                let (tid, level) = (fref / 10_000, fref % 10_000 - 1);
                self.next_ref += 1;
                let r = self.next_ref;
                self.var_refs.insert(r, (String::new(), tid, level));
                self.respond(&req, true, json!({"scopes": [{"name": "Locals", "variablesReference": r, "expensive": false}]}), None);
            }
            "variables" => {
                let vref = args["variablesReference"].as_i64().unwrap_or(0);
                let Some((vo, tid, level)) = self.var_refs.get(&vref).cloned() else {
                    self.respond(&req, true, json!({"variables": []}), None);
                    return true;
                };
                let mut vars = vec![];
                if vo.is_empty() {
                    let names: Vec<String> = match self.mi(&format!("-stack-list-variables --thread {tid} --frame {level} --no-values")) {
                        Ok(m) => m["variables"].as_array().cloned().unwrap_or_default().iter().filter_map(|v| v["name"].as_str().map(|s| s.to_string())).collect(),
                        Err(_) => vec![],
                    };
                    for n in names {
                        if let Ok(m) = self.mi(&format!("-var-create --thread {tid} --frame {level} - * {}", mi_quote(&n))) {
                            vars.push(self.var_json(&n, &m));
                        }
                    }
                } else if let Ok(m) = self.mi(&format!("-var-list-children --all-values {}", mi_quote(&vo))) {
                    for c in m["children"].as_array().cloned().unwrap_or_default() {
                        let c = c["child"].as_object().cloned().unwrap_or_default();
                        let exp = c.get("exp").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        vars.push(self.var_json(&exp, &c));
                    }
                }
                self.respond(&req, true, json!({"variables": vars}), None);
            }
            "evaluate" => {
                let expr = args["expression"].as_str().unwrap_or("");
                let fref = args["frameId"].as_i64().unwrap_or(10_001);
                let (tid, level) = (fref / 10_000, fref % 10_000 - 1);
                match self.mi(&format!("-data-evaluate-expression --thread {tid} --frame {level} {}", mi_quote(expr))) {
                    Ok(m) => self.respond(&req, true, json!({"result": m["value"].as_str().unwrap_or(""), "variablesReference": 0}), None),
                    Err(e) => self.respond(&req, false, json!({}), Some(e)),
                }
            }
            "continue" | "next" | "stepIn" | "stepOut" | "pause" => {
                let tid = args["threadId"].as_i64().unwrap_or(1);
                for v in std::mem::take(&mut self.varobjs) {
                    let _ = self.mi(&format!("-var-delete {}", mi_quote(&v)));
                }
                let mi = match cmd.as_str() {
                    "continue" => "-exec-continue".to_string(),
                    "next" => format!("-exec-next --thread {tid}"),
                    "stepIn" => format!("-exec-step --thread {tid}"),
                    "stepOut" => format!("-exec-finish --thread {tid}"),
                    _ => "-exec-interrupt".to_string(),
                };
                match self.mi(&mi) {
                    Ok(_) => self.respond(&req, true, json!({"allThreadsContinued": true}), None),
                    Err(e) => self.respond(&req, false, json!({}), Some(e)),
                }
            }
            "disconnect" | "terminate" => {
                if let Some(mut g) = self.gdb.take() {
                    let _ = writeln!(g.stdin, "-gdb-exit");
                    let _ = g.child.kill();
                    let _ = g.child.wait();
                }
                self.respond(&req, true, json!({}), None);
                if cmd == "terminate" && !self.exited {
                    self.event("terminated", json!({}));
                }
                return cmd != "disconnect";
            }
            other => self.respond(&req, false, json!({}), Some(format!("unsupported request `{other}`"))),
        }
        true
    }

    fn var_json(&mut self, name: &str, m: &Map<String, Value>) -> Value {
        let vo = m.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if !vo.is_empty() && !self.varobjs.contains(&vo) && !vo.contains('.') {
            self.varobjs.push(vo.clone());
        }
        let numchild: i64 = m.get("numchild").and_then(|v| v.as_str()).and_then(|s| s.parse().ok()).unwrap_or(0);
        let dynamic = m.get("dynamic").and_then(|v| v.as_str()) == Some("1");
        let has_more = m.get("has_more").and_then(|v| v.as_str()) == Some("1");
        let mut r = 0;
        if numchild > 0 || dynamic && has_more || dynamic && m.get("displayhint").and_then(|v| v.as_str()) == Some("array") {
            self.next_ref += 1;
            r = self.next_ref;
            self.var_refs.insert(r, (vo.clone(), 0, 0));
        }
        json!({
            "name": name,
            "value": m.get("value").and_then(|v| v.as_str()).unwrap_or(""),
            "type": m.get("type").and_then(|v| v.as_str()).unwrap_or(""),
            "variablesReference": r,
        })
    }
}

/// `nova dap`: serve the Debug Adapter Protocol on stdin/stdout.
pub fn serve() -> i32 {
    let (tx, rx) = channel();
    let tx2 = tx.clone();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let mut r = stdin.lock();
        while let Some(v) = read_dap(&mut r) {
            if tx2.send(Ev::Dap(v)).is_err() {
                return;
            }
        }
        let _ = tx2.send(Ev::DapClosed);
    });
    let mut s = Server {
        seq: 0,
        gdb: None,
        rx,
        tx,
        bps: HashMap::new(),
        fn_bps: vec![],
        exc_bps: vec![],
        var_refs: HashMap::new(),
        next_ref: 1_000_000,
        varobjs: vec![],
        stop_on_entry: false,
        pending_output: vec![],
        exited: false,
        pending: Default::default(),
    };
    loop {
        if let Some(v) = s.pending.pop_front() {
            if v["type"] == "request" && !s.handle(v) {
                break;
            }
            continue;
        }
        let ev = match s.rx.recv() {
            Ok(e) => e,
            Err(_) => break,
        };
        match ev {
            Ev::Dap(v) => {
                if v["type"] == "request" && !s.handle(v) {
                    break;
                }
            }
            Ev::Gdb(line) => s.on_gdb_line(&line),
            Ev::DapClosed => break,
        }
    }
    if let Some(mut g) = s.gdb.take() {
        let _ = g.child.kill();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_mi_records() {
        let m = parse_mi_results(r#"reason="breakpoint-hit",frame={addr="0x1",func="total",args=[{name="xs",value="array of 3"}],file="a.njs",line="11"},thread-id="1""#);
        assert_eq!(m["reason"], "breakpoint-hit");
        assert_eq!(m["frame"]["func"], "total");
        assert_eq!(m["frame"]["args"][0]["name"], "xs");
        assert_eq!(m["frame"]["line"], "11");
        let s = parse_mi_results(r#"stack=[frame={level="0",func="f"},frame={level="1",func="main"}]"#);
        assert_eq!(s["stack"][1]["frame"]["func"], "main");
        let v = parse_mi_results(r#"value="\"nova\"""#);
        assert_eq!(v["value"], "\"nova\"");
    }
}
