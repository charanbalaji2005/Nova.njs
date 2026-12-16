//! CUDA backend (Cargo feature `cuda`, on by default).
//!
//! No CUDA toolkit is needed to build NovaJS: the driver (`libcuda.so.1`),
//! cuBLAS (`libcublas.so.*`) and NVRTC (`libnvrtc.so.*`) are loaded at run time
//! with `dlopen`. When they are missing, `available()` is false, `accelerate`
//! (auto) stays on the CPU, and explicit CUDA requests fail with the reason.
//!
//! Kernels: `kernels/nova_kernels.ptx` (generated from `nova_kernels.cu` by
//! clang's NVPTX backend, sm_75 PTX JIT-compiled by the driver for newer GPUs).
//! If the driver rejects it, or `NOVA_CUDA_NVRTC=1`, the same source is
//! compiled with NVRTC for the device's exact compute capability.
//! Matrix multiplication uses cuBLAS `dgemm` when available, else a tiled kernel.
//!
//! Status: this module has NOT been executed on NVIDIA hardware by the
//! NovaJS authors (the development machine had no GPU). Kernel logic is
//! tested on a CPU emulation of the thread model (tests/cuda); everything
//! that talks to the driver is untested. See docs/STATUS.md.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::sync::{Mutex, OnceLock};

type CUresult = c_int;
type CUdevice = c_int;
type CUcontext = *mut c_void;
type CUmodule = *mut c_void;
type CUfunction = *mut c_void;
pub type CUdeviceptr = u64;

const PTX: &str = include_str!("../kernels/nova_kernels.ptx");
const CU_SOURCE: &str = include_str!("../kernels/nova_kernels.cu");

struct Driver {
    cu_init: unsafe extern "C" fn(c_uint) -> CUresult,
    cu_driver_get_version: unsafe extern "C" fn(*mut c_int) -> CUresult,
    cu_device_get_count: unsafe extern "C" fn(*mut c_int) -> CUresult,
    cu_device_get: unsafe extern "C" fn(*mut CUdevice, c_int) -> CUresult,
    cu_device_get_name: unsafe extern "C" fn(*mut c_char, c_int, CUdevice) -> CUresult,
    cu_device_total_mem: unsafe extern "C" fn(*mut usize, CUdevice) -> CUresult,
    cu_device_get_attribute: unsafe extern "C" fn(*mut c_int, c_int, CUdevice) -> CUresult,
    cu_primary_ctx_retain: unsafe extern "C" fn(*mut CUcontext, CUdevice) -> CUresult,
    cu_ctx_set_current: unsafe extern "C" fn(CUcontext) -> CUresult,
    cu_ctx_synchronize: unsafe extern "C" fn() -> CUresult,
    cu_module_load_data: unsafe extern "C" fn(*mut CUmodule, *const c_void) -> CUresult,
    cu_module_get_function: unsafe extern "C" fn(*mut CUfunction, CUmodule, *const c_char) -> CUresult,
    cu_mem_alloc: unsafe extern "C" fn(*mut CUdeviceptr, usize) -> CUresult,
    cu_mem_free: unsafe extern "C" fn(CUdeviceptr) -> CUresult,
    cu_memcpy_htod: unsafe extern "C" fn(CUdeviceptr, *const c_void, usize) -> CUresult,
    cu_memcpy_dtoh: unsafe extern "C" fn(*mut c_void, CUdeviceptr, usize) -> CUresult,
    cu_launch_kernel: unsafe extern "C" fn(CUfunction, c_uint, c_uint, c_uint, c_uint, c_uint, c_uint, c_uint, *mut c_void, *mut *mut c_void, *mut *mut c_void) -> CUresult,
    cu_get_error_string: unsafe extern "C" fn(CUresult, *mut *const c_char) -> CUresult,
}

struct Blas {
    handle: *mut c_void,
    dgemm: unsafe extern "C" fn(*mut c_void, c_int, c_int, c_int, c_int, c_int, *const f64, CUdeviceptr, c_int, CUdeviceptr, c_int, *const f64, CUdeviceptr, c_int) -> c_int,
}

pub struct DeviceInfo {
    pub index: i32,
    pub name: String,
    pub memory: usize,
    pub cc: (i32, i32),
    pub sms: i32,
}

