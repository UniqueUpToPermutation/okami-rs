//! A block's scratch memory (`Io::scratch`): its own, empty each time it runs,
//! and kept, so a step asks for no more once it has grown.

use bumpalo::collections::{CollectIn, Vec as BumpVec};
use okami_block::{Block, Child, Io, Nothing, Out, Phased, Ports, Workstream};

/// Lists `count` numbers in scratch memory, says what it saw.
#[derive(Ports, Default)]
struct Lists {
    count: usize,
    /// Its sum, where the list was, and what the scratch memory held before and after.
    #[output]
    out: Out<(usize, usize, usize, usize)>,
}

#[okami_block::block]
impl Block for Lists {
    fn process(&mut self, io: &Io) {
        let before = io.scratch().allocated_bytes_including_metadata() - io.scratch().chunk_capacity();
        let list: BumpVec<usize> = (0..self.count).collect_in(io.scratch());
        // While other blocks list theirs.
        std::thread::sleep(std::time::Duration::from_millis(1));
        *io.write(self.out) = (list.iter().sum(), list.as_ptr() as usize, before, io.scratch().allocated_bytes());
    }
}

#[derive(Ports, Default)]
struct Many {
    #[child(init = Lists { count: 5000, ..Default::default() })]
    a: Child<Lists>,
    #[child(init = Lists { count: 5000, ..Default::default() })]
    b: Child<Lists>,
    #[child(init = Lists { count: 300, ..Default::default() })]
    c: Child<Lists>,
}

#[okami_block::block]
impl Block for Many {}

/// Steps it: each block's list is its own, in the same place every step.
fn check(mut ws: Workstream, of: impl Fn(&Workstream) -> [Out<(usize, usize, usize, usize)>; 3], own_place: bool) {
    (0..4).for_each(|_| ws.step());
    let seen = |ws: &Workstream| of(ws).map(|out| *ws.read(out).unwrap());
    let grown = seen(&ws);
    assert_eq!(grown.map(|s| s.0), [12_497_500, 12_497_500, 44_850]);
    if own_place {
        assert!(grown[0].1 != grown[1].1 && grown[1].1 != grown[2].1, "{grown:?}");
    }
    (0..20).for_each(|_| {
        ws.step();
        assert_eq!(seen(&ws), grown, "nothing asked for, nothing left from the last step");
    });
    assert_eq!(ws.disabled().count(), 0);
}

#[test]
fn it_is_kept_and_empty_each_step() {
    let ws = Workstream::build(Many::default()).unwrap();
    check(ws, |ws| {
        let many = ws.root::<Many>().unwrap();
        [many.a, many.b, many.c].map(|c| ws.get(c).unwrap().out)
    }, false);
}

#[test]
fn blocks_on_the_pool_have_one_each() {
    let ws = Workstream::build(Phased::new(Nothing, Many::default(), Nothing)).unwrap();
    assert!(ws.is_pooled());
    check(ws, |ws| {
        let many = ws.parallel::<Many>().unwrap();
        [many.a, many.b, many.c].map(|c| ws.get(c).unwrap().out)
    }, true);
}

/// Growing would allocate on the audio thread.
#[test]
fn a_real_time_block_has_none() {
    let mut ws = Workstream::build_realtime(Many::default()).unwrap();
    ws.step();
    assert_eq!(ws.disabled().count(), 3);
    assert!(ws.failures()[0].message.contains("real-time"), "{:?}", ws.failures()[0].message);
}
