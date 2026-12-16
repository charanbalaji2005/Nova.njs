//! Device layer shared by the CUDA backend and the external adapter (GPUX).

use crate::adapter;
#[cfg(feature = "cuda")]
use crate::cuda;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Cuda,
    Gpux,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Cuda => "cuda",
            Kind::Gpux => "gpux",
        }
    }
    pub fn code(self) -> u8 {
        match self {
            Kind::Cuda => 1,
            Kind::Gpux => 2,
        }
    }
    pub fn from_code(c: u8) -> Option<Kind> {
        match c {
            1 => Some(Kind::Cuda),
            2 => Some(Kind::Gpux),
            _ => None,
        }
    }
}

pub enum Buf {
    #[cfg(feature = "cuda")]
    Cuda(cuda::DevBuf),
    Gpux(adapter::AdBuf),
}

impl Buf {
    pub fn kind(&self) -> Kind {
        match self {
            #[cfg(feature = "cuda")]
            Buf::Cuda(_) => Kind::Cuda,
            Buf::Gpux(_) => Kind::Gpux,
        }
    }
}

pub type R<T> = Result<T, String>;

/// Is the device usable? Err carries the reason.
pub fn status(k: Kind) -> Result<(), &'static str> {
    match k {
        #[cfg(feature = "cuda")]
        Kind::Cuda => cuda::get().map(|_| ()),
        #[cfg(not(feature = "cuda"))]
        Kind::Cuda => Err("this NovaJS runtime was built without the `cuda` feature"),
        Kind::Gpux => adapter::get().map(|_| ()),
    }
}

pub fn describe(k: Kind) -> String {
    match k {
        #[cfg(feature = "cuda")]
        Kind::Cuda => cuda::describe(),
        #[cfg(not(feature = "cuda"))]
        Kind::Cuda => "CUDA unavailable: runtime built without the `cuda` feature".into(),
        Kind::Gpux => adapter::describe(),
    }
}

pub fn device_count(k: Kind) -> usize {
    match k {
        #[cfg(feature = "cuda")]
        Kind::Cuda => cuda::get().map(|c| c.devices.len()).unwrap_or(0),
        #[cfg(not(feature = "cuda"))]
        Kind::Cuda => 0,
        Kind::Gpux => adapter::get().map(|a| a.devices.len()).unwrap_or(0),
    }
}

pub fn device_name(k: Kind, i: usize) -> Option<String> {
    match k {
        #[cfg(feature = "cuda")]
        Kind::Cuda => cuda::get().ok().and_then(|c| c.devices.get(i).map(|d| d.name.clone())),
        #[cfg(not(feature = "cuda"))]
        Kind::Cuda => None,
        Kind::Gpux => adapter::get().ok().and_then(|a| a.devices.get(i).cloned()),
    }
}

fn st(e: &'static str) -> String {
    e.to_string()
}

pub fn upload(k: Kind, host: &[f64]) -> R<Arc<Buf>> {
    Ok(Arc::new(match k {
        #[cfg(feature = "cuda")]
        Kind::Cuda => Buf::Cuda(cuda::get().map_err(st)?.upload(host)?),
        #[cfg(not(feature = "cuda"))]
        Kind::Cuda => return Err("built without the `cuda` feature".into()),
        Kind::Gpux => Buf::Gpux(adapter::get().map_err(st)?.upload(host)?),
    }))
}

pub fn alloc(k: Kind, n: usize) -> R<Buf> {
    Ok(match k {
        #[cfg(feature = "cuda")]
        Kind::Cuda => Buf::Cuda(cuda::get().map_err(st)?.alloc(n)?),
        #[cfg(not(feature = "cuda"))]
        Kind::Cuda => return Err("built without the `cuda` feature".into()),
        Kind::Gpux => Buf::Gpux(adapter::get().map_err(st)?.alloc(n)?),
    })
}

pub fn download(b: &Buf, host: &mut [f64]) -> R<()> {
    match b {
        #[cfg(feature = "cuda")]
        Buf::Cuda(d) => cuda::get().map_err(st)?.download(d, host),
        Buf::Gpux(d) => adapter::get().map_err(st)?.download(d, host),
    }
}

macro_rules! dispatch {
    ($bufs:expr, |$c:ident, $($b:ident),+| $cuda:expr, |$a:ident, $($g:ident),+| $gpux:expr) => {{
        #[allow(unreachable_patterns)]
        match $bufs {
            #[cfg(feature = "cuda")]
            ($(Buf::Cuda($b)),+) => {
                let $c = cuda::get().map_err(st)?;
                $cuda
            }
            ($(Buf::Gpux($g)),+) => {
                let $a = adapter::get().map_err(st)?;
                $gpux
            }
            _ => Err("operands live on different devices".to_string()),
        }
    }};
}

