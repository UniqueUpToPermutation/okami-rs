//! The Parallel phase on rayon's pool (always, no setting): as parallel
//! as the links allow, and otherwise the same as stepping on one thread.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

use okami_block::{
    Block, Child, In, Inbox, Io, LinkError, Linker, Nothing, Out, Phased, Ports, Registrar, Repeat, Tag,
    Workstream,
};

// ---- running at the same time ------------------------------------------------------

/// Waits (up to `patience`) until `want` blocks are inside at once: only
/// possible if they run in parallel.
#[derive(Ports)]
struct Meet {
    inside: Arc<AtomicUsize>,
    met: Arc<AtomicBool>,
    want: usize,
    patience: Duration,
    #[output]
    out: Out<u32>,
}

#[okami_block::block]
impl Block for Meet {
    fn process(&mut self, _io: &Io) {
        self.inside.fetch_add(1, SeqCst);
        let deadline = Instant::now() + self.patience;
        while self.inside.load(SeqCst) < self.want && Instant::now() < deadline {
            thread::yield_now();
        }
        if self.inside.load(SeqCst) >= self.want {
            self.met.store(true, SeqCst);
        }
        // Not inside any more: a block running after this one must not
        // count it.
        thread::sleep(Duration::from_millis(5));
        self.inside.fetch_sub(1, SeqCst);
    }
}

struct Meeting {
    blocks: Vec<Meet>,
}

impl Ports for Meeting {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}
}

#[okami_block::block]
impl Block for Meeting {
    fn register(&mut self, r: &mut Registrar) {
        for (i, block) in self.blocks.drain(..).enumerate() {
            r.child(format!("meet{i}"), block);
        }
    }
}

/// `n` blocks that meet if they run in parallel, each waiting `patience`.
fn meeting(n: usize, patience: Duration) -> (Meeting, Arc<AtomicBool>) {
    let (inside, met) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicBool::new(false)));
    let blocks = (0..n)
        .map(|_| Meet { inside: inside.clone(), met: met.clone(), want: n, patience, out: Out::default() })
        .collect();
    (Meeting { blocks }, met)
}

#[test]
fn independent_blocks_run_at_the_same_time() {
    let (work, met) = meeting(3, Duration::from_secs(2));
    let mut ws = Workstream::build(Phased::new(Nothing, work, Nothing)).unwrap();
    assert!(ws.is_pooled());
    ws.step();
    assert!(met.load(SeqCst), "three unlinked Parallel blocks should have run at once");
}

#[test]
fn without_phases_everything_runs_on_the_stepping_thread() {
    let (blocks, met) = meeting(2, Duration::from_millis(200));
    let mut ws = Workstream::build(blocks).unwrap();
    assert!(!ws.is_pooled());
    ws.step();
    assert!(!met.load(SeqCst));
}

// ---- dependencies -------------------------------------------------------------------

const SOURCE: Tag<f32> = Tag::named("pool test source");
const RESULT: Tag<f32> = Tag::named("pool test result");

/// Begin: the step number, as a value.
#[derive(Ports, Default)]
struct Count {
    #[output(provides = SOURCE)]
    out: Out<f32>,
}

#[okami_block::block]
impl Block for Count {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = io.step() as f32;
    }
}

/// Multiplies its input, slowly (so out-of-order runs would show).
#[derive(Ports)]
struct Scale {
    by: f32,
    #[input]
    input: In<f32>,
    #[output]
    out: Out<f32>,
}

#[okami_block::block]
impl Block for Scale {
    fn process(&mut self, io: &Io) {
        thread::sleep(Duration::from_millis(2));
        *io.write(self.out) = *io.read(self.input) * self.by;
    }
}

fn scale(by: f32) -> Scale {
    Scale { by, input: In::default(), out: Out::default() }
}

/// Sums whatever is linked in (a fan-in merge).
#[derive(Ports, Default)]
struct Sum {
    #[input(merge = Sum)]
    input: In<f32>,
    #[output]
    out: Out<f32>,
}

#[okami_block::block]
impl Block for Sum {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = *io.read(self.input);
    }
}

/// The diamond's result, for End (by tag).
#[derive(Ports, Default)]
struct Total {
    #[input]
    input: In<f32>,
    #[output(provides = RESULT)]
    out: Out<f32>,
}

#[okami_block::block]
impl Block for Total {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = *io.read(self.input);
    }
}

/// A diamond and a chain: x → (×2, ×3) → sum → ×10.
#[derive(Ports)]
struct Diamond {
    #[child(init = scale(1.0))]
    input: Child<Scale>,
    #[child(init = scale(2.0))]
    left: Child<Scale>,
    #[child(init = scale(3.0))]
    right: Child<Scale>,
    #[child]
    sum: Child<Sum>,
    #[child(init = scale(10.0))]
    last: Child<Scale>,
    #[child]
    total: Child<Total>,
}

#[okami_block::block]
impl Block for Diamond {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.input].out, l[self.left].input)?;
        l.connect(l[self.input].out, l[self.right].input)?;
        l.connect(l[self.left].out, l[self.sum].input)?;
        l.connect(l[self.right].out, l[self.sum].input)?;
        l.connect(l[self.sum].out, l[self.last].input)?;
        l.connect(l[self.last].out, l[self.total].input)
    }
}

