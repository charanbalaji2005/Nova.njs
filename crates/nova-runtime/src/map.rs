//! Insertion-ordered hash maps with integer (i64) or string keys and
//! fixed-size value slots.

use crate::array::{new_array, NArr};
use crate::string::{bytes, new_bytes, NStr};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

/// FxHash-style multiplicative hasher (fast, not DoS-resistant)
#[derive(Default)]
pub struct FastHasher(u64);
impl Hasher for FastHasher {
    fn finish(&self) -> u64 {
        // final avalanche so low bits are well mixed
        let mut h = self.0;
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51afd7ed558ccd);
        h ^= h >> 33;
        h
    }
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut b = [0u8; 8];
            b[..chunk.len()].copy_from_slice(chunk);
            self.write_u64(u64::from_le_bytes(b));
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_i64(&mut self, v: i64) {
        self.write_u64(v as u64)
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u64(v as u64)
    }
}
pub type Fast = BuildHasherDefault<FastHasher>;

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    I(i64),
    S(Vec<u8>),
}

pub struct NMap {
    int_index: HashMap<i64, usize, Fast>,
    str_index: HashMap<Vec<u8>, usize, Fast>,
    keys: Vec<Key>,
    /// values, `vsize` bytes each; stored in fixed chunks so slot pointers
    /// stay valid while the map grows
    chunks: Vec<*mut u8>,
    vsize: usize,
    string_keys: bool,
    key_strs: Vec<*const NStr>,
}

const CHUNK: usize = 64;

enum KeyRef<'a> {
    I(i64),
    S(&'a [u8]),
}

impl NMap {
    fn slot_ptr(&self, i: usize) -> *mut u8 {
        unsafe { self.chunks[i / CHUNK].add((i % CHUNK) * self.vsize) }
    }
    fn find(&self, k: &KeyRef) -> Option<usize> {
        match k {
            KeyRef::I(v) => self.int_index.get(v).copied(),
            KeyRef::S(b) => self.str_index.get(*b).copied(),
        }
    }
    fn insert(&mut self, k: KeyRef, sk: *const NStr) -> *mut u8 {
        if let Some(i) = self.find(&k) {
            return self.slot_ptr(i);
        }
        let i = self.keys.len();
        if i.is_multiple_of(CHUNK) {
            self.chunks.push(crate::alloc_bytes(CHUNK * self.vsize.max(1)));
        }
        let k = match k {
            KeyRef::I(v) => {
                self.int_index.insert(v, i);
                Key::I(v)
            }
            KeyRef::S(b) => {
                self.str_index.insert(b.to_vec(), i);
                Key::S(b.to_vec())
            }
        };
        self.keys.push(k);
        self.key_strs.push(sk);
        let p = self.slot_ptr(i);
        unsafe { std::ptr::write_bytes(p, 0, self.vsize) };
        p
    }
    fn get(&self, k: &KeyRef) -> *mut u8 {
        match self.find(k) {
            Some(i) => self.slot_ptr(i),
            None => std::ptr::null_mut(),
        }
    }
    fn reindex(&mut self, k: &Key, i: usize) {
        match k {
            Key::I(v) => {
                self.int_index.insert(*v, i);
            }
            Key::S(b) => {
                self.str_index.insert(b.clone(), i);
            }
        }
    }
    fn delete(&mut self, k: &KeyRef) {
        let removed = match k {
            KeyRef::I(v) => self.int_index.remove(v),
            KeyRef::S(b) => self.str_index.remove(*b),
        };
        if let Some(i) = removed {
            let last = self.keys.len() - 1;
            if i != last {
                unsafe { std::ptr::copy_nonoverlapping(self.slot_ptr(last), self.slot_ptr(i), self.vsize) };
                self.keys.swap(i, last);
                self.key_strs.swap(i, last);
                let moved = self.keys[i].clone();
                self.reindex(&moved, i);
            }
            self.keys.pop();
            self.key_strs.pop();
        }
    }
}

