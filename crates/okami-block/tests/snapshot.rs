//! `Engine::snapshot`: the plain-data picture inspection tools see.

use okami_block::{
    Block, Child, Delivery, Engine, EngineMailLink, In, Inbox, InterfaceKind, Io, LinkError, Linker, Out, Outbox,
    Ports, Workstream,
};

#[derive(Ports, Default)]
struct Constant {
    #[output(initial = 1.0)]
    out: Out<f32>,
}
#[okami_block::block]
impl Block for Constant {}

#[derive(Ports, Default)]
struct Double {
    #[input(name = "in")]
    input: In<f32>,
    #[input(default = 2.0)]
    factor: In<f32>,
    #[output]
    out: Out<f32>,
    #[outbox]
    level: Outbox<u32>,
}
#[okami_block::block]
impl Block for Double {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = *io.read(self.input) * *io.read(self.factor);
    }
}

#[derive(Ports, Default)]
struct Meter {
    #[inbox(latest)]
    level: Inbox<u32>,
}
#[okami_block::block]
impl Block for Meter {}

/// `source → double` by port, `double.level → meter.level` by mail.
#[derive(Ports, Default)]
struct Chain {
    #[child]
    source: Child<Constant>,
    #[child]
    double: Child<Double>,
    #[child]
    meter: Child<Meter>,
}
#[okami_block::block]
impl Block for Chain {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.source].out, l[self.double].input)?;
        l.connect_mail(l[self.double].level, l[self.meter].level)
    }
}

/// Nests a `Chain`, to check parents and paths.
#[derive(Ports, Default)]
struct Outer {
    #[child]
    chain: Child<Chain>,
}
#[okami_block::block]
impl Block for Outer {}

#[test]
fn describes_tree_links_and_order() {
    let mut engine = Engine::new();
    let ws = engine.add("main", Workstream::build(Outer::default()).unwrap());
    let snapshot = engine.snapshot();

    assert_eq!(snapshot.workstreams.len(), 1);
    let w = &snapshot.workstreams[0];
    assert_eq!((w.id, w.label.as_str(), w.realtime), (ws, "main", false));

    let paths: Vec<&str> = w.blocks.iter().map(|b| b.path.as_str()).collect();
    assert_eq!(paths, ["", "chain", "chain/source", "chain/double", "chain/meter"]);
    let block = |path: &str| w.blocks.iter().find(|b| b.path == path).unwrap();
    assert_eq!(w.root, block("").id);
    assert!(block("").type_name.ends_with("::Outer"));
    // The root is named after its workstream (one name, not two).
    assert_eq!(block("").label, "main");
    assert_eq!(block("chain").label, "chain");
    assert!(block("chain/double").type_name.ends_with("::Double"));
    assert_eq!(block("chain/double").parent, Some(block("chain").id));
    assert_eq!(block("chain").children.len(), 3);

    // The source runs before what it feeds.
    assert!(block("chain/source").order < block("chain/double").order);

    let double = block("chain/double");
    let kinds: Vec<(&str, InterfaceKind, bool)> =
        double.interfaces.iter().map(|i| (i.label.as_str(), i.kind, i.knob)).collect();
    assert_eq!(
        kinds,
        [
            ("in", InterfaceKind::In, false),
            ("factor", InterfaceKind::In, true),
            ("out", InterfaceKind::Out, false),
            ("level", InterfaceKind::Outbox, false),
        ]
    );
    assert_eq!(double.interfaces[1].path, "chain/double/factor");
    assert!(double.interfaces.iter().all(|i| i.exposed));

    let id = |path: &str, label: &str| block(path).interfaces.iter().find(|i| i.label == label).unwrap().id;
    assert_eq!(w.links.len(), 1);
    assert_eq!((w.links[0].from, w.links[0].to), (id("chain/source", "out"), id("chain/double", "in")));
    assert_eq!(w.mail_links.len(), 1);
    assert_eq!(w.mail_links[0].to, id("chain/meter", "level"));
    assert!(snapshot.mail_links.is_empty());
}

#[test]
fn engine_links_resolve_to_inboxes_across_workstreams() {
    let mut engine = Engine::new();
    let a = engine.add("a", Workstream::build(Chain::default()).unwrap());
    let b = engine.add("b", Workstream::build(Chain::default()).unwrap());
    let level = engine.get(engine.root::<Chain>(a).unwrap().double).unwrap().level;
    let meter = engine.get(engine.root::<Chain>(b).unwrap().meter).unwrap().level;
    let before = engine.revision();
    engine.connect_mail(level, meter).unwrap();
    let _listener = engine.listen(level, Delivery::Latest).unwrap();
    assert_eq!(engine.revision(), before + 2);

    let snapshot = engine.snapshot();
    let find = |ws: usize, path: &str, label: &str| {
        let w = &snapshot.workstreams[ws];
        let block = w.blocks.iter().find(|b| b.path == path).unwrap();
        block.interfaces.iter().find(|i| i.label == label).unwrap().id
    };
    let from = find(0, "double", "level");
    let mut expected =
        vec![EngineMailLink { from, to: Some(find(1, "meter", "level")), by_tag: false }, EngineMailLink { from, to: None, by_tag: false }];
    expected.sort();
    assert_eq!(snapshot.mail_links, expected);
}

#[test]
fn revision_moves_on_rebuild_and_snapshot_follows() {
    let mut engine = Engine::new();
    let ws = engine.add("main", Workstream::build(Chain::default()).unwrap());
    let first = engine.snapshot();
    engine.rebuild(ws, Outer::default()).unwrap();
    let second = engine.snapshot();
    assert!(second.revision > first.revision);
    assert_ne!(first, second);
    assert_eq!(second.workstreams[0].blocks.len(), 5);
    // Unchanged engine: equal snapshots, so tools can skip resending.
    assert_eq!(second, engine.snapshot());
}

#[test]
fn a_workstream_can_have_an_icon() {
    let mut engine = Engine::new();
    let ws = engine.add("main", Workstream::build(Chain::default()).unwrap());
    assert_eq!(engine.snapshot().workstreams[0].icon, None);
    let before = engine.revision();
    engine.set_icon(ws, "globe").unwrap();
    assert!(engine.revision() > before, "tools resend the graph");
    assert_eq!(engine.snapshot().workstreams[0].icon.as_deref(), Some("globe"));
    // Kept when the workstream moves to its thread, and across rebuilds.
    let _runner = engine.take(ws).unwrap();
    engine.rebuild(ws, Outer::default()).unwrap();
    assert_eq!(engine.snapshot().workstreams[0].icon.as_deref(), Some("globe"));
}

/// Counts what it's given.
///
/// - one line;
/// - and `another`.
#[derive(okami_block::Ports, Default)]
struct Documented {
    #[input]
    count: okami_block::In<u32>,
}
#[okami_block::block]
impl okami_block::Block for Documented {}

#[derive(okami_block::Ports, Default)]
struct Undocumented {}
#[okami_block::block]
impl okami_block::Block for Undocumented {}

#[test]
fn a_block_carries_its_doc_comment() {
    let mut engine = okami_block::Engine::new();
    engine.add("documented", okami_block::Workstream::build(Documented::default()).unwrap());
    engine.add("bare", okami_block::Workstream::build(Undocumented::default()).unwrap());
    let snapshot = engine.snapshot();
    assert_eq!(snapshot.workstreams[0].blocks[0].doc, "Counts what it's given.\n\n- one line;\n- and `another`.");
    assert_eq!(snapshot.workstreams[1].blocks[0].doc, "");
}
