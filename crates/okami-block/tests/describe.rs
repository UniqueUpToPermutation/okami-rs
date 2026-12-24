//! `#[derive(Describe)]` and port schemas in engine snapshots.

// The test types exist to be described, not used.
#![allow(dead_code)]

use okami_block::{
    Block, Describe, Engine, In, Inbox, Io, Out, Outbox, Ports, Workstream,
    describe::{Shape, describe},
};
use okami_core::KeyEvent;

#[derive(Describe, Clone)]
struct Note {
    key: u8,
    velocity: f32,
    /// No `Describe`: shown by name only.
    _opaque: Opaque,
}

#[derive(Clone)]
struct Opaque;

#[derive(Describe, Clone)]
enum Command {
    Stop,
    Play(Note),
    Seek { seconds: f64 },
}

#[derive(Describe, Clone)]
struct Tagged<T>(u32, T);

#[test]
fn derive_describes_structs_enums_and_generics() {
    let note = describe::<Note>();
    let Shape::Struct(fields) = &note.shape else { panic!("{note:?}") };
    let names: Vec<&str> = fields.iter().map(|f| f.name).collect();
    assert_eq!(names, ["key", "velocity", "_opaque"]);
    assert_eq!(fields[0].ty.shape, Shape::Value);
    assert_eq!(fields[2].ty.shape, Shape::Unknown);
    assert!(fields[2].ty.name.ends_with("Opaque"));

    let Shape::Enum(variants) = describe::<Command>().shape else { panic!() };
    let names: Vec<(&str, usize)> = variants.iter().map(|v| (v.name, v.fields.len())).collect();
    assert_eq!(names, [("Stop", 0), ("Play", 1), ("Seek", 1)]);
    assert_eq!(variants[1].fields[0].name, "0");
    assert!(matches!(variants[1].fields[0].ty.shape, Shape::Struct(_)), "the note inside is described too");

    // A generic parameter is described through its own impl.
    let Shape::Struct(fields) = describe::<Tagged<KeyEvent>>().shape else { panic!() };
    assert_eq!((fields[0].name, fields[1].name), ("0", "1"));
    assert!(matches!(fields[1].ty.shape, Shape::Struct(_)));
}

#[derive(Ports, Default)]
struct Player {
    #[inbox]
    commands: Inbox<Command>,
    #[outbox]
    keys: Outbox<KeyEvent>,
    #[input]
    gain: In<f32>,
    #[output]
    opaque: Out<OpaqueValue>,
}

#[derive(Default)]
struct OpaqueValue;

#[okami_block::block]
impl Block for Player {
    fn process(&mut self, _io: &Io) {}
}

#[test]
fn ports_carry_their_schema_into_snapshots() {
    let mut engine = Engine::new();
    engine.add("player", Workstream::build(Player::default()).unwrap());
    let snapshot = engine.snapshot();
    let root = &snapshot.workstreams[0].blocks[0];
    let schema = |label: &str| root.interfaces.iter().find(|i| i.label == label).unwrap().schema.clone();

    assert!(matches!(schema("commands").unwrap().shape, Shape::Enum(_)));
    assert!(schema("keys").unwrap().name.ends_with("KeyEvent"));
    assert_eq!(schema("gain").unwrap().shape, Shape::Value);
    assert_eq!(schema("opaque"), None, "no Describe: no schema");
}