pub struct Cuda {
    d: Driver,
    ctx: CUcontext,
    k_binop: CUfunction,
    k_scalar: CUfunction,
    k_unary: CUfunction,
    k_reduce: CUfunction,
    k_matmul: CUfunction,
    k_transpose: CUfunction,
    blas: Option<Blas>,
    pub devices: Vec<DeviceInfo>,
    pub driver_version: i32,
    pub kernel_source: &'static str,
    lock: Mutex<()>,
}

// The context and function handles are process-wide driver objects; all use
// is serialised through `lock` and the context is made current per call.
unsafe impl Send for Cuda {}
unsafe impl Sync for Cuda {}

unsafe fn open(names: &[&str]) -> Option<*mut c_void> {
    for n in names {
        let c = CString::new(*n).unwrap();
        let h = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if !h.is_null() {
            return Some(h);
        }
    }
    None
}

unsafe fn sym<T>(h: *mut c_void, name: &str) -> Result<T, String> {
    let c = CString::new(name).unwrap();
    let p = libc::dlsym(h, c.as_ptr());
    if p.is_null() {
        return Err(format!("symbol `{name}` not found in the CUDA library"));
    }
    Ok(std::mem::transmute_copy(&p))
}

impl Cuda {
    fn err(&self, r: CUresult, what: &str) -> String {
        let mut s: *const c_char = std::ptr::null();
        unsafe { (self.d.cu_get_error_string)(r, &mut s) };
        let msg = if s.is_null() { format!("error {r}") } else { unsafe { CStr::from_ptr(s) }.to_string_lossy().to_string() };
        format!("CUDA {what} failed: {msg}")
    }
    fn check(&self, r: CUresult, what: &str) -> Result<(), String> {
        if r == 0 {
            Ok(())
        } else {
            Err(self.err(r, what))
        }
    }