unsafe fn m<'a>(p: *mut NMap) -> &'a mut NMap {
    if p.is_null() {
        crate::fatal("use of a nil map");
    }
    &mut *p
}

/// GC trace: value chunks and string keys
unsafe fn trace_map(p: *mut u8, mk: &mut crate::gc::Marker) {
    let mm = &*(p as *const NMap);
    for c in &mm.chunks {
        mk.mark_ptr(*c);
    }
    for k in &mm.key_strs {
        mk.mark_ptr(*k);
    }
}

#[no_mangle]
pub extern "C" fn nova_map_new(key_kind: i32, vsize: i64) -> *mut NMap {
    crate::gc::new_native(
        NMap { int_index: HashMap::default(), str_index: HashMap::default(), keys: vec![], chunks: vec![], vsize: vsize as usize, string_keys: key_kind == 1, key_strs: vec![] },
        trace_map,
    )
}

#[no_mangle]
pub unsafe extern "C" fn nova_map_slot_i(mp: *mut NMap, k: i64) -> *mut u8 {
    m(mp).insert(KeyRef::I(k), std::ptr::null())
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_slot_s(mp: *mut NMap, k: *const NStr) -> *mut u8 {
    let ks = if k.is_null() { new_bytes(&[]) } else { k };
    m(mp).insert(KeyRef::S(bytes(k)), ks)
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_get_i(mp: *mut NMap, k: i64) -> *mut u8 {
    m(mp).get(&KeyRef::I(k))
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_get_s(mp: *mut NMap, k: *const NStr) -> *mut u8 {
    m(mp).get(&KeyRef::S(bytes(k)))
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_has_i(mp: *mut NMap, k: i64) -> bool {
    !m(mp).get(&KeyRef::I(k)).is_null()
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_has_s(mp: *mut NMap, k: *const NStr) -> bool {
    !m(mp).get(&KeyRef::S(bytes(k))).is_null()
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_delete_i(mp: *mut NMap, k: i64) {
    m(mp).delete(&KeyRef::I(k))
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_delete_s(mp: *mut NMap, k: *const NStr) {
    m(mp).delete(&KeyRef::S(bytes(k)))
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_len(mp: *mut NMap) -> i64 {
    if mp.is_null() {
        return 0;
    }
    (*mp).keys.len() as i64
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_keys(mp: *mut NMap, ksize: i64) -> *mut NArr {
    let mm = m(mp);
    let n = mm.keys.len();
    if mm.string_keys {
        let a = new_array(8, n as i64, false);
        std::ptr::copy_nonoverlapping(mm.key_strs.as_ptr() as *const u8, (*a).data, n * 8);
        return a;
    }
    let a = new_array(ksize, n as i64, true);
    for (i, k) in mm.keys.iter().enumerate() {
        if let Key::I(v) = k {
            let b = v.to_le_bytes();
            std::ptr::copy_nonoverlapping(b.as_ptr(), (*a).data.add(i * ksize as usize), ksize as usize);
        }
    }
    a
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_values(mp: *mut NMap) -> *mut NArr {
    let mm = m(mp);
    let n = mm.keys.len();
    let a = new_array(mm.vsize as i64, n as i64, false);
    for i in 0..n {
        std::ptr::copy_nonoverlapping(mm.slot_ptr(i), (*a).data.add(i * mm.vsize), mm.vsize);
    }
    a
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_key_at_i(mp: *mut NMap, i: i64) -> i64 {
    match &m(mp).keys[i as usize] {
        Key::I(v) => *v,
        Key::S(_) => 0,
    }
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_key_at_s(mp: *mut NMap, i: i64) -> *const NStr {
    m(mp).key_strs[i as usize]
}
#[no_mangle]
pub unsafe extern "C" fn nova_map_val_at(mp: *mut NMap, i: i64) -> *mut u8 {
    m(mp).slot_ptr(i as usize)
}
