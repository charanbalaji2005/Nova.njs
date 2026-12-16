//! Immutable UTF-8 strings. A string value is a pointer to `NStr`; a null
//! pointer is the empty string.

use crate::alloc_noscan;
use crate::array::{new_array, NArr};
use std::fmt::Write;

#[repr(C)]
pub struct NStr {
    pub len: i64,
    pub data: *const u8,
}

pub unsafe fn bytes<'a>(s: *const NStr) -> &'a [u8] {
    if s.is_null() || (*s).len == 0 {
        return &[];
    }
    std::slice::from_raw_parts((*s).data, (*s).len as usize)
}

pub unsafe fn as_str<'a>(s: *const NStr) -> &'a str {
    std::str::from_utf8_unchecked(bytes(s))
}

pub unsafe fn to_string(s: *const NStr) -> String {
    String::from_utf8_lossy(bytes(s)).into_owned()
}

pub fn new_bytes(b: &[u8]) -> *const NStr {
    let p = alloc_noscan(16 + b.len()) as *mut NStr;
    unsafe {
        let data = (p as *mut u8).add(16);
        std::ptr::copy_nonoverlapping(b.as_ptr(), data, b.len());
        (*p).len = b.len() as i64;
        (*p).data = data;
    }
    p
}

pub fn new_str(s: &str) -> *const NStr {
    new_bytes(s.as_bytes())
}

#[no_mangle]
pub unsafe extern "C" fn nova_str_concat(a: *const NStr, b: *const NStr) -> *const NStr {
    let (x, y) = (bytes(a), bytes(b));
    if x.is_empty() && !b.is_null() {
        return b;
    }
    if y.is_empty() && !a.is_null() {
        return a;
    }
    let mut v = Vec::with_capacity(x.len() + y.len());
    v.extend_from_slice(x);
    v.extend_from_slice(y);
    new_bytes(&v)
}

#[no_mangle]
pub unsafe extern "C" fn nova_str_concat_arr(parts: *const *const NStr, n: i64) -> *const NStr {
    let mut v = Vec::new();
    for i in 0..n as usize {
        v.extend_from_slice(bytes(*parts.add(i)));
    }
    new_bytes(&v)
}

#[no_mangle]
pub unsafe extern "C" fn nova_str_eq(a: *const NStr, b: *const NStr) -> bool {
    bytes(a) == bytes(b)
}

#[no_mangle]
pub unsafe extern "C" fn nova_str_cmp(a: *const NStr, b: *const NStr) -> i32 {
    match bytes(a).cmp(bytes(b)) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_str_len(s: *const NStr) -> i64 {
    bytes(s).len() as i64
}

#[no_mangle]
pub extern "C" fn nova_str_from_i64(v: i64) -> *const NStr {
    new_str(&v.to_string())
}

#[no_mangle]
pub extern "C" fn nova_str_from_u64(v: i64) -> *const NStr {
    new_str(&(v as u64).to_string())
}

pub fn fmt_f64(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "+Inf".into() } else { "-Inf".into() };
    }
    let a = v.abs();
    if a != 0.0 && !(1e-6..1e21).contains(&a) {
        // exponent notation like Go/JS for very large/small values
        let s = format!("{v:e}");
        return s.replace('e', "e+").replace("e+-", "e-");
    }
    format!("{v}")
}

#[no_mangle]
pub extern "C" fn nova_str_from_f64(v: f64) -> *const NStr {
    new_str(&fmt_f64(v))
}

