//! Garbage collector: non-moving, stop-the-world mark-and-sweep.
//!
//! * **Heap.** Small objects (≤ 2 KiB) live in 256 KiB chunks split into
//!   fixed-size blocks per size class, with allocation/mark/no-scan/native
//!   bitmaps. Larger objects are allocated individually. Every object's
//!   start and size are known exactly, so interior pointers resolve to
//!   their object.
//! * **Object kinds.** `Scan` objects (closures, environments, structs,
//!   array headers and element buffers that may hold references) are
//!   scanned word by word. `NoScan` objects (string bytes, numeric array
//!   buffers) are never scanned. `Native` objects (tensors, maps, channels,
//!   futures, files) are runtime structs stored inline in the GC heap with a
//!   precise `trace` function and a finaliser that runs when they die.
//! * **Roots.** Thread stacks and callee-saved registers are scanned
//!   conservatively (any word that points into an allocated object keeps
//!   it alive); globals are registered by the generated code; the runtime
//!   pins objects it hands to other threads (spawned closures, deferred
//!   calls, HTTP handlers). Conservative roots can only retain extra memory,
//!   never free live memory.
//! * **Stopping the world.** Mutator threads are registered. A collector
//!   sets `nova_gc_flag`; threads stop at safepoints (allocation, loop
//!   back-edges in generated code) or are already in a *safe region* (any
//!   blocking runtime call). Parallel kernels inhibit collection while they
//!   run, because pool threads are not registered.
//!
//! Configuration (environment, set by `nova run --gc=... --gc-stats
//! --memory-limit=...`): `NOVA_GC=auto|stress|off`, `NOVA_GC_STATS=1`,
//! `NOVA_MEMORY_LIMIT=<bytes>`.

use std::cell::{Cell, UnsafeCell};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Instant;

/// Mark block `p` allocated and zero it (no heap lock needed).
unsafe fn claim_block(p: usize, kind: Kind, native: bool) {
    let meta = &*(*((p & !(CHUNK - 1)) as *const usize) as *const ChunkMeta);
    let i = (p - meta.base - HDR) / meta.bsize;
    std::ptr::write_bytes(p as *mut u8, 0, meta.bsize);
    if kind == Kind::NoScan {
        set(&meta.noscan, i, true);
    }
    if native {
        set(&meta.native, i, true);
    }
    set(&meta.alloc, i, true);
}

const REFILL: usize = 32;

/// Thread-local fast path: pop a reserved block, refilling the cache from
/// the shared free list (one heap lock per REFILL allocations).
fn tl_alloc(size: usize, kind: Kind) -> Option<*mut u8> {
    if mode() == Mode::Stress {
        // stress testing: every allocation takes the collecting slow path
        return None;
    }
    let r = me()?;
    let c = class_of(size);
    if unsafe { (*r.cache.get())[c].is_empty() } {
        // flush this thread's allocation accounting; maybe collect first
        let bytes = TL_BYTES.with(|b| b.replace(0));
        ALLOCATED_TOTAL.fetch_add(bytes, Relaxed);
        if should_collect(bytes) {
            collect_if_possible();
        }
    }
    let cache = unsafe { &mut (*r.cache.get())[c] };
    if cache.is_empty() {
        let mut hg = heap();
        let h = hg.as_mut().unwrap();
        for _ in 0..REFILL {
            if h.free[c].is_empty() {
                h.new_chunk(c);
            }
            cache.push(h.free[c].pop().unwrap());
        }
    }
    let p = cache.pop()?;
    unsafe { claim_block(p, kind, false) };
    Some(p as *mut u8)
}

/// Read by generated code at loop back-edges.
#[no_mangle]
pub static nova_gc_flag: AtomicU32 = AtomicU32::new(0);

const CHUNK: usize = 256 * 1024;
const HDR: usize = 64;
const CLASSES: [usize; 14] = [16, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024, 1536, 2048];
const MAX_SMALL: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Scan,
    NoScan,
}

