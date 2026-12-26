//! Waking a workstream's thread that waits in its Begin phase (design §3a):
//! for mail ([`Io::wait`](crate::Io::wait)) or for time
//! ([`Io::sleep`](crate::Io::sleep)), until something arrives or the
//! workstream is [interrupted](Interrupter).
//!
//! A [`Waiter`] is where a waiting thread leaves its handle. Wakers never
//! block: they `try_lock`, and if that fails the waiter is still
//! registering and will look again before it parks. Both sides put a
//! `SeqCst` fence between their write (the message, `waiting`) and their
//! read (`waiting`, the queue), so one of them always sees the other: no
//! lost wake-ups.

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst, fence},
    },
    thread::{self, Thread},
};

use okami_core::Instant;

#[derive(Default)]
pub(crate) struct Waiter {
    thread: Mutex<Option<Thread>>,
    waiting: AtomicBool,
}

impl Waiter {
    /// The calling thread is about to check its condition and park.
    pub fn register(&self) {
        *self.thread.lock().unwrap_or_else(|p| p.into_inner()) = Some(thread::current());
        self.waiting.store(true, SeqCst);
        fence(SeqCst);
    }

    pub fn unregister(&self) {
        self.waiting.store(false, SeqCst);
    }

    /// Wake the waiting thread, if any. Never blocks, never allocates
    /// (unparking may make one system call).
    pub fn notify(&self) {
        fence(SeqCst);
        if self.waiting.load(SeqCst)
            && let Ok(thread) = self.thread.try_lock()
            && let Some(thread) = &*thread
        {
            thread.unpark();
        }
    }
}

/// What cancels a blocking call ([`Io::blocking`](crate::Io::blocking)).
type Cancel = Box<dyn FnOnce() + Send>;

/// A workstream's interrupt: once set, every wait in it returns at once,
/// and the blocking call it's in, if any, is cancelled.
#[derive(Default)]
pub(crate) struct Interrupt {
    pub flag: AtomicBool,
    pub waiter: Waiter,
    /// How to cancel the blocking call under way.
    cancel: Mutex<Option<Cancel>>,
}

impl Interrupt {
    pub fn is_set(&self) -> bool {
        self.flag.load(SeqCst)
    }

    /// Set the flag, wake a wait, cancel a blocking call.
    fn interrupt(&self) {
        self.flag.store(true, SeqCst);
        self.waiter.notify();
        // After the flag: a call armed from now on sees it and doesn't
        // start, one armed before is cancelled here.
        let cancel = self.cancel.lock().unwrap_or_else(|p| p.into_inner()).take();
        if let Some(cancel) = cancel {
            cancel();
        }
    }

    /// A blocking call starts: `cancel` ends it if interrupted. False (and
    /// `cancel` dropped) if interrupted already: don't start it.
    pub fn arm(&self, cancel: Cancel) -> bool {
        *self.cancel.lock().unwrap_or_else(|p| p.into_inner()) = Some(cancel);
        if self.is_set() {
            self.disarm();
            return false;
        }
        true
    }

    /// The blocking call is over: forget how to cancel it.
    pub fn disarm(&self) {
        let cancel = self.cancel.lock().unwrap_or_else(|p| p.into_inner()).take();
        drop(cancel);
    }

    /// Park until woken or `deadline` (`None`: no deadline). The caller
    /// registered with every waiter that may wake it, and checked its
    /// condition after registering.
    pub fn park(deadline: Option<Instant>) {
        match deadline {
            Some(deadline) => thread::park_timeout(deadline.saturating_duration_since(Instant::now())),
            None => thread::park(),
        }
    }
}

/// Wakes a workstream that waits in its Begin phase, and makes its later
/// waits return at once: for shutting it down (see
/// [`Workstream::interrupter`](crate::Workstream::interrupter)). Cheap to
/// clone; usable from any thread.
#[derive(Clone)]
pub struct Interrupter(pub(crate) Arc<Interrupt>);

impl Interrupter {
    /// Wake its wait, if any, cancel its blocking call
    /// ([`Io::blocking`](crate::Io::blocking)), if any, and make later
    /// ones return at once. Not from a real-time thread (cancelling may
    /// lock and free).
    pub fn interrupt(&self) {
        self.0.interrupt();
    }

    pub fn is_interrupted(&self) -> bool {
        self.0.is_set()
    }
}

/// How a wait ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waited {
    /// Mail is there to take ([`Io::wait`](crate::Io::wait)), or the time
    /// is up ([`Io::sleep`](crate::Io::sleep)).
    Ready,
    /// Nothing came before the timeout.
    TimedOut,
    /// The workstream was interrupted (it's shutting down), or it
    /// [takes turns](crate::Workstream::take_turns) with others on one
    /// thread and nothing is there: give up this step's work.
    Interrupted,
}
