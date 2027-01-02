//! Keys, animations and state machines edited, as the Timeline, the State
//! Machines view and Properties ask, and undone.

use okami_animation::{
    Interpolation, Key, Part, Value as KeyValue,
    ClipCue, SoundCue,
    edit::{AnimationEdit as A, ClipEdit as C, KeyEdit, MachineEdit as M, SoundEdit as S, TrackEdit, TrackEditKind as T},
};
use okami_editor::scene::{Change, SceneId, SceneModel, file};
use toml::{Table, Value};

const ANIMATED: &str = r#"
[[entity]]
name = "cube"
[entity.Mover]
position = [0, 0, 0]

[[entity]]
name = "lamp"
[entity.Light]
intensity = 2.0

[[animation]]
name = "bounce"
length = 4.0
loop = true

[[track]]
animation = "bounce"
entity = "cube"
field = "Mover.position"
keys = [{ time = 0, value = [0, 0, 0] }, { time = 2, value = [0, 1, 0], interpolation = "linear" }]

[[track]]
entity = "lamp"
field = "Light.intensity"
keys = [{ time = 0, value = 1 }, { time = 1, value = 3 }]
"#;

const TURNING: &str = r#"
[[entity]]
name = "cube"
[entity.Transform]
translation = [0, 0, 0]

[[track]]
entity = "cube"
field = "Transform"
keys = [{ time = 0, rotation_degrees = [0, 0, 0], interpolation = "linear" }, { time = 2, rotation_degrees = [0, 180, 0] }]
"#;

/// `text` with `change` done, once undoing it was seen to put it back.
fn done(scene: &SceneModel, change: Change) -> Result<SceneModel, String> {
    let mut after = scene.clone();
    let undo = after.apply(&[change])?;
    let mut back = after.clone();
    back.apply(&undo).unwrap();
    assert_eq!((&back.entities, &back.parts), (&scene.entities, &scene.parts));
    Ok(after)
}

fn read(text: &str) -> SceneModel {
    file::read(text).unwrap()
}

/// `text` (`x = ...` lines) as a table, to compare with.
fn table(text: &str) -> Value {
    Value::Table(text.parse::<Table>().unwrap())
}

fn keys(scene: &SceneModel, track: usize) -> Value {
    Value::Table(Table::from_iter([("keys".to_owned(), scene.parts["track"][track]["keys"].clone())]))
}

/// The field `key` of every table of `part`; empty: it hasn't one.
fn all<'a>(scene: &'a SceneModel, part: &str, key: &str) -> Vec<&'a str> {
    let list = scene.parts.get(part).and_then(Value::as_array).into_iter().flatten();
    list.map(|t| t.get(key).and_then(Value::as_str).unwrap_or("")).collect()
}

fn v(values: &[f32]) -> KeyValue {
    KeyValue::from_slice(values).unwrap()
}

fn key(animation: &str, entity: &str, field: &str, time: f32, value: KeyValue) -> Change {
    Change::Key(KeyEdit { animation: animation.into(), entity: entity.into(), field: field.into(), time, value })
}