pub type TraceFn = unsafe fn(*mut u8, &mut Marker);
pub type DropFn = unsafe fn(*mut u8);

struct ChunkMeta {
    base: usize,
    class: usize,
    bsize: usize,
    nblocks: usize,
    alloc: Vec<AtomicU64>,
    mark: Vec<AtomicU64>,
    noscan: Vec<AtomicU64>,
    native: Vec<AtomicU64>,
}

#[inline]
fn bit(v: &[AtomicU64], i: usize) -> bool {
    v[i >> 6].load(Relaxed) >> (i & 63) & 1 == 1
}
#[inline]
fn set(v: &[AtomicU64], i: usize, on: bool) {
    if on {
        v[i >> 6].fetch_or(1 << (i & 63), Relaxed);
    } else {
        v[i >> 6].fetch_and(!(1 << (i & 63)), Relaxed);
    }
}

struct Large {
    size: usize,
    mark: bool,
    noscan: bool,
    native: bool,
}

type FastMap<K, V> = HashMap<K, V, std::hash::BuildHasherDefault<crate::map::FastHasher>>;

struct Heap {
    chunks: FastMap<usize, Box<ChunkMeta>>,
    /// address range covered by chunks and large objects (quick rejection)
    lo: usize,
    hi: usize,
    free: [Vec<usize>; CLASSES.len()],
    large: BTreeMap<usize, Large>,
    natives: FastMap<usize, (TraceFn, DropFn)>,
    roots: Vec<(usize, usize)>,
    pins: HashMap<usize, usize>,
}

unsafe impl Send for Heap {}

pub struct Stats {
    pub collections: u64,
    pub total_pause_ns: u64,
    pub max_pause_ns: u64,
    pub freed_bytes: u64,
    pub allocated_bytes: u64,
    pub live_bytes: u64,
    pub heap_bytes: u64,
    pub peak_heap_bytes: u64,
    pub external_bytes: i64,
}

static HEAP: Mutex<Option<Heap>> = Mutex::new(None);
static STATS: Mutex<Stats> = Mutex::new(Stats {
    collections: 0,
    total_pause_ns: 0,
    max_pause_ns: 0,
    freed_bytes: 0,
    allocated_bytes: 0,
    live_bytes: 0,
    heap_bytes: 0,
    peak_heap_bytes: 0,
    external_bytes: 0,
});
/// bytes allocated (GC heap + external) since the last collection
static SINCE_GC: AtomicUsize = AtomicUsize::new(0);
static THRESHOLD: AtomicUsize = AtomicUsize::new(8 << 20);
static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);
static ALLOCATED_TOTAL: AtomicUsize = AtomicUsize::new(0);
/// >0 while parallel kernels run on unregistered pool threads
static INHIBIT: AtomicI64 = AtomicI64::new(0);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Auto,
    Stress,
    Off,
}

fn mode() -> Mode {
    static M: OnceLock<Mode> = OnceLock::new();
    *M.get_or_init(|| match std::env::var("NOVA_GC").as_deref() {
        Ok("stress") => Mode::Stress,
        Ok("off") => Mode::Off,
        _ => Mode::Auto,
    })
}

fn memory_limit() -> usize {
    static L: OnceLock<usize> = OnceLock::new();
    *L.get_or_init(|| std::env::var("NOVA_MEMORY_LIMIT").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX))
}

fn heap() -> MutexGuard<'static, Option<Heap>> {
    let mut g = HEAP.lock().unwrap_or_else(|e| e.into_inner());
    if g.is_none() {
        *g = Some(Heap {
            chunks: FastMap::default(),
            lo: usize::MAX,
            hi: 0,
            free: Default::default(),
            large: BTreeMap::new(),
            natives: FastMap::default(),
            roots: vec![],
            pins: HashMap::new(),
        });
    }
    g
}

fn class_of(size: usize) -> usize {
    CLASSES.iter().position(|c| *c >= size).unwrap()
}

