//! External accelerator adapter (ABI v1, see `include/nova_accel_adapter.h`).
//! This is the GPUX integration point: a GPUX adapter library implementing
//! the contract can be loaded with NOVA_GPUX_LIB=/path/libgpux_nova.so.
//! No GPUX adapter is bundled (the GPUX source was not available).

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

#[repr(C)]
struct V1 {
    abi_version: u32,
    name: *const c_char,
    device_count: unsafe extern "C" fn() -> c_int,
    device_name: unsafe extern "C" fn(c_int) -> *const c_char,
    select_device: unsafe extern "C" fn(c_int) -> c_int,
    alloc: unsafe extern "C" fn(usize) -> *mut c_void,
    release: unsafe extern "C" fn(*mut c_void),
    upload: unsafe extern "C" fn(*mut c_void, *const f64, usize) -> c_int,
    download: unsafe extern "C" fn(*mut f64, *const c_void, usize) -> c_int,
    binop: unsafe extern "C" fn(c_int, usize, *const c_void, *const c_void, *mut c_void) -> c_int,
    scalar: unsafe extern "C" fn(c_int, usize, *const c_void, f64, c_int, *mut c_void) -> c_int,
    unary: unsafe extern "C" fn(c_int, usize, *const c_void, *mut c_void) -> c_int,
    reduce: unsafe extern "C" fn(c_int, usize, *const c_void, *mut f64) -> c_int,
    matmul: unsafe extern "C" fn(usize, usize, usize, *const c_void, *const c_void, *mut c_void) -> c_int,
    transpose: Option<unsafe extern "C" fn(usize, usize, *const c_void, *mut c_void) -> c_int>,
    last_error: unsafe extern "C" fn() -> *const c_char,
}

pub struct Adapter {
    v: &'static V1,
    pub name: String,
    pub path: String,
    pub devices: Vec<String>,
    lock: Mutex<()>,
}
unsafe impl Send for Adapter {}
unsafe impl Sync for Adapter {}

pub struct AdBuf {
    pub ptr: *mut c_void,
    pub len: usize,
}
unsafe impl Send for AdBuf {}
unsafe impl Sync for AdBuf {}

impl Drop for AdBuf {
    fn drop(&mut self) {
        if let Ok(a) = get() {
            let _g = a.lock.lock().unwrap_or_else(|e| e.into_inner());
            unsafe { (a.v.release)(self.ptr) };
        }
    }
}

impl Adapter {
    fn r(&self, code: c_int, what: &str) -> Result<(), String> {
        if code == 0 {
            return Ok(());
        }
        let e = unsafe { (self.v.last_error)() };
        let msg = if e.is_null() { format!("code {code}") } else { unsafe { CStr::from_ptr(e) }.to_string_lossy().to_string() };
        Err(format!("{} adapter: {what} failed: {msg}", self.name))
    }
    fn g(&self) -> std::sync::MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub fn alloc(&self, n: usize) -> Result<AdBuf, String> {
        let _g = self.g();
        let p = unsafe { (self.v.alloc)(n.max(1)) };
        if p.is_null() {
            return Err(format!("{} adapter: allocation of {n} elements failed", self.name));
        }
        Ok(AdBuf { ptr: p, len: n })
    }
    pub fn upload(&self, host: &[f64]) -> Result<AdBuf, String> {
        let b = self.alloc(host.len())?;
        let _g = self.g();
        self.r(unsafe { (self.v.upload)(b.ptr, host.as_ptr(), host.len()) }, "upload")?;
        Ok(b)
    }
    pub fn download(&self, b: &AdBuf, host: &mut [f64]) -> Result<(), String> {
        let _g = self.g();
        self.r(unsafe { (self.v.download)(host.as_mut_ptr(), b.ptr, host.len().min(b.len)) }, "download")
    }
    pub fn binop(&self, op: i32, n: usize, a: &AdBuf, b: &AdBuf, o: &AdBuf) -> Result<(), String> {
        let _g = self.g();
        self.r(unsafe { (self.v.binop)(op, n, a.ptr, b.ptr, o.ptr) }, "binop")
    }
    pub fn scalar(&self, op: i32, n: usize, a: &AdBuf, s: f64, rev: bool, o: &AdBuf) -> Result<(), String> {
        let _g = self.g();
        self.r(unsafe { (self.v.scalar)(op, n, a.ptr, s, rev as c_int, o.ptr) }, "scalar")
    }
    pub fn unary(&self, code: i32, n: usize, a: &AdBuf, o: &AdBuf) -> Result<(), String> {
        let _g = self.g();
        self.r(unsafe { (self.v.unary)(code, n, a.ptr, o.ptr) }, "unary")
    }
    pub fn reduce(&self, code: i32, n: usize, a: &AdBuf) -> Result<f64, String> {
        let _g = self.g();
        let mut out = 0.0;
        self.r(unsafe { (self.v.reduce)(code, n, a.ptr, &mut out) }, "reduce")?;
        Ok(out)
    }
    pub fn matmul(&self, m: usize, k: usize, n: usize, a: &AdBuf, b: &AdBuf, c: &AdBuf) -> Result<(), String> {
        let _g = self.g();
        self.r(unsafe { (self.v.matmul)(m, k, n, a.ptr, b.ptr, c.ptr) }, "matmul")
    }
    pub fn has_transpose(&self) -> bool {
        self.v.transpose.is_some()
    }
    pub fn transpose(&self, rows: usize, cols: usize, a: &AdBuf, o: &AdBuf) -> Result<(), String> {
        let _g = self.g();
        let f = self.v.transpose.ok_or("transpose not provided")?;
        self.r(unsafe { f(rows, cols, a.ptr, o.ptr) }, "transpose")
    }
}

