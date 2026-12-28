//! Linking by tag (design §5a, decisions 30–31): one test per rule.

use okami_block::{
    Block, BuildError, Child, Delivery, Engine, EngineError, In, Inbox, Io, LinkError, Linker, Out, Outbox, Ports,
    Registrar, Tag, Workstream,
};

const DT: Tag<f32> = Tag::named("dt");
const ENV: Tag<f32> = Tag::named("env");
const MIX: Tag<f32> = Tag::named("mix");
const NOTES: Tag<u32> = Tag::named("notes");

// ---- small blocks -------------------------------------------------------------------

/// A constant output, optionally providing a tag (configured, so the tag is
/// given in `register` rather than by the derive).
#[derive(Ports, Default)]
struct Value {
    value: f32,
    provides: Option<Tag<f32>>,
    #[output(initial = self.value)]
    out: Out<f32>,
}

#[okami_block::block]
impl Block for Value {
    fn register(&mut self, r: &mut Registrar) {
        if let Some(tag) = self.provides {
            r.provide(self.out, tag);
        }
    }
}

fn value(value: f32, tag: Tag<f32>) -> Value {
    Value { value, provides: Some(tag), ..Default::default() }
}

/// Copies its input, which may request a tag (default -1: "unlinked").
#[derive(Ports, Default)]
struct Echo {
    requests: Option<Tag<f32>>,
    #[input(name = "in", default = -1.0)]
    input: In<f32>,
    #[output]
    out: Out<f32>,
}

#[okami_block::block]
impl Block for Echo {
    fn register(&mut self, r: &mut Registrar) {
        if let Some(tag) = self.requests {
            r.request(self.input, tag);
        }
    }
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = *io.read(self.input);
    }
}

fn echo(tag: Tag<f32>) -> Echo {
    Echo { requests: Some(tag), ..Default::default() }
}

/// Tags through the derive: provides `DT`.
#[derive(Ports, Default)]
struct Clock {
    #[output(initial = 0.5, provides = DT)]
    dt: Out<f32>,
}
#[okami_block::block]
impl Block for Clock {}

/// Tags through the derive: requests `DT`.
#[derive(Ports, Default)]
struct Integrate {
    #[input(default = -1.0, requests = DT)]
    dt: In<f32>,
    #[output]
    out: Out<f32>,
}
#[okami_block::block]
impl Block for Integrate {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = *io.read(self.dt);
    }
}

// ---- within a tree --------------------------------------------------------------------

/// work → deep → integrate, two levels below where `Clock` sits.
#[derive(Ports, Default)]
struct Deep {
    #[child]
    integrate: Child<Integrate>,
}
#[okami_block::block]
impl Block for Deep {}

#[derive(Ports, Default)]
struct Work {
    #[child]
    deep: Child<Deep>,
}
#[okami_block::block]
impl Block for Work {}

#[derive(Ports, Default)]
struct Phases {
    #[child]
    begin: Child<Clock>,
    #[child]
    work: Child<Work>,
}
#[okami_block::block]
impl Block for Phases {}

#[test]
fn a_request_finds_a_provider_anywhere_in_an_enclosing_scope() {
    let mut ws = Workstream::build(Phases::default()).unwrap();
    ws.step();
    let root = ws.root::<Phases>().unwrap();
    let deep = ws.get(ws.get(root.work).unwrap().deep).unwrap();
    let out = ws.get(deep.integrate).unwrap().out;
    assert_eq!(*ws.read(out).unwrap(), 0.5);
    assert!(ws.unresolved_tags().is_empty());
}

/// An explicit link wins: the tag only fills what's still unlinked.
#[derive(Ports, Default)]
struct Explicit {
    #[child(init = value(0.5, DT))]
    tagged: Child<Value>,
    #[child(init = Value { value: 7.0, ..Default::default() })]
    seven: Child<Value>,
    #[child(init = echo(DT))]
    echo: Child<Echo>,
}
#[okami_block::block]
impl Block for Explicit {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.seven].out, l[self.echo].input)
    }
}

#[test]
fn explicit_links_win() {
    let mut ws = Workstream::build(Explicit::default()).unwrap();
    ws.step();
    let out = ws.get(ws.root::<Explicit>().unwrap().echo).unwrap().out;
    assert_eq!(*ws.read(out).unwrap(), 7.0);
}