impl Heap {
    fn new_chunk(&mut self, class: usize) {
        let layout = std::alloc::Layout::from_size_align(CHUNK, CHUNK).unwrap();
        let base = unsafe { std::alloc::alloc(layout) } as usize;
        if base == 0 {
            crate::fatal("out of memory (cannot map a new heap chunk)");
        }
        let bsize = CLASSES[class];
        let nblocks = (CHUNK - HDR) / bsize;
        let words = nblocks.div_ceil(64);
        let meta = Box::new(ChunkMeta {
            base,
            class,
            bsize,
            nblocks,
            alloc: (0..words).map(|_| AtomicU64::new(0)).collect(),
            mark: (0..words).map(|_| AtomicU64::new(0)).collect(),
            noscan: (0..words).map(|_| AtomicU64::new(0)).collect(),
            native: (0..words).map(|_| AtomicU64::new(0)).collect(),
        });
        // header word: pointer to metadata (used by the allocation fast path)
        unsafe { *(base as *mut usize) = &*meta as *const ChunkMeta as usize };
        for i in (0..nblocks).rev() {
            self.free[class].push(base + HDR + i * bsize);
        }
        self.chunks.insert(base, meta);
        self.lo = self.lo.min(base);
        self.hi = self.hi.max(base + CHUNK);
        let mut s = STATS.lock().unwrap();
        s.heap_bytes += CHUNK as u64;
        s.peak_heap_bytes = s.peak_heap_bytes.max(s.heap_bytes);
    }

    fn alloc(&mut self, size: usize, kind: Kind, native: Option<(TraceFn, DropFn)>) -> *mut u8 {
        let size = size.max(1);
        let p = if size <= MAX_SMALL {
            let c = class_of(size);
            if self.free[c].is_empty() {
                self.new_chunk(c);
            }
            let p = self.free[c].pop().unwrap();
            unsafe { claim_block(p, kind, native.is_some()) };
            p
        } else {
            let layout = std::alloc::Layout::from_size_align(size, 16).unwrap();
            let p = unsafe { std::alloc::alloc_zeroed(layout) } as usize;
            if p == 0 {
                crate::fatal(&format!("out of memory allocating {size} bytes"));
            }
            self.large.insert(p, Large { size, mark: false, noscan: kind == Kind::NoScan, native: native.is_some() });
            self.lo = self.lo.min(p);
            self.hi = self.hi.max(p + size);
            let mut s = STATS.lock().unwrap();
            s.heap_bytes += size as u64;
            s.peak_heap_bytes = s.peak_heap_bytes.max(s.heap_bytes);
            p
        };
        if let Some(n) = native {
            self.natives.insert(p, n);
        }
        p as *mut u8
    }

    /// Resolve a possibly-interior address to (object start, size, noscan, native).
    fn find(&self, addr: usize) -> Option<(usize, usize, bool, bool)> {
        if addr < self.lo || addr >= self.hi {
            return None;
        }
        let base = addr & !(CHUNK - 1);
        if let Some(m) = self.chunks.get(&base) {
            if addr < base + HDR {
                return None;
            }
            let i = (addr - base - HDR) / m.bsize;
            if i >= m.nblocks || !bit(&m.alloc, i) {
                return None;
            }
            return Some((base + HDR + i * m.bsize, m.bsize, bit(&m.noscan, i), bit(&m.native, i)));
        }
        if self.large.is_empty() {
            return None;
        }
        let (start, l) = self.large.range(..=addr).next_back()?;
        if addr < start + l.size {
            Some((*start, l.size, l.noscan, l.native))
        } else {
            None
        }
    }

    /// Set the mark bit; returns true if newly marked.
    fn mark_obj(&mut self, start: usize) -> bool {
        let base = start & !(CHUNK - 1);
        if let Some(m) = self.chunks.get(&base) {
            let i = (start - base - HDR) / m.bsize;
            if bit(&m.mark, i) {
                return false;
            }
            set(&m.mark, i, true);
            return true;
        }
        match self.large.get_mut(&start) {
            Some(l) if !l.mark => {
                l.mark = true;
                true
            }
            _ => false,
        }
    }
}