#[test]
fn a_value_is_keyed_on_its_track_or_a_new_one() {
    let scene = read(ANIMATED);
    let position = |time, value: &[f32]| done(&scene, key("bounce", "cube", "Mover.position", time, v(value)));
    let added = position(1.0, &[5.0, 0.0, 0.0]).unwrap();
    assert_eq!(
        keys(&added, 0),
        table("keys = [{ time = 0, value = [0, 0, 0] }, { time = 1, value = [5, 0, 0] }, { time = 2, value = [0, 1, 0], interpolation = 'linear' }]")
    );
    // At a key's time: that key, going on as it did.
    let replaced = position(2.0, &[9.0, 9.0, 9.0]).unwrap();
    assert_eq!(keys(&replaced, 0)["keys"][1], table("time = 2\nvalue = [9, 9, 9]\ninterpolation = 'linear'"));
    // None there, or only in another animation: a new track.
    let fresh = done(&scene, key("main", "lamp", "Light.range", 0.25, v(&[0.1]))).unwrap();
    assert_eq!(fresh.parts["track"][2], table("entity = 'lamp'\nfield = 'Light.range'\nkeys = [{ time = 0.25, value = 0.1 }]"));
    let other = done(&scene, key("wave", "cube", "Mover.position", 0.0, v(&[1.0, 1.0, 1.0]))).unwrap();
    assert_eq!(all(&other, "track", "animation"), ["bounce", "", "wave"]);
    // A number is spread over a vector; a vector spreads a track of numbers.
    assert_eq!(keys(&position(3.0, &[1.0]).unwrap(), 0)["keys"][2]["value"], table("v = [1, 1, 1]")["v"]);
    let widened = done(&scene, key("main", "lamp", "Light.intensity", 2.0, v(&[1.0, 2.0]))).unwrap();
    assert_eq!(keys(&widened, 1), table("keys = [{ time = 0, value = [1, 1] }, { time = 1, value = [3, 3] }, { time = 2, value = [1, 2] }]"));
    // True and false: a track of their own kind.
    let on = done(&scene, key("main", "lamp", "Light.on", 0.0, KeyValue::bool(true))).unwrap();
    assert_eq!(keys(&on, 2), table("keys = [{ time = 0, value = true }]"));
    assert!(done(&on, key("main", "lamp", "Light.on", 1.0, v(&[0.5]))).is_err());

    assert!(position(-1.0, &[0.0; 3]).is_err());
    for (animation, field, value) in [("main", "position", v(&[1.0])), ("", "Mover.position", v(&[1.0])), ("main", "Transform.scale", KeyValue::bool(true))] {
        assert!(done(&scene, key(animation, "cube", field, 0.0, value)).is_err(), "{field}");
    }
}

#[test]
fn a_transform_is_keyed_whole() {
    let scene = read(TURNING);
    let keyed = |scene: &SceneModel, animation: &str, part: &str, time, value: &[f32]| done(scene, key(animation, "cube", &format!("Transform.{part}"), time, v(value)));
    // At a new time: turned as the track has it then, the scale the entity's.
    let moved = keyed(&scene, "main", "translation", 1.0, &[0.0, 2.0, 0.0]).unwrap();
    assert_eq!(keys(&moved, 0)["keys"][1], table("time = 1\ntranslation = [0, 2, 0]\nrotation_degrees = [0, 90, 0]\nscale = 1"));
    // At a key's: its rotation and the way it goes on, kept.
    let both = keyed(&scene, "main", "translation", 0.0, &[1.0, 0.0, 0.0]).unwrap();
    assert_eq!(keys(&both, 0)["keys"][0], table("time = 0\ntranslation = [1, 0, 0]\nrotation_degrees = [0, 0, 0]\nscale = 1\ninterpolation = 'linear'"));
    // As the gizmo reads it (X 180, Y 45, Z 180 is Y 135): near its neighbours.
    let turned = keyed(&scene, "main", "rotation_degrees", 1.5, &[180.0, 45.0, 180.0]).unwrap();
    assert_eq!(keys(&turned, 0)["keys"][1]["rotation_degrees"], table("v = [0, 135, 0]")["v"]);
    // An even scale is a number; one that isn't makes the others vectors.
    let even = keyed(&scene, "pop", "scale", 0.0, &[2.0, 2.0, 2.0]).unwrap();
    assert_eq!(keys(&even, 1), table("keys = [{ time = 0, translation = [0, 0, 0], rotation_degrees = [0, 0, 0], scale = 2 }]"));
    let uneven = keyed(&even, "pop", "scale", 1.0, &[1.0, 2.0, 1.0]).unwrap();
    assert_eq!((&uneven.parts["track"][1]["keys"][0]["scale"], &uneven.parts["track"][1]["keys"][1]["scale"]), (&table("v = [2, 2, 2]")["v"], &table("v = [1, 2, 1]")["v"]));
    // The entity's own, a quaternion in degrees; one that isn't the scene's isn't guessed.
    let placed = read(&TURNING.replace("translation = [0, 0, 0]", "translation = [1, 2, 3]\nrotation = [0, 0.70710678, 0, 0.70710678]\nscale = [1, 2, 1]"));
    let own = keyed(&placed, "pop", "translation", 0.0, &[4.0, 5.0, 6.0]).unwrap();
    assert_eq!(keys(&own, 1), table("keys = [{ time = 0, translation = [4, 5, 6], rotation_degrees = [0, 90, 0], scale = [1, 2, 1] }]"));
    let elsewhere = done(&scene, key("pop", "elsewhere", "Transform.scale", 0.0, v(&[2.0]))).unwrap();
    assert_eq!(keys(&elsewhere, 1), table("keys = [{ time = 0, scale = 2 }]"));
    assert!(keyed(&scene, "main", "rotation", 0.0, &[0.0, 0.0, 0.0, 1.0]).is_err());
}

