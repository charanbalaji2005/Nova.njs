//! NovaJS native runtime.
//!
//! Every compiled NovaJS program links this static library. All entry points
//! use the C ABI and are declared in `nova-llvm/src/runtime_abi.rs`.
//!
//! Memory: objects are allocated with `nova_alloc` and are currently never
//! freed (no garbage collector yet — see docs/STATUS.md). This keeps the
//! runtime memory-safe at the cost of unbounded growth for long-running,
//! allocation-heavy programs.
#![allow(
    clippy::result_unit_err,
    clippy::needless_range_loop,
    clippy::too_many_arguments,
    clippy::type_complexity,
    clippy::cloned_ref_to_slice_refs,
    clippy::wrong_self_convention,
    clippy::new_without_default,
    clippy::large_enum_variant
)]
#![allow(clippy::missing_safety_doc)]

pub mod accel;
pub mod adapter;
pub mod array;
pub mod chan;
#[cfg(feature = "cuda")]
pub mod cuda;
pub mod device;
pub mod gc;
pub mod http;
pub mod kernels;
pub mod map;
pub mod os;
pub mod planner;
pub mod string;
pub mod task;
pub mod tensor;

use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

pub use string::NStr;

static ALLOCATED: AtomicU64 = AtomicU64::new(0);
static ALLOCS: AtomicU64 = AtomicU64::new(0);

/// Allocate `size` zeroed bytes in the GC heap; the object may hold
/// references and is scanned. Never returns null.
#[no_mangle]
pub extern "C" fn nova_alloc(size: i64) -> *mut u8 {
    ALLOCATED.fetch_add(size.max(0) as u64, Ordering::Relaxed);
    ALLOCS.fetch_add(1, Ordering::Relaxed);
    gc::alloc(size.max(1) as usize, gc::Kind::Scan)
}

/// Allocate zeroed bytes that never contain references (string bytes,
/// numeric buffers); the collector does not scan them.
#[no_mangle]
pub extern "C" fn nova_alloc_noscan(size: i64) -> *mut u8 {
    ALLOCATED.fetch_add(size.max(0) as u64, Ordering::Relaxed);
    ALLOCS.fetch_add(1, Ordering::Relaxed);
    gc::alloc(size.max(1) as usize, gc::Kind::NoScan)
}

pub fn alloc_bytes(n: usize) -> *mut u8 {
    nova_alloc(n as i64)
}

pub fn alloc_noscan(n: usize) -> *mut u8 {
    nova_alloc_noscan(n as i64)
}

pub fn allocated_bytes() -> u64 {
    ALLOCATED.load(Ordering::Relaxed)
}

// ------------------------------------------------------------------ output

struct Out {
    buf: Vec<u8>,
    tty: bool,
}

static OUT: Mutex<Option<Out>> = Mutex::new(None);

pub fn write_out(bytes: &[u8]) {
    let mut g = OUT.lock().unwrap_or_else(|e| e.into_inner());
    let o = g.get_or_insert_with(|| Out { buf: Vec::with_capacity(1 << 16), tty: std::io::stdout().is_terminal() });
    o.buf.extend_from_slice(bytes);
    if o.tty || o.buf.len() > (1 << 16) {
        let mut so = std::io::stdout().lock();
        let _ = so.write_all(&o.buf);
        let _ = so.flush();
        o.buf.clear();
    }
}

