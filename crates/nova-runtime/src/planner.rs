//! Adaptive execution planner for `accelerate { ... }`.
//!
//! Decision procedure (deterministic):
//! 1. Requested mode: `cpu`, `simd`, `parallel` and `gpu` are honoured as
//!    given (an explicit `gpu` request fails clearly when no GPU backend
//!    is available). `auto` goes through the cost model.
//! 2. Cost model: per-backend estimated time from a one-off calibration of
//!    this machine (elementwise throughput, matmul FLOP rates, parallel
//!    dispatch overhead), cached on disk per CPU model.
//! 3. History: measured times of earlier decisions (same op, same work-size
//!    bucket, same backend) replace the model estimate once two or more
//!    samples exist, and are persisted, so later runs learn from earlier ones.
//! 4. The cheapest estimated backend wins; ties go to the simpler backend.
//!
//! Devices (CUDA, external adapter/GPUX) are candidates when available. Their
//! estimate is launch overhead + host<->device transfer of operands that are
//! not already resident on the device + compute at the calibrated device
//! rate. Tensors moved with `t.to(device.cuda(0))` stay resident, so chains of
//! operations on them avoid the transfer term. Devices are calibrated once
//! per process, on first consideration, and only for operations of at least
//! 2^16 units (smaller ones never amortise a device launch).
//!
//! Every decision is recorded; set NOVA_EXPLAIN_ACCEL=1 (what
//! `nova run --explain-plan` / `--explain-acceleration` does) to print a
//! report at exit.

use crate::accel::{self, DevCal, Kind};
use crate::kernels;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

pub const AUTO: u32 = 0;
pub const CPU: u32 = 1;
pub const SIMD: u32 = 2;
pub const PARALLEL: u32 = 3;
pub const GPU: u32 = 4;
pub const CUDA: u32 = 5;
pub const GPUX: u32 = 6;
/// internal: outside `accelerate`, operands resident on a device
const RESIDENT: u32 = 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Backend {
    Seq,
    Simd,
    Parallel,
    Cuda,
    Gpux,
}

impl Backend {
    pub fn name(self) -> &'static str {
        match self {
            Backend::Seq => "cpu",
            Backend::Simd => "simd",
            Backend::Parallel => "parallel",
            Backend::Cuda => "cuda",
            Backend::Gpux => "gpux",
        }
    }
    pub fn device(self) -> Option<Kind> {
        match self {
            Backend::Cuda => Some(Kind::Cuda),
            Backend::Gpux => Some(Kind::Gpux),
            _ => None,
        }
    }
    fn of(k: Kind) -> Backend {
        match k {
            Kind::Cuda => Backend::Cuda,
            Kind::Gpux => Backend::Gpux,
        }
    }
    fn from_name(s: &str) -> Option<Backend> {
        Some(match s {
            "cpu" => Backend::Seq,
            "simd" => Backend::Simd,
            "parallel" => Backend::Parallel,
            "cuda" => Backend::Cuda,
            "gpux" => Backend::Gpux,
            _ => return None,
        })
    }
}

fn mode_name(m: u32) -> &'static str {
    match m {
        AUTO => "auto",
        CPU => "cpu",
        SIMD => "simd",
        PARALLEL => "parallel",
        GPU => "gpu",
        CUDA => "cuda",
        GPUX => "gpux",
        RESIDENT => "data",
        _ => "none",
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Work {
    Elementwise(usize),
    Reduce(usize),
    MatMul(usize, usize, usize),
    /// closure map: n elements, measured ns per element (from sampling)
    Map(usize, f64),
    /// transcendental elementwise (exp, tanh, ...), scalar libm per element
    Unary(usize),
}

impl Work {
    #[allow(dead_code)]
    fn kind(&self) -> &'static str {
        match self {
            Work::Elementwise(_) => "elementwise",
            Work::Reduce(_) => "reduce",
            Work::MatMul(..) => "matmul",
            Work::Map(..) => "map",
            Work::Unary(_) => "unary",
        }
    }
    fn units(&self) -> f64 {
        match *self {
            Work::Elementwise(n) | Work::Reduce(n) | Work::Unary(n) | Work::Map(n, _) => n as f64,
            Work::MatMul(m, k, n) => 2.0 * m as f64 * k as f64 * n as f64,
        }
    }
    fn bucket(&self) -> u32 {
        (self.units().max(1.0)).log2().floor() as u32
    }
    fn bytes(&self) -> f64 {
        match *self {
            Work::Elementwise(n) => 24.0 * n as f64,
            Work::Reduce(n) | Work::Unary(n) | Work::Map(n, _) => 16.0 * n as f64,
            Work::MatMul(m, k, n) => 8.0 * (m * k + k * n + m * n) as f64,
        }
    }
}

