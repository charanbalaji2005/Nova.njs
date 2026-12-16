//! float64 tensors with broadcasting; numeric work is routed through the
//! planner so `accelerate { ... }` can pick sequential, SIMD or multicore
//! kernels.

use crate::accel::{self, Buf, Kind};
use crate::array::{from_vec, slice_of, NArr};
use crate::kernels::{self, BinOp, Reduce};
use crate::planner::{device_failed, finish, plan, plan_on, Backend, Place, Work};
use crate::string::{new_str, NStr};
use crate::{fatal, Closure};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

pub struct Tensor {
    pub shape: Vec<usize>,
    /// host copy (always valid: device results are copied back eagerly)
    pub data: Vec<f64>,
    /// cached device copy (valid while `home` is that device and the tensor
    /// has not been mutated)
    pub dev: Mutex<Option<Arc<Buf>>>,
    /// 0 = cpu, otherwise `Kind::code()` of the device the tensor lives on
    pub home: AtomicU8,
}

impl Drop for Tensor {
    fn drop(&mut self) {
        crate::gc::external(-((self.data.capacity() * 8) as i64));
    }
}

/// Tensors are GC objects; their float data lives outside the GC heap and
/// is accounted as external memory (freed by the finaliser).
fn boxed(shape: Vec<usize>, data: Vec<f64>) -> *mut Tensor {
    debug_assert_eq!(shape.iter().product::<usize>(), data.len());
    crate::gc::external((data.capacity() * 8) as i64);
    crate::gc::new_native(Tensor { shape, data, dev: Mutex::new(None), home: AtomicU8::new(0) }, crate::gc::trace_nothing)
}

/// A result of a device computation; stays resident when `keep`.
fn boxed_dev(shape: Vec<usize>, data: Vec<f64>, buf: Buf, keep: bool) -> *mut Tensor {
    let p = boxed(shape, data);
    if keep {
        let k = buf.kind();
        unsafe {
            *(*p).dev.lock().unwrap() = Some(Arc::new(buf));
            (*p).home.store(k.code(), Ordering::Relaxed);
        }
    }
    p
}

fn home(t: &Tensor) -> Option<Kind> {
    Kind::from_code(t.home.load(Ordering::Relaxed))
}

/// Placement of an operation's inputs.
fn place(ts: &[&Tensor], cuda_ok: bool, gpux_ok: bool) -> Place {
    let h = home(ts[0]);
    let resident = if ts.iter().all(|t| home(t) == h) { h } else { None };
    Place { resident, cuda_ok, gpux_ok }
}

/// Device buffer for `t` on `k` (uploaded on demand; cached for resident tensors).
fn dbuf(t: &Tensor, k: Kind) -> accel::R<Arc<Buf>> {
    let mut g = t.dev.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = g.as_ref() {
        if b.kind() == k {
            return Ok(b.clone());
        }
    }
    let b = accel::upload(k, &t.data)?;
    if home(t) == Some(k) {
        *g = Some(b.clone());
    }
    Ok(b)
}

unsafe fn t<'a>(p: *const Tensor) -> &'a Tensor {
    if p.is_null() {
        fatal("use of a nil tensor");
    }
    &*p
}

fn shape_str(s: &[usize]) -> String {
    format!("[{}]", s.iter().map(|d| d.to_string()).collect::<Vec<_>>().join(", "))
}

unsafe fn shape_arg(a: *const NArr) -> Vec<usize> {
    let s = slice_of::<i64>(a);
    if s.is_empty() {
        fatal("tensor shape must have at least one dimension");
    }
    s.iter()
        .map(|d| {
            if *d < 0 {
                fatal(&format!("negative tensor dimension {d}"));
            }
            *d as usize
        })
        .collect()
}

