//! Mailboxes: asynchronous, never-blocking messages between blocks, within
//! a workstream or across workstreams (threads).
//!
//! Every [`Inbox`](crate::Inbox) owns one [`Mailbox`]. **It never drops a
//! message** (owner, 2026-12-03; replaces decision 5's drop-oldest): it's a
//! lock-free queue that grows as needed (`crossbeam_queue::SegQueue`).
//!
//! **Except where a real-time thread is involved**, because growing and
//! shrinking allocate and free, which the audio thread must never do. A
//! mailbox is **fixed-size** (`crossbeam_queue::ArrayQueue`, made up front)
//! if its inbox belongs to a real-time workstream (the audio thread reads
//! it) or a real-time workstream's outbox sends to it (the audio thread
//! writes it): there, a full queue pushes its **oldest** message out and
//! counts it ([`MailSender::dropped`], `Workstream::dropped`). The switch
//! to fixed-size happens when the engine connects such an outbox, never on
//! the real-time thread; anything already queued is still delivered first.
//!
//! `Latest` delivery is a fixed queue with room for one message: a new value
//! replaces the unread one (not a loss, not counted).

use std::{
    any::Any,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

use std::sync::OnceLock;

use crossbeam_queue::{ArrayQueue, SegQueue};

/// What can travel through a mailbox: cloneable (one outbox may feed
/// several inboxes) and sendable to other threads. Implemented for every
/// such type.
pub trait Message: Clone + Send + 'static {}
impl<T: Clone + Send + 'static> Message for T {}

/// Messages a **real-time** workstream may send (decision 13): dropping
/// them runs no code, so an evicted message never frees memory on a
/// real-time thread. Implemented for every `Copy` message.
///
/// The engine checks the underlying property, `!std::mem::needs_drop::<M>()`,
/// when it connects a real-time workstream's outbox. That also admits
/// non-`Copy` types that own no memory.
pub trait RealtimeMessage: Message + Copy {}
impl<T: Message + Copy> RealtimeMessage for T {}

/// How an inbox's mailbox delivers. Chosen by the inbox's owner at
/// registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Delivery {
    /// Every message, in arrival order, never dropped: the queue grows as
    /// needed. Only a mailbox a real-time workstream reads or sends to is
    /// fixed, at this size: when it's full, the oldest is dropped (and
    /// counted).
    Queue(usize),
    /// Only the newest message (e.g. a level meter, a world snapshot).
    Latest,
}

impl Default for Delivery {
    fn default() -> Self {
        Delivery::Queue(64)
    }
}

/// One inbox's queue, shared (`Arc`) by everything that sends to it.
pub(crate) struct Mailbox<M> {
    /// Lossless: grows as needed. Used until `fixed` is set.
    queue: SegQueue<M>,
    /// Fixed-size (Latest, or real-time): set once, from then on every
    /// message goes here.
    fixed: OnceLock<ArrayQueue<M>>,
    /// The fixed queue's size.
    capacity: usize,
    latest: bool,
    dropped: AtomicU64,
    /// A Begin block waiting for mail here (`Io::wait`).
    pub(crate) waiter: crate::wake::Waiter,
}

impl<M> Mailbox<M> {
    /// Fixed-size from the start if `realtime` (a real-time workstream's
    /// inbox) or `Latest`; lossless otherwise.
    fn new(delivery: Delivery, realtime: bool) -> Self {
        let (capacity, latest) = match delivery {
            Delivery::Queue(capacity) => (capacity.max(1), false),
            Delivery::Latest => (1, true),
        };
        let mailbox = Self {
            queue: SegQueue::new(),
            fixed: OnceLock::new(),
            capacity,
            latest,
            dropped: AtomicU64::new(0),
            waiter: Default::default(),
        };
        if realtime || latest {
            mailbox.make_fixed();
        }
        mailbox
    }

    /// From now on, fixed-size (a real-time thread reads or writes it).
    /// Allocates the queue, so call it off the real-time thread: when
    /// building, or connecting.
    pub(crate) fn make_fixed(&self) {
        self.fixed.get_or_init(|| ArrayQueue::new(self.capacity));
    }

    /// Never blocks. Lossless: never drops. Fixed: a full queue pushes its
    /// oldest message out (counted, unless `Latest`). Wakes a thread
    /// waiting for mail here.
    pub(crate) fn post(&self, message: M) {
        match self.fixed.get() {
            Some(fixed) => {
                if let Some(evicted) = fixed.force_push(message) {
                    if !self.latest {
                        self.dropped.fetch_add(1, Relaxed);
                    }
                    drop(evicted); // freed here, on the sender's thread
                }
            }
            None => self.queue.push(message),
        }
        self.waiter.notify();
    }

    /// The oldest message: whatever was queued before the mailbox became
    /// fixed comes first.
    pub(crate) fn take(&self) -> Option<M> {
        self.queue.pop().or_else(|| self.fixed.get()?.pop())
    }

    pub(crate) fn pending(&self) -> usize {
        self.queue.len() + self.fixed.get().map_or(0, ArrayQueue::len)
    }

    pub(crate) fn dropped(&self) -> u64 {
        self.dropped.load(Relaxed)
    }
}

/// A type-erased mailbox, as the workstream stores it.
pub(crate) type AnyMailbox = Arc<dyn Any + Send + Sync>;