unsafe fn load() -> Result<Adapter, String> {
    let path = std::env::var("NOVA_GPUX_LIB").unwrap_or_else(|_| "libgpux_nova.so".into());
    let c = CString::new(path.clone()).map_err(|e| e.to_string())?;
    let h = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
    if h.is_null() {
        let e = libc::dlerror();
        let why = if e.is_null() { String::new() } else { CStr::from_ptr(e).to_string_lossy().to_string() };
        return Err(format!(
            "GPUX adapter not found ({why}). No GPUX adapter is bundled with NovaJS: the GPUX source was not available when this integration was written. Build an adapter implementing include/nova_accel_adapter.h and set NOVA_GPUX_LIB"
        ));
    }
    let sym = CString::new("nova_accel_adapter_v1").unwrap();
    let f = libc::dlsym(h, sym.as_ptr());
    if f.is_null() {
        return Err(format!("{path} does not export nova_accel_adapter_v1"));
    }
    let f: unsafe extern "C" fn() -> *const V1 = std::mem::transmute(f);
    let v = f();
    if v.is_null() {
        return Err(format!("{path}: nova_accel_adapter_v1() returned NULL (adapter failed to initialise)"));
    }
    let v: &'static V1 = &*v;
    if v.abi_version != 1 {
        return Err(format!("{path}: adapter ABI version {} is not supported (expected 1)", v.abi_version));
    }
    let name = if v.name.is_null() { "unnamed".to_string() } else { CStr::from_ptr(v.name).to_string_lossy().to_string() };
    let count = (v.device_count)();
    if count <= 0 {
        return Err(format!("adapter `{name}` reports no devices"));
    }
    let devices = (0..count)
        .map(|i| {
            let p = (v.device_name)(i);
            if p.is_null() {
                format!("device {i}")
            } else {
                CStr::from_ptr(p).to_string_lossy().to_string()
            }
        })
        .collect();
    let dev = std::env::var("NOVA_GPUX_DEVICE").ok().and_then(|d| d.parse().ok()).unwrap_or(0);
    if (v.select_device)(dev) != 0 {
        return Err(format!("adapter `{name}`: cannot select device {dev}"));
    }
    Ok(Adapter { v, name, path, devices, lock: Mutex::new(()) })
}

static ADAPTER: OnceLock<Result<Adapter, String>> = OnceLock::new();

pub fn get() -> Result<&'static Adapter, &'static str> {
    ADAPTER.get_or_init(|| unsafe { load() }).as_ref().map_err(|e| e.as_str())
}

pub fn describe() -> String {
    match get() {
        Ok(a) => format!("external adapter `{}` ({}): {} device{} — {}", a.name, a.path, a.devices.len(), if a.devices.len() == 1 { "" } else { "s" }, a.devices.join(", ")),
        Err(e) => format!("GPUX unavailable: {e}"),
    }
}
