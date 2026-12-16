//! Dynamic arrays: `{ len, cap, data, elem_size }`. Arrays are reference
//! values (like JS arrays / Go slices); `slice` copies.

use crate::string::{bytes, new_bytes, NStr};
use crate::{alloc_bytes, fatal};

#[repr(C)]
pub struct NArr {
    pub len: i64,
    pub cap: i64,
    pub data: *mut u8,
    pub esz: i64,
    /// 1 = elements never hold references (buffer is not scanned)
    pub noscan: i64,
}

fn alloc_data(bytes: usize, noscan: bool) -> *mut u8 {
    if noscan {
        crate::alloc_noscan(bytes)
    } else {
        alloc_bytes(bytes)
    }
}

pub fn new_array(esz: i64, len: i64, noscan: bool) -> *mut NArr {
    if len < 0 {
        fatal("negative array length");
    }
    let a = alloc_bytes(std::mem::size_of::<NArr>()) as *mut NArr;
    unsafe {
        (*a).len = len;
        (*a).cap = len;
        (*a).esz = esz;
        (*a).noscan = noscan as i64;
        let data = if len > 0 { alloc_data((esz * len) as usize, noscan) } else { std::ptr::null_mut() };
        (*a).data = data;
    }
    a
}

#[no_mangle]
pub extern "C" fn nova_array_new(esz: i64, len: i64, noscan: i32) -> *mut NArr {
    new_array(esz, len, noscan != 0)
}

pub unsafe fn slice_of<'a, T>(a: *const NArr) -> &'a [T] {
    if a.is_null() || (*a).len == 0 {
        return &[];
    }
    std::slice::from_raw_parts((*a).data as *const T, (*a).len as usize)
}

pub unsafe fn slice_of_mut<'a, T>(a: *mut NArr) -> &'a mut [T] {
    if a.is_null() || (*a).len == 0 {
        return &mut [];
    }
    std::slice::from_raw_parts_mut((*a).data as *mut T, (*a).len as usize)
}

/// Copy a slice into a new array. `noscan` must be false if `T` holds references.
pub fn from_vec<T: Copy>(v: &[T], noscan: bool) -> *mut NArr {
    let a = new_array(std::mem::size_of::<T>() as i64, v.len() as i64, noscan);
    unsafe {
        std::ptr::copy_nonoverlapping(v.as_ptr() as *const u8, (*a).data, std::mem::size_of_val(v));
    }
    a
}

/// grow if needed, bump length, return pointer to the new (zeroed) slot
#[no_mangle]
pub unsafe extern "C" fn nova_array_push_slot(a: *mut NArr) -> *mut u8 {
    if a.is_null() {
        fatal("push on a nil array");
    }
    let ar = &mut *a;
    if ar.len == ar.cap {
        let ncap = if ar.cap == 0 { 4 } else { ar.cap * 2 };
        let nd = alloc_data((ncap * ar.esz) as usize, ar.noscan != 0);
        if ar.len > 0 {
            std::ptr::copy_nonoverlapping(ar.data, nd, (ar.len * ar.esz) as usize);
        }
        ar.data = nd;
        ar.cap = ncap;
    }
    let slot = ar.data.add((ar.len * ar.esz) as usize);
    std::ptr::write_bytes(slot, 0, ar.esz as usize);
    ar.len += 1;
    slot
}

#[no_mangle]
pub unsafe extern "C" fn nova_array_pop_slot(a: *mut NArr) -> *mut u8 {
    if a.is_null() || (*a).len == 0 {
        fatal("pop from an empty array");
    }
    (*a).len -= 1;
    (*a).data.add(((*a).len * (*a).esz) as usize)
}

#[no_mangle]
pub unsafe extern "C" fn nova_array_slice(a: *mut NArr, lo: i64, hi: i64) -> *mut NArr {
    let len = if a.is_null() { 0 } else { (*a).len };
    let esz = if a.is_null() { 8 } else { (*a).esz };
    let hi = if hi < 0 { len } else { hi };
    if lo < 0 || lo > hi || hi > len {
        fatal(&format!("slice bounds out of range [{lo}:{hi}] with length {len}"));
    }
    let out = new_array(esz, hi - lo, !a.is_null() && (*a).noscan != 0);
    if hi > lo {
        std::ptr::copy_nonoverlapping((*a).data.add((lo * esz) as usize), (*out).data, ((hi - lo) * esz) as usize);
    }
    out
}