/// Passed to trace functions of native objects.
pub struct Marker<'h> {
    heap: &'h mut Heap,
    work: Vec<(usize, usize, bool, bool)>,
}

impl Marker<'_> {
    /// Treat `word` as a possible reference.
    pub fn mark_word(&mut self, word: usize) {
        if word < 4096 {
            return;
        }
        if let Some((start, size, noscan, native)) = self.heap.find(word) {
            if self.heap.mark_obj(start) {
                self.work.push((start, size, noscan, native));
            }
        }
    }
    pub fn mark_ptr<T>(&mut self, p: *const T) {
        self.mark_word(p as usize)
    }
    fn scan_range(&mut self, lo: usize, hi: usize) {
        let mut a = (lo + 7) & !7;
        while a + 8 <= hi {
            let w = unsafe { std::ptr::read_volatile(a as *const usize) };
            self.mark_word(w);
            a += 8;
        }
    }
    fn drain(&mut self) {
        while let Some((start, size, noscan, native)) = self.work.pop() {
            if native {
                if let Some((trace, _)) = self.heap.natives.get(&start).copied() {
                    unsafe { trace(start as *mut u8, self) };
                }
            } else if !noscan {
                self.scan_range(start, start + size);
            }
        }
    }
}

// ------------------------------------------------------------------ threads

const SAFE: u8 = 1;
const RUNNING: u8 = 0;

pub struct ThreadRec {
    /// per-size-class blocks reserved by this thread (not yet allocated)
    cache: UnsafeCell<[Vec<usize>; CLASSES.len()]>,
    stack_top: usize,
    sp: AtomicUsize,
    regs: UnsafeCell<[usize; 16]>,
    state: AtomicU8,
}
unsafe impl Sync for ThreadRec {}
unsafe impl Send for ThreadRec {}

static REGISTRY: Mutex<Vec<Arc<ThreadRec>>> = Mutex::new(Vec::new());
static RESUME_LOCK: Mutex<u64> = Mutex::new(0);
static RESUME: Condvar = Condvar::new();

thread_local! {
    static ME: UnsafeCell<Option<Arc<ThreadRec>>> = const { UnsafeCell::new(None) };
    static SAFE_DEPTH: Cell<u32> = const { Cell::new(0) };
}

fn me() -> Option<&'static ThreadRec> {
    ME.with(|m| unsafe { (*m.get()).as_ref().map(|a| &*(Arc::as_ptr(a))) })
}

/// Spill callee-saved registers into `out` so the collector can scan them.
#[inline(never)]
fn capture_regs(out: &mut [usize; 16]) {
    #[cfg(target_arch = "x86_64")]
    unsafe {
        std::arch::asm!(
            "mov [{0}], rbx", "mov [{0}+8], rbp", "mov [{0}+16], r12", "mov [{0}+24], r13", "mov [{0}+32], r14", "mov [{0}+40], r15",
            in(reg) out.as_mut_ptr(), options(nostack, preserves_flags)
        );
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!(
            "stp x19, x20, [{0}]", "stp x21, x22, [{0}, #16]", "stp x23, x24, [{0}, #32]", "stp x25, x26, [{0}, #48]", "stp x27, x28, [{0}, #64]", "str x29, [{0}, #80]",
            in(reg) out.as_mut_ptr(), options(nostack, preserves_flags)
        );
    }
}

#[inline(always)]
fn current_sp() -> usize {
    let x = 0u8;
    std::hint::black_box(&x) as *const u8 as usize
}

fn stack_top() -> usize {
    #[cfg(target_os = "linux")]
    unsafe {
        let mut attr: libc::pthread_attr_t = std::mem::zeroed();
        if libc::pthread_getattr_np(libc::pthread_self(), &mut attr) == 0 {
            let mut addr: *mut libc::c_void = std::ptr::null_mut();
            let mut size: libc::size_t = 0;
            libc::pthread_attr_getstack(&attr, &mut addr, &mut size);
            libc::pthread_attr_destroy(&mut attr);
            return addr as usize + size;
        }
    }
    // fallback: a generous margin above the current frame
    current_sp() + (64 << 10)
}