#[test]
fn the_timeline_edits_keys_and_tracks() {
    let scene = read(ANIMATED);
    let edit = |scene: &SceneModel, track: usize, kind| {
        let (entity, field) = [("cube", "Mover.position"), ("lamp", "Light.intensity")][track];
        done(scene, Change::Track(TrackEdit { kind, track, entity: entity.into(), field: field.into() }))
    };
    let set = |key, time, value, interpolation| T::SetKey { key, time, value, part: None, interpolation };
    let moved = edit(&scene, 1, set(0, Some(1.5), None, None)).unwrap();
    assert_eq!(keys(&moved, 1), table("keys = [{ time = 1, value = 3 }, { time = 1.5, value = 1 }]"));
    let onto = edit(&scene, 1, set(0, Some(1.0), None, None)).unwrap();
    assert_eq!(keys(&onto, 1), table("keys = [{ time = 1, value = 1 }]"));
    let smooth = edit(&scene, 0, set(1, None, Some(v(&[1.0, 1.0, 1.0])), Some(Interpolation::Bezier))).unwrap();
    assert_eq!(keys(&smooth, 0)["keys"][1], table("time = 2\nvalue = [1, 1, 1]"));
    // Several at once: neither replaces the other on its way.
    let along = edit(&scene, 1, T::MoveKeys { keys: vec![(0, 1.0), (1, 2.0)] }).unwrap();
    assert_eq!(keys(&along, 1), table("keys = [{ time = 1, value = 1 }, { time = 2, value = 3 }]"));
    assert!(edit(&scene, 1, T::MoveKeys { keys: vec![(0, 1.0), (7, 2.0)] }).is_err());
    assert!(edit(&scene, 1, T::DeleteKeys { keys: vec![7] }).is_err());
    assert_eq!(all(&edit(&scene, 0, T::DeleteKeys { keys: vec![0, 1] }).unwrap(), "track", "entity"), ["lamp"]);
    // The last key takes the track; the last track, the list.
    let fewer = edit(&scene, 0, T::DeleteKeys { keys: vec![0] }).unwrap();
    let none = edit(&fewer, 0, T::DeleteKeys { keys: vec![0] }).unwrap();
    assert_eq!(all(&none, "track", "entity"), ["lamp"]);
    let lamp = TrackEdit { kind: T::DeleteTrack, track: 0, entity: "lamp".into(), field: "Light.intensity".into() };
    assert!(!done(&none, Change::Track(lamp.clone())).unwrap().parts.contains_key("track"));
    // Another track there, a key that isn't: made against an older scene.
    assert!(done(&scene, Change::Track(lamp)).is_err() && edit(&scene, 0, set(7, Some(1.0), None, None)).is_err());

    let turning = read(TURNING);
    let part = |part, value: &[f32]| {
        let kind = T::SetKey { key: 0, time: None, value: Some(v(value)), part, interpolation: None };
        done(&turning, Change::Track(TrackEdit { kind, track: 0, entity: "cube".into(), field: "Transform".into() }))
    };
    assert_eq!(keys(&part(Some(Part::Translation), &[5.0, 0.0, 0.0]).unwrap(), 0)["keys"][0]["translation"], table("v = [5, 0, 0]")["v"]);
    assert!(part(Some(Part::Scale), &[1.0, 2.0]).is_err() && part(None, &[1.0]).is_err());
}

