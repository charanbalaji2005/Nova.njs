//! Tasks (`spawn`, `sync`, `group`), deferred calls and futures.
//!
//! Scheduling model: every spawned task runs on its own OS thread (1:1).
//! This is simpler than Go's M:N scheduler and documented as such; channel
//! operations may block freely because no task can starve a worker pool.
//!
//! Deadlock diagnostics: blocking operations register themselves; if every
//! live task is blocked and no channel/task progress happens for a short
//! grace period, the program aborts with a Go-style deadlock message.

use crate::Closure;
use std::cell::RefCell;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

struct TaskRec {
    group: i64,
    handle: JoinHandle<()>,
    done: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

static TASKS: Mutex<Vec<TaskRec>> = Mutex::new(Vec::new());
static NEXT_GROUP: AtomicI64 = AtomicI64::new(1);
/// live tasks including the main thread
pub static LIVE: AtomicI64 = AtomicI64::new(1);
pub static BLOCKED: AtomicI64 = AtomicI64::new(0);
pub static PROGRESS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static GROUPS: RefCell<Vec<i64>> = const { RefCell::new(Vec::new()) };
    static DEFERS: RefCell<Vec<*const Closure>> = const { RefCell::new(Vec::new()) };
}

struct SendPtr(*const Closure);
unsafe impl Send for SendPtr {}

pub fn progress() {
    PROGRESS.fetch_add(1, Ordering::Relaxed);
}

/// Called periodically by blocked threads. Aborts on a global deadlock.
pub fn check_deadlock(seen_progress: &mut (u64, u32)) {
    let p = PROGRESS.load(Ordering::Relaxed);
    let live = LIVE.load(Ordering::SeqCst);
    let blocked = BLOCKED.load(Ordering::SeqCst);
    if blocked >= live && p == seen_progress.0 {
        seen_progress.1 += 1;
        if seen_progress.1 >= 5 {
            crate::fatal("all tasks are asleep - deadlock! (every task is blocked on a channel, sync or await)");
        }
    } else {
        *seen_progress = (p, 0);
    }
}

pub struct BlockGuard;
impl BlockGuard {
    pub fn new() -> BlockGuard {
        BLOCKED.fetch_add(1, Ordering::SeqCst);
        BlockGuard
    }
}
impl Drop for BlockGuard {
    fn drop(&mut self) {
        BLOCKED.fetch_sub(1, Ordering::SeqCst);
    }
}
impl Default for BlockGuard {
    fn default() -> Self {
        Self::new()
    }
}

pub const POLL: Duration = Duration::from_millis(40);

#[no_mangle]
pub unsafe extern "C" fn nova_spawn(clo: *const Closure) {
    let group = GROUPS.with(|g| g.borrow().last().copied().unwrap_or(0));
    crate::gc::pin(clo as *const u8);
    let p = SendPtr(clo);
    LIVE.fetch_add(1, Ordering::SeqCst);
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done2 = done.clone();
    let h = std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let p = p;
            crate::gc::register_thread();
            unsafe { crate::call0(p.0) };
            crate::gc::unpin(p.0 as *const u8);
            crate::gc::unregister_thread();
            LIVE.fetch_sub(1, Ordering::SeqCst);
            progress();
            done2.store(true, Ordering::SeqCst);
            task_finished();
        })
        .unwrap_or_else(|e| crate::fatal(&format!("failed to spawn task: {e}")));
    TASKS.lock().unwrap().push(TaskRec { group, handle: h, done });
}

static DONE_LOCK: Mutex<u64> = Mutex::new(0);
static DONE_CV: Condvar = Condvar::new();

fn task_finished() {
    *DONE_LOCK.lock().unwrap() += 1;
    DONE_CV.notify_all();
}

fn join_where(pred: impl Fn(i64) -> bool) {
    loop {
        let batch: Vec<TaskRec> = {
            let mut t = TASKS.lock().unwrap();
            let (take, keep): (Vec<TaskRec>, Vec<TaskRec>) = t.drain(..).partition(|r| pred(r.group));
            *t = keep;
            take
        };
        if batch.is_empty() {
            return;
        }
        let _g = BlockGuard::new();
        for r in batch {
            let mut seen = (PROGRESS.load(Ordering::Relaxed), 0);
            crate::gc::enter_safe();
            {
                let mut d = DONE_LOCK.lock().unwrap();
                while !r.done.load(Ordering::SeqCst) {
                    let (nd, _) = DONE_CV.wait_timeout(d, POLL).unwrap();
                    d = nd;
                    if !r.done.load(Ordering::SeqCst) {
                        check_deadlock(&mut seen);
                    }
                }
            }
            let _ = r.handle.join();
            crate::gc::exit_safe();
        }
    }
}