/// kinds: 0..=3 i8..i64, 4..=7 u8..u64, 8 f32, 9 f64, 10 string
#[no_mangle]
pub unsafe extern "C" fn nova_array_sort(a: *mut NArr, kind: i32) {
    macro_rules! s {
        ($t:ty) => {
            slice_of_mut::<$t>(a).sort_unstable()
        };
    }
    match kind {
        0 => s!(i8),
        1 => s!(i16),
        2 => s!(i32),
        3 => s!(i64),
        4 => s!(u8),
        5 => s!(u16),
        6 => s!(u32),
        7 => s!(u64),
        8 => slice_of_mut::<f32>(a).sort_unstable_by(|x, y| x.total_cmp(y)),
        9 => slice_of_mut::<f64>(a).sort_unstable_by(|x, y| x.total_cmp(y)),
        _ => slice_of_mut::<*const NStr>(a).sort_by(|x, y| bytes(*x).cmp(bytes(*y))),
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_array_reverse(a: *mut NArr) {
    if a.is_null() {
        return;
    }
    let (n, esz) = ((*a).len as usize, (*a).esz as usize);
    let d = (*a).data;
    let mut tmp = vec![0u8; esz];
    for i in 0..n / 2 {
        let (p, q) = (d.add(i * esz), d.add((n - 1 - i) * esz));
        std::ptr::copy_nonoverlapping(p, tmp.as_mut_ptr(), esz);
        std::ptr::copy_nonoverlapping(q, p, esz);
        std::ptr::copy_nonoverlapping(tmp.as_ptr(), q, esz);
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_array_join(a: *mut NArr, sep: *const NStr) -> *const NStr {
    let parts = slice_of::<*const NStr>(a);
    let sep = bytes(sep);
    let mut v = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            v.extend_from_slice(sep);
        }
        v.extend_from_slice(bytes(*p));
    }
    new_bytes(&v)
}

/// Map a pure closure over a numeric array, letting the planner choose
/// sequential or multicore execution. kinds: 0 = int (i64), 1 = float64.
#[no_mangle]
pub unsafe extern "C" fn nova_par_map(a: *mut NArr, clo: *const crate::Closure, in_kind: i32, out_kind: i32, mode: i32) -> *mut NArr {
    let n = if a.is_null() { 0 } else { (*a).len as usize };
    let out = new_array(8, n as i64, true);
    // closures run on pool threads the collector cannot see
    let _nogc = crate::gc::NoGc::new();
    let src = slice_of::<u64>(a);
    let dst = slice_of_mut::<u64>(out);
    let func = (*clo).func as usize;
    let env = (*clo).env as usize;
    // all four signatures take/return 8-byte values in either an integer
    // or a floating-point register, so dispatch on the kinds.
    let f = move |x: u64| -> u64 {
        let env = env as *mut u8;
        unsafe {
            match (in_kind, out_kind) {
                (0, 0) => {
                    let f: extern "C" fn(*mut u8, i64) -> i64 = std::mem::transmute(func as *const u8);
                    f(env, x as i64) as u64
                }
                (0, _) => {
                    let f: extern "C" fn(*mut u8, i64) -> f64 = std::mem::transmute(func as *const u8);
                    f(env, x as i64).to_bits()
                }
                (_, 0) => {
                    let f: extern "C" fn(*mut u8, f64) -> i64 = std::mem::transmute(func as *const u8);
                    f(env, f64::from_bits(x)) as u64
                }
                _ => {
                    let f: extern "C" fn(*mut u8, f64) -> f64 = std::mem::transmute(func as *const u8);
                    f(env, f64::from_bits(x)).to_bits()
                }
            }
        }
    };
    crate::planner::run_map("array.map", src, dst, mode as u32, &f);
    out
}