/// Each voice provides `env` inside; its echo finds its own.
#[derive(Ports, Default)]
struct Voice {
    level: f32,
    #[child(init = value(self.level, ENV))]
    env: Child<Value>,
    #[child(init = echo(ENV))]
    echo: Child<Echo>,
}
#[okami_block::block]
impl Block for Voice {}

#[derive(Ports, Default)]
struct Voices {
    #[child(init = Voice { level: 1.0, ..Default::default() })]
    one: Child<Voice>,
    #[child(init = Voice { level: 2.0, ..Default::default() })]
    two: Child<Voice>,
}
#[okami_block::block]
impl Block for Voices {}

#[test]
fn the_nearest_provider_wins() {
    let mut ws = Workstream::build(Voices::default()).unwrap();
    ws.step();
    let root = ws.root::<Voices>().unwrap();
    let echo_of = |voice| ws.get(ws.get::<Voice>(voice).unwrap().echo).unwrap().out;
    assert_eq!(*ws.read(echo_of(root.one)).unwrap(), 1.0);
    assert_eq!(*ws.read(echo_of(root.two)).unwrap(), 2.0);
}

/// From outside both voices, `env` is provided twice at the same level.
#[derive(Ports, Default)]
struct Ambiguous {
    #[child]
    voices: Child<Voices>,
    #[child(init = echo(ENV))]
    echo: Child<Echo>,
}
#[okami_block::block]
impl Block for Ambiguous {}

#[test]
fn two_providers_at_the_same_level_are_an_error() {
    let err = Workstream::build(Ambiguous::default()).err().expect("ambiguous");
    match &err {
        BuildError::AmbiguousTag { path, tag, candidates } => {
            assert_eq!(path, "echo/in");
            assert_eq!(*tag, "env");
            assert_eq!(candidates.len(), 2);
        }
        other => panic!("expected AmbiguousTag, got {other}"),
    }
}

/// Nothing provides `dt`: the input stays a knob, with a warning.
#[derive(Ports, Default)]
struct Lonely {
    #[child(init = echo(DT))]
    echo: Child<Echo>,
}
#[okami_block::block]
impl Block for Lonely {}

#[test]
fn a_request_without_provider_keeps_its_default_and_warns() {
    let mut ws = Workstream::build(Lonely::default()).unwrap();
    ws.step();
    let echo = ws.get(ws.root::<Lonely>().unwrap().echo).unwrap();
    let (input, out) = (echo.input, echo.out);
    assert_eq!(*ws.read(out).unwrap(), -1.0);
    let warnings = ws.unresolved_tags();
    assert_eq!(warnings.len(), 1);
    assert_eq!((warnings[0].path.as_str(), warnings[0].tag), ("echo/in", "dt"));
    // Still a knob.
    ws.set(input, 3.0).unwrap();
    ws.step();
    assert_eq!(*ws.read(out).unwrap(), 3.0);
}

/// `private` keeps a provider from being found outside.
#[derive(Ports, Default)]
struct Hidden {
    #[child(init = value(0.5, DT))]
    clock: Child<Value>,
}
#[okami_block::block]
impl Block for Hidden {
    fn register(&mut self, r: &mut Registrar) {
        let out = r.get(self.clock).out;
        r.private(out);
    }
}

#[derive(Ports, Default)]
struct BehindPrivate {
    #[child]
    hidden: Child<Hidden>,
    #[child(init = echo(DT))]
    echo: Child<Echo>,
}
#[okami_block::block]
impl Block for BehindPrivate {}

#[test]
fn private_providers_are_not_found_outside() {
    let mut ws = Workstream::build(BehindPrivate::default()).unwrap();
    ws.step();
    let out = ws.get(ws.root::<BehindPrivate>().unwrap().echo).unwrap().out;
    assert_eq!(*ws.read(out).unwrap(), -1.0);
    assert_eq!(ws.unresolved_tags().len(), 1);
}

/// An input may provide a tag that outputs request: fan-in, merged.
#[derive(Ports, Default)]
struct Mixer {
    #[input(merge = Sum, provides = MIX)]
    sum: In<f32>,
    #[output]
    out: Out<f32>,
}
#[okami_block::block]
impl Block for Mixer {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = *io.read(self.sum);
    }
}

#[derive(Ports, Default)]
struct Tap {
    level: f32,
    #[output(initial = self.level, requests = MIX)]
    out: Out<f32>,
}
#[okami_block::block]
impl Block for Tap {}

