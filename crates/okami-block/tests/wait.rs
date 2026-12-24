//! Waiting in the Begin phase (design §3a): a workstream that steps when
//! mail arrives, `AwaitMail`, timeouts, interrupts, no lost wake-ups.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use okami_block::{
    AwaitMail, Block, Delivery, Engine, In, Io, Nothing, Phased, Ports, Repeat, Tag, Waited, Workstream,
};

const NUMBERS: Tag<u64> = Tag::named("numbers");
const LATEST: Tag<Option<u64>> = Tag::named("latest number");
const RETURNED: Tag<u64> = Tag::named("returned numbers");

/// Parallel: records the latest number it sees, and counts its steps.
#[derive(Ports)]
struct Record {
    seen: Arc<AtomicU64>,
    steps: Arc<AtomicU64>,
    #[input(requests = LATEST)]
    latest: In<Option<u64>>,
}

#[okami_block::block]
impl Block for Record {
    fn process(&mut self, io: &Io) {
        self.steps.fetch_add(1, SeqCst);
        if let Some(n) = *io.read(self.latest) {
            self.seen.store(n, SeqCst);
        }
    }
}

struct Running {
    engine: Engine,
    seen: Arc<AtomicU64>,
    steps: Arc<AtomicU64>,
    thread: thread::JoinHandle<()>,
    stop: okami_block::Interrupter,
    sender: okami_block::MailSender<u64>,
}

