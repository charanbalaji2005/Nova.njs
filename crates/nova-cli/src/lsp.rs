//! Minimal Language Server Protocol implementation over stdio:
//! full-document sync, diagnostics (parse + type errors and lint warnings),
//! and whole-document formatting.

use crate::driver;
use nova_syntax::{Diagnostic, Level, SourceMap};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::PathBuf;

fn read_msg(r: &mut impl BufRead) -> Option<Value> {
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

fn send(v: &Value) {
    let s = v.to_string();
    let mut out = std::io::stdout().lock();
    let _ = write!(out, "Content-Length: {}\r\n\r\n{s}", s.len());
    let _ = out.flush();
}

fn uri_to_path(uri: &str) -> PathBuf {
    let p = uri.strip_prefix("file://").unwrap_or(uri);
    let mut out = Vec::new();
    let b = p.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&p[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    PathBuf::from(String::from_utf8_lossy(&out).into_owned())
}

fn range(sm: &SourceMap, d: &Diagnostic) -> Value {
    let f = sm.get(d.span.file);
    let (l1, c1) = f.line_col(d.span.start as usize);
    let (l2, c2) = f.line_col((d.span.end as usize).max(d.span.start as usize + 1).min(f.text.len()));
    json!({"start": {"line": l1, "character": c1}, "end": {"line": l2, "character": c2.max(c1 + 1)}})
}

pub fn diagnostics_for(path: &std::path::Path, text: &str) -> Vec<Value> {
    let fe = match driver::parse_program_with(path, Some(text)) {
        Ok(fe) => fe,
        Err(e) => return vec![json!({"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 1}}, "severity": 1, "source": "nova", "message": e})],
    };
    let mut diags = fe.diags.clone();
    if !driver::has_errors(&diags) {
        let (_, d) = nova_sema::check(&fe.module);
        let had_errors = driver::has_errors(&d);
        diags.extend(d);
        if !had_errors {
            diags.extend(crate::lint::run(&fe.module));
        }
    }
    diags
        .iter()
        .filter(|d| d.span.file == 0)
        .map(|d| {
            let mut msg = d.message.clone();
            if let Some(h) = &d.help {
                msg.push_str(&format!("\nhelp: {h}"));
            }
            json!({
                "range": range(&fe.sm, d),
                "severity": match d.level { Level::Error => 1, Level::Warning => 2, Level::Note => 3 },
                "source": "nova",
                "message": msg,
            })
        })
        .collect()
}

pub fn serve() -> i32 {
    let stdin = std::io::stdin();
    let mut r = stdin.lock();
    let mut docs: HashMap<String, String> = HashMap::new();
    let mut shutdown = false;
    while let Some(msg) = read_msg(&mut r) {
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        match method {
            "initialize" => send(&json!({"jsonrpc": "2.0", "id": id, "result": {
                "capabilities": {"textDocumentSync": 1, "documentFormattingProvider": true},
                "serverInfo": {"name": "nova-lsp", "version": driver::VERSION}
            }})),
            "textDocument/didOpen" | "textDocument/didChange" => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
                let text = if method == "textDocument/didOpen" {
                    params["textDocument"]["text"].as_str().unwrap_or("").to_string()
                } else {
                    params["contentChanges"].as_array().and_then(|a| a.last()).and_then(|c| c["text"].as_str()).unwrap_or("").to_string()
                };
                let diags = diagnostics_for(&uri_to_path(&uri), &text);
                docs.insert(uri.clone(), text);
                send(&json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": diags}}));
            }
            "textDocument/didClose" => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("").to_string();
                docs.remove(&uri);
                send(&json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": []}}));
            }
            "textDocument/formatting" => {
                let uri = params["textDocument"]["uri"].as_str().unwrap_or("");
                let result = match docs.get(uri).and_then(|t| nova_syntax::printer::format_source(t).map(|f| (t.clone(), f))) {
                    Some((old, new)) if old != new => {
                        let lines = old.lines().count() + 1;
                        json!([{"range": {"start": {"line": 0, "character": 0}, "end": {"line": lines, "character": 0}}, "newText": new}])
                    }
                    _ => json!([]),
                };
                send(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
            }
            "shutdown" => {
                shutdown = true;
                send(&json!({"jsonrpc": "2.0", "id": id, "result": null}));
            }
            "exit" => return if shutdown { 0 } else { 1 },
            _ => {
                if id.is_some() && !method.is_empty() {
                    send(&json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not supported: {method}")}}));
                }
            }
        }
    }
    0
}