#[derive(Ports, Default)]
struct Bus {
    #[child(init = Tap { level: 1.0, ..Default::default() })]
    a: Child<Tap>,
    #[child(init = Tap { level: 2.5, ..Default::default() })]
    b: Child<Tap>,
    #[child]
    mixer: Child<Mixer>,
}
#[okami_block::block]
impl Block for Bus {}

#[test]
fn outputs_can_request_an_input_and_merge_into_it() {
    let mut ws = Workstream::build(Bus::default()).unwrap();
    ws.step();
    let out = ws.get(ws.root::<Bus>().unwrap().mixer).unwrap().out;
    assert_eq!(*ws.read(out).unwrap(), 3.5);
}

/// A tag whose ID matches but whose type doesn't is a link error.
#[derive(Ports, Default)]
struct Counter {
    #[output(provides = Tag::<u32>::named("dt"))]
    out: Out<u32>,
}
#[okami_block::block]
impl Block for Counter {}

#[derive(Ports, Default)]
struct Mismatch {
    #[child]
    counter: Child<Counter>,
    #[child(init = echo(DT))]
    echo: Child<Echo>,
}
#[okami_block::block]
impl Block for Mismatch {}

#[test]
fn a_provider_of_another_type_is_an_error() {
    let err = Workstream::build(Mismatch::default()).err().expect("type mismatch");
    assert!(matches!(err, BuildError::Link { source: LinkError::TypeMismatch { .. }, .. }), "{err}");
}

// ---- mailboxes ------------------------------------------------------------------------

/// Sends the step number every step, to whoever provides `notes`.
#[derive(Ports, Default)]
struct Sender {
    #[outbox(requests = NOTES)]
    out: Outbox<u32>,
}
#[okami_block::block]
impl Block for Sender {
    fn process(&mut self, io: &Io) {
        io.send(self.out, io.step() as u32);
    }
}

/// Counts what arrives in its `notes` inbox.
#[derive(Ports, Default)]
struct Receiver {
    #[inbox(capacity = 16, provides = NOTES)]
    input: Inbox<u32>,
    #[output]
    total: Out<u32>,
}
#[okami_block::block]
impl Block for Receiver {
    fn process(&mut self, io: &Io) {
        let n = io.receive(self.input).count() as u32;
        *io.write(self.total) += n;
    }
}

#[derive(Ports, Default)]
struct Both {
    #[child]
    tx: Child<Sender>,
    #[child]
    rx: Child<Receiver>,
}
#[okami_block::block]
impl Block for Both {}

#[test]
fn mailboxes_link_by_tag_within_a_tree() {
    let mut ws = Workstream::build(Both::default()).unwrap();
    ws.step(); // the receiver runs after the sender, but takes only what was there at the start
    ws.step();
    let total = ws.get(ws.root::<Both>().unwrap().rx).unwrap().total;
    assert_eq!(*ws.read(total).unwrap(), 1);
    assert!(ws.unresolved_tags().is_empty());
}

#[derive(Ports, Default)]
struct TxRoot {
    #[child]
    tx: Child<Sender>,
}
#[okami_block::block]
impl Block for TxRoot {}

#[derive(Ports, Default)]
struct RxRoot {
    #[child]
    rx: Child<Receiver>,
}
#[okami_block::block]
impl Block for RxRoot {}

fn total(engine: &Engine, rx: okami_block::WorkstreamId) -> u32 {
    let total = engine.get(engine.root::<RxRoot>(rx).unwrap().rx).unwrap().total;
    *engine.workstream(rx).unwrap().read(total).unwrap()
}

#[test]
fn mailboxes_link_by_tag_across_workstreams_in_either_order() {
    for receiver_first in [false, true] {
        let mut engine = Engine::new();
        let (rx, tx_ws);
        if receiver_first {
            rx = engine.add("rx", Workstream::build(RxRoot::default()).unwrap());
            tx_ws = engine.add("tx", Workstream::build(TxRoot::default()).unwrap());
        } else {
            tx_ws = engine.add("tx", Workstream::build(TxRoot::default()).unwrap());
            rx = engine.add("rx", Workstream::build(RxRoot::default()).unwrap());
        }
        let _ = tx_ws;
        engine.check_tags().unwrap();
        assert!(engine.unresolved_tags().is_empty());
        for _ in 0..3 {
            engine.step_all();
        }
        // Three sent; with the receiver stepped first, the last is still queued.
        assert_eq!(total(&engine, rx), if receiver_first { 2 } else { 3 }, "receiver_first = {receiver_first}");

        let snapshot = engine.snapshot();
        assert_eq!(snapshot.mail_links.len(), 1);
        assert!(snapshot.mail_links[0].by_tag);
    }
}

