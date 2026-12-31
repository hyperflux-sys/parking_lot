//! Threads sleep with the futex of FluxOS, so that a waiting thread does not
//! occupy a virtual CPU.

use core::{
    ptr::NonNull,
    sync::atomic::{AtomicU32, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

const NO_TIMEOUT: u64 = u64::MAX;

unsafe extern "C" {
    /// Sleeps for up to `timeout` nanoseconds if `futex` holds `expected`. Can
    /// also return early without a wake.
    fn fluxos_futex_wait(futex: *const u32, expected: u32, timeout: u64) -> bool;

    /// Wakes up to `count` threads that sleep on `futex`. The address is only
    /// compared and never read, so it does not have to be valid.
    safe fn fluxos_futex_wake(futex: *const u32, count: u32) -> u32;
}

// Helper type for putting a thread to sleep until some other thread wakes it up
pub struct ThreadParker {
    futex: AtomicU32,
}

impl super::ThreadParkerT for ThreadParker {
    type UnparkHandle = UnparkHandle;

    const IS_CHEAP_TO_CONSTRUCT: bool = true;

    #[inline]
    fn new() -> ThreadParker {
        ThreadParker {
            futex: AtomicU32::new(0),
        }
    }

    #[inline]
    unsafe fn prepare_park(&self) {
        self.futex.store(1, Ordering::Relaxed);
    }

    #[inline]
    unsafe fn timed_out(&self) -> bool {
        self.futex.load(Ordering::Relaxed) != 0
    }

    #[inline]
    unsafe fn park(&self) {
        while self.futex.load(Ordering::Acquire) != 0 {
            self.futex_wait(None);
        }
    }

    #[inline]
    unsafe fn park_until(&self, timeout: Instant) -> bool {
        while self.futex.load(Ordering::Acquire) != 0 {
            let now = Instant::now();
            if timeout <= now {
                return false;
            }
            self.futex_wait(Some(timeout - now));
        }
        true
    }

    // Marks the thread as unparked while holding the queue lock. A late futex
    // wake remains harmless even if the target's ThreadData has been freed.
    #[inline]
    unsafe fn unpark_lock(&self) -> UnparkHandle {
        // The target may destroy the parker as soon as the store below is
        // observed, so construct the handle first.
        let handle = UnparkHandle {
            futex: NonNull::from(&self.futex),
        };
        self.futex.store(0, Ordering::Release);
        handle
    }
}

impl ThreadParker {
    #[inline]
    fn futex_wait(&self, timeout: Option<Duration>) {
        // The callers check the state and the time again, so a timeout that
        // does not fit in 64 bits can be shortened.
        let timeout = timeout.map_or(NO_TIMEOUT, |timeout| {
            u64::try_from(timeout.as_nanos()).map_or(NO_TIMEOUT - 1, |ns| ns.min(NO_TIMEOUT - 1))
        });
        // SAFETY: the futex outlives the call.
        unsafe { fluxos_futex_wait(self.futex.as_ptr(), 1, timeout) };
    }
}

pub struct UnparkHandle {
    futex: NonNull<AtomicU32>,
}

impl super::UnparkHandleT for UnparkHandle {
    #[inline]
    unsafe fn unpark(self) {
        fluxos_futex_wake(self.futex.as_ptr().cast_const().cast(), 1);
    }
}

#[inline]
pub fn thread_yield() {
    thread::yield_now();
}