/// A workstream waiting for numbers, stepped on its own thread until
/// interrupted.
fn run(begin: AwaitMail<u64>) -> Running {
    let (seen, steps) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let work = Record { seen: seen.clone(), steps: steps.clone(), latest: In::default() };
    let mut engine = Engine::new();
    let id = engine.add("waits", Workstream::build(Phased::new(begin, work, Repeat::default())).unwrap());
    let sender = engine.sender_tag(NUMBERS).unwrap();
    let mut ws = engine.take(id).unwrap();
    let stop = ws.interrupter();
    let stopping = stop.clone();
    // As the engine's threads do: step while a block asks, until interrupted.
    let thread = thread::spawn(move || {
        loop {
            ws.step();
            if stopping.is_interrupted() || !ws.should_loop() {
                break;
            }
        }
    });
    Running { engine, seen, steps, thread, stop, sender }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_workstream_steps_when_mail_arrives() {
    let r = run(AwaitMail::new(NUMBERS, LATEST));
    // Nothing sent: Begin waits, Parallel never runs.
    thread::sleep(Duration::from_millis(50));
    assert_eq!(r.steps.load(SeqCst), 0);

    r.sender.send(7);
    wait_until("7", || r.seen.load(SeqCst) == 7);
    assert_eq!(r.steps.load(SeqCst), 1, "one step per message");
    r.sender.send(8);
    wait_until("8", || r.seen.load(SeqCst) == 8);
    assert_eq!(r.steps.load(SeqCst), 2);

    // Interrupting wakes the waiting Begin; the thread ends.
    r.stop.interrupt();
    r.thread.join().unwrap();
    drop(r.engine);
}

#[test]
fn a_timeout_steps_without_mail() {
    let r = run(AwaitMail::new(NUMBERS, LATEST).timeout(Duration::from_millis(5)));
    wait_until("a few steps", || r.steps.load(SeqCst) >= 3);
    assert_eq!(r.seen.load(SeqCst), 0, "no mail: Work saw None");
    r.sender.send(3);
    wait_until("3", || r.seen.load(SeqCst) == 3);
    // Later steps still see the last message.
    let steps = r.steps.load(SeqCst);
    wait_until("more steps", || r.steps.load(SeqCst) > steps + 2);
    assert_eq!(r.seen.load(SeqCst), 3);
    r.stop.interrupt();
    r.thread.join().unwrap();
}

#[test]
fn no_wake_up_is_lost() {
    // Each message is sent right after the previous one was seen: a lost
    // wake-up would leave Begin waiting forever (no timeout) and time out
    // this test.
    let r = run(AwaitMail::new(NUMBERS, LATEST));
    for n in 1..=2000 {
        r.sender.send(n);
        wait_until("the next number", || r.seen.load(SeqCst) == n);
    }
    r.stop.interrupt();
    r.thread.join().unwrap();
}

#[test]
fn replaced_messages_go_back() {
    // Begin hands replaced numbers back (tag RETURNED), to a listener here.
    let (seen, steps) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let begin = AwaitMail::new(NUMBERS, LATEST).returning(RETURNED);
    let work = Record { seen: seen.clone(), steps, latest: In::default() };
    let mut engine = Engine::new();
    let id = engine.add("waits", Workstream::build(Phased::new(begin, work, Repeat::default())).unwrap());
    // The tag is unanswered here; listen to the outbox directly.
    let begin = engine.root::<Phased<AwaitMail<u64>, Record, Repeat>>(id).unwrap().begin;
    let outbox = engine.get(begin).unwrap().returned;
    let returned = engine.listen(outbox, Delivery::Queue(16)).unwrap();
    let sender = engine.sender_tag(NUMBERS).unwrap();
    sender.send(1);
    sender.send(2);
    engine.step_all(); // latest: 2; 1 went back
    sender.send(3);
    engine.step_all(); // latest: 3; 2 went back
    assert_eq!(seen.load(SeqCst), 3);
    assert_eq!(returned.drain().collect::<Vec<_>>(), [1, 2]);
}

/// Begin: sleeps a long time, unless interrupted.
#[derive(Ports, Default)]
struct Nap {
    result: Option<Waited>,
}

#[okami_block::block]
impl Block for Nap {
    fn process(&mut self, io: &Io) {
        self.result = Some(io.sleep(Duration::from_secs(60)));
    }
}

#[test]
fn sleeping_is_interrupted() {
    let mut ws = Workstream::build(Phased::new(Nap::default(), Nothing, Nothing)).unwrap();
    let stop = ws.interrupter();
    let start = Instant::now();
    let napper = thread::spawn(move || {
        ws.step();
        ws
    });
    thread::sleep(Duration::from_millis(20));
    stop.interrupt();
    let ws = napper.join().unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
    let root = ws.root::<Phased<Nap, Nothing, Nothing>>().unwrap();
    assert_eq!(ws.get(root.begin).unwrap().result, Some(Waited::Interrupted));
}

const WORDS: Tag<String> = Tag::named("words");

/// Begin waking for either of two inboxes (`Io::wait_any`), with a
/// timeout: what it took, step by step.
#[derive(Ports)]
struct EitherBegin {
    #[inbox(provides = NUMBERS)]
    numbers: okami_block::Inbox<u64>,
    #[inbox(provides = WORDS)]
    words: okami_block::Inbox<String>,
    log: Arc<std::sync::Mutex<Vec<String>>>,
    timeout: Option<Duration>,
}

#[okami_block::block]
impl Block for EitherBegin {
    fn process(&mut self, io: &Io) {
        let waited = io.wait_any(&[self.numbers.into(), self.words.into()], self.timeout);
        let mut taken: Vec<String> = io.receive(self.numbers).map(|n| n.to_string()).collect();
        taken.extend(io.receive(self.words));
        let entry = match waited {
            Waited::Ready => taken.join(","),
            Waited::TimedOut => "timed out".to_owned(),
            Waited::Interrupted => "interrupted".to_owned(),
        };
        self.log.lock().unwrap().push(entry);
    }
}

#[test]
fn wait_any_wakes_for_either_inbox_and_times_out() {
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let begin = EitherBegin {
        numbers: Default::default(),
        words: Default::default(),
        log: log.clone(),
        timeout: Some(Duration::from_millis(200)),
    };
    let mut engine = Engine::new();
    let id = engine.add("either", Workstream::build(Phased::new(begin, Nothing, Repeat::default())).unwrap());
    let (numbers, words) = (engine.sender_tag(NUMBERS).unwrap(), engine.sender_tag(WORDS).unwrap());
    let mut ws = engine.take(id).unwrap();
    let stop = ws.interrupter();
    let stopping = stop.clone();
    let thread = thread::spawn(move || {
        while !stopping.is_interrupted() {
            ws.step();
        }
    });
    let entries = |n: usize| {
        wait_until("an entry", || log.lock().unwrap().len() >= n);
        log.lock().unwrap()[n - 1].clone()
    };
    words.send("hello".into());
    assert_eq!(entries(1), "hello", "woken by the second inbox");
    numbers.send(5);
    assert_eq!(entries(2), "5", "and by the first");
    assert_eq!(entries(3), "timed out", "nothing came within the timeout");
    stop.interrupt();
    thread.join().unwrap();
}