fn checked_size(shape: &[usize]) -> usize {
    shape
        .iter()
        .try_fold(1usize, |acc, d| acc.checked_mul(*d))
        .filter(|n| *n <= (1usize << 33))
        .unwrap_or_else(|| fatal(&format!("tensor of shape {} is too large", shape_str(shape))))
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_zeros(shape: *const NArr) -> *mut Tensor {
    let s = shape_arg(shape);
    let n = checked_size(&s);
    boxed(s, vec![0.0; n])
}
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_ones(shape: *const NArr) -> *mut Tensor {
    nova_tensor_full(1.0, shape)
}
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_full(v: f64, shape: *const NArr) -> *mut Tensor {
    let s = shape_arg(shape);
    let n = checked_size(&s);
    boxed(s, vec![v; n])
}
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_random(shape: *const NArr) -> *mut Tensor {
    let s = shape_arg(shape);
    let n = checked_size(&s);
    boxed(s, (0..n).map(|_| crate::os::next_f64()).collect())
}
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_randn(shape: *const NArr) -> *mut Tensor {
    let s = shape_arg(shape);
    let n = checked_size(&s);
    let mut v = Vec::with_capacity(n);
    while v.len() < n {
        let (u1, u2) = (crate::os::next_f64().max(1e-300), crate::os::next_f64());
        let r = (-2.0 * u1.ln()).sqrt();
        v.push(r * (2.0 * std::f64::consts::PI * u2).cos());
        if v.len() < n {
            v.push(r * (2.0 * std::f64::consts::PI * u2).sin());
        }
    }
    boxed(s, v)
}
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_from(data: *const NArr, shape: *const NArr) -> *mut Tensor {
    let d = slice_of::<f64>(data).to_vec();
    let s = shape_arg(shape);
    if checked_size(&s) != d.len() {
        fatal(&format!("tensor.from: {} values cannot have shape {}", d.len(), shape_str(&s)));
    }
    boxed(s, d)
}
#[no_mangle]
pub extern "C" fn nova_tensor_arange(n: i64) -> *mut Tensor {
    if n < 0 {
        fatal("tensor.arange: negative length");
    }
    boxed(vec![n as usize], (0..n).map(|i| i as f64).collect())
}
#[no_mangle]
pub extern "C" fn nova_tensor_eye(n: i64) -> *mut Tensor {
    if n < 0 {
        fatal("tensor.eye: negative size");
    }
    let n = n as usize;
    let mut d = vec![0.0; n * n];
    for i in 0..n {
        d[i * n + i] = 1.0;
    }
    boxed(vec![n, n], d)
}

// ------------------------------------------------------------- broadcasting

fn broadcast_shape(a: &[usize], b: &[usize]) -> Option<Vec<usize>> {
    let n = a.len().max(b.len());
    let mut out = vec![0; n];
    for i in 0..n {
        let x = if i + a.len() >= n { a[i + a.len() - n] } else { 1 };
        let y = if i + b.len() >= n { b[i + b.len() - n] } else { 1 };
        out[i] = if x == y || y == 1 {
            x
        } else if x == 1 {
            y
        } else {
            return None;
        };
    }
    Some(out)
}

fn strides_for(shape: &[usize], out: &[usize]) -> Vec<usize> {
    // strides of `shape` aligned to `out`, 0 for broadcast dims
    let n = out.len();
    let mut st = vec![0; n];
    let mut acc = 1;
    for i in (0..shape.len()).rev() {
        let oi = i + n - shape.len();
        st[oi] = if shape[i] == 1 { 0 } else { acc };
        acc *= shape[i];
    }
    st
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_binop(a: *const Tensor, b: *const Tensor, code: i32) -> *mut Tensor {
    let (a, b) = (t(a), t(b));
    let op = BinOp::from_code(code);
    let name = ["add", "sub", "mul", "div"][code.clamp(0, 3) as usize];
    if a.shape == b.shape {
        let n = a.data.len();
        let mut out = vec![0.0; n];
        let pl = place(&[a, b], true, true);
        let mut p = plan_on(name, Work::Elementwise(n), pl, || shape_str(&a.shape));
        if let Some(k) = p.backend.device() {
            let r = (|| {
                let (da, db) = (dbuf(a, k)?, dbuf(b, k)?);
                let o = accel::alloc(k, n)?;
                accel::binop(code, n, &da, &db, &o)?;
                accel::download(&o, &mut out)?;
                Ok::<_, String>(o)
            })();
            match r {
                Ok(o) => {
                    finish(p);
                    return boxed_dev(a.shape.clone(), out, o, pl.resident == Some(k));
                }
                Err(e) => device_failed(&mut p, &e),
            }
        }
        match p.backend {
            Backend::Seq | Backend::Cuda | Backend::Gpux => kernels::binop_seq(op, &a.data, &b.data, &mut out),
            Backend::Simd => kernels::binop_simd(op, &a.data, &b.data, &mut out),
            Backend::Parallel => kernels::binop_par(op, &a.data, &b.data, &mut out),
        }
        finish(p);
        return boxed(a.shape.clone(), out);
    }
    if b.data.len() == 1 {
        return nova_tensor_scalar(a, b.data[0], code, 0);
    }
    if a.data.len() == 1 {
        return nova_tensor_scalar(b, a.data[0], code, 1);
    }
    let Some(os) = broadcast_shape(&a.shape, &b.shape) else {
        fatal(&format!("cannot broadcast tensor shapes {} and {}", shape_str(&a.shape), shape_str(&b.shape)));
    };
    let n = checked_size(&os);
    let (sa, sb) = (strides_for(&a.shape, &os), strides_for(&b.shape, &os));
    let mut out = Vec::with_capacity(n);
    let mut idx = vec![0usize; os.len()];
    let p = plan(name, Work::Elementwise(n), || format!("{} ⊕ {} (broadcast)", shape_str(&a.shape), shape_str(&b.shape)));
    for _ in 0..n {
        let (mut ia, mut ib) = (0, 0);
        for d in 0..os.len() {
            ia += idx[d] * sa[d];
            ib += idx[d] * sb[d];
        }
        out.push(op.apply(a.data[ia], b.data[ib]));
        for d in (0..os.len()).rev() {
            idx[d] += 1;
            if idx[d] < os[d] {
                break;
            }
            idx[d] = 0;
        }
    }
    finish(p);
    boxed(os, out)
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_scalar(a: *const Tensor, s: f64, code: i32, rev: i32) -> *mut Tensor {
    let a = t(a);
    let op = BinOp::from_code(code);
    let n = a.data.len();
    let mut out = vec![0.0; n];
    let name = ["add", "sub", "mul", "div"][code.clamp(0, 3) as usize];
    let pl = place(&[a], true, true);
    let mut p = plan_on(name, Work::Elementwise(n), pl, || format!("{} ⊕ scalar", shape_str(&a.shape)));
    if let Some(k) = p.backend.device() {
        let r = (|| {
            let da = dbuf(a, k)?;
            let o = accel::alloc(k, n)?;
            accel::scalar(code, n, &da, s, rev != 0, &o)?;
            accel::download(&o, &mut out)?;
            Ok::<_, String>(o)
        })();
        match r {
            Ok(o) => {
                finish(p);
                return boxed_dev(a.shape.clone(), out, o, pl.resident == Some(k));
            }
            Err(e) => device_failed(&mut p, &e),
        }
    }
    match p.backend {
        Backend::Seq | Backend::Cuda | Backend::Gpux => kernels::scalar_seq(op, &a.data, s, rev != 0, &mut out),
        Backend::Simd => kernels::scalar_simd(op, &a.data, s, rev != 0, &mut out),
        Backend::Parallel => kernels::scalar_par(op, &a.data, s, rev != 0, &mut out),
    }
    finish(p);
    boxed(a.shape.clone(), out)
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_matmul(a: *const Tensor, b: *const Tensor) -> *mut Tensor {
    let (a, b) = (t(a), t(b));
    // promote vectors: [k] @ [k, n] -> [n], [m, k] @ [k] -> [m]
    let (m, k, a_vec) = match a.shape.len() {
        1 => (1, a.shape[0], true),
        2 => (a.shape[0], a.shape[1], false),
        _ => fatal(&format!("matmul expects 1-D or 2-D tensors, got shape {}", shape_str(&a.shape))),
    };
    let (k2, n, b_vec) = match b.shape.len() {
        1 => (b.shape[0], 1, true),
        2 => (b.shape[0], b.shape[1], false),
        _ => fatal(&format!("matmul expects 1-D or 2-D tensors, got shape {}", shape_str(&b.shape))),
    };
    if k != k2 {
        fatal(&format!("matmul shape mismatch: {} @ {} (inner dimensions {k} and {k2} differ)", shape_str(&a.shape), shape_str(&b.shape)));
    }
    let mut c = vec![0.0; m * n];
    let shape = match (a_vec, b_vec) {
        (true, true) => vec![1],
        (true, false) => vec![n],
        (false, true) => vec![m],
        _ => vec![m, n],
    };
    let pl = place(&[a, b], true, true);
    let mut p = plan_on("matmul", Work::MatMul(m, k, n), pl, || format!("{}@{}", shape_str(&a.shape), shape_str(&b.shape)));
    if let Some(dk) = p.backend.device() {
        let r = (|| {
            let (da, db) = (dbuf(a, dk)?, dbuf(b, dk)?);
            let o = accel::alloc(dk, m * n)?;
            accel::matmul(m, k, n, &da, &db, &o)?;
            accel::download(&o, &mut c)?;
            Ok::<_, String>(o)
        })();
        match r {
            Ok(o) => {
                finish(p);
                return boxed_dev(shape, c, o, pl.resident == Some(dk));
            }
            Err(e) => device_failed(&mut p, &e),
        }
    }
    match p.backend {
        Backend::Seq | Backend::Cuda | Backend::Gpux => kernels::matmul_seq(&a.data, &b.data, &mut c, m, k, n),
        Backend::Simd => kernels::matmul_simd(&a.data, &b.data, &mut c, m, k, n),
        Backend::Parallel => kernels::matmul_par(&a.data, &b.data, &mut c, m, k, n),
    }
    finish(p);
    boxed(shape, c)
}

/// codes: transpose, copy, relu, sigmoid, tanh, exp, sqrt, abs, softmax
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_unary(a: *const Tensor, code: i32) -> *mut Tensor {
    let a = t(a);
    match code {
        0 => {
            if a.shape.len() == 1 {
                return boxed(a.shape.clone(), a.data.clone());
            }
            if a.shape.len() != 2 {
                fatal(&format!("transpose expects a 2-D tensor, got shape {}", shape_str(&a.shape)));
            }
            let (r, c) = (a.shape[0], a.shape[1]);
            let mut out = vec![0.0; r * c];
            let pl = place(&[a], true, accel::can_transpose(Kind::Gpux));
            if pl.resident.is_some() || crate::planner::current_mode().is_some() {
                let mut p = plan_on("transpose", Work::Elementwise(r * c), pl, || shape_str(&a.shape));
                if let Some(k) = p.backend.device() {
                    let res = (|| {
                        let da = dbuf(a, k)?;
                        let o = accel::alloc(k, r * c)?;
                        accel::transpose(r, c, &da, &o)?;
                        accel::download(&o, &mut out)?;
                        Ok::<_, String>(o)
                    })();
                    match res {
                        Ok(o) => {
                            finish(p);
                            return boxed_dev(vec![c, r], out, o, pl.resident == Some(k));
                        }
                        Err(e) => device_failed(&mut p, &e),
                    }
                }
                finish(p);
            }
            for i in 0..r {
                for j in 0..c {
                    out[j * r + i] = a.data[i * c + j];
                }
            }
            boxed(vec![c, r], out)
        }
        1 => boxed(a.shape.clone(), a.data.clone()),
        8 => {
            // softmax over the last axis
            let last = *a.shape.last().unwrap();
            let mut out = a.data.clone();
            if last > 0 {
                for row in out.chunks_mut(last) {
                    let mx = row.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    let mut s = 0.0;
                    for x in row.iter_mut() {
                        *x = (*x - mx).exp();
                        s += *x;
                    }
                    for x in row.iter_mut() {
                        *x /= s;
                    }
                }
            }
            boxed(a.shape.clone(), out)
        }
        _ => {
            let f: fn(f64) -> f64 = match code {
                2 => |x| x.max(0.0),
                3 => |x| 1.0 / (1.0 + (-x).exp()),
                4 => f64::tanh,
                5 => f64::exp,
                6 => f64::sqrt,
                _ => f64::abs,
            };
            let name = ["transpose", "copy", "relu", "sigmoid", "tanh", "exp", "sqrt", "abs"][code.clamp(0, 7) as usize];
            let n = a.data.len();
            let mut out = vec![0.0; n];
            // relu, sqrt and abs have device kernels (exact in IEEE-754); the
            // transcendental functions stay on the CPU so results match libm
            let dcode = match code {
                2 => Some(0),
                6 => Some(1),
                7 => Some(2),
                _ => None,
            };
            let pl = place(&[a], dcode.is_some(), dcode.is_some());
            let mut p = plan_on(name, Work::Unary(n), pl, || shape_str(&a.shape));
            if let (Some(k), Some(dc)) = (p.backend.device(), dcode) {
                let r = (|| {
                    let da = dbuf(a, k)?;
                    let o = accel::alloc(k, n)?;
                    accel::unary(dc, n, &da, &o)?;
                    accel::download(&o, &mut out)?;
                    Ok::<_, String>(o)
                })();
                match r {
                    Ok(o) => {
                        finish(p);
                        return boxed_dev(a.shape.clone(), out, o, pl.resident == Some(k));
                    }
                    Err(e) => device_failed(&mut p, &e),
                }
            }
            if p.backend == Backend::Parallel {
                use rayon::prelude::*;
                out.par_iter_mut().zip(a.data.par_iter()).with_min_len(4096).for_each(|(o, x)| *o = f(*x));
            } else {
                for (o, x) in out.iter_mut().zip(a.data.iter()) {
                    *o = f(*x);
                }
            }
            finish(p);
            boxed(a.shape.clone(), out)
        }
    }
}

/// codes: sum, mean, max, min
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_reduce(a: *const Tensor, code: i32) -> f64 {
    let a = t(a);
    let n = a.data.len();
    if n == 0 {
        return if code == 0 { 0.0 } else { f64::NAN };
    }
    let r = match code {
        2 => Reduce::Max,
        3 => Reduce::Min,
        _ => Reduce::Sum,
    };
    let name = ["sum", "mean", "max", "min"][code.clamp(0, 3) as usize];
    let pl = place(&[a], true, true);
    let mut p = plan_on(name, Work::Reduce(n), pl, || shape_str(&a.shape));
    if let Some(k) = p.backend.device() {
        let dc = match code {
            2 => 1,
            3 => 2,
            _ => 0,
        };
        match dbuf(a, k).and_then(|da| accel::reduce(dc, n, &da)) {
            Ok(v) => {
                finish(p);
                return if code == 1 { v / n as f64 } else { v };
            }
            Err(e) => device_failed(&mut p, &e),
        }
    }
    let v = match p.backend {
        Backend::Seq | Backend::Cuda | Backend::Gpux => kernels::reduce_seq(r, &a.data),
        Backend::Simd => kernels::reduce_simd(r, &a.data),
        Backend::Parallel => kernels::reduce_par(r, &a.data),
    };
    finish(p);
    if code == 1 {
        v / n as f64
    } else {
        v
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_dot(a: *const Tensor, b: *const Tensor) -> f64 {
    let (a, b) = (t(a), t(b));
    if a.data.len() != b.data.len() {
        fatal(&format!("dot: size mismatch {} vs {}", shape_str(&a.shape), shape_str(&b.shape)));
    }
    a.data.iter().zip(&b.data).map(|(x, y)| x * y).sum()
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_argmax(a: *const Tensor) -> i64 {
    let a = t(a);
    let mut best = 0;
    for (i, x) in a.data.iter().enumerate() {
        if *x > a.data[best] {
            best = i;
        }
    }
    best as i64
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_to_array(a: *const Tensor) -> *mut NArr {
    from_vec(&t(a).data, true)
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_reshape(a: *const Tensor, shape: *const NArr) -> *mut Tensor {
    let a = t(a);
    let s = shape_arg(shape);
    if checked_size(&s) != a.data.len() {
        fatal(&format!("cannot reshape tensor of shape {} into {}", shape_str(&a.shape), shape_str(&s)));
    }
    boxed(s, a.data.clone())
}

unsafe fn flat_index(a: &Tensor, idx: *const NArr) -> usize {
    let ix = slice_of::<i64>(idx);
    if ix.len() != a.shape.len() {
        fatal(&format!("tensor of rank {} indexed with {} indices", a.shape.len(), ix.len()));
    }
    let mut off = 0;
    for (d, (&i, &n)) in ix.iter().zip(&a.shape).enumerate() {
        if i < 0 || i as usize >= n {
            fatal(&format!("tensor index {i} out of range for dimension {d} of size {n}"));
        }
        off = off * n + i as usize;
    }
    off
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_get(a: *const Tensor, idx: *const NArr) -> f64 {
    let a = t(a);
    a.data[flat_index(a, idx)]
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_set(a: *mut Tensor, v: f64, idx: *const NArr) {
    let off = flat_index(t(a), idx);
    let tm = &mut *a;
    tm.data[off] = v;
    // the device copy is stale now; it is re-uploaded on next device use
    *tm.dev.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_shape(a: *const Tensor) -> *mut NArr {
    let s: Vec<i64> = t(a).shape.iter().map(|d| *d as i64).collect();
    from_vec(&s, true)
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_rank(a: *const Tensor) -> i64 {
    t(a).shape.len() as i64
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_size(a: *const Tensor) -> i64 {
    t(a).data.len() as i64
}

/// Map a NovaJS closure (float64 → float64) over a tensor. Only pure
/// closures (as proven by the compiler) may run in parallel.
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_map(a: *const Tensor, clo: *const Closure, pure_: i32) -> *mut Tensor {
    let a = t(a);
    let func: extern "C" fn(*mut u8, f64) -> f64 = std::mem::transmute((*clo).func);
    let env = (*clo).env as usize;
    let n = a.data.len();
    let mut out = vec![0.0; n];
    let mode = crate::planner::current_mode();
    let _nogc = crate::gc::NoGc::new();
    if let (true, Some(m)) = (pure_ != 0, mode) {
        let src: &[u64] = std::slice::from_raw_parts(a.data.as_ptr() as *const u64, n);
        let dst: &mut [u64] = std::slice::from_raw_parts_mut(out.as_mut_ptr() as *mut u64, n);
        let f = move |x: u64| func(env as *mut u8, f64::from_bits(x)).to_bits();
        crate::planner::run_map("tensor.map", src, dst, m, &f);
    } else {
        if mode.is_some() && pure_ == 0 {
            // impure closure: must stay sequential (recorded for the report)
            let p = plan("tensor.map", Work::Map(n, 1.0), || format!("{} (impure closure: sequential)", shape_str(&a.shape)));
            for (o, x) in out.iter_mut().zip(&a.data) {
                *o = func(env as *mut u8, *x);
            }
            finish(p);
        } else {
            for (o, x) in out.iter_mut().zip(&a.data) {
                *o = func(env as *mut u8, *x);
            }
        }
    }
    boxed(a.shape.clone(), out)
}

fn fmt_nested(out: &mut String, shape: &[usize], data: &[f64], json: bool) {
    if shape.len() <= 1 {
        out.push('[');
        for (i, x) in data.iter().enumerate() {
            if i > 0 {
                out.push_str(if json { "," } else { ", " });
            }
            if json && !x.is_finite() {
                out.push_str("null");
            } else {
                out.push_str(&crate::string::fmt_f64(*x));
            }
        }
        out.push(']');
        return;
    }
    let inner: usize = shape[1..].iter().product();
    out.push('[');
    for i in 0..shape[0] {
        if i > 0 {
            out.push_str(if json { "," } else { ", " });
        }
        fmt_nested(out, &shape[1..], &data[i * inner..(i + 1) * inner], json);
    }
    out.push(']');
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_tostr(a: *const Tensor) -> *const NStr {
    if a.is_null() {
        return new_str("nil");
    }
    let a = t(a);
    if a.data.len() <= 64 {
        let mut s = String::from("tensor(");
        fmt_nested(&mut s, &a.shape, &a.data, false);
        s.push_str(&format!(", shape={})", shape_str(&a.shape)));
        return new_str(&s);
    }
    let (mn, mx) = a.data.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), x| (l.min(*x), h.max(*x)));
    let mean = a.data.iter().sum::<f64>() / a.data.len() as f64;
    new_str(&format!(
        "tensor(shape={}, dtype=float64, min={}, max={}, mean={})",
        shape_str(&a.shape),
        crate::string::fmt_f64((mn * 1e4).round() / 1e4),
        crate::string::fmt_f64((mx * 1e4).round() / 1e4),
        crate::string::fmt_f64((mean * 1e4).round() / 1e4)
    ))
}

#[no_mangle]
pub unsafe extern "C" fn nova_tensor_json(a: *const Tensor) -> *const NStr {
    if a.is_null() {
        return new_str("null");
    }
    let a = t(a);
    let mut s = String::new();
    fmt_nested(&mut s, &a.shape, &a.data, true);
    new_str(&s)
}

/// Release a tensor's data now (deterministic cleanup); later use panics.
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_dispose(a: *mut Tensor) {
    if a.is_null() {
        return;
    }
    let tm = &mut *a;
    crate::gc::external(-((tm.data.capacity() * 8) as i64));
    tm.data = Vec::new();
    tm.shape = vec![0];
    *tm.dev.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// `t.to(device)`: a copy of `t` living on the device (`kind` 0 = cpu).
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_to(a: *const Tensor, dev: *const crate::device::Device) -> *mut Tensor {
    let a = t(a);
    let d = &*dev;
    let out = boxed(a.shape.clone(), a.data.clone());
    if let Some(k) = Kind::from_code(d.kind) {
        match accel::upload(k, &a.data) {
            Ok(b) => {
                *(*out).dev.lock().unwrap() = Some(b);
                (*out).home.store(k.code(), Ordering::Relaxed);
            }
            Err(e) => fatal(&format!("cannot move tensor to {}:{}: {e}", k.name(), d.index)),
        }
    }
    out
}

/// "cpu", "cuda:0", "gpux:0"
#[no_mangle]
pub unsafe extern "C" fn nova_tensor_device(a: *const Tensor) -> *const NStr {
    match home(t(a)) {
        None => new_str("cpu"),
        Some(k) => new_str(&format!("{}:0", k.name())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn broadcasting() {
        assert_eq!(broadcast_shape(&[2, 3], &[3]), Some(vec![2, 3]));
        assert_eq!(broadcast_shape(&[2, 1], &[1, 4]), Some(vec![2, 4]));
        assert_eq!(broadcast_shape(&[2, 3], &[2]), None);
    }
}