    unsafe fn load() -> Result<Cuda, String> {
        if std::env::var("NOVA_CUDA").is_ok_and(|v| v == "0" || v == "off") {
            return Err("disabled by NOVA_CUDA=0".into());
        }
        let h = open(&["libcuda.so.1", "libcuda.so", "/usr/lib/wsl/lib/libcuda.so.1"]).ok_or("NVIDIA driver library libcuda.so.1 not found (no NVIDIA GPU driver installed)")?;
        let d = Driver {
            cu_init: sym(h, "cuInit")?,
            cu_driver_get_version: sym(h, "cuDriverGetVersion")?,
            cu_device_get_count: sym(h, "cuDeviceGetCount")?,
            cu_device_get: sym(h, "cuDeviceGet")?,
            cu_device_get_name: sym(h, "cuDeviceGetName")?,
            cu_device_total_mem: sym(h, "cuDeviceTotalMem_v2")?,
            cu_device_get_attribute: sym(h, "cuDeviceGetAttribute")?,
            cu_primary_ctx_retain: sym(h, "cuDevicePrimaryCtxRetain")?,
            cu_ctx_set_current: sym(h, "cuCtxSetCurrent")?,
            cu_ctx_synchronize: sym(h, "cuCtxSynchronize")?,
            cu_module_load_data: sym(h, "cuModuleLoadData")?,
            cu_module_get_function: sym(h, "cuModuleGetFunction")?,
            cu_mem_alloc: sym(h, "cuMemAlloc_v2")?,
            cu_mem_free: sym(h, "cuMemFree_v2")?,
            cu_memcpy_htod: sym(h, "cuMemcpyHtoD_v2")?,
            cu_memcpy_dtoh: sym(h, "cuMemcpyDtoH_v2")?,
            cu_launch_kernel: sym(h, "cuLaunchKernel")?,
            cu_get_error_string: sym(h, "cuGetErrorString")?,
        };
        let r = (d.cu_init)(0);
        if r != 0 {
            return Err(format!("cuInit failed with code {r} (driver installed but no usable GPU?)"));
        }
        let mut ver = 0;
        (d.cu_driver_get_version)(&mut ver);
        let mut count = 0;
        (d.cu_device_get_count)(&mut count);
        if count == 0 {
            return Err("the NVIDIA driver reports no CUDA devices".into());
        }
        let mut devices = vec![];
        for i in 0..count {
            let mut dev = 0;
            (d.cu_device_get)(&mut dev, i);
            let mut name = [0 as c_char; 256];
            (d.cu_device_get_name)(name.as_mut_ptr(), 256, dev);
            let mut mem = 0usize;
            (d.cu_device_total_mem)(&mut mem, dev);
            let (mut ma, mut mi, mut sms) = (0, 0, 0);
            (d.cu_device_get_attribute)(&mut ma, 75, dev); // COMPUTE_CAPABILITY_MAJOR
            (d.cu_device_get_attribute)(&mut mi, 76, dev); // COMPUTE_CAPABILITY_MINOR
            (d.cu_device_get_attribute)(&mut sms, 16, dev); // MULTIPROCESSOR_COUNT
            devices.push(DeviceInfo { index: i, name: CStr::from_ptr(name.as_ptr()).to_string_lossy().to_string(), memory: mem, cc: (ma, mi), sms });
        }
        let ordinal = std::env::var("NOVA_CUDA_DEVICE").ok().and_then(|v| v.parse().ok()).unwrap_or(0).clamp(0, count - 1);
        let mut dev = 0;
        (d.cu_device_get)(&mut dev, ordinal);
        let mut ctx: CUcontext = std::ptr::null_mut();
        let r = (d.cu_primary_ctx_retain)(&mut ctx, dev);
        if r != 0 {
            return Err(format!("cuDevicePrimaryCtxRetain failed with code {r}"));
        }
        (d.cu_ctx_set_current)(ctx);
        let mut c = Cuda {
            d,
            ctx,
            k_binop: std::ptr::null_mut(),
            k_scalar: std::ptr::null_mut(),
            k_unary: std::ptr::null_mut(),
            k_reduce: std::ptr::null_mut(),
            k_matmul: std::ptr::null_mut(),
            k_transpose: std::ptr::null_mut(),
            blas: None,
            devices,
            driver_version: ver,
            kernel_source: "embedded PTX (clang NVPTX, sm_75)",
            lock: Mutex::new(()),
        };
        // kernels: embedded PTX, or NVRTC for this exact architecture
        let force_nvrtc = std::env::var("NOVA_CUDA_NVRTC").is_ok_and(|v| v == "1");
        let mut module: CUmodule = std::ptr::null_mut();
        let ptx_err = if force_nvrtc {
            Some("NOVA_CUDA_NVRTC=1".to_string())
        } else {
            let ptx = CString::new(PTX).unwrap();
            let r = (c.d.cu_module_load_data)(&mut module, ptx.as_ptr() as *const c_void);
            if r == 0 {
                None
            } else {
                Some(c.err(r, "loading the embedded PTX"))
            }
        };
        if let Some(why) = ptx_err {
            let cc = c.devices[ordinal as usize].cc;
            let ptx = nvrtc_compile(CU_SOURCE, cc).map_err(|e| format!("{why}; NVRTC fallback failed: {e}"))?;
            let ptx = CString::new(ptx).map_err(|e| e.to_string())?;
            let r = (c.d.cu_module_load_data)(&mut module, ptx.as_ptr() as *const c_void);
            c.check(r, "loading NVRTC-compiled kernels")?;
            c.kernel_source = "NVRTC (compiled at run time for this GPU)";
        }
        let get = |c: &Cuda, n: &str| -> Result<CUfunction, String> {
            let mut f: CUfunction = std::ptr::null_mut();
            let cn = CString::new(n).unwrap();
            c.check((c.d.cu_module_get_function)(&mut f, module, cn.as_ptr()), &format!("cuModuleGetFunction({n})"))?;
            Ok(f)
        };
        c.k_binop = get(&c, "nova_ew_binop")?;
        c.k_scalar = get(&c, "nova_ew_scalar")?;
        c.k_unary = get(&c, "nova_unary")?;
        c.k_reduce = get(&c, "nova_reduce_partial")?;
        c.k_matmul = get(&c, "nova_matmul_tiled")?;
        c.k_transpose = get(&c, "nova_transpose")?;
        if std::env::var("NOVA_CUBLAS").map(|v| v != "0").unwrap_or(true) {
            c.blas = load_cublas();
        }
        Ok(c)
    }