#[no_mangle]
pub extern "C" fn nova_str_from_f32(v: f32) -> *const NStr {
    if v.is_finite() {
        new_str(&format!("{v}"))
    } else {
        new_str(&fmt_f64(v as f64))
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_str_quote(s: *const NStr) -> *const NStr {
    let mut o = String::from("\"");
    for c in as_str(s).chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{{{:x}}}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    new_str(&o)
}

#[no_mangle]
pub unsafe extern "C" fn nova_json_quote(s: *const NStr) -> *const NStr {
    let mut o = String::from("\"");
    for c in as_str(s).chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\t' => o.push_str("\\t"),
            '\r' => o.push_str("\\r"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    new_str(&o)
}

#[no_mangle]
pub extern "C" fn nova_json_f64(v: f64) -> *const NStr {
    if !v.is_finite() {
        return new_str("null");
    }
    if v == v.trunc() && v.abs() < 1e15 {
        return new_str(&format!("{}", v as i64));
    }
    new_str(&format!("{v}"))
}

// ---------------------------------------------------------------- methods

#[no_mangle]
pub unsafe extern "C" fn nova_str_contains(s: *const NStr, p: *const NStr) -> bool {
    as_str(s).contains(as_str(p))
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_starts_with(s: *const NStr, p: *const NStr) -> bool {
    bytes(s).starts_with(bytes(p))
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_ends_with(s: *const NStr, p: *const NStr) -> bool {
    bytes(s).ends_with(bytes(p))
}
/// byte index of the first occurrence, or -1
#[no_mangle]
pub unsafe extern "C" fn nova_str_index_of(s: *const NStr, p: *const NStr) -> i64 {
    as_str(s).find(as_str(p)).map(|i| i as i64).unwrap_or(-1)
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_to_upper(s: *const NStr) -> *const NStr {
    new_str(&as_str(s).to_uppercase())
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_to_lower(s: *const NStr) -> *const NStr {
    new_str(&as_str(s).to_lowercase())
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_trim(s: *const NStr) -> *const NStr {
    new_str(as_str(s).trim())
}

fn str_array(items: impl Iterator<Item = *const NStr>) -> *mut NArr {
    // the new strings live only in this Rust Vec until copied into the
    // array, so the collector must not run in between
    let _nogc = crate::gc::NoGc::new();
    let v: Vec<*const NStr> = items.collect();
    let a = new_array(8, v.len() as i64, false);
    unsafe {
        std::ptr::copy_nonoverlapping(v.as_ptr() as *const u8, (*a).data, v.len() * 8);
    }
    a
}

#[no_mangle]
pub unsafe extern "C" fn nova_str_split(s: *const NStr, sep: *const NStr) -> *mut NArr {
    let s = as_str(s);
    let sep = as_str(sep);
    if sep.is_empty() {
        return str_array(s.chars().map(|c| new_str(&c.to_string())));
    }
    str_array(s.split(sep).map(new_str))
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_replace(s: *const NStr, a: *const NStr, b: *const NStr) -> *const NStr {
    if bytes(a).is_empty() {
        return s;
    }
    new_str(&as_str(s).replace(as_str(a), as_str(b)))
}

fn clamp_range(len: usize, lo: i64, hi: i64) -> (usize, usize) {
    let hi = if hi < 0 { len as i64 } else { hi.min(len as i64) };
    let lo = lo.clamp(0, hi.max(0));
    (lo as usize, hi.max(lo) as usize)
}

/// substring by byte offsets [lo, hi); hi < 0 means end. Offsets are snapped
/// to UTF-8 character boundaries.
#[no_mangle]
pub unsafe extern "C" fn nova_str_substring(s: *const NStr, lo: i64, hi: i64) -> *const NStr {
    let st = as_str(s);
    let (mut a, mut b) = clamp_range(st.len(), lo, hi);
    while a < st.len() && !st.is_char_boundary(a) {
        a += 1;
    }
    while b < st.len() && !st.is_char_boundary(b) {
        b += 1;
    }
    new_str(&st[a..b.max(a)])
}
/// i-th Unicode character as a string ("" if out of range)
#[no_mangle]
pub unsafe extern "C" fn nova_str_char_at(s: *const NStr, i: i64) -> *const NStr {
    if i < 0 {
        return new_str("");
    }
    match as_str(s).chars().nth(i as usize) {
        Some(c) => new_str(&c.to_string()),
        None => new_str(""),
    }
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_repeat(s: *const NStr, n: i64) -> *const NStr {
    if n < 0 {
        crate::fatal("negative repeat count");
    }
    new_str(&as_str(s).repeat(n as usize))
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_chars(s: *const NStr) -> *mut NArr {
    str_array(as_str(s).chars().map(|c| new_str(&c.to_string())))
}
#[no_mangle]
pub unsafe extern "C" fn nova_str_byte_at(s: *const NStr, i: i64) -> u8 {
    let b = bytes(s);
    if i < 0 || i as usize >= b.len() {
        crate::nova_bounds_fail(i, b.len() as i64);
    }
    b[i as usize]
}

#[no_mangle]
pub unsafe extern "C" fn nova_parse_int(s: *const NStr, err: *mut *const NStr) -> i64 {
    let t = as_str(s).trim();
    match t.parse::<i64>() {
        Ok(v) => v,
        Err(_) => {
            *err = crate::make_error(&format!("invalid integer: {t:?}"));
            0
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_parse_float(s: *const NStr, err: *mut *const NStr) -> f64 {
    let t = as_str(s).trim();
    match t.parse::<f64>() {
        Ok(v) => v,
        Err(_) => {
            *err = crate::make_error(&format!("invalid number: {t:?}"));
            0.0
        }
    }
}

// ---------------------------------------------------------------- builder

#[no_mangle]
pub extern "C" fn nova_sb_new() -> *mut Vec<u8> {
    Box::into_raw(Box::new(Vec::with_capacity(32)))
}

#[no_mangle]
pub unsafe extern "C" fn nova_sb_push(sb: *mut Vec<u8>, s: *const NStr) {
    (*sb).extend_from_slice(bytes(s));
}

#[no_mangle]
pub unsafe extern "C" fn nova_sb_finish(sb: *mut Vec<u8>) -> *const NStr {
    let b = Box::from_raw(sb);
    new_bytes(&b)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn float_format() {
        assert_eq!(fmt_f64(3.0), "3");
        assert_eq!(fmt_f64(0.1), "0.1");
        assert_eq!(fmt_f64(1e21), "1e+21");
        assert_eq!(fmt_f64(1.5e-7), "1.5e-7");
    }
    #[test]
    fn substring_snaps_to_char_boundaries() {
        unsafe {
            let s = new_str("héllo");
            assert_eq!(as_str(nova_str_substring(s, 0, 2)), "hé");
            assert_eq!(as_str(nova_str_substring(s, 1, -1)), "éllo");
        }
    }
}