/// Register the calling thread as a mutator (idempotent).
pub fn register_thread() {
    if me().is_some() {
        return;
    }
    let rec = Arc::new(ThreadRec {
        cache: UnsafeCell::new(Default::default()),
        stack_top: stack_top(),
        sp: AtomicUsize::new(0),
        regs: UnsafeCell::new([0; 16]),
        state: AtomicU8::new(RUNNING),
    });
    let mut reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    reg.push(rec.clone());
    drop(reg);
    ME.with(|m| unsafe { *m.get() = Some(rec) });
    // if a collection is running right now, wait for it
    poll();
}

pub fn unregister_thread() {
    let Some(r) = me() else { return };
    r.state.store(SAFE, SeqCst);
    let ptr = r as *const ThreadRec;
    let mut reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    reg.retain(|x| Arc::as_ptr(x) != ptr);
    drop(reg);
    ME.with(|m| unsafe { *m.get() = None });
}

fn record_stopped_state(r: &ThreadRec) {
    unsafe { capture_regs(&mut *r.regs.get()) };
    r.sp.store(current_sp(), SeqCst);
}

/// Enter a region in which this thread does not touch the GC heap (it is
/// blocked in the runtime). The collector may run meanwhile.
pub fn enter_safe() {
    let Some(r) = me() else { return };
    let d = SAFE_DEPTH.with(|c| {
        let v = c.get();
        c.set(v + 1);
        v
    });
    if d == 0 {
        record_stopped_state(r);
        r.state.store(SAFE, SeqCst);
    }
}

/// Leave a safe region; waits if a collection is in progress. Must not be
/// called while holding a runtime lock.
pub fn exit_safe() {
    let Some(r) = me() else { return };
    let d = SAFE_DEPTH.with(|c| {
        let v = c.get() - 1;
        c.set(v);
        v
    });
    if d > 0 {
        return;
    }
    loop {
        r.state.store(RUNNING, SeqCst);
        if nova_gc_flag.load(SeqCst) == 0 {
            return;
        }
        record_stopped_state(r);
        r.state.store(SAFE, SeqCst);
        wait_for_gc_end();
    }
}

fn wait_for_gc_end() {
    let mut g = RESUME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    while nova_gc_flag.load(SeqCst) != 0 {
        g = RESUME.wait_timeout(g, std::time::Duration::from_millis(5)).unwrap().0;
    }
}

/// Safepoint: called from generated code when `nova_gc_flag` is set.
#[no_mangle]
pub extern "C" fn nova_gc_safepoint() {
    poll();
}

#[inline]
fn poll() {
    if nova_gc_flag.load(Relaxed) == 0 {
        return;
    }
    let Some(r) = me() else { return };
    if SAFE_DEPTH.with(|c| c.get()) > 0 {
        return;
    }
    record_stopped_state(r);
    r.state.store(SAFE, SeqCst);
    wait_for_gc_end();
    loop {
        r.state.store(RUNNING, SeqCst);
        if nova_gc_flag.load(SeqCst) == 0 {
            return;
        }
        record_stopped_state(r);
        r.state.store(SAFE, SeqCst);
        wait_for_gc_end();
    }
}

/// RAII guard: collection is deferred while it lives (parallel regions).
pub struct NoGc;
impl NoGc {
    pub fn new() -> NoGc {
        INHIBIT.fetch_add(1, SeqCst);
        NoGc
    }
}
impl Default for NoGc {
    fn default() -> Self {
        Self::new()
    }
}
impl Drop for NoGc {
    fn drop(&mut self) {
        INHIBIT.fetch_sub(1, SeqCst);
    }
}

// ------------------------------------------------------------------ allocation API

fn should_collect(size: usize) -> bool {
    let n = ALLOC_COUNT.fetch_add(1, Relaxed);
    let since = SINCE_GC.fetch_add(size, Relaxed) + size;
    match mode() {
        Mode::Off => false,
        Mode::Stress => n.is_multiple_of(2),
        Mode::Auto => since >= THRESHOLD.load(Relaxed),
    }
}

