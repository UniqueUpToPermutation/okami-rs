//! Late blocks (`Registrar::late_child`, `Block::register_late`), port
//! marks, and draining fan-in (`MergeMode::Drain`), with two toy marked
//! types standing in for the ECS's queries and stores.

use std::{
    any::TypeId,
    sync::{Arc, Mutex},
};

use okami_block::{
    AnyPort, Block, BuildError, Child, In, InterfaceKind, Io, LateScope, LinkError, Linker, Mark, Marked, Merge,
    MergeMode, Out, PortType, Ports, Registrar, Unlinked, Workstream,
};

// ---- the toy marks --------------------------------------------------------------

/// Kinds of mark (what a late block looks for).
struct AskKind;
struct NoteKind;

/// A value a late block in Begin answers (like a query).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
struct Ask(u32);

impl Marked for Ask {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<AskKind>(), info: Arc::new(PortType::of::<Ask>()) }
    }
}

/// Values a late block in End collects (like a store), drained each step.
#[derive(Debug, Default, Clone, PartialEq)]
struct Notes(Vec<u32>);

impl Merge for Notes {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Append | MergeMode::Drain)
    }
    fn clear(&mut self) {
        self.0.clear();
    }
    fn merge(&mut self, other: &Self, _mode: MergeMode) {
        self.0.extend_from_slice(&other.0);
    }
    fn drain(&mut self, other: &mut Self) {
        self.0.append(&mut other.0);
    }
}

impl Marked for Notes {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<NoteKind>(), info: Arc::new(PortType::merging::<Notes>()) }
    }
}

/// One port per distinct type among `unlinked` of `kind` and `direction`,
/// each linked to every pin of its type. Returns the ports made.
fn per_type(
    r: &mut Registrar,
    unlinked: &[Unlinked],
    kind: TypeId,
    direction: InterfaceKind,
    make: &mut dyn FnMut(&mut Registrar, &Unlinked) -> AnyPort,
) -> Vec<AnyPort> {
    let mut made: Vec<(TypeId, AnyPort)> = Vec::new();
    for pin in unlinked.iter().filter(|u| u.mark.kind == kind && u.kind == direction) {
        let port = match made.iter().find(|(t, _)| *t == pin.type_id) {
            Some(&(_, port)) => port,
            None => {
                let port = make(r, pin);
                made.push((pin.type_id, port));
                port
            }
        };
        let linked =
            if direction == InterfaceKind::In { r.connect_late(port, pin.port) } else { r.connect_late(pin.port, port) };
        linked.expect("links");
    }
    made.into_iter().map(|(_, p)| p).collect()
}

/// Late, in Begin: answers every unlinked `Ask` input in Parallel with 42.
#[derive(Ports, Default)]
struct Answer {
    outs: Vec<AnyPort>,
    /// The type of every interface it was offered.
    offered: Vec<&'static str>,
}

#[okami_block::block]
impl Block for Answer {
    fn register_late(&mut self, r: &mut Registrar, unlinked: &[Unlinked]) {
        self.offered = unlinked.iter().map(|u| u.type_name).collect();
        self.outs = per_type(r, unlinked, TypeId::of::<AskKind>(), InterfaceKind::In, &mut |r, pin| {
            let ty = pin.mark.info.downcast_ref::<PortType>().expect("a PortType");
            r.output_of(pin.type_name, ty)
        });
    }

    fn process(&mut self, io: &Io) {
        for &out in &self.outs {
            if let Some(ask) = io.write_any(out).downcast_mut::<Ask>() {
                ask.0 = 42;
            }
        }
    }
}

/// Late, in End: collects every unlinked `Notes` output in Parallel, draining.
#[derive(Ports)]
struct Collect {
    ins: Vec<AnyPort>,
    seen: Arc<Mutex<Vec<Vec<u32>>>>,
}