/// Feeds Begin's count into the diamond (an input requesting a tag).
#[derive(Ports)]
struct Fed {
    #[child(init = Diamond { input: Child::default(), left: Child::default(), right: Child::default(), sum: Child::default(), last: Child::default(), total: Child::default() })]
    diamond: Child<Diamond>,
    #[child]
    feed: Child<Feed>,
}

#[okami_block::block]
impl Block for Fed {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        let diamond = &l[self.diamond];
        let input = l[diamond.input].input;
        l.connect(l[self.feed].out, input)
    }
}

/// Copies Begin's count into the Parallel phase.
#[derive(Ports, Default)]
struct Feed {
    #[input(requests = SOURCE)]
    input: In<f32>,
    #[output]
    out: Out<f32>,
}

#[okami_block::block]
impl Block for Feed {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = *io.read(self.input);
    }
}

/// End: records what Parallel computed.
#[derive(Ports, Default)]
struct Record {
    #[input(requests = RESULT)]
    result: In<f32>,
    #[output]
    seen: Out<f32>,
}

#[okami_block::block]
impl Block for Record {
    fn process(&mut self, io: &Io) {
        *io.write(self.seen) = *io.read(self.result);
    }
}

fn diamond() -> Workstream {
    let fed = Fed { diamond: Child::default(), feed: Child::default() };
    Workstream::build(Phased::new(Count::default(), fed, Record::default())).unwrap()
}

fn seen(ws: &Workstream) -> f32 {
    let root = ws.root::<Phased<Count, Fed, Record>>().unwrap();
    *ws.read(ws.get(root.end).unwrap().seen).unwrap()
}

#[test]
fn dependencies_and_merges_hold_on_the_pool() {
    let mut ws = diamond();
    assert!(ws.is_pooled());
    for step in 0..10 {
        ws.step();
        // x·2 + x·3, ×10, summed into `total`: 50·x.
        assert_eq!(seen(&ws), 50.0 * step as f32, "step {step}");
    }
}

#[test]
fn two_workstreams_share_the_pool() {
    let handles: Vec<_> = (0..2)
        .map(|_| {
            thread::spawn(move || {
                let mut ws = diamond();
                for step in 0..20 {
                    ws.step();
                    assert_eq!(seen(&ws), 50.0 * step as f32);
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().unwrap();
    }
}

// ---- failures -----------------------------------------------------------------------

#[derive(Ports, Default)]
struct Panics {
    #[output]
    out: Out<u32>,
}

#[okami_block::block]
impl Block for Panics {
    fn process(&mut self, _io: &Io) {
        panic!("boom");
    }
}

/// Tries to wait for mail in Parallel.
#[derive(Ports, Default)]
struct Waits {
    #[inbox]
    inbox: Inbox<u32>,
}

#[okami_block::block]
impl Block for Waits {
    fn process(&mut self, io: &Io) {
        io.wait(self.inbox, Some(Duration::from_secs(10)));
    }
}

#[derive(Ports, Default)]
struct Trouble {
    #[child]
    panics: Child<Panics>,
    #[child]
    waits: Child<Waits>,
    #[child]
    count: Child<Count>,
}

#[okami_block::block]
impl Block for Trouble {}

#[test]
fn failing_blocks_are_switched_off_and_the_step_completes() {
    let mut ws = Workstream::build(Phased::new(Nothing, Trouble::default(), Repeat::default())).unwrap();
    let started = Instant::now();
    ws.step();
    assert!(started.elapsed() < Duration::from_secs(5), "waiting in Work must be refused, not block");
    let mut disabled: Vec<_> = ws.disabled().collect();
    disabled.sort();
    assert_eq!(disabled, ["trouble/panics", "trouble/waits"]);
    let failures = ws.failures();
    let waits = failures.iter().find(|f| f.path == "trouble/waits").unwrap();
    assert!(waits.message.contains("must not block"), "{}", waits.message);
    // The others go on, step after step.
    ws.step();
    assert!(ws.should_loop());
    assert_eq!(ws.steps(), 2);
}

// ---- when the pool isn't used -------------------------------------------------------

#[test]
fn a_single_parallel_block_runs_inline() {
    let ws = Workstream::build(Phased::new(Nothing, Count::default(), Nothing)).unwrap();
    assert!(!ws.is_pooled(), "nothing to run in parallel");
}

#[test]
fn realtime_workstreams_never_use_the_pool() {
    let (work, met) = meeting(2, Duration::from_millis(200));
    let mut ws = Workstream::build_realtime(Phased::new(Nothing, work, Nothing)).unwrap();
    assert!(!ws.is_pooled());
    ws.step();
    assert!(!met.load(SeqCst));
}

// ---- the pool's size ---------------------------------------------------------------------

#[test]
fn the_default_size_leaves_a_core_per_heavy_thread() {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    assert_eq!(okami_block::default_parallel_threads(0), cores);
    assert_eq!(okami_block::default_parallel_threads(1), cores.saturating_sub(1).max(1));
    assert_eq!(okami_block::default_parallel_threads(cores + 5), 1, "never empty");

    let mut engine = okami_block::Engine::new();
    let a = engine.add("a", Workstream::build(Count::default()).unwrap());
    let _b = engine.add("b", Workstream::build(Count::default()).unwrap());
    assert_eq!(engine.heavy_threads(), 0);
    engine.set_heavy_thread(a, true).unwrap();
    assert_eq!(engine.heavy_threads(), 1);
}