// ------------------------------------------------------------- hardware

#[derive(Clone, Debug)]
pub struct Hardware {
    pub cores: usize,
    pub avx2: bool,
    pub avx512: bool,
    pub cpu_model: String,
    pub gpu_present: bool,
    pub gpu_desc: String,
}

pub fn hardware() -> &'static Hardware {
    static HW: OnceLock<Hardware> = OnceLock::new();
    HW.get_or_init(|| {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
        let cpu_model = std::fs::read_to_string("/proc/cpuinfo")
            .ok()
            .and_then(|s| s.lines().find(|l| l.starts_with("model name")).map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string()))
            .unwrap_or_else(|| std::env::consts::ARCH.to_string());
        #[cfg(target_arch = "x86_64")]
        let avx512 = std::is_x86_feature_detected!("avx512f");
        #[cfg(not(target_arch = "x86_64"))]
        let avx512 = false;
        let (gpu_present, gpu_desc) = detect_gpu();
        Hardware { cores, avx2: kernels::has_avx2(), avx512, cpu_model, gpu_present, gpu_desc }
    })
}

/// Cheap GPU presence check (no driver initialisation): the planner only
/// initialises a device when an operation could profit from it.
fn detect_gpu() -> (bool, String) {
    let driver = std::fs::read_to_string("/proc/driver/nvidia/version").ok();
    let wsl_lib = std::path::Path::new("/usr/lib/wsl/lib/libcuda.so.1").exists() || std::path::Path::new("/usr/lib/wsl/lib/libcuda.so").exists();
    let cuda_built = cfg!(feature = "cuda");
    match (driver, wsl_lib, cuda_built) {
        (_, _, false) => (false, "CUDA backend not built (runtime compiled without the `cuda` feature)".into()),
        (Some(v), _, true) => {
            (true, format!("NVIDIA driver {}", v.lines().next().unwrap_or("").split_whitespace().find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit())).unwrap_or("?")))
        }
        (None, true, true) => (true, "NVIDIA driver (WSL)".into()),
        _ => (false, "no NVIDIA driver found".into()),
    }
}

/// Initialised, calibrated devices (None = unusable, with the reason).
fn device_cal(k: Kind) -> Result<DevCal, String> {
    static CAL: Mutex<Vec<(Kind, Result<DevCal, String>)>> = Mutex::new(Vec::new());
    if let Some((_, r)) = CAL.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(x, _)| *x == k) {
        return r.clone();
    }
    let r = match accel::status(k) {
        Err(e) => Err(e.to_string()),
        Ok(()) => {
            let _nogc = crate::gc::NoGc::new();
            accel::calibrate(k)
        }
    };
    CAL.lock().unwrap_or_else(|e| e.into_inner()).push((k, r.clone()));
    r
}

/// devices the auto planner may consider (without initialising anything)
fn auto_devices() -> Vec<Kind> {
    let mut v = vec![];
    if hardware().gpu_present && !std::env::var("NOVA_CUDA").is_ok_and(|v| v == "0" || v == "off") {
        v.push(Kind::Cuda);
    }
    if std::env::var("NOVA_GPUX_LIB").is_ok() {
        v.push(Kind::Gpux);
    }
    v
}

// ------------------------------------------------------------- calibration

#[derive(Clone, Debug)]
pub struct Calibration {
    pub ew_seq_ns: f64,
    pub ew_simd_ns: f64,
    pub ew_par_ns: f64,
    pub par_overhead_ns: f64,
    pub mm_seq_gflops: f64,
    pub mm_simd_gflops: f64,
    pub mm_par_gflops: f64,
    pub unary_ns: f64,
    pub red_seq_ns: f64,
    pub red_simd_ns: f64,
    pub red_par_ns: f64,
    pub from_cache: bool,
}

const CAL_VERSION: u32 = 5;

fn cache_dir() -> Option<std::path::PathBuf> {
    if let Ok(d) = std::env::var("NOVA_CACHE_DIR") {
        return Some(d.into());
    }
    let base = std::env::var("XDG_CACHE_HOME").ok().map(std::path::PathBuf::from).or_else(|| std::env::var("HOME").ok().map(|h| std::path::Path::new(&h).join(".cache")))?;
    Some(base.join("novajs"))
}

