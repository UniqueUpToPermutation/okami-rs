//! Workstream phases (design §3a, decisions 28–29): Begin → Parallel → End,
//! and looping only while some block asks.

use std::sync::{Arc, Mutex};

use okami_block::{
    Block, BuildError, Child, Engine, In, Io, Nothing, Out, Phase, Phased, Ports, RUN_PARALLEL, Repeat, SHOULD_LOOP, Tag, Workstream,
};

type Log = Arc<Mutex<Vec<&'static str>>>;

/// Logs its name when it runs.
#[derive(Ports)]
struct Note {
    name: &'static str,
    log: Log,
}

#[okami_block::block]
impl Block for Note {
    fn process(&mut self, _io: &Io) {
        self.log.lock().unwrap().push(self.name);
    }
}

fn note(name: &'static str, log: &Log) -> Note {
    Note { name, log: log.clone() }
}

/// Two notes as one phase.
#[derive(Ports)]
struct Pair {
    #[child(init = note(self.names.0, &self.log))]
    a: Child<Note>,
    #[child(init = note(self.names.1, &self.log))]
    b: Child<Note>,
    names: (&'static str, &'static str),
    log: Log,
}

#[okami_block::block]
impl Block for Pair {}

fn pair(names: (&'static str, &'static str), log: &Log) -> Pair {
    Pair { a: Child::default(), b: Child::default(), names, log: log.clone() }
}

#[test]
fn phases_run_in_order() {
    let log = Log::default();
    let mut ws =
        Workstream::build(Phased::new(pair(("b1", "b2"), &log), pair(("w1", "w2"), &log), note("e", &log))).unwrap();
    assert!(ws.is_phased());
    ws.step();
    assert_eq!(*log.lock().unwrap(), ["b1", "b2", "w1", "w2", "e"]);
    // No SHOULD_LOOP anywhere: the workstream has finished.
    assert!(!ws.should_loop());
}

/// Counts its steps; provides the count.
const COUNT: Tag<u32> = Tag::named("count");

#[derive(Ports, Default)]
struct Counter {
    #[output(provides = COUNT)]
    count: Out<u32>,
}

#[okami_block::block]
impl Block for Counter {
    fn process(&mut self, io: &Io) {
        *io.write(self.count) += 1;
    }
}

/// End: loops until the count reaches 3.
#[derive(Ports, Default)]
struct UntilThree {
    #[input(requests = COUNT)]
    count: In<u32>,
    #[output(provides = SHOULD_LOOP)]
    again: Out<bool>,
}

#[okami_block::block]
impl Block for UntilThree {
    fn process(&mut self, io: &Io) {
        *io.write(self.again) = *io.read(self.count) < 3;
    }
}

#[test]
fn should_loop_decides_whether_to_loop() {
    let mut ws = Workstream::build(Phased::new(Nothing, Counter::default(), UntilThree::default())).unwrap();
    let mut steps = 0;
    loop {
        ws.step();
        steps += 1;
        if !ws.should_loop() {
            break;
        }
    }
    assert_eq!(steps, 3);

    let mut forever = Workstream::build(Phased::new(Nothing, Counter::default(), Repeat::default())).unwrap();
    forever.step();
    assert!(forever.should_loop());

    // Nothing asks: it has finished after any step.
    let mut plain = Workstream::build(Counter::default()).unwrap();
    plain.step();
    assert!(!plain.should_loop());
}

/// Any block can ask, in any phase or with no phases; the workstream loops
/// while any of them does.
#[derive(Ports, Default)]
struct AnyAsk {
    #[child]
    counter: Child<Counter>,
    #[child]
    never: Child<Never>,
    #[child]
    until_three: Child<UntilThree>,
}

#[okami_block::block]
impl Block for AnyAsk {}

/// Never asks for another step (but has the output).
#[derive(Ports, Default)]
struct Never {
    #[output(provides = SHOULD_LOOP)]
    should_loop: Out<bool>,
}

#[okami_block::block]
impl Block for Never {}

