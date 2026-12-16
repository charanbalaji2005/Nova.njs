//! time, random, fs and os modules.

use crate::array::from_vec;
use crate::string::{as_str, new_bytes, new_str, NStr};
use std::cell::Cell;
use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

/// Monotonic nanoseconds since program start.
#[no_mangle]
pub extern "C" fn nova_time_now() -> i64 {
    START.get_or_init(Instant::now).elapsed().as_nanos() as i64
}

#[no_mangle]
pub extern "C" fn nova_sleep_ms(ms: i64) {
    crate::flush_out();
    if ms > 0 {
        crate::gc::enter_safe();
        std::thread::sleep(std::time::Duration::from_millis(ms as u64));
        crate::gc::exit_safe();
    }
}

// xoshiro256** per thread, seeded from time + thread id unless seeded
thread_local! {
    static RNG: Cell<[u64; 4]> = Cell::new(seed_state(initial_seed()));
}

fn initial_seed() -> u64 {
    if let Ok(s) = std::env::var("NOVA_SEED") {
        if let Ok(v) = s.parse() {
            return v;
        }
    }
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(42);
    let id = std::thread::current().id();
    t ^ (format!("{id:?}").len() as u64).wrapping_mul(0x9E3779B97F4A7C15) ^ (&t as *const u64 as u64)
}

fn seed_state(mut s: u64) -> [u64; 4] {
    let mut st = [0u64; 4];
    for x in st.iter_mut() {
        // splitmix64
        s = s.wrapping_add(0x9E3779B97F4A7C15);
        let mut z = s;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58476D1CE4E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D049BB133111EB);
        *x = z ^ (z >> 31);
    }
    st
}

pub fn next_u64() -> u64 {
    RNG.with(|r| {
        let mut s = r.get();
        let result = s[1].wrapping_mul(5).rotate_left(7).wrapping_mul(9);
        let t = s[1] << 17;
        s[2] ^= s[0];
        s[3] ^= s[1];
        s[1] ^= s[2];
        s[0] ^= s[3];
        s[2] ^= t;
        s[3] = s[3].rotate_left(45);
        r.set(s);
        result
    })
}

pub fn next_f64() -> f64 {
    (next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
}

#[no_mangle]
pub extern "C" fn nova_random_f64() -> f64 {
    next_f64()
}

/// uniform integer in [lo, hi)
#[no_mangle]
pub extern "C" fn nova_random_int(lo: i64, hi: i64) -> i64 {
    if hi <= lo {
        crate::fatal(&format!("random.int: empty range [{lo}, {hi})"));
    }
    let span = (hi as i128 - lo as i128) as u128;
    lo + ((next_u64() as u128 % span) as i64)
}

#[no_mangle]
pub extern "C" fn nova_random_seed(seed: i64) {
    RNG.with(|r| r.set(seed_state(seed as u64)));
}

#[no_mangle]
pub unsafe extern "C" fn nova_fs_read(path: *const NStr, err: *mut *const NStr) -> *const NStr {
    let p = as_str(path);
    match std::fs::read(p) {
        Ok(b) => {
            if std::str::from_utf8(&b).is_err() {
                *err = crate::make_error(&format!("{p}: file is not valid UTF-8"));
                return new_str("");
            }
            new_bytes(&b)
        }
        Err(e) => {
            *err = crate::make_error(&format!("{p}: {e}"));
            new_str("")
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_fs_write(path: *const NStr, data: *const NStr) -> *const NStr {
    let p = as_str(path);
    match std::fs::write(p, crate::string::bytes(data)) {
        Ok(()) => std::ptr::null(),
        Err(e) => crate::make_error(&format!("{p}: {e}")),
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_fs_exists(path: *const NStr) -> bool {
    std::path::Path::new(as_str(path)).exists()
}

#[no_mangle]
pub extern "C" fn nova_os_args() -> *mut crate::array::NArr {
    let _nogc = crate::gc::NoGc::new();
    let v: Vec<*const NStr> = crate::args().iter().map(|s| new_str(s)).collect();
    from_vec(&v, false)
}

#[no_mangle]
pub extern "C" fn nova_os_exit(code: i64) {
    crate::nova_rt_shutdown();
    std::process::exit(code as i32);
}

#[no_mangle]
pub unsafe extern "C" fn nova_os_env(name: *const NStr) -> *const NStr {
    new_str(&std::env::var(as_str(name)).unwrap_or_default())
}

/// File handle: a GC object whose finaliser closes the file if the
/// program did not (`close()` or `using` give deterministic cleanup).
pub struct NFile {
    file: std::sync::Mutex<Option<std::fs::File>>,
    path: String,
    err: Option<String>,
}

#[no_mangle]
pub unsafe extern "C" fn nova_fs_open(path: *const NStr) -> *mut NFile {
    let p = as_str(path).to_string();
    let (file, err) = match std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&p) {
        Ok(f) => (Some(f), None),
        Err(e) => match std::fs::File::open(&p) {
            Ok(f) => (Some(f), None),
            Err(_) => (None, Some(format!("{p}: {e}"))),
        },
    };
    crate::gc::new_native(NFile { file: std::sync::Mutex::new(file), path: p, err }, crate::gc::trace_nothing)
}

#[no_mangle]
pub unsafe extern "C" fn nova_file_read(f: *mut NFile) -> *const NStr {
    use std::io::{Read, Seek};
    let mut g = (*f).file.lock().unwrap();
    match g.as_mut() {
        Some(file) => {
            let _ = file.seek(std::io::SeekFrom::Start(0));
            let mut s = String::new();
            let _ = file.read_to_string(&mut s);
            new_str(&s)
        }
        None => crate::fatal(&format!("read from a closed or unopened file {}", (*f).path)),
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_file_write(f: *mut NFile, s: *const NStr) -> *const NStr {
    use std::io::Write;
    let mut g = (*f).file.lock().unwrap();
    match g.as_mut() {
        Some(file) => match file.write_all(crate::string::bytes(s)) {
            Ok(()) => std::ptr::null(),
            Err(e) => crate::make_error(&format!("{}: {e}", (*f).path)),
        },
        None => crate::make_error(&format!("{}: file is closed", (*f).path)),
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_file_close(f: *mut NFile) {
    (*f).file.lock().unwrap().take();
}

#[no_mangle]
pub unsafe extern "C" fn nova_file_error(f: *mut NFile) -> *const NStr {
    match &(*f).err {
        Some(e) => crate::make_error(e),
        None => std::ptr::null(),
    }
}