fn profile_path() -> Option<std::path::PathBuf> {
    let hw = hardware();
    let mut h: u64 = 1469598103934665603;
    for b in hw.cpu_model.bytes().chain(hw.cores.to_le_bytes()) {
        h = (h ^ b as u64).wrapping_mul(1099511628211);
    }
    Some(cache_dir()?.join(format!("planner-{h:016x}.txt")))
}

fn time_ns(mut f: impl FnMut()) -> f64 {
    // best of 3
    let mut best = f64::INFINITY;
    for _ in 0..3 {
        let t = Instant::now();
        f();
        best = best.min(t.elapsed().as_nanos() as f64);
    }
    best
}

fn measure() -> Calibration {
    let n = 1 << 18;
    let a: Vec<f64> = (0..n).map(|i| i as f64 * 0.5).collect();
    let b: Vec<f64> = (0..n).map(|i| 1.0 + i as f64).collect();
    // elementwise ops allocate a fresh output (as tensor ops do), so the
    // first-touch page-fault cost is part of what we measure
    let fresh = |f: &dyn Fn(&mut [f64])| {
        let mut o = vec![0.0; n];
        f(&mut o);
        // never recycled, like real tensor outputs (no GC yet)
        std::mem::forget(std::hint::black_box(o));
    };
    let ew_seq = time_ns(|| fresh(&|o| kernels::binop_seq(kernels::BinOp::Mul, &a, &b, o))) / n as f64;
    let ew_simd = time_ns(|| fresh(&|o| kernels::binop_simd(kernels::BinOp::Mul, &a, &b, o))) / n as f64;
    let ew_par_total = time_ns(|| fresh(&|o| kernels::binop_par(kernels::BinOp::Mul, &a, &b, o)));
    let mut o = vec![0.0; n];
    // parallel dispatch overhead: a tiny parallel region
    let small = &a[..64];
    let mut so = vec![0.0; 64];
    let overhead = time_ns(|| {
        use rayon::prelude::*;
        so.par_chunks_mut(8).for_each(|c| c.iter_mut().for_each(|x| *x += small[0]));
    });
    let ew_par = ((ew_par_total - overhead).max(0.0) / n as f64).max(ew_simd / hardware().cores as f64 * 0.5);
    let un = time_ns(|| {
        for (x, y) in o.iter_mut().zip(a.iter()).take(1 << 14) {
            *x = (y * 1e-5).exp();
        }
        std::hint::black_box(&o);
    }) / (1 << 14) as f64;
    let red_seq = time_ns(|| {
        std::hint::black_box(kernels::reduce_seq(kernels::Reduce::Sum, std::hint::black_box(&a)));
    }) / n as f64;
    let red_simd = time_ns(|| {
        std::hint::black_box(kernels::reduce_simd(kernels::Reduce::Sum, std::hint::black_box(&a)));
    }) / n as f64;
    let red_par = (time_ns(|| {
        std::hint::black_box(kernels::reduce_par(kernels::Reduce::Sum, std::hint::black_box(&a)));
    }) - overhead)
        .max(0.0)
        / n as f64;
    let m = 160;
    let ma: Vec<f64> = (0..m * m).map(|i| (i % 7) as f64).collect();
    let mb = ma.clone();
    let mut mc = vec![0.0; m * m];
    let flops = 2.0 * (m * m * m) as f64;
    let t_seq = time_ns(|| kernels::matmul_seq(&ma, &mb, &mut mc, m, m, m));
    let t_simd = time_ns(|| kernels::matmul_simd(&ma, &mb, &mut mc, m, m, m));
    let t_par = time_ns(|| kernels::matmul_par(&ma, &mb, &mut mc, m, m, m));
    Calibration {
        ew_seq_ns: ew_seq,
        ew_simd_ns: ew_simd,
        ew_par_ns: ew_par,
        par_overhead_ns: overhead,
        mm_seq_gflops: flops / t_seq,
        mm_simd_gflops: flops / t_simd,
        mm_par_gflops: flops / (t_par - overhead).max(t_par * 0.5),
        unary_ns: un,
        red_seq_ns: red_seq,
        red_simd_ns: red_simd,
        red_par_ns: red_par.max(red_simd / hardware().cores as f64 * 0.5),
        from_cache: false,
    }
}

// ------------------------------------------------------------- state

#[derive(Clone, Default)]
struct Hist {
    n: u32,
    ns_per_unit: f64,
}