#[okami_block::block]
impl Block for Collect {
    fn register_late(&mut self, r: &mut Registrar, unlinked: &[Unlinked]) {
        self.ins = per_type(r, unlinked, TypeId::of::<NoteKind>(), InterfaceKind::Out, &mut |r, pin| {
            let ty = pin.mark.info.downcast_ref::<PortType>().expect("a PortType");
            r.input_of(pin.type_name, ty, MergeMode::Drain)
        });
    }

    fn process(&mut self, io: &Io) {
        for &input in &self.ins {
            if let Some(notes) = io.read_any(input).downcast_ref::<Notes>() {
                self.seen.lock().unwrap().push(notes.0.clone());
            }
        }
    }
}

/// Begin: just the late `Answer`.
#[derive(Ports, Default)]
struct AnswerBegin {
    answer: Child<Answer>,
}

#[okami_block::block]
impl Block for AnswerBegin {
    fn register(&mut self, r: &mut Registrar) {
        self.answer = r.late_child("answer", Answer::default(), LateScope::Parallel);
    }
}

/// End: just the late `Collect`.
#[derive(Ports)]
struct CollectEnd {
    collect: Child<Collect>,
    seen: Arc<Mutex<Vec<Vec<u32>>>>,
}

#[okami_block::block]
impl Block for CollectEnd {
    fn register(&mut self, r: &mut Registrar) {
        let collect = Collect { ins: Vec::new(), seen: self.seen.clone() };
        self.collect = r.late_child("collect", collect, LateScope::Parallel);
    }
}

// ---- Parallel blocks ----------------------------------------------------------------

/// Reads an `Ask` (unlinked: the late block answers it).
#[derive(Ports, Default)]
struct Asker {
    #[input]
    ask: In<Ask>,
    #[output]
    got: Out<u32>,
}

#[okami_block::block]
impl Block for Asker {
    fn process(&mut self, io: &Io) {
        *io.write(self.got) = io.read(self.ask).0;
    }
}

/// Provides an `Ask` of its own (linked by hand, so the late block leaves
/// its reader alone).
#[derive(Ports, Default)]
struct Seven {
    #[output(initial = Ask(7))]
    out: Out<Ask>,
}

#[okami_block::block]
impl Block for Seven {}

/// Writes one note a step: its number.
#[derive(Ports, Default)]
struct Writer {
    n: u32,
    #[output]
    notes: Out<Notes>,
}

#[okami_block::block]
impl Block for Writer {
    fn process(&mut self, io: &Io) {
        io.write(self.notes).0.push(self.n);
    }
}

#[derive(Ports, Default)]
struct Work {
    #[child]
    a: Child<Asker>,
    #[child]
    b: Child<Asker>,
    #[child]
    c: Child<Asker>,
    #[child]
    seven: Child<Seven>,
    #[child(init = Writer { n: 1, notes: Out::default() })]
    w1: Child<Writer>,
    #[child(init = Writer { n: 2, notes: Out::default() })]
    w2: Child<Writer>,
}


#[okami_block::block]
impl Block for Work {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.seven].out, l[self.c].ask)
    }
}

type Root = okami_block::Phased<AnswerBegin, Work, CollectEnd>;

fn build(seen: &Arc<Mutex<Vec<Vec<u32>>>>) -> Workstream {
    let end = CollectEnd { collect: Child::default(), seen: seen.clone() };
    Workstream::build(Root::new(AnswerBegin::default(), Work::default(), end)).unwrap()
}

fn got(ws: &Workstream, asker: impl Fn(&Work) -> Child<Asker>) -> u32 {
    let work = ws.parallel::<Work>().unwrap();
    *ws.read(ws.get(asker(work)).unwrap().got).unwrap()
}

#[test]
fn a_late_block_answers_unlinked_marked_inputs_one_port_per_type() {
    let seen = Arc::default();
    let mut ws = build(&seen);
    ws.step();
    assert_eq!(got(&ws, |w| w.a), 42);
    assert_eq!(got(&ws, |w| w.b), 42);
    // `c` was linked by hand: left alone.
    assert_eq!(got(&ws, |w| w.c), 7);
    // One output for the one type, shared by both pins.
    let root = ws.root::<Root>().unwrap();
    let begin = ws.get(root.begin).unwrap();
    assert_eq!(ws.get(begin.answer).unwrap().outs.len(), 1);
    assert!(ws.unresolved_tags().is_empty());
}