/// Wait for every spawned task (including tasks they spawned).
#[no_mangle]
pub extern "C" fn nova_sync() {
    crate::flush_out();
    join_where(|_| true);
}

#[no_mangle]
pub extern "C" fn nova_group_begin() -> i64 {
    let id = NEXT_GROUP.fetch_add(1, Ordering::SeqCst);
    GROUPS.with(|g| g.borrow_mut().push(id));
    id
}

/// Structured concurrency: wait for all tasks spawned inside the group.
#[no_mangle]
pub extern "C" fn nova_group_end(id: i64) {
    GROUPS.with(|g| {
        let mut g = g.borrow_mut();
        if let Some(pos) = g.iter().rposition(|x| *x == id) {
            g.truncate(pos);
        }
    });
    join_where(|grp| grp == id);
}

// ------------------------------------------------------------------ defer

#[no_mangle]
pub extern "C" fn nova_defer_depth() -> i64 {
    DEFERS.with(|d| d.borrow().len() as i64)
}

#[no_mangle]
pub extern "C" fn nova_defer_push(clo: *const Closure) {
    crate::gc::pin(clo as *const u8);
    DEFERS.with(|d| d.borrow_mut().push(clo));
}

/// Run deferred calls (LIFO) down to `depth`.
#[no_mangle]
pub unsafe extern "C" fn nova_defer_run(depth: i64) {
    loop {
        let c = DEFERS.with(|d| {
            let mut d = d.borrow_mut();
            if d.len() as i64 > depth {
                d.pop()
            } else {
                None
            }
        });
        match c {
            Some(c) => {
                crate::call0(c);
                crate::gc::unpin(c as *const u8);
            }
            None => break,
        }
    }
}

// ------------------------------------------------------------------ futures

pub struct Future {
    done: Mutex<bool>,
    cv: Condvar,
    out: *mut u8,
}

unsafe fn trace_future(p: *mut u8, m: &mut crate::gc::Marker) {
    m.mark_ptr((*(p as *const Future)).out);
}
unsafe impl Send for Future {}
unsafe impl Sync for Future {}

struct FutPtr(*const Future, *const u8, *const Closure);
unsafe impl Send for FutPtr {}

#[no_mangle]
pub unsafe extern "C" fn nova_future_spawn(thunk: *const u8, clo: *const Closure, size: i64) -> *const Future {
    let out = crate::nova_alloc(size);
    let fut = crate::gc::new_native(Future { done: Mutex::new(false), cv: Condvar::new(), out }, trace_future) as *const Future;
    // the task thread holds these until it finishes
    crate::gc::pin(fut as *const u8);
    crate::gc::pin(clo as *const u8);
    let p = FutPtr(fut, thunk, clo);
    LIVE.fetch_add(1, Ordering::SeqCst);
    std::thread::Builder::new()
        .stack_size(8 << 20)
        .spawn(move || {
            let p = p;
            crate::gc::register_thread();
            unsafe {
                let f: extern "C" fn(*const Closure, *mut u8) = std::mem::transmute(p.1);
                f(p.2, (*p.0).out);
                *(*p.0).done.lock().unwrap() = true;
                (*p.0).cv.notify_all();
            }
            crate::gc::unpin(p.2 as *const u8);
            crate::gc::unpin(p.0 as *const u8);
            crate::gc::unregister_thread();
            LIVE.fetch_sub(1, Ordering::SeqCst);
            progress();
        })
        .unwrap_or_else(|e| crate::fatal(&format!("failed to start async task: {e}")));
    fut
}

#[no_mangle]
pub unsafe extern "C" fn nova_future_await(f: *const Future) -> *mut u8 {
    if f.is_null() {
        crate::fatal("await on a nil future");
    }
    let fu = &*f;
    if !*fu.done.lock().unwrap() {
        let _g = BlockGuard::new();
        crate::gc::enter_safe();
        {
            let mut d = fu.done.lock().unwrap();
            let mut seen = (PROGRESS.load(Ordering::Relaxed), 0);
            while !*d {
                let (nd, _) = fu.cv.wait_timeout(d, POLL).unwrap();
                d = nd;
                if !*d {
                    check_deadlock(&mut seen);
                }
            }
        }
        crate::gc::exit_safe();
    }
    fu.out
}