pub fn alloc(size: usize, kind: Kind) -> *mut u8 {
    alloc_impl(size, kind, None)
}

thread_local! {
    static TL_BYTES: Cell<usize> = const { Cell::new(0) };
}

fn alloc_impl(size: usize, kind: Kind, native: Option<(TraceFn, DropFn)>) -> *mut u8 {
    poll();
    if size <= MAX_SMALL && native.is_none() {
        TL_BYTES.with(|b| b.set(b.get() + size));
        if let Some(p) = tl_alloc(size, kind) {
            return p;
        }
    }
    ALLOCATED_TOTAL.fetch_add(size, Relaxed);
    if should_collect(size) {
        collect_if_possible();
    }
    let mut h = heap();
    h.as_mut().unwrap().alloc(size, kind, native)
}

/// Allocate a runtime object in the GC heap with a precise trace function
/// and a finaliser (`Drop` of `T`).
pub fn new_native<T>(value: T, trace: TraceFn) -> *mut T {
    unsafe fn drop_it<T>(p: *mut u8) {
        std::ptr::drop_in_place(p as *mut T)
    }
    let p = alloc_impl(std::mem::size_of::<T>().max(8), Kind::Scan, Some((trace, drop_it::<T> as DropFn))) as *mut T;
    unsafe { std::ptr::write(p, value) };
    p
}

/// No-op trace for native objects without references.
pub unsafe fn trace_nothing(_: *mut u8, _: &mut Marker) {}

/// Account for memory owned by GC objects but allocated elsewhere
/// (e.g. tensor data); positive when allocated, negative when freed.
pub fn external(bytes: i64) {
    if bytes > 0 {
        SINCE_GC.fetch_add(bytes as usize, Relaxed);
    }
    STATS.lock().unwrap().external_bytes += bytes;
}

pub fn add_root(addr: usize, size: usize) {
    heap().as_mut().unwrap().roots.push((addr, addr + size));
}

pub fn pin(p: *const u8) {
    if p.is_null() {
        return;
    }
    *heap().as_mut().unwrap().pins.entry(p as usize).or_insert(0) += 1;
}

pub fn unpin(p: *const u8) {
    if p.is_null() {
        return;
    }
    let mut h = heap();
    let pins = &mut h.as_mut().unwrap().pins;
    if let Some(c) = pins.get_mut(&(p as usize)) {
        *c -= 1;
        if *c == 0 {
            pins.remove(&(p as usize));
        }
    }
}

// ------------------------------------------------------------------ collection

fn collect_if_possible() {
    if INHIBIT.load(SeqCst) > 0 || me().is_none() {
        return;
    }
    collect(false);
}