    pub fn has_cublas(&self) -> bool {
        self.blas.is_some()
    }

    fn enter(&self) -> std::sync::MutexGuard<'_, ()> {
        let g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { (self.d.cu_ctx_set_current)(self.ctx) };
        g
    }

    pub fn alloc(&self, n: usize) -> Result<DevBuf, String> {
        let _g = self.enter();
        let mut p: CUdeviceptr = 0;
        self.check(unsafe { (self.d.cu_mem_alloc)(&mut p, (n.max(1)) * 8) }, "cuMemAlloc (out of GPU memory?)")?;
        Ok(DevBuf { ptr: p, len: n })
    }
    pub fn upload(&self, host: &[f64]) -> Result<DevBuf, String> {
        let b = self.alloc(host.len())?;
        let _g = self.enter();
        self.check(unsafe { (self.d.cu_memcpy_htod)(b.ptr, host.as_ptr() as *const c_void, host.len() * 8) }, "cuMemcpyHtoD")?;
        Ok(b)
    }
    pub fn download(&self, b: &DevBuf, host: &mut [f64]) -> Result<(), String> {
        let _g = self.enter();
        let n = host.len().min(b.len);
        self.check(unsafe { (self.d.cu_memcpy_dtoh)(host.as_mut_ptr() as *mut c_void, b.ptr, n * 8) }, "cuMemcpyDtoH")
    }
    fn free(&self, p: CUdeviceptr) {
        let _g = self.enter();
        unsafe { (self.d.cu_mem_free)(p) };
    }

    fn launch(&self, f: CUfunction, grid: (u32, u32), block: (u32, u32), params: &mut [*mut c_void]) -> Result<(), String> {
        let _g = self.enter();
        let r = unsafe { (self.d.cu_launch_kernel)(f, grid.0, grid.1, 1, block.0, block.1, 1, 0, std::ptr::null_mut(), params.as_mut_ptr(), std::ptr::null_mut()) };
        self.check(r, "cuLaunchKernel")?;
        self.check(unsafe { (self.d.cu_ctx_synchronize)() }, "kernel execution")
    }

    fn grid1(n: usize) -> u32 {
        n.div_ceil(256).clamp(1, 4096) as u32
    }

    pub fn binop(&self, op: i32, n: usize, a: &DevBuf, b: &DevBuf, out: &DevBuf) -> Result<(), String> {
        let (mut op, mut n64, mut pa, mut pb, mut po) = (op, n as i64, a.ptr, b.ptr, out.ptr);
        let mut p: [*mut c_void; 5] = [&mut op as *mut _ as _, &mut n64 as *mut _ as _, &mut pa as *mut _ as _, &mut pb as *mut _ as _, &mut po as *mut _ as _];
        self.launch(self.k_binop, (Self::grid1(n), 1), (256, 1), &mut p)
    }
    pub fn scalar(&self, op: i32, n: usize, a: &DevBuf, s: f64, rev: bool, out: &DevBuf) -> Result<(), String> {
        let (mut op, mut n64, mut pa, mut s, mut rev, mut po) = (op, n as i64, a.ptr, s, rev as i32, out.ptr);
        let mut p: [*mut c_void; 6] =
            [&mut op as *mut _ as _, &mut n64 as *mut _ as _, &mut pa as *mut _ as _, &mut s as *mut _ as _, &mut rev as *mut _ as _, &mut po as *mut _ as _];
        self.launch(self.k_scalar, (Self::grid1(n), 1), (256, 1), &mut p)
    }
    /// code: 0 relu, 1 sqrt, 2 abs
    pub fn unary(&self, code: i32, n: usize, a: &DevBuf, out: &DevBuf) -> Result<(), String> {
        let (mut code, mut n64, mut pa, mut po) = (code, n as i64, a.ptr, out.ptr);
        let mut p: [*mut c_void; 4] = [&mut code as *mut _ as _, &mut n64 as *mut _ as _, &mut pa as *mut _ as _, &mut po as *mut _ as _];
        self.launch(self.k_unary, (Self::grid1(n), 1), (256, 1), &mut p)
    }
    /// code: 0 sum, 1 max, 2 min (n >= 1)
    pub fn reduce(&self, code: i32, n: usize, a: &DevBuf) -> Result<f64, String> {
        let g = Self::grid1(n);
        let part = self.alloc(g as usize)?;
        let (mut code, mut n64, mut pa, mut pp) = (code, n as i64, a.ptr, part.ptr);
        let mut p: [*mut c_void; 4] = [&mut code as *mut _ as _, &mut n64 as *mut _ as _, &mut pa as *mut _ as _, &mut pp as *mut _ as _];
        self.launch(self.k_reduce, (g, 1), (256, 1), &mut p)?;
        let mut host = vec![0.0; g as usize];
        self.download(&part, &mut host)?;
        Ok(host[1..].iter().fold(host[0], |r, &x| match code {
            0 => r + x,
            1 => r.max(x),
            _ => r.min(x),
        }))
    }
    /// row-major C[m,n] = A[m,k] @ B[k,n]
    pub fn matmul(&self, m: usize, k: usize, n: usize, a: &DevBuf, b: &DevBuf, c: &DevBuf) -> Result<&'static str, String> {
        if let Some(bl) = &self.blas {
            if m < i32::MAX as usize && k < i32::MAX as usize && n < i32::MAX as usize {
                let _g = self.enter();
                // row-major C = A B  <=>  column-major C^T = B^T A^T
                let (one, zero) = (1.0f64, 0.0f64);
                let r = unsafe { (bl.dgemm)(bl.handle, 0, 0, n as c_int, m as c_int, k as c_int, &one, b.ptr, n as c_int, a.ptr, k as c_int, &zero, c.ptr, n as c_int) };
                if r != 0 {
                    return Err(format!("cublasDgemm failed with status {r}"));
                }
                self.check(unsafe { (self.d.cu_ctx_synchronize)() }, "cuBLAS dgemm")?;
                return Ok("cuBLAS dgemm");
            }
        }
        let (mut m64, mut k64, mut n64, mut pa, mut pb, mut pc) = (m as i64, k as i64, n as i64, a.ptr, b.ptr, c.ptr);
        let mut p: [*mut c_void; 6] =
            [&mut m64 as *mut _ as _, &mut k64 as *mut _ as _, &mut n64 as *mut _ as _, &mut pa as *mut _ as _, &mut pb as *mut _ as _, &mut pc as *mut _ as _];
        self.launch(self.k_matmul, (n.div_ceil(16) as u32, m.div_ceil(16) as u32), (16, 16), &mut p)?;
        Ok("NovaJS tiled kernel")
    }
    pub fn transpose(&self, rows: usize, cols: usize, a: &DevBuf, out: &DevBuf) -> Result<(), String> {
        let (mut r, mut c, mut pa, mut po) = (rows as i64, cols as i64, a.ptr, out.ptr);
        let mut p: [*mut c_void; 4] = [&mut r as *mut _ as _, &mut c as *mut _ as _, &mut pa as *mut _ as _, &mut po as *mut _ as _];
        self.launch(self.k_transpose, (cols.div_ceil(16) as u32, rows.div_ceil(16) as u32), (16, 16), &mut p)
    }
}

