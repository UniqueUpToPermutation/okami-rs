//! Threads that can't be workstreams, and workstreams that block outside
//! the engine: `Io::forward` (send through a block's outbox from another
//! thread, following its links), `Io::blocking` (a blocking call an
//! interrupt cancels) and `WorkstreamThread`.

use std::{
    sync::{
        Arc, Mutex, mpsc,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use okami_block::{
    Block, Delivery, Engine, Forwarder, Inbox, Io, Outbox, Ports, Repeat, Tag, Workstream, WorkstreamThread,
};

const NOTES: Tag<u32> = Tag::named("forward test notes");

/// Hands out a forwarder for its outbox on its first step (as a device
/// block gives one to a driver's callback).
#[derive(Ports, Default)]
struct Device {
    #[outbox(requests = NOTES)]
    notes: Outbox<u32>,
    handed: Arc<Mutex<Option<Forwarder<u32>>>>,
}

#[okami_block::block]
impl Block for Device {
    fn process(&mut self, io: &Io) {
        let mut handed = self.handed.lock().unwrap();
        if handed.is_none() {
            *handed = Some(io.forward(self.notes));
        }
    }
}

#[derive(Ports, Default)]
struct Synth {
    #[inbox(provides = NOTES)]
    notes: Inbox<u32>,
}

#[okami_block::block]
impl Block for Synth {}

#[test]
fn a_forwarder_sends_where_the_outbox_is_linked_and_follows_new_links() {
    let mut engine = Engine::new();
    let handed = Arc::new(Mutex::new(None));
    let device = engine.add("device", Workstream::build(Device { handed: handed.clone(), ..Default::default() }).unwrap());
    // Not linked yet: sends go nowhere.
    engine.workstream_mut(device).unwrap().step();
    let forwarder = handed.lock().unwrap().clone().unwrap();
    forwarder.send(1);

    // A synth appears: linked by tag. The forwarder follows once the
    // device's workstream has taken the new link (its next step).
    engine.add("synth", Workstream::build(Synth::default()).unwrap());
    let outbox = engine.root::<Device>(device).unwrap().notes;
    let heard = engine.listen(outbox, Delivery::default()).unwrap();
    engine.workstream_mut(device).unwrap().step();
    thread::spawn(move || forwarder.send(2)).join().unwrap();
    assert_eq!(heard.drain().collect::<Vec<_>>(), [2]);
    // And it's an ordinary link in the graph: synth ← device, by tag.
    let snapshot = engine.snapshot();
    assert!(snapshot.mail_links.iter().any(|l| l.by_tag && l.to.is_some()), "{:?}", snapshot.mail_links);
}

/// Blocks on a channel nothing sends to, until cancelled.
#[derive(Ports)]
struct Reader {
    cancelled: Arc<AtomicBool>,
    /// The sender, dropped by the cancel: then `recv` returns.
    sender: Arc<Mutex<Option<mpsc::Sender<()>>>>,
    receiver: mpsc::Receiver<()>,
    #[output(provides = okami_block::SHOULD_LOOP)]
    again: okami_block::Out<bool>,
}

#[okami_block::block]
impl Block for Reader {
    fn process(&mut self, io: &Io) {
        *io.write(self.again) = true;
        let sender = self.sender.clone();
        let cancelled = self.cancelled.clone();
        let cancel = move || {
            cancelled.store(true, SeqCst);
            sender.lock().unwrap().take();
        };
        let read = io.blocking(cancel, || self.receiver.recv());
        if matches!(read, None | Some(Err(_))) {
            *io.write(self.again) = false;
        }
    }
}

#[test]
fn interrupting_cancels_a_blocking_call_and_the_thread_stops() {
    let (sender, receiver) = mpsc::channel();
    let cancelled = Arc::new(AtomicBool::new(false));
    let reader = Reader {
        cancelled: cancelled.clone(),
        sender: Arc::new(Mutex::new(Some(sender))),
        receiver,
        again: Default::default(),
    };
    let thread = WorkstreamThread::spawn("reader", "test:reader", Workstream::build(reader).unwrap()).unwrap();
    thread::sleep(Duration::from_millis(20));
    assert!(!thread.is_finished(), "blocked in its read");
    let start = Instant::now();
    thread.stop().unwrap();
    assert!(cancelled.load(SeqCst));
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_blocking_call_after_the_interrupt_doesnt_start() {
    #[derive(Ports, Default)]
    struct Late {
        ran: Arc<AtomicBool>,
    }
    #[okami_block::block]
    impl Block for Late {
        fn process(&mut self, io: &Io) {
            if io.blocking(|| {}, || ()).is_some() {
                self.ran.store(true, SeqCst);
            }
        }
    }
    let ran = Arc::new(AtomicBool::new(false));
    let mut workstream = Workstream::build(Late { ran: ran.clone() }).unwrap();
    workstream.interrupter().interrupt();
    workstream.step();
    assert!(!ran.load(SeqCst));
}

#[test]
fn a_workstream_thread_ends_with_its_workstream() {
    // Nothing asks for another step: one step, then the thread ends.
    let thread = WorkstreamThread::spawn("once", "test:once", Workstream::build(Synth::default()).unwrap()).unwrap();
    let start = Instant::now();
    while !thread.is_finished() {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(1));
    }
    // One that always asks runs until stopped.
    let thread = WorkstreamThread::spawn("loops", "test:loops", Workstream::build(Repeat::default()).unwrap()).unwrap();
    thread::sleep(Duration::from_millis(5));
    assert!(!thread.is_finished());
    thread.stop().unwrap();
}