/// Run a full collection (explicit requests ignore the inhibit counter only
/// if no parallel region is active).
pub fn collect(explicit: bool) {
    if mode() == Mode::Off && !explicit {
        return;
    }
    let Some(r) = me() else { return };
    if INHIBIT.load(SeqCst) > 0 {
        return;
    }
    // become the collector, or wait for the one already running
    if nova_gc_flag.compare_exchange(0, 1, SeqCst, SeqCst).is_err() {
        poll();
        return;
    }
    let t0 = Instant::now();
    record_stopped_state(r);
    let my_sp = current_sp();
    let reg = REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    // wait until every other mutator is stopped
    for t in reg.iter() {
        if std::ptr::eq(Arc::as_ptr(t), r) {
            continue;
        }
        let mut spins = 0u32;
        while t.state.load(SeqCst) != SAFE {
            spins += 1;
            if spins < 200 {
                std::hint::spin_loop();
            } else {
                std::thread::yield_now();
            }
        }
    }
    // a parallel region started after we raised the flag: its pool threads may
    // hold references we cannot see, so give up this cycle
    if INHIBIT.load(SeqCst) > 0 {
        drop(reg);
        let _g = RESUME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        nova_gc_flag.store(0, SeqCst);
        RESUME.notify_all();
        r.state.store(RUNNING, SeqCst);
        return;
    }
    let mut hg = heap();
    let h = hg.as_mut().unwrap();
    // mark
    let mut m = Marker { heap: h, work: Vec::with_capacity(1024) };
    for t in reg.iter() {
        let (lo, hi) = if std::ptr::eq(Arc::as_ptr(t), r) { (my_sp.min(t.sp.load(SeqCst)), t.stack_top) } else { (t.sp.load(SeqCst), t.stack_top) };
        let regs = unsafe { *t.regs.get() };
        for w in regs {
            m.mark_word(w);
        }
        if lo > 0 && lo < hi {
            m.scan_range(lo, hi);
        }
        m.drain();
    }
    let roots = m.heap.roots.clone();
    for (lo, hi) in roots {
        m.scan_range(lo, hi);
    }
    let pins: Vec<usize> = m.heap.pins.keys().copied().collect();
    for p in pins {
        m.mark_word(p);
    }
    m.drain();
    // sweep
    let (freed, live) = sweep(h, &reg);
    let heap_bytes = h.chunks.len() * CHUNK + h.large.values().map(|l| l.size).sum::<usize>();
    drop(hg);
    let pause = t0.elapsed().as_nanos() as u64;
    let ext = {
        let mut s = STATS.lock().unwrap();
        s.collections += 1;
        s.total_pause_ns += pause;
        s.max_pause_ns = s.max_pause_ns.max(pause);
        s.freed_bytes += freed as u64;
        s.live_bytes = live as u64;
        s.heap_bytes = heap_bytes as u64;
        s.external_bytes
    };
    // next collection after the heap (including external memory) doubles
    let live_total = live + ext.max(0) as usize;
    THRESHOLD.store(live_total.max(8 << 20), Relaxed);
    SINCE_GC.store(0, Relaxed);
    drop(reg);
    {
        let _g = RESUME_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        nova_gc_flag.store(0, SeqCst);
        RESUME.notify_all();
    }
    r.state.store(RUNNING, SeqCst);
    if live_total > memory_limit() {
        crate::fatal(&format!("out of memory: live heap {} bytes exceeds the memory limit of {} bytes", live_total, memory_limit()));
    }
}

fn sweep(h: &mut Heap, threads: &[Arc<ThreadRec>]) -> (usize, usize) {
    let mut freed = 0;
    let mut live = 0;
    let mut dead_natives: Vec<usize> = vec![];
    for f in h.free.iter_mut() {
        f.clear();
    }
    let mut empty: Vec<usize> = vec![];
    let mut empty_per_class = [0usize; CLASSES.len()];
    // blocks cached by threads are unallocated: drop every cache, the sweep
    // below returns them to the shared free lists
    for t in threads {
        unsafe { (*t.cache.get()).iter_mut().for_each(|c| c.clear()) };
    }
    for m in h.chunks.values_mut() {
        for i in 0..m.nblocks {
            let p = m.base + HDR + i * m.bsize;
            if bit(&m.alloc, i) {
                if bit(&m.mark, i) {
                    set(&m.mark, i, false);
                    live += m.bsize;
                    continue;
                }
                if bit(&m.native, i) {
                    dead_natives.push(p);
                }
                set(&m.alloc, i, false);
                set(&m.native, i, false);
                set(&m.noscan, i, false);
                freed += m.bsize;
            }
        }
        let any_live = m.alloc.iter().any(|w| w.load(Relaxed) != 0);
        if !any_live {
            empty_per_class[m.class] += 1;
            if empty_per_class[m.class] > 2 {
                empty.push(m.base);
                continue;
            }
        }
        for i in (0..m.nblocks).rev() {
            if !bit(&m.alloc, i) {
                h.free[m.class].push(m.base + HDR + i * m.bsize);
            }
        }
    }
    let large_dead: Vec<usize> = h.large.iter().filter(|(_, l)| !l.mark).map(|(a, _)| *a).collect();
    for l in h.large.values_mut() {
        if l.mark {
            l.mark = false;
            live += l.size;
        }
    }
    // finalise dead native objects (before their memory is reused)
    for p in dead_natives.iter().chain(large_dead.iter().filter(|a| h.large[a].native)) {
        if let Some((_, drop)) = h.natives.remove(p) {
            unsafe { drop(*p as *mut u8) };
        }
    }
    for a in large_dead {
        let l = h.large.remove(&a).unwrap();
        freed += l.size;
        unsafe { std::alloc::dealloc(a as *mut u8, std::alloc::Layout::from_size_align(l.size, 16).unwrap()) };
    }
    for b in empty {
        h.chunks.remove(&b);
        unsafe { std::alloc::dealloc(b as *mut u8, std::alloc::Layout::from_size_align(CHUNK, CHUNK).unwrap()) };
    }
    (freed, live)
}