fn load_cublas() -> Option<Blas> {
    unsafe {
        let h = open(&["libcublas.so.12", "libcublas.so.11", "libcublas.so"])?;
        let create: unsafe extern "C" fn(*mut *mut c_void) -> c_int = sym(h, "cublasCreate_v2").ok()?;
        let dgemm = sym(h, "cublasDgemm_v2").ok()?;
        let mut handle = std::ptr::null_mut();
        if create(&mut handle) != 0 {
            return None;
        }
        Some(Blas { handle, dgemm })
    }
}

/// Compile CUDA C source to PTX with NVRTC for compute capability `cc`.
pub fn nvrtc_compile(src: &str, cc: (i32, i32)) -> Result<String, String> {
    unsafe {
        let h = open(&["libnvrtc.so.12", "libnvrtc.so.11.2", "libnvrtc.so"]).ok_or("libnvrtc.so not found (install the CUDA runtime compiler, or the cuda-nvrtc package)")?;
        type Prog = *mut c_void;
        let create: unsafe extern "C" fn(*mut Prog, *const c_char, *const c_char, c_int, *const *const c_char, *const *const c_char) -> c_int = sym(h, "nvrtcCreateProgram")?;
        let compile: unsafe extern "C" fn(Prog, c_int, *const *const c_char) -> c_int = sym(h, "nvrtcCompileProgram")?;
        let ptx_size: unsafe extern "C" fn(Prog, *mut usize) -> c_int = sym(h, "nvrtcGetPTXSize")?;
        let get_ptx: unsafe extern "C" fn(Prog, *mut c_char) -> c_int = sym(h, "nvrtcGetPTX")?;
        let log_size: unsafe extern "C" fn(Prog, *mut usize) -> c_int = sym(h, "nvrtcGetProgramLogSize")?;
        let get_log: unsafe extern "C" fn(Prog, *mut c_char) -> c_int = sym(h, "nvrtcGetProgramLog")?;
        let destroy: unsafe extern "C" fn(*mut Prog) -> c_int = sym(h, "nvrtcDestroyProgram")?;
        let csrc = CString::new(src).unwrap();
        let name = CString::new("nova_kernels.cu").unwrap();
        let mut prog: Prog = std::ptr::null_mut();
        if create(&mut prog, csrc.as_ptr(), name.as_ptr(), 0, std::ptr::null(), std::ptr::null()) != 0 {
            return Err("nvrtcCreateProgram failed".into());
        }
        let arch = CString::new(format!("--gpu-architecture=compute_{}{}", cc.0, cc.1)).unwrap();
        let opts = [arch.as_ptr()];
        let r = compile(prog, 1, opts.as_ptr());
        if r != 0 {
            let mut n = 0;
            log_size(prog, &mut n);
            let mut log = vec![0 as c_char; n.max(1)];
            get_log(prog, log.as_mut_ptr());
            destroy(&mut prog);
            return Err(format!("NVRTC compilation failed: {}", CStr::from_ptr(log.as_ptr()).to_string_lossy()));
        }
        let mut n = 0;
        ptx_size(prog, &mut n);
        let mut buf = vec![0 as c_char; n.max(1)];
        get_ptx(prog, buf.as_mut_ptr());
        destroy(&mut prog);
        Ok(CStr::from_ptr(buf.as_ptr()).to_string_lossy().to_string())
    }
}

