//! Minimal HTTP/1.1 server built on the `tiny_http` crate: routing with
//! `:param` segments, middleware, JSON/text responses, a worker pool.

use crate::string::{as_str, bytes, new_str, NStr};
use crate::Closure;
use std::io::Read;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

struct Route {
    method: String,
    parts: Vec<String>,
    handler: usize,
}

pub struct Server {
    routes: Vec<Route>,
    middleware: Vec<usize>,
}

pub struct Req {
    method: String,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: String,
    params: Vec<(String, String)>,
}

pub struct Res {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    sent: bool,
}

fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(v);
                    i += 2;
                } else {
                    out.push(b'%');
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[no_mangle]
pub extern "C" fn nova_http_server() -> *mut Server {
    Box::into_raw(Box::new(Server { routes: vec![], middleware: vec![] }))
}

#[no_mangle]
pub unsafe extern "C" fn nova_http_route(s: *mut Server, method: *const NStr, path: *const NStr, handler: *const Closure) {
    let parts = as_str(path).split('/').filter(|p| !p.is_empty()).map(|p| p.to_string()).collect();
    crate::gc::pin(handler as *const u8);
    (*s).routes.push(Route { method: as_str(method).to_string(), parts, handler: handler as usize });
}

#[no_mangle]
pub unsafe extern "C" fn nova_http_use(s: *mut Server, mw: *const Closure) {
    crate::gc::pin(mw as *const u8);
    (*s).middleware.push(mw as usize);
}

fn match_route(r: &Route, segs: &[&str]) -> Option<Vec<(String, String)>> {
    if r.parts.len() != segs.len() {
        return None;
    }
    let mut params = vec![];
    for (p, s) in r.parts.iter().zip(segs) {
        if let Some(name) = p.strip_prefix(':') {
            params.push((name.to_string(), url_decode(s)));
        } else if p != s {
            return None;
        }
    }
    Some(params)
}

unsafe fn call_handler(h: usize, req: *mut Req, res: *mut Res) {
    let c = h as *const Closure;
    let f: extern "C" fn(*mut u8, *mut Req, *mut Res) = std::mem::transmute((*c).func);
    f((*c).env, req, res)
}

unsafe fn call_middleware(h: usize, req: *mut Req, res: *mut Res) -> bool {
    let c = h as *const Closure;
    let f: extern "C" fn(*mut u8, *mut Req, *mut Res) -> u8 = std::mem::transmute((*c).func);
    f((*c).env, req, res) & 1 == 1
}

fn handle(server: &Server, mut rq: tiny_http::Request) {
    let url = rq.url().to_string();
    let (path, qs) = match url.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (url.clone(), String::new()),
    };
    let query = qs
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|kv| match kv.split_once('=') {
            Some((k, v)) => (url_decode(k), url_decode(v)),
            None => (url_decode(kv), String::new()),
        })
        .collect();
    let headers = rq.headers().iter().map(|h| (h.field.as_str().as_str().to_ascii_lowercase(), h.value.as_str().to_string())).collect();
    let mut body = String::new();
    let _ = rq.as_reader().take(16 << 20).read_to_string(&mut body);
    let method = rq.method().as_str().to_uppercase();
    let req = Box::into_raw(Box::new(Req { method: method.clone(), path: path.clone(), query, headers, body, params: vec![] }));
    let res = Box::into_raw(Box::new(Res { status: 200, headers: vec![], body: vec![], sent: false }));
    unsafe {
        let mut proceed = true;
        for mw in &server.middleware {
            if !call_middleware(*mw, req, res) {
                proceed = false;
                break;
            }
        }
        if proceed {
            let segs: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
            let mut found = false;
            let mut method_mismatch = false;
            for r in &server.routes {
                if let Some(params) = match_route(r, &segs) {
                    if r.method != method {
                        method_mismatch = true;
                        continue;
                    }
                    (*req).params = params;
                    call_handler(r.handler, req, res);
                    found = true;
                    break;
                }
            }
            if !found {
                (*res).status = if method_mismatch { 405 } else { 404 };
                (*res).body = if method_mismatch { b"method not allowed".to_vec() } else { b"not found".to_vec() };
            }
        }
        crate::flush_out();
        let r = Box::from_raw(res);
        let mut resp = tiny_http::Response::from_data(r.body).with_status_code(r.status);
        let mut has_ct = false;
        for (k, v) in &r.headers {
            if k.eq_ignore_ascii_case("content-type") {
                has_ct = true;
            }
            if let Ok(h) = tiny_http::Header::from_bytes(k.as_bytes(), v.as_bytes()) {
                resp.add_header(h);
            }
        }
        if !has_ct {
            resp.add_header(tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/plain; charset=utf-8"[..]).unwrap());
        }
        let _ = rq.respond(resp);
        drop(Box::from_raw(req));
    }
}