#[test]
fn draining_fan_in_empties_every_writer_each_step() {
    let seen = Arc::default();
    let mut ws = build(&seen);
    for _ in 0..3 {
        ws.step();
    }
    // Each step: one note from each writer, in their execution order; never
    // the earlier steps' again.
    assert_eq!(*seen.lock().unwrap(), [vec![1, 2], vec![1, 2], vec![1, 2]]);
    let work = ws.parallel::<Work>().unwrap();
    let w1 = ws.get(work.w1).unwrap().notes;
    assert!(ws.read(w1).unwrap().0.is_empty(), "drained");
}

/// A draining input's source may have no other reader.
#[derive(Ports, Default)]
struct DrainTwice {
    #[child(init = Writer { n: 1, notes: Out::default() })]
    writer: Child<Writer>,
    #[child]
    drain: Child<Drainer>,
    #[child]
    other: Child<Reader>,
}

#[derive(Ports, Default)]
struct Drainer {
    #[input(merge = Drain)]
    notes: In<Notes>,
}
#[okami_block::block]
impl Block for Drainer {}

#[derive(Ports, Default)]
struct Reader {
    #[input]
    notes: In<Notes>,
}
#[okami_block::block]
impl Block for Reader {}

#[okami_block::block]
impl Block for DrainTwice {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.writer].notes, l[self.drain].notes)?;
        l.connect(l[self.writer].notes, l[self.other].notes)
    }
}

#[test]
fn a_drained_output_has_no_other_reader() {
    let err = Workstream::build(DrainTwice::default()).err().expect("build fails");
    assert!(matches!(err, BuildError::SharedTake { .. }), "{err}");
}

/// Tries to link outside register_late.
#[derive(Ports, Default)]
struct Early {
    #[child]
    seven: Child<Seven>,
    #[child]
    asker: Child<Asker>,
    result: Option<Result<(), LinkError>>,
}

#[okami_block::block]
impl Block for Early {
    fn register(&mut self, r: &mut Registrar) {
        let (out, input) = (r.get(self.seven).out, r.get(self.asker).ask);
        self.result = Some(r.connect_late(out, input));
    }
}

#[test]
fn only_late_blocks_link_late() {
    let ws = Workstream::build(Early::default()).unwrap();
    assert_eq!(ws.root::<Early>().unwrap().result, Some(Err(LinkError::NotLate)));
}

#[test]
fn a_late_block_looking_in_work_needs_phases() {
    let err = Workstream::build(AnswerBegin::default()).err().expect("build fails");
    assert!(err.to_string().contains("phased root"), "{err}");
}

#[test]
fn late_blocks_rebuild_with_their_ports() {
    let seen = Arc::default();
    let mut ws = build(&seen);
    ws.step();
    let end = CollectEnd { collect: Child::default(), seen: seen.clone() };
    ws.rebuild(Root::new(AnswerBegin::default(), Work::default(), end)).unwrap();
    ws.step();
    assert_eq!(got(&ws, |w| w.a), 42);
    assert_eq!(seen.lock().unwrap().last(), Some(&vec![1, 2]));
}

#[test]
fn only_unlinked_marked_interfaces_are_offered() {
    // Unlinked but unmarked (`Asker::got`, a u32) or marked but linked
    // (`c.ask`, `seven.out`): never offered.
    let seen = Arc::default();
    let ws = build(&seen);
    let root = ws.root::<Root>().unwrap();
    let answer = ws.get(ws.get(root.begin).unwrap().answer).unwrap();
    let mut offered = answer.offered.clone();
    offered.sort();
    let ask = std::any::type_name::<Ask>();
    let notes = std::any::type_name::<Notes>();
    assert_eq!(offered, [ask, ask, notes, notes]);
}