/// A float64 buffer in GPU memory, freed on drop.
pub struct DevBuf {
    pub ptr: CUdeviceptr,
    pub len: usize,
}

impl Drop for DevBuf {
    fn drop(&mut self) {
        if let Ok(c) = get() {
            c.free(self.ptr);
        }
    }
}

static CUDA: OnceLock<Result<Cuda, String>> = OnceLock::new();

/// The CUDA backend, initialised on first use.
pub fn get() -> Result<&'static Cuda, &'static str> {
    CUDA.get_or_init(|| unsafe { Cuda::load() }).as_ref().map_err(|e| e.as_str())
}

pub fn available() -> bool {
    get().is_ok()
}

pub fn describe() -> String {
    match get() {
        Ok(c) => {
            let d = &c.devices[0];
            format!(
                "CUDA: {} device{} — {} (sm_{}{}, {} SMs, {:.1} GiB), driver {}.{}, kernels: {}, matmul: {}",
                c.devices.len(),
                if c.devices.len() == 1 { "" } else { "s" },
                d.name,
                d.cc.0,
                d.cc.1,
                d.sms,
                d.memory as f64 / (1u64 << 30) as f64,
                c.driver_version / 1000,
                (c.driver_version % 1000) / 10,
                c.kernel_source,
                if c.has_cublas() { "cuBLAS" } else { "tiled kernel (cuBLAS not found)" }
            )
        }
        Err(e) => format!("CUDA unavailable: {e}"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ptx_embedded_and_self_contained() {
        assert!(super::PTX.contains(".visible .entry nova_ew_binop"));
        assert!(super::PTX.contains(".visible .entry nova_matmul_tiled"));
        // no calls to external device functions (libdevice is not linked)
        assert!(!super::PTX.contains("call.uni"), "PTX must not call external functions");
    }

    #[test]
    fn unavailable_is_reported_not_faked() {
        // On machines without an NVIDIA driver this must be an error with a reason.
        if let Err(e) = super::get() {
            assert!(!e.is_empty());
            assert!(super::describe().starts_with("CUDA unavailable"));
        }
    }
}
