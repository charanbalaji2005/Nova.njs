//! Numeric kernels in three flavours:
//! - `seq`: single-threaded, portable code (baseline target; the compiler
//!   may still use SSE2)
//! - `simd`: single-threaded, explicit AVX2+FMA code selected at runtime
//!   (function multiversioning; falls back to `seq` without AVX2)
//! - `par`: multicore (rayon work-stealing pool) running the best
//!   single-thread kernel per chunk

use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
}

impl BinOp {
    pub fn from_code(c: i32) -> BinOp {
        match c {
            0 => BinOp::Add,
            1 => BinOp::Sub,
            2 => BinOp::Mul,
            _ => BinOp::Div,
        }
    }
    #[inline(always)]
    pub fn apply(self, a: f64, b: f64) -> f64 {
        match self {
            BinOp::Add => a + b,
            BinOp::Sub => a - b,
            BinOp::Mul => a * b,
            BinOp::Div => a / b,
        }
    }
}

pub fn has_avx2() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("fma")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

pub const PAR_CHUNK: usize = 1 << 14;

// ------------------------------------------------------------- elementwise

pub fn binop_seq(op: BinOp, a: &[f64], b: &[f64], out: &mut [f64]) {
    for i in 0..out.len() {
        out[i] = op.apply(a[i], b[i]);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn binop_avx2(op: BinOp, a: &[f64], b: &[f64], out: &mut [f64]) {
    use std::arch::x86_64::*;
    let n = out.len();
    let mut i = 0;
    while i + 4 <= n {
        let x = _mm256_loadu_pd(a.as_ptr().add(i));
        let y = _mm256_loadu_pd(b.as_ptr().add(i));
        let r = match op {
            BinOp::Add => _mm256_add_pd(x, y),
            BinOp::Sub => _mm256_sub_pd(x, y),
            BinOp::Mul => _mm256_mul_pd(x, y),
            BinOp::Div => _mm256_div_pd(x, y),
        };
        _mm256_storeu_pd(out.as_mut_ptr().add(i), r);
        i += 4;
    }
    while i < n {
        out[i] = op.apply(a[i], b[i]);
        i += 1;
    }
}

pub fn binop_simd(op: BinOp, a: &[f64], b: &[f64], out: &mut [f64]) {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        return unsafe { binop_avx2(op, a, b, out) };
    }
    binop_seq(op, a, b, out)
}

pub fn binop_par(op: BinOp, a: &[f64], b: &[f64], out: &mut [f64]) {
    out.par_chunks_mut(PAR_CHUNK).enumerate().for_each(|(c, o)| {
        let s = c * PAR_CHUNK;
        binop_simd(op, &a[s..s + o.len()], &b[s..s + o.len()], o);
    });
}

pub fn scalar_seq(op: BinOp, a: &[f64], s: f64, rev: bool, out: &mut [f64]) {
    for i in 0..out.len() {
        out[i] = if rev { op.apply(s, a[i]) } else { op.apply(a[i], s) };
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn scalar_avx2(op: BinOp, a: &[f64], s: f64, rev: bool, out: &mut [f64]) {
    use std::arch::x86_64::*;
    let n = out.len();
    let sv = _mm256_set1_pd(s);
    let mut i = 0;
    while i + 4 <= n {
        let x = _mm256_loadu_pd(a.as_ptr().add(i));
        let (l, r) = if rev { (sv, x) } else { (x, sv) };
        let v = match op {
            BinOp::Add => _mm256_add_pd(l, r),
            BinOp::Sub => _mm256_sub_pd(l, r),
            BinOp::Mul => _mm256_mul_pd(l, r),
            BinOp::Div => _mm256_div_pd(l, r),
        };
        _mm256_storeu_pd(out.as_mut_ptr().add(i), v);
        i += 4;
    }
    while i < n {
        out[i] = if rev { op.apply(s, a[i]) } else { op.apply(a[i], s) };
        i += 1;
    }
}

pub fn scalar_simd(op: BinOp, a: &[f64], s: f64, rev: bool, out: &mut [f64]) {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        return unsafe { scalar_avx2(op, a, s, rev, out) };
    }
    scalar_seq(op, a, s, rev, out)
}

pub fn scalar_par(op: BinOp, a: &[f64], s: f64, rev: bool, out: &mut [f64]) {
    out.par_chunks_mut(PAR_CHUNK).enumerate().for_each(|(c, o)| {
        let st = c * PAR_CHUNK;
        scalar_simd(op, &a[st..st + o.len()], s, rev, o);
    });
}

// ------------------------------------------------------------- reductions

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduce {
    Sum,
    Max,
    Min,
}

pub fn reduce_seq(r: Reduce, a: &[f64]) -> f64 {
    match r {
        Reduce::Sum => {
            let mut s = 0.0;
            for x in a {
                s += *x;
            }
            s
        }
        Reduce::Max => a.iter().copied().fold(f64::NEG_INFINITY, f64::max),
        Reduce::Min => a.iter().copied().fold(f64::INFINITY, f64::min),
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn reduce_avx2(r: Reduce, a: &[f64]) -> f64 {
    use std::arch::x86_64::*;
    let n = a.len();
    let init = match r {
        Reduce::Sum => 0.0,
        Reduce::Max => f64::NEG_INFINITY,
        Reduce::Min => f64::INFINITY,
    };
    let mut acc = [_mm256_set1_pd(init); 4];
    let mut i = 0;
    while i + 16 <= n {
        for (j, a_j) in acc.iter_mut().enumerate() {
            let x = _mm256_loadu_pd(a.as_ptr().add(i + 4 * j));
            *a_j = match r {
                Reduce::Sum => _mm256_add_pd(*a_j, x),
                Reduce::Max => _mm256_max_pd(*a_j, x),
                Reduce::Min => _mm256_min_pd(*a_j, x),
            };
        }
        i += 16;
    }
    let mut lanes = [0.0f64; 16];
    for (j, v) in acc.iter().enumerate() {
        _mm256_storeu_pd(lanes.as_mut_ptr().add(4 * j), *v);
    }
    let mut s = reduce_seq(r, &lanes);
    if r != Reduce::Sum {
        s = match r {
            Reduce::Max => s.max(init),
            _ => s.min(init),
        };
    }
    let tail = reduce_seq(r, &a[i..]);
    match r {
        Reduce::Sum => s + tail,
        Reduce::Max => s.max(tail),
        Reduce::Min => s.min(tail),
    }
}

pub fn reduce_simd(r: Reduce, a: &[f64]) -> f64 {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        return unsafe { reduce_avx2(r, a) };
    }
    reduce_seq(r, a)
}

pub fn reduce_par(r: Reduce, a: &[f64]) -> f64 {
    let parts: Vec<f64> = a.par_chunks(PAR_CHUNK).map(|c| reduce_simd(r, c)).collect();
    reduce_seq(r, &parts)
}

// ------------------------------------------------------------- matmul
// C[m×n] = A[m×k] · B[k×n], all row-major.

pub fn matmul_seq(a: &[f64], b: &[f64], c: &mut [f64], m: usize, k: usize, n: usize) {
    c.iter_mut().for_each(|x| *x = 0.0);
    for i in 0..m {
        let crow = &mut c[i * n..(i + 1) * n];
        for p in 0..k {
            let aik = a[i * k + p];
            let brow = &b[p * n..(p + 1) * n];
            for j in 0..n {
                crow[j] += aik * brow[j];
            }
        }
    }
}

const KC: usize = 256;

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn matmul_rows_avx2(a: &[f64], b: &[f64], c: &mut [f64], row0: usize, rows: usize, k: usize, n: usize) {
    use std::arch::x86_64::*;
    // c holds `rows` rows starting at global row `row0`
    c.iter_mut().for_each(|x| *x = 0.0);
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    let cp = c.as_mut_ptr();
    let mut kk = 0;
    while kk < k {
        let kend = (kk + KC).min(k);
        let mut i = 0;
        while i < rows {
            let ib = (rows - i).min(4);
            let mut j = 0;
            while j + 8 <= n {
                if ib == 4 {
                    let mut acc = [[_mm256_setzero_pd(); 2]; 4];
                    for (r, row) in acc.iter_mut().enumerate() {
                        row[0] = _mm256_loadu_pd(cp.add((i + r) * n + j));
                        row[1] = _mm256_loadu_pd(cp.add((i + r) * n + j + 4));
                    }
                    for p in kk..kend {
                        let b0 = _mm256_loadu_pd(bp.add(p * n + j));
                        let b1 = _mm256_loadu_pd(bp.add(p * n + j + 4));
                        for (r, row) in acc.iter_mut().enumerate() {
                            let av = _mm256_set1_pd(*ap.add((row0 + i + r) * k + p));
                            row[0] = _mm256_fmadd_pd(av, b0, row[0]);
                            row[1] = _mm256_fmadd_pd(av, b1, row[1]);
                        }
                    }
                    for (r, row) in acc.iter().enumerate() {
                        _mm256_storeu_pd(cp.add((i + r) * n + j), row[0]);
                        _mm256_storeu_pd(cp.add((i + r) * n + j + 4), row[1]);
                    }
                } else {
                    for r in 0..ib {
                        let mut c0 = _mm256_loadu_pd(cp.add((i + r) * n + j));
                        let mut c1 = _mm256_loadu_pd(cp.add((i + r) * n + j + 4));
                        for p in kk..kend {
                            let av = _mm256_set1_pd(*ap.add((row0 + i + r) * k + p));
                            c0 = _mm256_fmadd_pd(av, _mm256_loadu_pd(bp.add(p * n + j)), c0);
                            c1 = _mm256_fmadd_pd(av, _mm256_loadu_pd(bp.add(p * n + j + 4)), c1);
                        }
                        _mm256_storeu_pd(cp.add((i + r) * n + j), c0);
                        _mm256_storeu_pd(cp.add((i + r) * n + j + 4), c1);
                    }
                }
                j += 8;
            }
            // column remainder
            if j < n {
                for r in 0..ib {
                    for p in kk..kend {
                        let av = *ap.add((row0 + i + r) * k + p);
                        for jj in j..n {
                            *cp.add((i + r) * n + jj) += av * *bp.add(p * n + jj);
                        }
                    }
                }
            }
            i += 4;
        }
        kk = kend;
    }
}

fn matmul_rows_seq(a: &[f64], b: &[f64], c: &mut [f64], row0: usize, rows: usize, k: usize, n: usize) {
    matmul_seq(&a[row0 * k..(row0 + rows) * k], b, c, rows, k, n);
}

pub fn matmul_simd(a: &[f64], b: &[f64], c: &mut [f64], m: usize, k: usize, n: usize) {
    #[cfg(target_arch = "x86_64")]
    if has_avx2() {
        return unsafe { matmul_rows_avx2(a, b, c, 0, m, k, n) };
    }
    matmul_seq(a, b, c, m, k, n)
}

pub fn matmul_par(a: &[f64], b: &[f64], c: &mut [f64], m: usize, k: usize, n: usize) {
    let rows_per = 16.max(m / (rayon::current_num_threads() * 4)).div_ceil(4) * 4;
    let avx = has_avx2();
    c.par_chunks_mut(rows_per * n).enumerate().for_each(|(ci, chunk)| {
        let row0 = ci * rows_per;
        let rows = chunk.len() / n;
        #[cfg(target_arch = "x86_64")]
        if avx {
            unsafe { matmul_rows_avx2(a, b, chunk, row0, rows, k, n) };
            return;
        }
        let _ = avx;
        matmul_rows_seq(a, b, chunk, row0, rows, k, n);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    fn data(n: usize, s: u64) -> Vec<f64> {
        (0..n).map(|i| (((i as u64 * 2654435761 + s) % 1000) as f64) / 997.0 - 0.3).collect()
    }
    #[test]
    fn matmul_variants_agree() {
        for &(m, k, n) in &[(1, 1, 1), (3, 5, 7), (17, 33, 9), (64, 300, 70), (5, 260, 16)] {
            let a = data(m * k, 1);
            let b = data(k * n, 2);
            let mut c1 = vec![0.0; m * n];
            let mut c2 = vec![0.0; m * n];
            let mut c3 = vec![0.0; m * n];
            matmul_seq(&a, &b, &mut c1, m, k, n);
            matmul_simd(&a, &b, &mut c2, m, k, n);
            matmul_par(&a, &b, &mut c3, m, k, n);
            for i in 0..m * n {
                assert!((c1[i] - c2[i]).abs() < 1e-9, "simd mismatch at {i} for {m}x{k}x{n}");
                assert!((c1[i] - c3[i]).abs() < 1e-9, "par mismatch at {i} for {m}x{k}x{n}");
            }
        }
    }
    #[test]
    fn elementwise_and_reduce_variants_agree() {
        let a = data(100_003, 3);
        let b: Vec<f64> = data(100_003, 4).iter().map(|x| x + 2.0).collect();
        for op in [BinOp::Add, BinOp::Sub, BinOp::Mul, BinOp::Div] {
            let mut o1 = vec![0.0; a.len()];
            let mut o2 = vec![0.0; a.len()];
            let mut o3 = vec![0.0; a.len()];
            binop_seq(op, &a, &b, &mut o1);
            binop_simd(op, &a, &b, &mut o2);
            binop_par(op, &a, &b, &mut o3);
            assert_eq!(o1, o2);
            assert_eq!(o1, o3);
        }
        for r in [Reduce::Sum, Reduce::Max, Reduce::Min] {
            let s = reduce_seq(r, &a);
            assert!((s - reduce_simd(r, &a)).abs() < 1e-6);
            assert!((s - reduce_par(r, &a)).abs() < 1e-6);
        }
    }
}