pub fn flush_out() {
    let mut g = OUT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(o) = g.as_mut() {
        let mut so = std::io::stdout().lock();
        let _ = so.write_all(&o.buf);
        let _ = so.flush();
        o.buf.clear();
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_println_arr(parts: *const *const NStr, n: i64) {
    let mut line = Vec::new();
    for i in 0..n as usize {
        if i > 0 {
            line.push(b' ');
        }
        line.extend_from_slice(string::bytes(*parts.add(i)));
    }
    line.push(b'\n');
    write_out(&line);
}

// ------------------------------------------------------------------ lifecycle

static ARGS: Mutex<Vec<String>> = Mutex::new(Vec::new());
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

#[no_mangle]
pub unsafe extern "C" fn nova_rt_init(argc: i32, argv: *const *const std::os::raw::c_char) {
    let mut a = ARGS.lock().unwrap();
    for i in 0..argc as usize {
        let s = std::ffi::CStr::from_ptr(*argv.add(i));
        a.push(s.to_string_lossy().into_owned());
    }
    drop(a);
    gc::register_thread();
    planner::init();
}

pub fn args() -> Vec<String> {
    ARGS.lock().unwrap().clone()
}

#[no_mangle]
pub extern "C" fn nova_rt_shutdown() {
    SHUTTING_DOWN.store(true, Ordering::SeqCst);
    flush_out();
    planner::shutdown();
    gc::report_at_exit();
    if std::env::var("NOVA_MEMSTATS").is_ok() {
        eprintln!("[nova] allocations: {} ({} bytes)", ALLOCS.load(Ordering::Relaxed), ALLOCATED.load(Ordering::Relaxed));
    }
}

// ------------------------------------------------------------------ failures

pub fn fatal(msg: &str) -> ! {
    flush_out();
    eprintln!("panic: {msg}");
    if std::env::var("NOVA_BACKTRACE").is_ok() {
        eprintln!("{}", std::backtrace::Backtrace::force_capture());
    }
    std::process::exit(2);
}

#[no_mangle]
pub unsafe extern "C" fn nova_panic(msg: *const NStr) {
    fatal(&string::to_string(msg));
}

#[no_mangle]
pub unsafe extern "C" fn nova_assert_fail(msg: *const NStr) {
    fatal(&format!("assertion failed: {}", string::to_string(msg)));
}

#[no_mangle]
pub extern "C" fn nova_bounds_fail(idx: i64, len: i64) {
    fatal(&format!("index out of range [{idx}] with length {len}"));
}

#[no_mangle]
pub extern "C" fn nova_overflow_fail() {
    fatal("integer overflow");
}

#[no_mangle]
pub extern "C" fn nova_divzero_fail() {
    fatal("integer divide by zero");
}

#[no_mangle]
pub extern "C" fn nova_unwrap_fail() {
    fatal("unwrapped a nil optional value");
}

// ------------------------------------------------------------------ closures

/// Closure object layout: { fn ptr, env ptr }
#[repr(C)]
pub struct Closure {
    pub func: *const u8,
    pub env: *mut u8,
}

pub unsafe fn call0(c: *const Closure) {
    let f: extern "C" fn(*mut u8) = std::mem::transmute((*c).func);
    f((*c).env)
}

// ------------------------------------------------------------------ errors

/// Errors are represented by a pointer to their message string (null = nil).
#[no_mangle]
pub unsafe extern "C" fn nova_error_new(msg: *const NStr) -> *const NStr {
    if msg.is_null() {
        return string::new_str("");
    }
    msg
}

#[no_mangle]
pub unsafe extern "C" fn nova_error_message(e: *const NStr) -> *const NStr {
    if e.is_null() {
        return string::new_str("");
    }
    e
}

#[no_mangle]
pub unsafe extern "C" fn nova_error_tostr(e: *const NStr) -> *const NStr {
    if e.is_null() {
        return string::new_str("nil");
    }
    e
}

#[no_mangle]
pub unsafe extern "C" fn nova_error_json(e: *const NStr) -> *const NStr {
    if e.is_null() {
        return string::new_str("null");
    }
    string::nova_json_quote(e)
}

pub fn make_error(msg: &str) -> *const NStr {
    string::new_str(msg)
}

#[cfg(test)]
mod tests {
    #[test]
    fn abi_names_exist() {
        // every declared runtime symbol must be defined in this crate
        let src: String =
            ["lib.rs", "gc.rs", "string.rs", "array.rs", "map.rs", "chan.rs", "task.rs", "os.rs", "tensor.rs", "planner.rs", "http.rs", "device.rs", "accel.rs", "adapter.rs"]
                .iter()
                .map(|f| std::fs::read_to_string(format!("{}/src/{f}", env!("CARGO_MANIFEST_DIR"))).unwrap())
                .collect();
        let abi = std::fs::read_to_string(format!("{}/../nova-llvm/src/runtime_abi.rs", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let mut missing = vec![];
        for line in abi.lines() {
            let l = line.trim();
            if let Some(rest) = l.strip_prefix("(\"nova_") {
                let name = format!("nova_{}", rest.split('"').next().unwrap());
                if !src.contains(&format!("fn {name}(")) {
                    missing.push(name);
                }
            }
        }
        assert!(missing.is_empty(), "runtime functions declared but not defined: {missing:?}");
    }
}
