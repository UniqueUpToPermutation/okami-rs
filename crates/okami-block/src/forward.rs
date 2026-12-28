//! Reaching the engine from threads that aren't workstreams but can't be
//! (a device driver's callback):
//!
//! - [`Forwarder`]: send through a block's **own outbox** from such a
//!   thread ([`Io::forward`](crate::Io::forward)). The messages go where
//!   the outbox is linked (by tag, by its parent, by the engine), so the
//!   link shows in the graph like any other: a device's callback
//!   posting straight into another workstream's inbox, without a hop through the
//!   block's own thread.
//! - [`WorkstreamThread`]: a workstream stepped on a thread of its own,
//!   until it finishes or is stopped. What `okami-engine`'s runtime does
//!   for every scheduled workstream, for programs that run workstreams
//!   without it.

use std::{
    any::Any,
    sync::{
        Arc, Mutex, PoisonError, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

use crate::{Interrupter, Message, Workstream, mail::Mailbox};

type Targets<M> = Arc<Vec<Arc<Mailbox<M>>>>;
/// An outbox's typed targets, type-erased (`None`: the port is gone).
type AnyTargets<'a> = Option<&'a (dyn Any + Send + Sync)>;
/// Hands a forwarder its new targets: false once it has been dropped.
type Refresh = Box<dyn Fn(AnyTargets<'_>) -> bool + Send>;

/// Sends through a block's outbox from any thread: get it with [`Io::forward`](crate::Io::forward)
/// and hand it to the thread that has the messages. It follows the
/// outbox's links as they change (an inbox linked later gets what's sent
/// from then on). Cheap to clone; never blocks for longer than it takes
/// the workstream to swap in a new list of targets.
pub struct Forwarder<M> {
    targets: Arc<Mutex<Targets<M>>>,
}

impl<M> Clone for Forwarder<M> {
    fn clone(&self) -> Self {
        Self { targets: self.targets.clone() }
    }
}

impl<M: Message> Forwarder<M> {
    /// Send `message` to every inbox the outbox is linked to now (cloned
    /// for all but the last), as [`Io::send`](crate::Io::send) does.
    pub fn send(&self, message: M) {
        // Held only to copy the pointer: the posts happen outside.
        let targets = self.targets.lock().unwrap_or_else(PoisonError::into_inner).clone();
        if let Some((last, rest)) = targets.split_last() {
            for target in rest {
                target.post(message.clone());
            }
            last.post(message);
        }
    }
}

/// A forwarder the workstream keeps up to date: its outbox's port and how
/// to hand it a new target list.
pub(crate) struct Forwarding {
    pub port: u32,
    /// Given the port's typed targets; false once the forwarder has been
    /// dropped (forget it then).
    refresh: Refresh,
}

impl Forwarding {
    /// A forwarder for outbox `port`, sending to `targets` (the port's
    /// typed list) until the workstream says otherwise.
    pub fn new<M: Message>(port: u32, targets: AnyTargets<'_>) -> (Self, Forwarder<M>) {
        let forwarder = Forwarder { targets: Arc::new(Mutex::new(typed::<M>(targets))) };
        let weak: Weak<Mutex<Targets<M>>> = Arc::downgrade(&forwarder.targets);
        let refresh = move |targets: AnyTargets<'_>| {
            let Some(slot) = weak.upgrade() else { return false };
            let fresh = typed::<M>(targets);
            // Swap under the lock, drop the old list outside it.
            let old = std::mem::replace(&mut *slot.lock().unwrap_or_else(PoisonError::into_inner), fresh);
            drop(old);
            true
        };
        (Self { port, refresh: Box::new(refresh) }, forwarder)
    }

    /// Hand the forwarder its port's new targets: false if it's gone.
    pub fn refresh(&self, targets: AnyTargets<'_>) -> bool {
        (self.refresh)(targets)
    }
}

fn typed<M: Message>(targets: AnyTargets<'_>) -> Targets<M> {
    let list = targets.and_then(|t| t.downcast_ref::<Vec<Arc<Mailbox<M>>>>());
    Arc::new(list.cloned().unwrap_or_default())
}

/// A workstream stepped on a thread of its own: step after step while it
/// asks for another ([`Workstream::should_loop`]), until it finishes or is
/// stopped by [`halt`](Self::halt) or [`stop`](Self::stop).
pub struct WorkstreamThread {
    label: String,
    handle: thread::JoinHandle<()>,
    halt: Arc<AtomicBool>,
    interrupter: Interrupter,
}

impl WorkstreamThread {
    /// Start stepping `workstream` on a thread called `name` (shown by
    /// debuggers and profilers); `label` names it in messages.
    pub fn spawn(label: impl Into<String>, name: impl Into<String>, workstream: Workstream) -> std::io::Result<Self> {
        let halt = Arc::new(AtomicBool::new(false));
        let interrupter = workstream.interrupter();
        let halted = halt.clone();
        let handle = thread::Builder::new().name(name.into()).spawn(move || step_until_halted(workstream, &halted))?;
        Ok(Self { label: label.into(), handle, halt, interrupter })
    }

    pub fn label(&self) -> &str {
        &self.label
    }

    /// Whether the thread has ended (the workstream stopped asking for
    /// steps, or was stopped).
    pub fn is_finished(&self) -> bool {
        self.handle.is_finished()
    }

    /// Ask it to stop, without waiting: its current step ends early where
    /// it waits (for mail, for time) or blocks in
    /// [`Io::blocking`](crate::Io::blocking), and no other starts.
    pub fn halt(&self) {
        self.halt.store(true, Ordering::Relaxed);
        self.interrupter.interrupt();
    }

    /// [`halt`](Self::halt) it and wait until it has. `Err`: its thread
    /// panicked (a block's panic doesn't: it only switches the block off).
    pub fn stop(self) -> thread::Result<()> {
        self.halt();
        self.handle.join()
    }
}

fn step_until_halted(mut workstream: Workstream, halt: &AtomicBool) {
    while !halt.load(Ordering::Relaxed) {
        workstream.step();
        if !workstream.should_loop() {
            break;
        }
    }
}
