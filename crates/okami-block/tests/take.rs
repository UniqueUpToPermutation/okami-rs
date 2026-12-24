//! Inputs whose block moves the value out (`#[input(take)]`, `Io::take`).

use okami_block::{Block, BuildError, Child, In, Io, LinkError, Linker, Out, Ports, Tag, Workstream};

const BUFFER: Tag<Vec<u32>> = Tag::named("buffer");

/// Fills its output with a fresh buffer every step.
#[derive(Ports, Default)]
struct Make {
    #[output(provides = BUFFER)]
    out: Out<Vec<u32>>,
}

#[okami_block::block]
impl Block for Make {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = vec![1, 2, 3];
    }
}

/// Takes the buffer and keeps it.
#[derive(Ports, Default)]
struct Keep {
    #[input(take, requests = BUFFER)]
    input: In<Vec<u32>>,
    #[output]
    kept: Out<usize>,
}

#[okami_block::block]
impl Block for Keep {
    fn process(&mut self, io: &Io) {
        let taken = io.take(self.input);
        *io.write(self.kept) = taken.len();
    }
}

/// Reads the buffer (without taking it).
#[derive(Ports, Default)]
struct Look {
    #[input(requests = BUFFER)]
    input: In<Vec<u32>>,
}

#[okami_block::block]
impl Block for Look {}

/// Tries to take from an input not marked `take`.
#[derive(Ports, Default)]
struct Grab {
    #[input(requests = BUFFER)]
    input: In<Vec<u32>>,
}

#[okami_block::block]
impl Block for Grab {
    fn process(&mut self, io: &Io) {
        io.take(self.input);
    }
}

#[derive(Ports, Default)]
struct MakeKeep {
    #[child]
    make: Child<Make>,
    #[child]
    keep: Child<Keep>,
}

#[okami_block::block]
impl Block for MakeKeep {}

#[test]
fn take_moves_the_value_out() {
    let mut ws = Workstream::build(MakeKeep::default()).unwrap();
    ws.step();
    let root = ws.root::<MakeKeep>().unwrap();
    let (make, keep) = (ws.get(root.make).unwrap().out, ws.get(root.keep).unwrap().kept);
    assert_eq!(*ws.read(keep).unwrap(), 3);
    // The source's value is gone: the default was left behind.
    assert!(ws.read(make).unwrap().is_empty());
}

#[derive(Ports, Default)]
struct Shared {
    #[child]
    make: Child<Make>,
    #[child]
    keep: Child<Keep>,
    #[child]
    look: Child<Look>,
}

#[okami_block::block]
impl Block for Shared {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.make].out, l[self.look].input)
    }
}

#[test]
fn a_taken_output_has_no_other_readers() {
    let err = Workstream::build(Shared::default()).err().expect("build fails");
    assert!(matches!(&err, BuildError::SharedTake { input, others, .. }
        if input == "keep/input" && others == &["look/input"]), "{err}");
}

#[derive(Ports, Default)]
struct MakeGrab {
    #[child]
    make: Child<Make>,
    #[child]
    grab: Child<Grab>,
}

#[okami_block::block]
impl Block for MakeGrab {}

#[test]
fn taking_an_unmarked_input_switches_the_block_off() {
    let mut ws = Workstream::build(MakeGrab::default()).unwrap();
    ws.step();
    assert_eq!(ws.disabled().collect::<Vec<_>>(), ["grab"]);
    let make = ws.get(ws.root::<MakeGrab>().unwrap().make).unwrap().out;
    assert_eq!(*ws.read(make).unwrap(), [1, 2, 3]);
}

#[test]
fn an_unlinked_take_input_takes_its_knob() {
    let mut ws = Workstream::build(Keep::default()).unwrap();
    let root = ws.root::<Keep>().unwrap();
    let (input, kept) = (root.input, root.kept);
    ws.set(input, vec![7, 7]).unwrap();
    ws.step();
    assert_eq!(*ws.read(kept).unwrap(), 2);
    ws.step();
    assert_eq!(*ws.read(kept).unwrap(), 0);
}

/// Swaps the buffer for one of its own, which the writer refills.
#[derive(Ports, Default)]
struct Swap {
    #[input(take, requests = BUFFER)]
    input: In<Vec<u32>>,
    #[output]
    got: Out<Vec<u32>>,
}

#[okami_block::block]
impl Block for Swap {
    fn process(&mut self, io: &Io) {
        let full = io.replace(self.input, Vec::with_capacity(64));
        *io.write(self.got) = full;
    }
}

/// Appends to whatever buffer it finds (keeping its memory).
#[derive(Ports, Default)]
struct Refill {
    #[output(provides = BUFFER)]
    out: Out<Vec<u32>>,
}

#[okami_block::block]
impl Block for Refill {
    fn process(&mut self, io: &Io) {
        io.write(self.out).push(7);
    }
}

#[derive(Ports, Default)]
struct RefillSwap {
    #[child]
    refill: Child<Refill>,
    #[child]
    swap: Child<Swap>,
}

#[okami_block::block]
impl Block for RefillSwap {}

#[test]
fn replace_hands_the_writer_a_buffer_back() {
    let mut ws = Workstream::build(RefillSwap::default()).unwrap();
    ws.step();
    ws.step();
    let root = ws.root::<RefillSwap>().unwrap();
    let (out, got) = (ws.get(root.refill).unwrap().out, ws.get(root.swap).unwrap().got);
    assert_eq!(*ws.read(got).unwrap(), vec![7], "one push a step, in the buffer handed back");
    assert!(ws.read(out).unwrap().capacity() >= 64, "the writer's buffer is the one Swap gave");
}