#[test]
fn animations_are_added_set_renamed_and_deleted() {
    let scene = read(ANIMATED);
    let edit = |scene: &SceneModel, edit| done(scene, Change::Animation(edit));
    let name = |s: &str| s.to_owned();
    assert_eq!(all(&edit(&scene, A::Add { name: name("wave") }).unwrap(), "animation", "name"), ["bounce", "wave"]);
    assert!(edit(&scene, A::Add { name: name("main") }).is_err(), "a track names it");
    assert!(edit(&scene, A::Add { name: name(" ") }).is_err());
    let set = |scene: &SceneModel, animation: &str, length, looping, autoplay| edit(scene, A::Set { name: name(animation), length, looping, autoplay });
    let once = set(&scene, "bounce", Some(None), Some(false), Some(false)).unwrap();
    assert_eq!(once.parts["animation"][0], table("name = 'bounce'\nautoplay = false"));
    assert_eq!(set(&scene, "bounce", Some(Some(6.5)), None, None).unwrap().parts["animation"][0]["length"], Value::Float(6.5));
    assert!(set(&scene, "bounce", Some(Some(-1.0)), None, None).is_err() && set(&scene, "nope", None, None, None).is_err());
    // One only tracks name is declared, to be set.
    assert_eq!(set(&scene, "main", None, Some(true), None).unwrap().parts["animation"][1], table("name = 'main'\nloop = true"));

    let renamed = |scene: &SceneModel, from: &str, to: &str| edit(scene, A::Rename { name: name(from), to: name(to) });
    let hop = renamed(&scene, "bounce", "hop").unwrap();
    assert_eq!((all(&hop, "animation", "name"), all(&hop, "track", "animation")), (vec!["hop"], vec!["hop", ""]));
    assert!(renamed(&scene, "bounce", "main").is_err());
    let into_main = renamed(&renamed(&scene, "main", "flicker").unwrap(), "bounce", "main").unwrap();
    assert_eq!(all(&into_main, "track", "animation"), ["", "flicker"]);
    let deleted = edit(&scene, A::Delete { name: name("bounce") }).unwrap();
    assert!(!deleted.parts.contains_key("animation"));
    assert_eq!(all(&deleted, "track", "entity"), ["lamp"]);

    assert_eq!(done(&scene, Change::Fps(30.0)).unwrap().parts["timeline"], table("fps = 30"));
    assert!(done(&scene, Change::Fps(0.0)).is_err());
}

#[test]
fn a_component_takes_its_tracks_with_it() {
    let scene = read(ANIMATED);
    let removed = done(&scene, Change::Remove { entity: SceneId(1), component: "Light".into() }).unwrap();
    assert_eq!(all(&removed, "track", "entity"), ["cube"]);
}