/// What a wait needs of a mailbox of any message type.
pub(crate) trait Pending {
    fn pending(&self) -> usize;
    fn waiter(&self) -> &crate::wake::Waiter;
}

impl<M> Pending for Mailbox<M> {
    fn pending(&self) -> usize {
        Mailbox::pending(self)
    }

    fn waiter(&self) -> &crate::wake::Waiter {
        &self.waiter
    }
}

/// An inbox of any message type, for [`Io::wait_any`](crate::Io::wait_any):
/// `inbox.into()`.
#[derive(Clone, Copy)]
pub struct AnyInbox {
    pub(crate) index: u32,
    /// Its mailbox, from the workstream's type-erased one.
    pub(crate) mailbox: fn(&(dyn Any + Send + Sync)) -> Option<&dyn Pending>,
}

impl<M: 'static> From<crate::Inbox<M>> for AnyInbox {
    fn from(inbox: crate::Inbox<M>) -> Self {
        Self { index: inbox.index, mailbox: |any| any.downcast_ref::<Mailbox<M>>().map(|m| m as &dyn Pending) }
    }
}

/// Type-specific operations, captured when a mailbox interface is
/// registered (generic code, stored as plain function pointers).
#[derive(Clone, Copy)]
pub(crate) struct MailFns {
    /// `true`: a real-time workstream's inbox (fixed-size from the start).
    pub make_mailbox: fn(Delivery, bool) -> AnyMailbox,
    /// A real-time outbox was connected to this mailbox: fixed-size from now on.
    pub make_fixed: fn(&(dyn Any + Send + Sync)),
    pub pending: fn(&(dyn Any + Send + Sync)) -> usize,
    pub dropped: fn(&(dyn Any + Send + Sync)) -> u64,
    /// An outbox's (empty) list of target mailboxes.
    pub make_targets: fn() -> Box<dyn Any + Send + Sync>,
    pub add_target: fn(&mut (dyn Any + Send + Sync), AnyMailbox) -> bool,
    /// `std::mem::needs_drop::<M>()`: whether evicting a message runs code.
    pub drops: bool,
}

pub(crate) fn mail_fns<M: Message>() -> MailFns {
    MailFns {
        make_mailbox: |delivery, realtime| Arc::new(Mailbox::<M>::new(delivery, realtime)),
        make_fixed: |mailbox| {
            if let Some(mailbox) = mailbox.downcast_ref::<Mailbox<M>>() {
                mailbox.make_fixed();
            }
        },
        pending: |mailbox| mailbox.downcast_ref::<Mailbox<M>>().map_or(0, Mailbox::pending),
        dropped: |mailbox| mailbox.downcast_ref::<Mailbox<M>>().map_or(0, Mailbox::dropped),
        make_targets: || Box::new(Vec::<Arc<Mailbox<M>>>::new()),
        add_target: |targets, mailbox| {
            match (targets.downcast_mut::<Vec<Arc<Mailbox<M>>>>(), mailbox.downcast::<Mailbox<M>>()) {
                (Some(targets), Ok(mailbox)) => {
                    targets.push(mailbox);
                    true
                }
                _ => false,
            }
        },
        drops: std::mem::needs_drop::<M>(),
    }
}

/// Sends into a workstream's inbox from outside any block, e.g. from a
/// device driver's callback. Clone it freely; it never blocks.
///
/// Don't send from a real-time thread into an inbox that isn't a real-time
/// workstream's: that inbox is lossless, and growing it allocates.
pub struct MailSender<M> {
    pub(crate) mailbox: Arc<Mailbox<M>>,
}

impl<M> Clone for MailSender<M> {
    fn clone(&self) -> Self {
        Self { mailbox: self.mailbox.clone() }
    }
}

impl<M> MailSender<M> {
    pub fn send(&self, message: M) {
        self.mailbox.post(message);
    }

    /// Messages lost because the inbox was full: only ever more than 0 for
    /// a real-time workstream's inbox (the others never drop).
    pub fn dropped(&self) -> u64 {
        self.mailbox.dropped()
    }
}

/// Receives what a workstream's outbox sends, outside any block (a test,
/// the host's main loop).
pub struct MailReceiver<M> {
    pub(crate) mailbox: Arc<Mailbox<M>>,
}

impl<M> MailReceiver<M> {
    /// The oldest waiting message, if any. Never blocks.
    pub fn try_recv(&self) -> Option<M> {
        self.mailbox.take()
    }

    /// Everything waiting right now.
    pub fn drain(&self) -> impl Iterator<Item = M> + '_ {
        std::iter::from_fn(|| self.mailbox.take())
    }

    /// Messages lost because this receiver's queue was full: only if it
    /// listens to a real-time workstream's outbox (else it never drops).
    pub fn dropped(&self) -> u64 {
        self.mailbox.dropped()
    }
}

/// A receiver created by the engine for an outbox (`realtime`: of a
/// real-time workstream, so fixed-size).
pub(crate) fn receiver<M: Message>(delivery: Delivery, realtime: bool) -> (MailReceiver<M>, AnyMailbox) {
    let mailbox = Arc::new(Mailbox::<M>::new(delivery, realtime));
    (MailReceiver { mailbox: mailbox.clone() }, mailbox)
}