#[test]
fn any_block_asking_keeps_it_looping_phases_or_not() {
    // No phases: `until_three` asks twice, `never` doesn't.
    let mut ws = Workstream::build(AnyAsk::default()).unwrap();
    let mut steps = 0;
    while steps < 10 {
        ws.step();
        steps += 1;
        if !ws.should_loop() {
            break;
        }
    }
    assert_eq!(steps, 3);

    // In Begin or Parallel, not only End.
    let mut begin = Workstream::build(Phased::new(Repeat::default(), Counter::default(), Never::default())).unwrap();
    begin.step();
    assert!(begin.should_loop());
    let mut parallel = Workstream::build(Phased::new(Nothing, Repeat::default(), Nothing)).unwrap();
    parallel.step();
    assert!(parallel.should_loop());
}

#[test]
fn the_parallel_block_is_reachable_by_type() {
    let ws = Workstream::build(Phased::new(Nothing, Counter::default(), Repeat::default())).unwrap();
    let count = ws.parallel::<Counter>().unwrap().count;
    assert!(ws.parallel::<Repeat>().is_none(), "wrong type");
    let mut engine = Engine::new();
    let id = engine.add("counter", ws);
    engine.step_all();
    assert_eq!(*engine.workstream(id).unwrap().read(count).unwrap(), 1);
    assert!(engine.parallel::<Counter>(id).is_ok());
}

/// A Parallel block that wants something End computes: a link back in time.
#[derive(Ports, Default)]
struct WantsCount {
    #[input(requests = COUNT)]
    count: In<u32>,
}

#[okami_block::block]
impl Block for WantsCount {}

#[test]
fn a_link_back_to_an_earlier_phase_is_an_error() {
    let err = Workstream::build(Phased::new(Nothing, WantsCount::default(), Counter::default())).err().expect("error");
    match err {
        BuildError::PhaseOrder { from, to, from_phase, to_phase } => {
            assert_eq!((from.as_str(), to.as_str()), ("counter/count", "wants count/count"));
            assert_eq!((from_phase, to_phase), (Phase::End, Phase::Parallel));
        }
        other => panic!("expected PhaseOrder, got {other}"),
    }
}

#[test]
fn the_snapshot_shows_phases() {
    let log = Log::default();
    let mut engine = Engine::new();
    engine.add(
        "ws",
        Workstream::build(
            Phased::new(note("b", &log), pair(("w1", "w2"), &log), Repeat::default()).named(Phase::Begin, "listen"),
        )
        .unwrap(),
    );
    let snapshot = engine.snapshot();
    let phases: Vec<(&str, Option<Phase>)> =
        snapshot.workstreams[0].blocks.iter().map(|b| (b.path.as_str(), b.phase)).collect();
    assert_eq!(
        phases,
        [
            ("", None),
            ("listen", Some(Phase::Begin)),
            ("pair", Some(Phase::Parallel)),
            ("pair/a", Some(Phase::Parallel)),
            ("pair/b", Some(Phase::Parallel)),
            ("repeat", Some(Phase::End)),
        ]
    );
}

/// A phase's block is labelled by what it does: its type's name in words,
/// or the label it was given. Its ID comes from its phase, so relabelling
/// doesn't change it.
#[test]
fn phases_are_labelled_by_what_they_do() {
    assert_eq!(okami_block::type_words::<okami_block::AwaitMail<u32>>(), "await mail");
    assert_eq!(okami_block::type_words::<WantsCount>(), "wants count");
    #[allow(clippy::upper_case_acronyms, dead_code)]
    struct GPUUploader;
    assert_eq!(okami_block::type_words::<GPUUploader>(), "gpu uploader");
    #[allow(dead_code)]
    struct Mp3Decoder;
    assert_eq!(okami_block::type_words::<Mp3Decoder>(), "mp3 decoder");

    // The Begin block's ID and label, in a workstream whose root has the
    // same ID each time.
    let root_id = Workstream::build(Nothing).unwrap().id();
    let id = |root: Phased<Nothing, Counter, Repeat>| {
        let options = okami_block::BuildOptions { id: Some(root_id), ..Default::default() };
        let mut engine = Engine::new();
        engine.add("ws", Workstream::build_with(root, options).unwrap());
        let snapshot = engine.snapshot();
        let begin = snapshot.workstreams[0].blocks.iter().find(|b| b.phase == Some(Phase::Begin)).unwrap();
        (begin.id, begin.label.clone())
    };
    let (plain, plain_label) = id(Phased::new(Nothing, Counter::default(), Repeat::default()));
    let (named, named_label) = id(Phased::new(Nothing, Counter::default(), Repeat::default()).named(Phase::Begin, "idle"));
    assert_eq!((plain_label.as_str(), named_label.as_str()), ("nothing", "idle"));
    assert_eq!(plain, named);
}