#[test]
fn state_machines_are_edited() {
    let name = |s: &str| s.to_owned();
    let door = || name("door");
    let mut scene = read("[[animation]]\nname = 'open'\nlength = 1.0\n[[animation]]\nname = 'idle'\nlength = 2.0\nloop = true\n");
    let edit = |scene: &SceneModel, edit: M| done(scene, Change::Machine(edit));
    let link = |index, set: &dyn Fn(&mut M)| {
        let mut edit = M::SetTransition { machine: door(), index, from: None, to: None, trigger: None, on_finish: None, duration: None, animation: None };
        set(&mut edit);
        edit
    };
    for change in [
        M::AddMachine { name: door() },
        M::AddState { machine: door(), name: name("closed"), place: [0.0, 0.0] },
        M::AddState { machine: door(), name: name("open"), place: [200.0, 40.0] },
        M::SetInitial { machine: door(), state: name("closed") },
        M::SetAnimations { machine: door(), name: name("open"), animations: vec![name("open")] },
        M::SetAnimations { machine: door(), name: name("closed"), animations: vec![name("idle")] },
        M::AddTransition { machine: door(), from: name("closed"), to: name("open"), trigger: name("push") },
        M::AddTransition { machine: door(), from: name("*"), to: name("closed"), trigger: name("reset") },
        link(0, &|e| if let M::SetTransition { duration, animation, .. } = e { (*duration, *animation) = (Some(0.5), Some(Some(name("open")))) }),
        M::Places { machine: door(), places: vec![(name("closed"), [10.0, 20.0])] },
    ] {
        scene = edit(&scene, change).unwrap();
    }
    assert_eq!(scene.parts["machine"][0], table("name = 'door'\ninitial = 'closed'"));
    assert_eq!(scene.parts["state"][0], table("machine = 'door'\nname = 'closed'\nanimations = ['idle']\nplace = [10, 20]"));
    let push = "machine = 'door'\nfrom = 'closed'\nto = 'open'\nduration = 0.5\nanimation = 'open'\n";
    assert_eq!(scene.parts["transition"][0], table(&format!("{push}trigger = 'push'")));

    let finishing = |index| link(index, &|e| if let M::SetTransition { on_finish, .. } = e { *on_finish = Some(true) });
    for refused in [
        M::AddMachine { name: door() },
        M::AddState { machine: door(), name: name("*"), place: [0.0, 0.0] },
        M::AddState { machine: door(), name: name("open"), place: [0.0, 0.0] },
        M::AddTransition { machine: door(), from: name("ajar"), to: name("open"), trigger: name("x") },
        finishing(1), // from any state: only a trigger
        M::DeleteTransition { machine: door(), index: 2 },
        M::DeleteMachine { name: name("gate") },
    ] {
        assert!(edit(&scene, refused.clone()).is_err(), "{refused:?}");
    }

    // A trigger, or finishing: one or the other.
    let finished = edit(&scene, finishing(0)).unwrap();
    assert_eq!(finished.parts["transition"][0], table(&format!("{push}on_finish = true")));
    let shoved = edit(&finished, link(0, &|e| if let M::SetTransition { trigger, .. } = e { *trigger = Some(name("shove")) })).unwrap();
    assert_eq!(shoved.parts["transition"][0], table(&format!("{push}trigger = 'shove'")));
    let waits = edit(&finished, link(0, &|e| if let M::SetTransition { on_finish, .. } = e { *on_finish = Some(false) })).unwrap();
    assert_eq!(waits.parts["transition"][0], table(&format!("{push}trigger = 'to open'")));

    let shut = edit(&scene, M::RenameState { machine: door(), name: name("closed"), to: name("shut") }).unwrap();
    assert_eq!((all(&shut, "machine", "initial"), all(&shut, "transition", "from"), all(&shut, "transition", "to")), (vec!["shut"], vec!["shut", "*"], vec!["open", "shut"]));
    let open_only = edit(&scene, M::DeleteState { machine: door(), name: name("closed") }).unwrap();
    assert_eq!((all(&open_only, "state", "name"), all(&open_only, "machine", "initial")), (vec!["open"], vec![""]));
    assert!(!open_only.parts.contains_key("transition"));
    let reset = edit(&scene, M::DeleteTransition { machine: door(), index: 0 }).unwrap();
    assert_eq!(all(&reset, "transition", "trigger"), ["reset"]);
    let gate = edit(&scene, M::RenameMachine { name: door(), to: name("gate") }).unwrap();
    assert_eq!([all(&gate, "state", "machine"), all(&gate, "transition", "machine")].concat(), ["gate"; 4]);
    let none = edit(&scene, M::DeleteMachine { name: door() }).unwrap();
    assert_eq!(none.parts.keys().collect::<Vec<_>>(), ["animation"]);

    // The animations' names reach the states and transitions playing them.
    let swing = done(&scene, Change::Animation(A::Rename { name: name("open"), to: name("swing") })).unwrap();
    assert_eq!((&swing.parts["state"][1]["animations"][0], all(&swing, "transition", "animation")), (&Value::from("swing"), vec!["swing", ""]));
    let gone = done(&scene, Change::Animation(A::Delete { name: name("open") })).unwrap();
    assert_eq!(all(&gone, "state", "name"), ["closed", "open"], "the state of that name stays");
    assert!(gone.parts["state"][1].get("animations").is_none() && gone.parts["transition"][0].get("animation").is_none());
}