pub fn binop(op: i32, n: usize, a: &Buf, b: &Buf, o: &Buf) -> R<()> {
    dispatch!((a, b, o), |c, x, y, z| c.binop(op, n, x, y, z), |g, x, y, z| g.binop(op, n, x, y, z))
}

pub fn scalar(op: i32, n: usize, a: &Buf, s: f64, rev: bool, o: &Buf) -> R<()> {
    dispatch!((a, o), |c, x, z| c.scalar(op, n, x, s, rev, z), |g, x, z| g.scalar(op, n, x, s, rev, z))
}

/// code: 0 relu, 1 sqrt, 2 abs
pub fn unary(code: i32, n: usize, a: &Buf, o: &Buf) -> R<()> {
    dispatch!((a, o), |c, x, z| c.unary(code, n, x, z), |g, x, z| g.unary(code, n, x, z))
}

/// code: 0 sum, 1 max, 2 min
pub fn reduce(code: i32, n: usize, a: &Buf) -> R<f64> {
    match a {
        #[cfg(feature = "cuda")]
        Buf::Cuda(x) => cuda::get().map_err(st)?.reduce(code, n, x),
        Buf::Gpux(x) => adapter::get().map_err(st)?.reduce(code, n, x),
    }
}

/// returns the implementation used (for planner reports)
pub fn matmul(m: usize, k: usize, n: usize, a: &Buf, b: &Buf, o: &Buf) -> R<&'static str> {
    dispatch!((a, b, o), |c, x, y, z| c.matmul(m, k, n, x, y, z), |g, x, y, z| g.matmul(m, k, n, x, y, z).map(|_| "adapter matmul"))
}

pub fn can_transpose(k: Kind) -> bool {
    match k {
        Kind::Cuda => true,
        Kind::Gpux => adapter::get().map(|a| a.has_transpose()).unwrap_or(false),
    }
}

pub fn transpose(rows: usize, cols: usize, a: &Buf, o: &Buf) -> R<()> {
    dispatch!((a, o), |c, x, z| c.transpose(rows, cols, x, z), |g, x, z| g.transpose(rows, cols, x, z))
}

/// Measured device characteristics for the planner's cost model.
#[derive(Clone, Copy, Debug)]
pub struct DevCal {
    /// host<->device bytes per ns (GB/s)
    pub xfer_gbps: f64,
    /// fixed cost of one kernel launch + synchronisation
    pub launch_ns: f64,
    /// element-wise kernel throughput (elements per ns)
    pub ew_per_ns: f64,
    /// matmul throughput
    pub mm_gflops: f64,
}

fn time<T>(f: impl FnOnce() -> R<T>) -> R<(T, f64)> {
    let t = std::time::Instant::now();
    let v = f()?;
    Ok((v, t.elapsed().as_nanos() as f64))
}

/// Calibrate a device (a few hundred ms on a GPU). Errors leave the device
/// out of the planner's candidate set.
pub fn calibrate(k: Kind) -> R<DevCal> {
    let n = 1 << 22; // 4M doubles = 32 MiB
    let host = vec![1.0f64; n];
    let _ = upload(k, &host[..1024])?; // warm-up (context creation, JIT)
    let (a, up_ns) = time(|| upload(k, &host))?;
    let b = upload(k, &host)?;
    let o = alloc(k, n)?;
    binop(0, 1, &a, &b, &o)?; // warm-up launch
    let (_, launch_ns) = time(|| binop(0, 1, &a, &b, &o))?;
    let (_, ew_ns) = time(|| binop(0, n, &a, &b, &o))?;
    let mut back = vec![0.0; n];
    let (_, down_ns) = time(|| download(&o, &mut back))?;
    if back[0] != 2.0 || back[n - 1] != 2.0 {
        return Err(format!("{} calibration produced wrong results (got {} instead of 2); device disabled", k.name(), back[0]));
    }
    let m = 512;
    let ma = upload(k, &host[..m * m])?;
    let mc = alloc(k, m * m)?;
    matmul(m, m, m, &ma, &ma, &mc)?; // warm-up (cuBLAS handle, heuristics)
    let (_, mm_ns) = time(|| matmul(m, m, m, &ma, &ma, &mc))?;
    let bytes = (n * 8) as f64;
    Ok(DevCal {
        xfer_gbps: 2.0 * bytes / (up_ns + down_ns).max(1.0),
        launch_ns,
        ew_per_ns: n as f64 / (ew_ns - launch_ns).max(1.0),
        mm_gflops: 2.0 * (m * m * m) as f64 / mm_ns.max(1.0),
    })
}