/// Serve forever (or until NOVA_HTTP_MAX_REQUESTS requests were handled,
/// which is used by tests for a graceful stop).
#[no_mangle]
pub unsafe extern "C" fn nova_http_listen(s: *mut Server, port: i64) {
    crate::flush_out();
    let server = match tiny_http::Server::http(("0.0.0.0", port as u16)) {
        Ok(sv) => Arc::new(sv),
        Err(e) => crate::fatal(&format!("http: cannot listen on port {port}: {e}")),
    };
    let max: u64 = std::env::var("NOVA_HTTP_MAX_REQUESTS").ok().and_then(|v| v.parse().ok()).unwrap_or(u64::MAX);
    let served = Arc::new(AtomicU64::new(0));
    let cfg = &*s;
    let workers = (std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2) * 2).max(4);
    let cfg_addr = cfg as *const Server as usize;
    let mut hs = vec![];
    for _ in 0..workers {
        let server = server.clone();
        let served = served.clone();
        hs.push(std::thread::spawn(move || {
            let cfg = unsafe { &*(cfg_addr as *const Server) };
            crate::gc::register_thread();
            loop {
                if served.load(Ordering::SeqCst) >= max {
                    crate::gc::unregister_thread();
                    return;
                }
                crate::gc::enter_safe();
                let next = server.recv();
                crate::gc::exit_safe();
                match next {
                    Ok(rq) => {
                        handle(cfg, rq);
                        if served.fetch_add(1, Ordering::SeqCst) + 1 >= max {
                            // wake every worker blocked in recv() so all exit
                            for _ in 0..workers {
                                server.unblock();
                            }
                            crate::gc::unregister_thread();
                            return;
                        }
                    }
                    Err(_) => {
                        crate::gc::unregister_thread();
                        return;
                    }
                }
            }
        }));
    }
    crate::gc::enter_safe();
    for h in hs {
        let _ = h.join();
    }
    crate::gc::exit_safe();
}

unsafe fn rq<'a>(r: *mut Req) -> &'a Req {
    &*r
}

#[no_mangle]
pub unsafe extern "C" fn nova_http_req_field(r: *mut Req, which: i32) -> *const NStr {
    let r = rq(r);
    new_str(match which {
        0 => &r.path,
        1 => &r.method,
        _ => &r.body,
    })
}

fn lookup(v: &[(String, String)], k: &str) -> String {
    v.iter().find(|(a, _)| a == k).map(|(_, b)| b.clone()).unwrap_or_default()
}

#[no_mangle]
pub unsafe extern "C" fn nova_http_req_query(r: *mut Req, k: *const NStr) -> *const NStr {
    new_str(&lookup(&rq(r).query, as_str(k)))
}
#[no_mangle]
pub unsafe extern "C" fn nova_http_req_header(r: *mut Req, k: *const NStr) -> *const NStr {
    new_str(&lookup(&rq(r).headers, &as_str(k).to_ascii_lowercase()))
}
#[no_mangle]
pub unsafe extern "C" fn nova_http_req_param(r: *mut Req, k: *const NStr) -> *const NStr {
    new_str(&lookup(&rq(r).params, as_str(k)))
}

#[no_mangle]
pub unsafe extern "C" fn nova_http_res_send(r: *mut Res, body: *const NStr) {
    (*r).body = bytes(body).to_vec();
    (*r).sent = true;
}
#[no_mangle]
pub unsafe extern "C" fn nova_http_res_json(r: *mut Res, body: *const NStr) {
    (*r).body = bytes(body).to_vec();
    (*r).headers.retain(|(k, _)| !k.eq_ignore_ascii_case("content-type"));
    (*r).headers.push(("Content-Type".into(), "application/json".into()));
    (*r).sent = true;
}
#[no_mangle]
pub unsafe extern "C" fn nova_http_res_status(r: *mut Res, code: i64) {
    if !(100..=999).contains(&code) {
        crate::fatal(&format!("invalid HTTP status code {code}"));
    }
    (*r).status = code as u16;
}
#[no_mangle]
pub unsafe extern "C" fn nova_http_res_header(r: *mut Res, k: *const NStr, v: *const NStr) {
    (*r).headers.push((as_str(k).to_string(), as_str(v).to_string()));
}