#[test]
fn sounds_are_added_changed_and_deleted() {
    let scene = read(ANIMATED);
    let clip = "sounds/step.ogg".to_owned();
    let sound = SoundCue { bus: "effects".into(), pan: 0.3, ..SoundCue::new("bounce", 1.1, &clip) };
    let one = done(&scene, Change::Sound(S::Add { sound: sound.clone() })).unwrap();
    // Only what isn't the default, and no more decimals than meant.
    assert_eq!(one.parts["sound"][0], table("animation = 'bounce'\ntime = 1.1\nclip = 'sounds/step.ogg'\nbus = 'effects'\npan = 0.3"));
    let two = done(&one, Change::Sound(S::Add { sound: SoundCue::new("main", 0.0, "b.wav") })).unwrap();
    let louder = SoundCue { volume_db: 3.0, lane: 1, ..sound.clone() };
    let set = done(&two, Change::Sound(S::Set { index: 0, clip: clip.clone(), sound: louder })).unwrap();
    assert_eq!((&set.parts["sound"][0]["volume_db"], &set.parts["sound"][0]["lane"]), (&Value::from(3), &Value::from(1)));
    let key = |time, value| Key::new(time, okami_animation::Value::number(value), Default::default());
    let keyed = SoundCue { volume_keys: vec![key(0.0, -60.0), key(0.1, -2.3)], ..sound.clone() };
    let set = done(&two, Change::Sound(S::Set { index: 0, clip: clip.clone(), sound: keyed })).unwrap();
    assert_eq!(set.parts["sound"][0]["volume_keys"], table("k = [{ time = 0, value = -60 }, { time = 0.1, value = -2.3 }]")["k"]);
    // Another is there now: not this one's to change.
    assert!(done(&two, Change::Sound(S::Delete { index: 1, clip: clip.clone() })).is_err());
    assert!(done(&two, Change::Sound(S::Add { sound: SoundCue { pan: 7.0, ..sound } })).is_err());
    let gone = done(&one, Change::Sound(S::Delete { index: 0, clip })).unwrap();
    assert!(!gone.parts.contains_key("sound"));

    // They follow their animation.
    let renamed = done(&two, Change::Animation(A::Rename { name: "bounce".into(), to: "hop".into() })).unwrap();
    assert_eq!(all(&renamed, "sound", "animation"), ["hop", ""]);
    let deleted = done(&two, Change::Animation(A::Delete { name: "bounce".into() })).unwrap();
    assert_eq!(all(&deleted, "sound", "clip"), ["b.wav"]);
    // One only sounds name is an animation too.
    let only = read("[[sound]]\nanimation = \"ring\"\ntime = 0\nclip = \"b.wav\"\n");
    assert!(done(&only, Change::Animation(A::Set { name: "ring".into(), length: None, looping: Some(true), autoplay: None })).is_ok());
}

#[test]
fn clips_are_edited_and_follow_their_animation_and_character() {
    let scene = read(ANIMATED);
    let path = "person.glb#anim.Wave".to_owned();
    let cue = ClipCue { fade_in: 0.35, lane: 1, ..ClipCue::new("bounce", "cube", &path, 1.1, 2.0) };
    let one = done(&scene, Change::Clip(C::Add { cue: cue.clone() })).unwrap();
    assert_eq!(
        one.parts["clip"][0],
        table("animation = 'bounce'\nentity = 'cube'\nclip = 'person.glb#anim.Wave'\ntime = 1.1\nlength = 2\nfade_in = 0.35\nlane = 1")
    );
    let two = done(&one, Change::Clip(C::Add { cue: ClipCue::new("main", "lamp", "b.glb#anim.Nod", 0.0, 1.0) })).unwrap();
    let longer = ClipCue { length: 3.0, ..cue.clone() };
    let set = done(&two, Change::Clip(C::Set { index: 0, clip: path.clone(), cue: longer })).unwrap();
    assert_eq!(set.parts["clip"][0]["length"], Value::from(3));
    assert!(done(&two, Change::Clip(C::Delete { index: 1, clip: path.clone() })).is_err(), "another is there");
    assert!(done(&two, Change::Clip(C::Add { cue: ClipCue { length: 0.0, ..cue } })).is_err());
    assert!(!done(&one, Change::Clip(C::Delete { index: 0, clip: path })).unwrap().parts.contains_key("clip"));

    let renamed = done(&two, Change::Animation(A::Rename { name: "bounce".into(), to: "hop".into() })).unwrap();
    assert_eq!(all(&renamed, "clip", "animation"), ["hop", ""]);
    let deleted = done(&two, Change::Animation(A::Delete { name: "bounce".into() })).unwrap();
    assert_eq!(all(&deleted, "clip", "entity"), ["lamp"]);
    let cube = two.named("cube").unwrap();
    let renamed = done(&two, Change::Rename { entity: cube, name: Some("box".into()) }).unwrap();
    assert_eq!(all(&renamed, "clip", "entity"), ["box", "lamp"]);
    let gone = done(&two, Change::Despawn(cube)).unwrap();
    assert_eq!(all(&gone, "clip", "entity"), ["lamp"]);
}