#[test]
fn an_unanswered_mailbox_request_is_a_warning_in_the_engine() {
    let mut engine = Engine::new();
    engine.add("tx", Workstream::build(TxRoot::default()).unwrap());
    let warnings = engine.unresolved_tags();
    assert_eq!(warnings.len(), 1);
    assert_eq!((warnings[0].path.as_str(), warnings[0].tag), ("tx/tx/out", "notes"));
    engine.check_tags().unwrap();
}

#[test]
fn two_workstreams_providing_a_tag_are_an_error() {
    let mut engine = Engine::new();
    engine.add("tx", Workstream::build(TxRoot::default()).unwrap());
    engine.add("rx1", Workstream::build(RxRoot::default()).unwrap());
    engine.add("rx2", Workstream::build(RxRoot::default()).unwrap());
    match engine.check_tags() {
        Err(EngineError::AmbiguousTag { tag, candidates }) => {
            assert_eq!(tag, "notes");
            assert_eq!(candidates, ["rx1/rx/input", "rx2/rx/input"]);
        }
        other => panic!("expected AmbiguousTag, got {other:?}"),
    }
    // And outside senders can't choose either.
    assert!(matches!(engine.sender_tag(NOTES), Err(EngineError::AmbiguousTag { .. })));
}

#[test]
fn outside_senders_find_inboxes_by_tag() {
    let mut engine = Engine::new();
    let rx = engine.add("rx", Workstream::build(RxRoot::default()).unwrap());
    assert!(matches!(engine.sender_tag(Tag::<u32>::named("nope")), Err(EngineError::UnknownTag("nope"))));
    let sender = engine.sender_tag(NOTES).unwrap();
    sender.send(1);
    sender.send(2);
    engine.step_all();
    assert_eq!(total(&engine, rx), 2);
}

#[test]
fn rebuilding_doesnt_duplicate_engine_tag_links() {
    let mut engine = Engine::new();
    let tx = engine.add("tx", Workstream::build(TxRoot::default()).unwrap());
    let rx = engine.add("rx", Workstream::build(RxRoot::default()).unwrap());
    engine.rebuild(tx, TxRoot::default()).unwrap();
    engine.rebuild(rx, RxRoot::default()).unwrap();
    engine.step_all();
    // One message, delivered once (a duplicate link would deliver it twice).
    assert_eq!(total(&engine, rx), 1);
    assert_eq!(engine.snapshot().mail_links.len(), 1);
}

#[test]
fn the_snapshot_marks_tags_and_tag_links() {
    let mut engine = Engine::new();
    engine.add("phases", Workstream::build(Phases::default()).unwrap());
    let snapshot = engine.snapshot();
    let ws = &snapshot.workstreams[0];
    assert_eq!(ws.links.len(), 1);
    assert!(ws.links[0].by_tag);
    let interfaces: Vec<_> = ws.blocks.iter().flat_map(|b| &b.interfaces).collect();
    let provider = interfaces.iter().find(|i| i.path == "begin/dt").unwrap();
    let requester = interfaces.iter().find(|i| i.path == "work/deep/integrate/dt").unwrap();
    assert_eq!(provider.provides.map(|t| t.name), Some("dt"));
    assert_eq!(requester.requests.map(|t| (t.id, t.name)), Some((DT.id(), "dt")));
    assert!(!requester.knob);
}

#[test]
fn listeners_find_outboxes_by_tag() {
    #[derive(Ports, Default)]
    struct Meter {
        #[outbox(provides = Tag::<u32>::named("level"))]
        level: Outbox<u32>,
    }
    #[okami_block::block]
    impl Block for Meter {
        fn process(&mut self, io: &Io) {
            io.send(self.level, 9);
        }
    }
    #[derive(Ports, Default)]
    struct MeterRoot {
        #[child]
        meter: Child<Meter>,
    }
    #[okami_block::block]
    impl Block for MeterRoot {}

    let mut engine = Engine::new();
    engine.add("meter", Workstream::build(MeterRoot::default()).unwrap());
    let rx = engine.listen_tag(Tag::<u32>::named("level"), Delivery::Latest).unwrap();
    engine.step_all();
    assert_eq!(rx.try_recv(), Some(9));
}