#[test]
fn phased_must_be_the_root() {
    #[derive(Ports)]
    struct Nested {
        #[child(init = Phased::new(Nothing, Nothing, Nothing))]
        inner: Child<Phased<Nothing, Nothing, Nothing>>,
    }
    #[okami_block::block]
    impl Block for Nested {}
    let err = Workstream::build(Nested { inner: Child::default() }).err().expect("error");
    assert!(err.to_string().contains("root"), "{err}");
}

/// Wraps a phase's block, as an ECS's Parallel phase does, and orders its
/// two other children though no link says so.
#[derive(Ports)]
struct Wrapper {
    #[child(init = note("first", &self.log))]
    first: Child<Note>,
    #[child(init = pair(("inner a", "inner b"), &self.log))]
    inner: Child<Pair>,
    #[child(init = note("last", &self.log))]
    last: Child<Note>,
    log: Log,
}

#[okami_block::block]
impl Block for Wrapper {
    fn register(&mut self, r: &mut okami_block::Registrar) {
        // Registered after `first`, but ordered before it.
        r.order(self.last, self.first);
    }
}

#[test]
fn order_runs_blocks_in_order_without_links_and_parallel_finds_a_wrapped_block() {
    let log = Log::default();
    let wrapper = Wrapper { first: Child::default(), inner: Child::default(), last: Child::default(), log: log.clone() };
    let mut ws = Workstream::build(Phased::new(Nothing, wrapper, Nothing)).unwrap();
    ws.step();
    let ran = log.lock().unwrap().clone();
    let at = |name| ran.iter().position(|n| *n == name).unwrap();
    assert!(at("last") < at("first"), "{ran:?}");
    assert!(ws.parallel::<Pair>().is_some(), "the first Pair inside the Work phase");
    assert!(ws.parallel::<Wrapper>().is_some());
}

/// Begin: lets the Parallel phase run every other step.
#[derive(Ports)]
struct EveryOther {
    log: Log,
    steps: u32,
    #[output(provides = RUN_PARALLEL)]
    run: Out<bool>,
}

#[okami_block::block]
impl Block for EveryOther {
    fn process(&mut self, io: &Io) {
        self.log.lock().unwrap().push("b");
        *io.write(self.run) = self.steps.is_multiple_of(2);
        self.steps += 1;
    }
}

#[test]
fn begin_can_skip_the_parallel_phase() {
    for two in [false, true] {
        let log = Log::default();
        let begin = EveryOther { log: log.clone(), steps: 0, run: Out::default() };
        let mut ws = if two {
            // A composite of two blocks.
            Workstream::build(Phased::new(begin, pair(("w1", "w2"), &log), note("e", &log))).unwrap()
        } else {
            Workstream::build(Phased::new(begin, note("w", &log), note("e", &log))).unwrap()
        };
        for _ in 0..3 {
            ws.step();
        }
        let ran: Vec<&str> = log.lock().unwrap().iter().copied().filter(|n| n.starts_with('w')).collect();
        let expected: &[&str] = if two { &["w1", "w2", "w1", "w2"] } else { &["w", "w"] };
        assert_eq!(ran, expected, "the Parallel phase ran in steps 1 and 3 only");
        assert_eq!(log.lock().unwrap().iter().filter(|n| **n == "e").count(), 3, "End ran every step");
    }
}