// ------------------------------------------------------------------ C ABI + reporting

#[no_mangle]
pub extern "C" fn nova_gc_add_root(addr: *const u8, size: i64) {
    add_root(addr as usize, size as usize)
}

#[no_mangle]
pub extern "C" fn nova_gc_collect() {
    collect(true);
}

pub fn snapshot() -> (u64, u64, u64, u64, u64, u64, u64, i64) {
    let s = STATS.lock().unwrap();
    (s.collections, s.total_pause_ns, s.max_pause_ns, s.live_bytes, s.heap_bytes, ALLOCATED_TOTAL.load(Relaxed) as u64, s.peak_heap_bytes, s.external_bytes)
}

pub fn stats_string() -> String {
    let (n, tp, mp, live, heap, alloc, peak, ext) = snapshot();
    format!(
        "gc: {n} collections, total pause {:.2} ms, max pause {:.2} ms, live {} KiB, heap {} KiB (peak {} KiB), allocated {} KiB total, external {} KiB, mode {}",
        tp as f64 / 1e6,
        mp as f64 / 1e6,
        live / 1024,
        heap / 1024,
        peak / 1024,
        alloc / 1024,
        ext / 1024,
        match mode() {
            Mode::Auto => "auto",
            Mode::Stress => "stress",
            Mode::Off => "off",
        }
    )
}

pub fn report_at_exit() {
    if std::env::var("NOVA_GC_STATS").is_ok_and(|v| v != "0") {
        eprintln!("[nova] {}", stats_string());
    }
}

#[no_mangle]
pub extern "C" fn nova_gc_stats() -> *const crate::NStr {
    crate::string::new_str(&stats_string())
}
#[no_mangle]
pub extern "C" fn nova_gc_heap_bytes() -> i64 {
    snapshot().4 as i64
}
#[no_mangle]
pub extern "C" fn nova_gc_live_bytes() -> i64 {
    snapshot().3 as i64
}
#[no_mangle]
pub extern "C" fn nova_gc_collections() -> i64 {
    snapshot().0 as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocate_collect_and_reuse() {
        register_thread();
        // garbage: not referenced from anywhere
        for _ in 0..20_000 {
            let p = alloc(64, Kind::Scan);
            assert!(!p.is_null());
        }
        // keep one object alive through a registered root
        let keep = Box::new([0usize; 1]);
        let obj = alloc(100, Kind::Scan);
        unsafe { *(obj as *mut u64) = 0xdead_beef };
        let root = Box::into_raw(keep);
        unsafe { (*root)[0] = obj as usize };
        add_root(root as usize, 8);
        collect(true);
        let (_, _, _, live, ..) = snapshot();
        assert!(live < 1 << 20, "garbage was not freed: live = {live}");
        assert_eq!(unsafe { *(obj as *mut u64) }, 0xdead_beef, "rooted object was overwritten");
        // interior pointers resolve to their object
        let h = heap();
        let found = h.as_ref().unwrap().find(obj as usize + 50).map(|f| f.0);
        assert_eq!(found, Some(obj as usize));
    }
}