pub struct Decision {
    op: &'static str,
    desc: String,
    mode: u32,
    chosen: Backend,
    estimates: Vec<(Backend, f64, &'static str)>,
    measured_ns: f64,
    reason: String,
}

#[derive(Default)]
struct State {
    cal: Option<Calibration>,
    hist: HashMap<(String, u32, Backend), Hist>,
    hist_dirty: bool,
    decisions: Vec<Decision>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

thread_local! {
    static MODES: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

pub fn init() {
    let _ = hardware;
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(State::default))
}

fn calibration(st: &mut State) -> Calibration {
    if let Some(c) = &st.cal {
        return c.clone();
    }
    let path = profile_path();
    let recal = std::env::var("NOVA_RECALIBRATE").is_ok();
    if !recal {
        if let Some(p) = &path {
            if let Ok(s) = std::fs::read_to_string(p) {
                if let Some(c) = parse_profile(&s, &mut st.hist) {
                    st.cal = Some(c.clone());
                    return c;
                }
            }
        }
    }
    let c = measure();
    st.cal = Some(c.clone());
    st.hist_dirty = true;
    c
}

fn parse_profile(s: &str, hist: &mut HashMap<(String, u32, Backend), Hist>) -> Option<Calibration> {
    let mut kv: HashMap<&str, f64> = HashMap::new();
    for line in s.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() == 2 {
            if let Ok(v) = parts[1].parse() {
                kv.insert(parts[0], v);
            }
        } else if parts.len() == 6 && parts[0] == "hist" {
            if let (Ok(b), Some(be), Ok(n), Ok(v)) = (parts[2].parse(), Backend::from_name(parts[3]), parts[4].parse(), parts[5].parse()) {
                hist.insert((parts[1].to_string(), b, be), Hist { n, ns_per_unit: v });
            }
        }
    }
    if kv.get("version").copied() != Some(CAL_VERSION as f64) {
        return None;
    }
    Some(Calibration {
        ew_seq_ns: *kv.get("ew_seq_ns")?,
        ew_simd_ns: *kv.get("ew_simd_ns")?,
        ew_par_ns: *kv.get("ew_par_ns")?,
        par_overhead_ns: *kv.get("par_overhead_ns")?,
        mm_seq_gflops: *kv.get("mm_seq_gflops")?,
        mm_simd_gflops: *kv.get("mm_simd_gflops")?,
        mm_par_gflops: *kv.get("mm_par_gflops")?,
        unary_ns: *kv.get("unary_ns")?,
        red_seq_ns: *kv.get("red_seq_ns")?,
        red_simd_ns: *kv.get("red_simd_ns")?,
        red_par_ns: *kv.get("red_par_ns")?,
        from_cache: true,
    })
}

fn save_profile(st: &State) {
    let (Some(c), Some(p)) = (&st.cal, profile_path()) else { return };
    let mut s = format!(
        "version {CAL_VERSION}\new_seq_ns {}\new_simd_ns {}\new_par_ns {}\npar_overhead_ns {}\nmm_seq_gflops {}\nmm_simd_gflops {}\nmm_par_gflops {}\nunary_ns {}\nred_seq_ns {}\nred_simd_ns {}\nred_par_ns {}\n",
        c.ew_seq_ns, c.ew_simd_ns, c.ew_par_ns, c.par_overhead_ns, c.mm_seq_gflops, c.mm_simd_gflops, c.mm_par_gflops, c.unary_ns, c.red_seq_ns, c.red_simd_ns, c.red_par_ns
    );
    let mut keys: Vec<_> = st.hist.iter().collect();
    keys.sort_by(|a, b| a.0.cmp(b.0));
    for ((op, b, be), h) in keys {
        s.push_str(&format!("hist {op} {b} {} {} {}\n", be.name(), h.n, h.ns_per_unit));
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension("tmp");
    if std::fs::write(&tmp, s).is_ok() {
        let _ = std::fs::rename(tmp, p);
    }
}

pub fn calibration_summary() -> String {
    let c = with_state(calibration);
    format!(
        "elementwise: cpu {:.2} ns/elem, simd {:.2} ns/elem, parallel {:.2} ns/elem (+{:.1} µs dispatch); matmul: cpu {:.2} GFLOP/s, simd {:.2} GFLOP/s, parallel {:.2} GFLOP/s; transcendental {:.1} ns/elem; sum: cpu {:.2}, simd {:.2}, parallel {:.2} ns/elem{}",
        c.ew_seq_ns,
        c.ew_simd_ns,
        c.ew_par_ns,
        c.par_overhead_ns / 1000.0,
        c.mm_seq_gflops,
        c.mm_simd_gflops,
        c.mm_par_gflops,
        c.unary_ns,
        c.red_seq_ns,
        c.red_simd_ns,
        c.red_par_ns,
        if c.from_cache { " (cached)" } else { " (measured now)" }
    )
}

// ------------------------------------------------------------- cost model

fn model_ns(c: &Calibration, w: &Work, b: Backend, cores: usize) -> f64 {
    let units = w.units();
    match (w, b) {
        (Work::MatMul(..), Backend::Seq) => units / c.mm_seq_gflops,
        (Work::MatMul(..), Backend::Simd) => units / c.mm_simd_gflops,
        (Work::MatMul(..), Backend::Parallel) => c.par_overhead_ns + units / c.mm_par_gflops,
        (Work::Elementwise(_), Backend::Seq) => units * c.ew_seq_ns,
        (Work::Elementwise(_), Backend::Simd) => units * c.ew_simd_ns,
        (Work::Elementwise(_), Backend::Parallel) => c.par_overhead_ns + units * c.ew_par_ns,
        (Work::Reduce(_), Backend::Seq) => units * c.red_seq_ns,
        (Work::Reduce(_), Backend::Simd) => units * c.red_simd_ns,
        (Work::Reduce(_), Backend::Parallel) => c.par_overhead_ns + units * c.red_par_ns,
        (Work::Unary(_), Backend::Seq | Backend::Simd) => units * c.unary_ns,
        (Work::Unary(_), Backend::Parallel) => c.par_overhead_ns + units * c.unary_ns / (cores as f64 * 0.85),
        (Work::Map(_, per), Backend::Seq | Backend::Simd) => units * per,
        (Work::Map(_, per), Backend::Parallel) => c.par_overhead_ns + units * per / (cores as f64 * 0.85),
        (_, Backend::Cuda | Backend::Gpux) => f64::NAN, // see device_ns
    }
}

/// Device estimate: launch + transfers of non-resident inputs and of the
/// result (results are copied back eagerly) + compute.
fn device_ns(d: &DevCal, w: &Work, resident: bool) -> f64 {
    let (in_bytes, out_bytes, compute) = match *w {
        Work::Elementwise(n) => (16.0 * n as f64, 8.0 * n as f64, n as f64 / d.ew_per_ns),
        Work::Reduce(n) => (8.0 * n as f64, 8.0 * (n as f64 / 256.0).min(32768.0), n as f64 / d.ew_per_ns),
        Work::Unary(n) => (8.0 * n as f64, 8.0 * n as f64, n as f64 / d.ew_per_ns),
        Work::MatMul(m, k, n) => (8.0 * (m * k + k * n) as f64, 8.0 * (m * n) as f64, 2.0 * m as f64 * k as f64 * n as f64 / d.mm_gflops),
        Work::Map(..) => return f64::NAN,
    };
    let xfer = if resident { out_bytes } else { in_bytes + out_bytes };
    d.launch_ns + xfer / d.xfer_gbps + compute
}

pub struct Plan {
    pub backend: Backend,
    idx: Option<usize>,
    start: Instant,
    op: &'static str,
    bucket: u32,
    units: f64,
}

pub fn current_mode() -> Option<u32> {
    MODES.with(|m| m.borrow().last().copied())
}

/// NOVA_PLANNER_NO_HISTORY=1 disables learned estimates (ablation studies)
fn no_history() -> bool {
    static E: OnceLock<bool> = OnceLock::new();
    *E.get_or_init(|| std::env::var("NOVA_PLANNER_NO_HISTORY").is_ok_and(|v| v != "0"))
}

fn explain_enabled() -> bool {
    static E: OnceLock<bool> = OnceLock::new();
    *E.get_or_init(|| std::env::var("NOVA_EXPLAIN_ACCEL").is_ok_and(|v| v != "0"))
}

/// Choose a backend for an operation. `desc` describes the operands.
pub fn plan(op: &'static str, w: Work, desc: impl FnOnce() -> String) -> Plan {
    plan_on(op, w, Place::default(), desc)
}

/// Where the operands live and whether the op has a device kernel.
#[derive(Clone, Copy, Default)]
pub struct Place {
    /// all inputs are resident on this device
    pub resident: Option<Kind>,
    /// the operation can run on CUDA / the adapter
    pub cuda_ok: bool,
    pub gpux_ok: bool,
}

impl Place {
    pub fn device_ok(&self, k: Kind) -> bool {
        match k {
            Kind::Cuda => self.cuda_ok,
            Kind::Gpux => self.gpux_ok,
        }
    }
}

fn explicit_device(op: &str, mode: u32, place: &Place) -> (Backend, String) {
    let want: Vec<Kind> = match mode {
        CUDA => vec![Kind::Cuda],
        GPUX => vec![Kind::Gpux],
        _ => match place.resident {
            Some(k) => vec![k],
            None => vec![Kind::Cuda, Kind::Gpux],
        },
    };
    let mut why = vec![];
    for k in &want {
        if !place.device_ok(*k) {
            return (Backend::Seq, format!("requested: {}, but `{op}` has no {} kernel: ran on cpu", mode_name(mode), k.name()));
        }
        match accel::status(*k).map_err(str::to_string) {
            Ok(_) if mode == RESIDENT => return (Backend::of(*k), format!("operands live on {}", k.name())),
            Ok(_) => return (Backend::of(*k), format!("requested: {}", mode_name(mode))),
            Err(e) => why.push(format!("{}: {e}", k.name())),
        }
    }
    crate::fatal(&format!(
        "accelerate({}) requested for `{op}`, but no usable device: {}. Use `accelerate` (auto) to let the planner fall back to the CPU.",
        mode_name(mode),
        why.join("; ")
    ));
}

pub fn plan_on(op: &'static str, w: Work, place: Place, desc: impl FnOnce() -> String) -> Plan {
    let mode = current_mode();
    let hw = hardware();
    let mk = |backend: Backend, idx: Option<usize>| Plan { backend, idx, start: Instant::now(), op, bucket: w.bucket(), units: w.units() };
    let mode = match (mode, place.resident) {
        // outside `accelerate`: data on a device is processed there
        (None, Some(k)) if place.device_ok(k) => {
            if !explain_enabled() {
                return mk(Backend::of(k), None);
            }
            RESIDENT
        }
        // outside `accelerate`: plain sequential execution, not recorded
        (None, _) => return mk(Backend::Seq, None),
        (Some(m), _) => m,
    };
    let (chosen, estimates, reason) = match mode {
        CPU => (Backend::Seq, vec![], "requested: cpu".to_string()),
        SIMD => {
            if hw.avx2 {
                (Backend::Simd, vec![], "requested: simd (AVX2+FMA)".to_string())
            } else {
                (Backend::Seq, vec![], "requested: simd, but AVX2/FMA is not available: fell back to cpu".to_string())
            }
        }
        PARALLEL => (Backend::Parallel, vec![], format!("requested: parallel ({} threads)", rayon::current_num_threads())),
        GPU | CUDA | GPUX | RESIDENT => {
            let (b, r) = explicit_device(op, mode, &place);
            (b, vec![], r)
        }
        _ => {
            // auto: cost model + history
            let devices = auto_devices();
            let big = w.units() >= 65536.0 || place.resident.is_some();
            let mut dev_est: Vec<(Backend, f64, &'static str)> = vec![];
            for k in [Kind::Cuda, Kind::Gpux] {
                let b = Backend::of(k);
                if !devices.contains(&k) {
                    dev_est.push((b, f64::NAN, "unavailable"));
                } else if !place.device_ok(k) {
                    dev_est.push((b, f64::NAN, "no kernel"));
                } else if !big {
                    dev_est.push((b, f64::NAN, "too small"));
                } else {
                    match device_cal(k) {
                        Ok(d) => dev_est.push((b, device_ns(&d, &w, place.resident == Some(k)), if place.resident == Some(k) { "model, resident" } else { "model" })),
                        Err(_) => dev_est.push((b, f64::NAN, "init failed")),
                    }
                }
            }
            with_state(|st| {
                let c = calibration(st);
                let mut est = vec![];
                let mut cands = vec![Backend::Seq];
                if hw.avx2 {
                    cands.push(Backend::Simd);
                }
                if hw.cores > 1 {
                    cands.push(Backend::Parallel);
                }
                for b in [Backend::Seq, Backend::Simd, Backend::Parallel] {
                    if !cands.contains(&b) {
                        est.push((b, f64::NAN, if b == Backend::Simd { "no AVX2" } else { "1 core" }));
                        continue;
                    }
                    let mut model = model_ns(&c, &w, b, hw.cores);
                    if let Some(k) = place.resident {
                        // device-resident input: CPU backends must download it first
                        if let Ok(d) = device_cal(k) {
                            model += w.bytes() / 3.0 / d.xfer_gbps;
                        }
                    }
                    let key = (op.to_string(), w.bucket(), b);
                    match st.hist.get(&key) {
                        Some(h) if h.n >= 2 && !no_history() && place.resident.is_none() => est.push((b, h.ns_per_unit * w.units(), "history")),
                        _ => est.push((b, model, "model")),
                    }
                }
                for (b, v, why) in dev_est {
                    let key = (op.to_string(), w.bucket(), b);
                    match st.hist.get(&key) {
                        Some(h) if v.is_finite() && h.n >= 2 && !no_history() && place.resident.is_none() => est.push((b, h.ns_per_unit * w.units(), "history")),
                        _ => est.push((b, v, why)),
                    }
                }
                let best = est.iter().filter(|e| e.1.is_finite()).min_by(|a, b| a.1.partial_cmp(&b.1).unwrap().then(a.0.cmp(&b.0))).map(|e| e.0).unwrap_or(Backend::Seq);
                let src = est.iter().find(|e| e.0 == best).map(|e| e.2).unwrap_or("model");
                (best, est, format!("auto: lowest estimated time ({src})"))
            })
        }
    };
    let idx = if mode == AUTO || explain_enabled() {
        Some(with_state(|st| {
            st.decisions.push(Decision { op, desc: desc(), mode, chosen, estimates, measured_ns: 0.0, reason });
            st.decisions.len() - 1
        }))
    } else {
        None
    };
    mk(chosen, idx)
}

/// A device operation failed at run time. Explicit device requests abort;
/// auto decisions fall back to the CPU and say so in the report.
pub fn device_failed(p: &mut Plan, err: &str) {
    let explicit = matches!(current_mode(), Some(GPU | CUDA | GPUX) | None);
    if explicit {
        crate::fatal(&format!("{} failed for `{}`: {err}", p.backend.name(), p.op));
    }
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        eprintln!("warning: {} failed ({err}); falling back to the CPU", p.backend.name());
    }
    if let Some(i) = p.idx {
        with_state(|st| {
            if let Some(d) = st.decisions.get_mut(i) {
                d.reason = format!("{}; device error, ran on cpu: {err}", d.reason);
                d.chosen = Backend::Seq;
            }
        });
    }
    p.backend = Backend::Seq;
}

/// Record the measured time of a planned operation.
pub fn finish(p: Plan) {
    let Some(idx) = p.idx else { return };
    let ns = p.start.elapsed().as_nanos() as f64;
    with_state(|st| {
        if let Some(d) = st.decisions.get_mut(idx) {
            d.measured_ns = ns;
        }
        let h = st.hist.entry((p.op.to_string(), p.bucket, p.backend)).or_default();
        let per = ns / p.units.max(1.0);
        // exponential moving average (first sample taken as is)
        h.ns_per_unit = if h.n == 0 { per } else { 0.7 * h.ns_per_unit + 0.3 * per };
        h.n = h.n.saturating_add(1);
        st.hist_dirty = true;
    });
}

// ------------------------------------------------------------- map helper

/// Run a pure element-wise closure over `src` into `dst` (both 8-byte
/// lanes), sampling its per-element cost to decide on parallelism.
pub fn run_map(op: &'static str, src: &[u64], dst: &mut [u64], mode: u32, f: &(dyn Fn(u64) -> u64 + Sync)) {
    let n = src.len();
    let _nogc = crate::gc::NoGc::new();
    MODES.with(|m| m.borrow_mut().push(mode));
    // sample the first elements sequentially
    let sample = n.min(256);
    let t = Instant::now();
    for i in 0..sample {
        dst[i] = f(src[i]);
    }
    let per = t.elapsed().as_nanos() as f64 / sample.max(1) as f64;
    let rest = n - sample;
    let p = plan(op, Work::Map(rest, per.max(0.1)), || format!("{n} elements, sampled {per:.1} ns/elem"));
    match p.backend {
        Backend::Parallel if rest > 0 => {
            use rayon::prelude::*;
            dst[sample..].par_iter_mut().zip(src[sample..].par_iter()).with_min_len(1024).for_each(|(d, s)| *d = f(*s));
        }
        _ => {
            for i in sample..n {
                dst[i] = f(src[i]);
            }
        }
    }
    finish(p);
    MODES.with(|m| m.borrow_mut().pop());
}

// ------------------------------------------------------------- ABI

#[no_mangle]
pub extern "C" fn nova_accel_push(mode: i32) {
    MODES.with(|m| m.borrow_mut().push(mode as u32));
}

#[no_mangle]
pub extern "C" fn nova_accel_pop() {
    MODES.with(|m| {
        m.borrow_mut().pop();
    });
}

#[no_mangle]
pub extern "C" fn nova_gpu_available() -> bool {
    accel::status(Kind::Cuda).is_ok() || (std::env::var("NOVA_GPUX_LIB").is_ok() && accel::status(Kind::Gpux).is_ok())
}

/// Detailed device report (initialises the devices): `gpu.info()`, `nova gpu info`.
pub fn devices_summary() -> String {
    let mut s = accel::describe(Kind::Cuda);
    if let Ok(d) = device_cal(Kind::Cuda) {
        s.push_str(&format!(
            "\n  calibration: transfer {:.1} GB/s, launch {:.1} µs, element-wise {:.2} Gelem/s, dgemm {:.1} GFLOP/s",
            d.xfer_gbps,
            d.launch_ns / 1e3,
            d.ew_per_ns,
            d.mm_gflops
        ));
    }
    s.push('\n');
    s.push_str(&accel::describe(Kind::Gpux));
    s
}

pub fn hardware_summary() -> String {
    let hw = hardware();
    let mut simd = vec![];
    if hw.avx2 {
        simd.push("AVX2+FMA");
    }
    if hw.avx512 {
        simd.push("AVX-512F (detected, not used)");
    }
    format!("cpu: {} | {} logical cores | simd: {} | gpu: {}", hw.cpu_model, hw.cores, if simd.is_empty() { "none".into() } else { simd.join(", ") }, hw.gpu_desc)
}

#[no_mangle]
pub extern "C" fn nova_accel_info() -> *const crate::NStr {
    crate::string::new_str(&format!("{}\ncalibration: {}\n{}", hardware_summary(), calibration_summary(), devices_summary()))
}

fn fmt_ns(ns: f64) -> String {
    if !ns.is_finite() {
        return "n/a".into();
    }
    if ns < 1e3 {
        format!("{ns:.0}ns")
    } else if ns < 1e6 {
        format!("{:.1}µs", ns / 1e3)
    } else if ns < 1e9 {
        format!("{:.1}ms", ns / 1e6)
    } else {
        format!("{:.2}s", ns / 1e9)
    }
}

pub fn shutdown() {
    let report = explain_enabled();
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(st) = g.as_mut() else { return };
    if st.hist_dirty && std::env::var("NOVA_NO_PROFILE_SAVE").is_err() {
        save_profile(st);
    }
    if !report || st.decisions.is_empty() {
        if report {
            eprintln!("\n== NovaJS acceleration report ==\nno accelerated operations were executed");
        }
        return;
    }
    let mut out = String::new();
    out.push_str("\n== NovaJS acceleration report ==\n");
    out.push_str(&format!("hardware: {}\n", hardware_summary()));
    if let Some(c) = &st.cal {
        let _ = c;
        drop(g);
        out.push_str(&format!("calibration: {}\n", calibration_summary()));
        g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    }
    let st = g.as_mut().unwrap();
    // aggregate identical decisions
    let mut groups: Vec<(String, String, u32, Backend, usize, f64, Vec<(Backend, f64, &'static str)>, String)> = vec![];
    for d in &st.decisions {
        if let Some(gr) = groups.iter_mut().find(|g| g.0 == d.op && g.1 == d.desc && g.2 == d.mode && g.3 == d.chosen) {
            gr.4 += 1;
            gr.5 += d.measured_ns;
        } else {
            groups.push((d.op.to_string(), d.desc.clone(), d.mode, d.chosen, 1, d.measured_ns, d.estimates.clone(), d.reason.clone()));
        }
    }
    out.push_str(&format!(
        "{:<4}{:<12}{:<30}{:<10}{:<10}{:>7}{:>12}  {}\n",
        "#", "op", "operands", "mode", "backend", "calls", "avg time", "estimates (cpu / simd / parallel / cuda / gpux) and reason"
    ));
    for (i, (op, desc, mode, b, n, total, est, reason)) in groups.iter().enumerate() {
        let e = if est.is_empty() {
            String::from("-")
        } else {
            est.iter().map(|(_, v, why)| if v.is_finite() { fmt_ns(*v) } else { format!("n/a({why})") }).collect::<Vec<_>>().join(" / ")
        };
        let d = if desc.len() > 29 { format!("{}…", &desc[..28]) } else { desc.clone() };
        out.push_str(&format!("{:<4}{:<12}{:<30}{:<10}{:<10}{:>7}{:>12}  {e}; {reason}\n", i + 1, op, d, mode_name(*mode), b.name(), n, fmt_ns(total / *n as f64)));
    }
    drop(g);
    crate::flush_out();
    eprint!("{out}");
}
