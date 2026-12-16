//! Typed channels (elements travel as 64-bit payloads; the compiler boxes
//! larger values). Capacity 0 = unbuffered rendezvous channel.
//!
//! Channels are GC objects; their queued payloads are traced
//! conservatively (a payload may be a reference).

use crate::gc;
use crate::task::{check_deadlock, progress, BlockGuard, POLL, PROGRESS};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Condvar, Mutex, MutexGuard};

struct State {
    q: VecDeque<i64>,
    closed: bool,
    sent: u64,
    taken: u64,
    recv_waiting: u32,
    send_waiting: u32,
}

pub struct Chan {
    cap: usize,
    st: Mutex<State>,
    /// signalled when an item arrives or the channel closes
    not_empty: Condvar,
    /// signalled when space frees up / an item is taken
    not_full: Condvar,
}

unsafe fn ch<'a>(c: *const Chan) -> &'a Chan {
    if c.is_null() {
        crate::fatal("use of a nil channel");
    }
    &*c
}

unsafe fn trace_chan(p: *mut u8, m: &mut gc::Marker) {
    let c = &*(p as *const Chan);
    let st = c.st.lock().unwrap_or_else(|e| e.into_inner());
    for v in st.q.iter() {
        m.mark_word(*v as usize);
    }
}

#[no_mangle]
pub extern "C" fn nova_chan_new(cap: i64) -> *const Chan {
    if cap < 0 {
        crate::fatal("negative channel capacity");
    }
    gc::new_native(
        Chan {
            cap: cap as usize,
            st: Mutex::new(State { q: VecDeque::with_capacity((cap as usize).min(4096)), closed: false, sent: 0, taken: 0, recv_waiting: 0, send_waiting: 0 }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
        },
        trace_chan,
    )
}

#[derive(Clone, Copy)]
enum Side {
    Send,
    Recv,
}

/// Block until `ready(state)` holds. Spins briefly first, then waits as a
/// GC safe region. Never leaves the safe region while holding the lock.
fn wait_until<'a>(c: &'a Chan, mut st: MutexGuard<'a, State>, side: Side, ready: impl Fn(&State) -> bool) -> MutexGuard<'a, State> {
    if ready(&st) {
        return st;
    }
    // short optimistic spin: the other side usually reacts quickly
    drop(st);
    for i in 0..64 {
        if i < 48 {
            std::hint::spin_loop()
        } else {
            std::thread::yield_now()
        }
        let s = c.st.lock().unwrap();
        if ready(&s) {
            return s;
        }
    }
    st = c.st.lock().unwrap();
    let cv = match side {
        Side::Send => &c.not_full,
        Side::Recv => &c.not_empty,
    };
    loop {
        if ready(&st) {
            return st;
        }
        let guard = BlockGuard::new();
        gc::enter_safe();
        match side {
            Side::Send => st.send_waiting += 1,
            Side::Recv => st.recv_waiting += 1,
        }
        let mut seen = (PROGRESS.load(Ordering::Relaxed), 0);
        while !ready(&st) {
            st = cv.wait_timeout(st, POLL).unwrap().0;
            if !ready(&st) {
                check_deadlock(&mut seen);
            }
        }
        match side {
            Side::Send => st.send_waiting -= 1,
            Side::Recv => st.recv_waiting -= 1,
        }
        drop(st);
        gc::exit_safe();
        drop(guard);
        st = c.st.lock().unwrap();
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_chan_send(c: *const Chan, v: i64) {
    let c = ch(c);
    let limit = c.cap.max(1);
    let st = c.st.lock().unwrap();
    let mut st = wait_until(c, st, Side::Send, |s| s.q.len() < limit || s.closed);
    if st.closed {
        drop(st);
        crate::fatal("send on closed channel");
    }
    st.q.push_back(v);
    st.sent += 1;
    let my = st.sent;
    if st.recv_waiting > 0 {
        c.not_empty.notify_one();
    }
    if c.cap == 0 {
        // rendezvous: wait until a receiver took our value
        progress();
        let _st = wait_until(c, st, Side::Send, |s| s.taken >= my || s.closed);
    } else if my % 64 == 0 {
        progress();
    }
}

unsafe fn recv(c: *const Chan) -> (i64, bool) {
    let c = ch(c);
    let st = c.st.lock().unwrap();
    let mut st = wait_until(c, st, Side::Recv, |s| !s.q.is_empty() || s.closed);
    match st.q.pop_front() {
        Some(v) => {
            st.taken += 1;
            if st.send_waiting > 0 {
                // unbuffered senders wait for their own item: wake them all;
                // otherwise let the buffer drain to half before waking senders
                if c.cap == 0 || st.q.len() <= c.cap / 2 {
                    c.not_full.notify_all();
                }
            }
            if st.taken % 64 == 0 || c.cap == 0 {
                progress();
            }
            (v, true)
        }
        None => (0, false),
    }
}

#[no_mangle]
pub unsafe extern "C" fn nova_chan_recv(c: *const Chan) -> i64 {
    recv(c).0
}

#[no_mangle]
pub unsafe extern "C" fn nova_chan_recv2(c: *const Chan, ok: *mut u8) -> i64 {
    let (v, k) = recv(c);
    *ok = k as u8;
    v
}

#[no_mangle]
pub unsafe extern "C" fn nova_chan_close(c: *const Chan) {
    let c = ch(c);
    let mut st = c.st.lock().unwrap();
    if st.closed {
        drop(st);
        crate::fatal("close of closed channel");
    }
    st.closed = true;
    progress();
    c.not_empty.notify_all();
    c.not_full.notify_all();
}

#[no_mangle]
pub unsafe extern "C" fn nova_chan_len(c: *const Chan) -> i64 {
    ch(c).st.lock().unwrap().q.len() as i64
}
