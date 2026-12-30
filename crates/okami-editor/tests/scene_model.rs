//! A scene as data: its edits undone and redone, and its file written back
//! with everything a person put there kept.

use std::path::{Path, PathBuf};

use okami_editor::scene::{Authored, Change, EditHistory, NewEntity, SceneDiff, SceneId, SceneModel, file, wire};
use toml::{Table, Value};

const SCENE: &str = r#"# A yard at night.

[[entity]] # what everything's under
name = "yard"

[[entity]]
name = "lamp" # by the gate
parent = "yard"
[entity.Transform]
translation = [0.0, 2.0, 0.0] # above the gate
[entity.Light]
color = [1.0, 0.8, 0.5]
intensity = 4.0

# The gate itself.
[[entity]]
name = "gate"
parent = "yard"
[entity.Transform]
translation = [1.0, 0.0, 0.0]

[[entity]]
name = "hinge"
parent = "gate"

[[animation]]
name = "main"
length = 2.0

[[track]] # it flickers
entity = "lamp"
field = "Light.intensity"
keys = [
    { time = 0.0, value = 4.0 }, # bright
    { time = 1.0, value = 1.0 }, # dim
]

[[track]]
entity = "gate"
field = "Transform.translation"
keys = [{ time = 0.0, value = [1.0, 0.0, 0.0] }]

[behaviours.open]
nodes.start = { op = "on_start", then = "tell" }
nodes.tell = { op = "send", signal = "hi", to = { op = "entity", name = "lamp" } }
"#;

const YARD: SceneId = SceneId(0);
const LAMP: SceneId = SceneId(1);
const GATE: SceneId = SceneId(2);
const HINGE: SceneId = SceneId(3);

fn scene() -> SceneModel {
    file::read(SCENE).unwrap()
}

fn table(text: &str) -> Table {
    text.parse().unwrap()
}

/// `scene` without what undo leaves as it is: which id is next.
fn said(scene: &SceneModel) -> SceneModel {
    SceneModel { next: 0, ..scene.clone() }
}

fn set(entity: SceneId, component: &str, path: &str, value: impl Into<Value>) -> Change {
    Change::SetField { entity, component: component.into(), path: vec![path.into()], value: Some(value.into()) }
}

/// Write `changes` into [`SCENE`]: the lines gone, and those new.
fn lines_changed(changes: &[Change]) -> (Vec<String>, Vec<String>) {
    let mut scene = scene();
    let ids = scene.order.clone();
    scene.apply(changes).unwrap();
    let text = file::write(SCENE, &ids, &scene).unwrap();
    assert_same_scene(&file::read(&text).unwrap(), &scene, &text);
    let gone = SCENE.lines().filter(|l| !text.lines().any(|t| t == *l)).map(str::to_owned).collect();
    let new = text.lines().filter(|l| !SCENE.lines().any(|t| t == *l)).map(str::to_owned).collect();
    (gone, new)
}

/// An entity's name, its parent's place and its components, by name.
type PlainEntity = (Option<String>, Option<usize>, Vec<(String, Table)>);

/// `read`, from a file of `scene`, is it (its ids aside).
fn assert_same_scene(read: &SceneModel, scene: &SceneModel, text: &str) {
    let plain = |s: &SceneModel| -> Vec<PlainEntity> {
        let place = |id| s.order.iter().position(|&o| o == id);
        s.order
            .iter()
            .map(|id| {
                let e = &s.entities[id];
                let mut components = e.components.clone();
                components.sort_by(|a, b| a.0.cmp(&b.0));
                (e.name.clone(), e.parent.and_then(place), components)
            })
            .collect()
    };
    assert_eq!(plain(read), plain(scene), "{text}");
    assert_eq!(read.parts, scene.parts, "{text}");
}

#[test]
fn a_value_changed_changes_its_line_only() {
    let (gone, new) = lines_changed(&[set(LAMP, "Light", "intensity", 6.0)]);
    assert_eq!((gone, new), (vec!["intensity = 4.0".into()], vec!["intensity = 6.0".into()]));
    // Its comment stays beside it.
    let at = Value::Array(vec![0.0.into(), 3.0.into(), 0.0.into()]);
    let (_, new) = lines_changed(&[set(LAMP, "Transform", "translation", at)]);
    assert_eq!(new, ["translation = [0.0, 3.0, 0.0] # above the gate"]);
}

#[test]
fn a_key_changed_or_added_keeps_the_others_comments() {
    let mut tracks = scene().parts["track"].clone();
    tracks[0]["keys"][1]["value"] = 2.0.into();
    let (_, new) = lines_changed(&[Change::SetPart { part: "track".into(), value: Some(tracks) }]);
    assert_eq!(new, ["    { time = 1.0, value = 2.0 }, # dim"]);

    let mut tracks = scene().parts["track"].clone();
    tracks[0]["keys"].as_array_mut().unwrap().insert(1, Value::Table(table("time = 0.5\nvalue = 3.0")));
    let (gone, new) = lines_changed(&[Change::SetPart { part: "track".into(), value: Some(tracks) }]);
    assert!(gone.is_empty(), "{gone:?}");
    assert!(new.iter().any(|l| l.contains("time = 0.5")), "{new:?}");
}

#[test]
fn an_entity_added_or_deleted_leaves_the_rest_as_written() {
    let mut scene = scene();
    let ids = scene.order.clone();
    let post = Authored { name: Some("post".into()), parent: Some(YARD), components: vec![("Transform".into(), table("scale = 2.0"))] };
    scene.apply(&[Change::Spawn(NewEntity { id: None, entity: post, before: None })]).unwrap();
    let text = file::write(SCENE, &ids, &scene).unwrap();
    assert!(text.contains("\n[[entity]]\nname = \"post\"\nparent = \"yard\"\n"), "{text}");
    assert!(text.contains("[entity.Transform]\nscale = 2.0\n"), "{text}");
    assert!(text.find("hinge").unwrap() < text.find("post").unwrap(), "{text}");
    assert_same_scene(&file::read(&text).unwrap(), &scene, &text);

    // Before another: there, not at the end; a component without a blank line.
    let first = Authored { name: Some("first".into()), ..Default::default() };
    let camera = Change::Set { entity: YARD, component: "Camera".into(), value: table("fov = 1.0"), at: None };
    scene.apply(&[Change::Spawn(NewEntity { id: None, entity: first, before: Some(YARD) }), camera]).unwrap();
    let text = file::write(SCENE, &ids, &scene).unwrap();
    assert!(text.find("\"first\"").unwrap() < text.find("\"yard\"").unwrap(), "{text}");
    assert!(text.contains("name = \"yard\"\n[entity.Camera]\nfov = 1.0\n"), "{text}");

    let (gone, new) = lines_changed(&[Change::Despawn(GATE)]);
    assert!(new.is_empty(), "{new:?}");
    assert!(gone.contains(&"# The gate itself.".to_owned()), "{gone:?}");
    assert!(!gone.iter().any(|l| l.contains("lamp") || l.contains("flickers")), "{gone:?}");
}

#[test]
fn deleting_takes_what_is_under_and_undo_brings_it_back_in_place() {
    let (mut scene, mut history) = (scene(), EditHistory::default());
    let before = said(&scene);
    let was = scene.clone();
    history.edit(&mut scene, 1, &[Change::Despawn(GATE)]).unwrap();
    assert_eq!(SceneDiff::between(&was, &scene).despawned.into_iter().collect::<Vec<_>>(), [GATE, HINGE]);
    assert_eq!(scene.parts["track"].as_array().unwrap().len(), 1, "its track went with it");
    history.undo(&mut scene).unwrap().unwrap();
    assert_eq!(said(&scene), before);
    history.redo(&mut scene).unwrap().unwrap();
    assert!(scene.get(GATE).is_err() && scene.get(HINGE).is_err());
    assert!(history.redo(&mut scene).is_none());
}

#[test]
fn a_rename_is_followed_by_what_names_it() {
    let (mut scene, mut history) = (scene(), EditHistory::default());
    let before = said(&scene);
    history.edit(&mut scene, 1, &[Change::Rename { entity: LAMP, name: Some("lantern".into()) }]).unwrap();
    assert_eq!(scene.parts["track"][0]["entity"].as_str(), Some("lantern"));
    assert_eq!(scene.parts["behaviours"]["open"]["nodes"]["tell"]["to"]["name"].as_str(), Some("lantern"));
    history.undo(&mut scene).unwrap().unwrap();
    assert_eq!(said(&scene), before);
}

#[test]
fn a_drag_is_one_step() {
    let (mut scene, mut history) = (scene(), EditHistory::default());
    let before = said(&scene);
    history.edit(&mut scene, 1, &[set(LAMP, "Light", "radius", 1.0)]).unwrap();
    for i in 0..50 {
        history.edit(&mut scene, 2, &[set(LAMP, "Light", "intensity", f64::from(i))]).unwrap();
    }
    history.undo(&mut scene).unwrap().unwrap();
    assert_eq!(scene.get(LAMP).unwrap().component("Light").unwrap()["intensity"].as_float(), Some(4.0));
    assert_eq!(history.at(), Some(1));
    history.undo(&mut scene).unwrap().unwrap();
    assert_eq!(said(&scene), before);
    assert_eq!(history.at(), None);
}

#[test]
fn an_edit_that_cannot_be_done_does_nothing() {
    let (mut scene, mut history) = (scene(), EditHistory::default());
    let before = scene.clone();
    let good = set(LAMP, "Light", "intensity", 9.0);
    for (bad, why) in [
        (Change::Rename { entity: LAMP, name: Some("gate".into()) }, "taken"),
        (Change::Reparent { entity: GATE, parent: Some(HINGE) }, "under itself"),
        (Change::Remove { entity: GATE, component: "Light".into() }, "has no Light"),
        (Change::Despawn(SceneId(99)), "no entity 99"),
        (Change::Despawn(LAMP), "the behaviour `open` names `lamp`"),
    ] {
        let err = history.edit(&mut scene, 1, &[good.clone(), bad]).unwrap_err();
        assert!(err.contains(why), "{err}");
        assert_eq!(scene, before);
        assert_eq!(history.at(), None);
    }
}

#[test]
fn a_file_changed_elsewhere_keeps_the_entities_it_shares() {
    let scene = scene();
    // An entity first, the gate gone with its hinge, the lamp moved, the yard renamed.
    let text = SCENE
        .replacen("[[entity]] # what", "[[entity]]\nname = \"new\"\n\n[[entity]] # what", 1)
        .replace("[0.0, 2.0, 0.0]", "[0.0, 5.0, 0.0]");
    let read = scene.recognize(&file::read(&text).unwrap());
    let diff = SceneDiff::between(&scene, &read);
    assert_eq!(diff.spawned.len(), 1, "{diff:?}");
    assert!(diff.despawned.is_empty() && diff.heads.is_empty(), "{diff:?}");
    assert_eq!(diff.components.keys().collect::<Vec<_>>(), [&LAMP]);

    let read = scene.recognize(&file::read(&SCENE.replace("\"yard\"", "\"garden\"")).unwrap());
    let diff = SceneDiff::between(&scene, &read);
    assert!(diff.spawned.is_empty() && diff.despawned.is_empty(), "renamed: {diff:?}");
    assert_eq!(diff.heads.into_iter().collect::<Vec<_>>(), [YARD]);

    let (mut now, mut history) = (scene.clone(), EditHistory::default());
    history.edit(&mut now, 1, &[Change::Replace(Box::new(read))]).unwrap();
    history.undo(&mut now).unwrap().unwrap();
    assert_eq!(said(&now), said(&scene));
}

/// The scenes of both repositories (okami-demos' if this is its submodule).
fn scenes() -> Vec<PathBuf> {
    fn within(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() && !matches!(name.as_str(), "target" | "node_modules") {
                within(&path, found);
            } else if name.ends_with(".scene.toml") || name.ends_with(".prefab.toml") {
                found.push(path);
            }
        }
    }
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut found = Vec::new();
    within(&crates, &mut found);
    within(&crates.join("../../content"), &mut found);
    found
}

#[test]
fn every_scene_is_written_as_it_was() {
    let scenes = scenes();
    assert!(scenes.len() >= 10, "{scenes:?}");
    for path in scenes {
        let text = std::fs::read_to_string(&path).unwrap();
        let scene = file::read(&text).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        // Whichever line endings git gave it (CRLF on Windows).
        let lf = text.replace("\r\n", "\n");
        for text in [lf.replace('\n', "\r\n"), lf] {
            assert_eq!(file::write(&text, &scene.order, &scene).unwrap(), text, "{}", path.display());
        }
        // And as a new file it's the same scene.
        let plain = file::write("", &[], &scene).unwrap();
        assert_same_scene(&file::read(&plain).unwrap(), &scene, &plain);
    }
}

#[test]
fn an_edit_keeps_the_files_line_endings() {
    let mut scene = scene();
    let ids = scene.order.clone();
    let new = Authored { name: Some("new".into()), ..Default::default() };
    scene.apply(&[Change::Spawn(NewEntity { id: None, entity: new, before: None })]).unwrap();
    let lf = file::write(SCENE, &ids, &scene).unwrap();
    assert!(lf.contains("\"new\"") && !lf.contains('\r'), "{lf}");
    let crlf = file::write(&SCENE.replace('\n', "\r\n"), &ids, &scene).unwrap();
    assert_eq!(crlf, lf.replace('\n', "\r\n"));
}

/// Any edits, undone, are as if never made; redone, as if never undone; and
/// what's written of them, into the file as it was, reads the same.
#[test]
fn what_vs_code_is_told_of_every_scene_is_the_scene() {
    let mut told = vec![(PathBuf::from("lines"), "[[entity]]\n[entity.Text]\ntext = \"a \\\"b\\\"\\n[c]\\t\\\\\"\nlist = [{ x = \"1\\n2\" }]\n".to_owned())];
    told.extend(scenes().into_iter().map(|path| (path.clone(), std::fs::read_to_string(path).unwrap())));
    for (path, text) in told {
        let scene = file::read(&text).unwrap();
        let (entities, parts) = wire::said(&scene, &scene.order, scene.parts.keys());
        for (entity, id) in entities.iter().zip(&scene.order) {
            for (said, (name, value)) in entity.components.iter().zip(&scene.entities[id].components) {
                assert_eq!((&said.name, &table(&said.text)), (name, value), "{}", path.display());
                assert_eq!(said.text.lines().count(), value.len(), "a line each: {}", said.text);
            }
        }
        for (part, said) in parts {
            assert_eq!(table(&said.unwrap()).get(&part), scene.parts.get(&part), "{}: {part}", path.display());
        }
    }
}

#[test]
fn a_behaviour_added_has_its_nodes_a_line_each() {
    let mut scene = scene();
    let Some(Value::Table(mut behaviours)) = scene.parts.get("behaviours").cloned() else { panic!() };
    behaviours.insert("close".into(), Value::Table(table("nodes.start = { op = \"on_start\", then = \"tell\" }\nnodes.tell = { op = \"stop\" }")));
    scene.apply(&[Change::SetPart { part: "behaviours".into(), value: Some(Value::Table(behaviours)) }]).unwrap();
    let ids: Vec<SceneId> = file::read(SCENE).unwrap().order;
    let text = file::write(SCENE, &ids, &scene).unwrap();
    assert!(text.contains("[behaviours.close.nodes]\nstart = { op = \"on_start\", then = \"tell\" }\ntell = "), "{text}");
}

#[test]
fn random_edits_are_undone_redone_and_written() {
    let mut seed = 7u64;
    let mut random = |n: usize| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n.max(1)
    };
    let (mut done, mut refused) = (0, 0);
    for _ in 0..150 {
        let (mut scene, mut history) = (scene(), EditHistory::default());
        let ids = scene.order.clone();
        let mut states = vec![said(&scene)];
        for step in 0..12 {
            let mut changes = Vec::new();
            for _ in 0..=random(3) {
                let entity = SceneId(random(scene.next as usize) as u32);
                let other = SceneId(random(scene.next as usize) as u32);
                let component = ["Transform", "Light", "Camera"][random(3)].to_owned();
                changes.push(match random(8) {
                    0 => Change::Set { entity, component, value: table("a = 1\nb = { c = 2 }"), at: None },
                    1 => Change::SetField { entity, component, path: vec!["b".into(), "c".into()], value: (random(2) == 0).then(|| Value::Integer(random(9) as i64)) },
                    2 => Change::Remove { entity, component },
                    3 | 4 => {
                        let name = (random(2) == 0).then(|| format!("new {}", random(1000)));
                        let new = Authored { name, parent: (random(2) == 0).then_some(other), components: vec![(component, table("x = 1.5"))] };
                        Change::Spawn(NewEntity { id: None, entity: new, before: (random(2) == 0).then_some(entity) })
                    }
                    5 => Change::Despawn(entity),
                    6 => Change::Rename { entity, name: Some(format!("named {}", random(1000))) },
                    _ => Change::Reparent { entity, parent: (random(4) > 0).then_some(other) },
                });
            }
            match history.edit(&mut scene, step, &changes) {
                Ok(_) => {
                    done += 1;
                    states.push(said(&scene));
                }
                Err(_) => refused += 1,
            }
            assert_eq!(said(&scene), *states.last().unwrap());
        }
        let text = file::write(SCENE, &ids, &scene).unwrap();
        assert_same_scene(&file::read(&text).unwrap(), &scene, &text);
        for state in states.iter().rev().skip(1) {
            history.undo(&mut scene).unwrap().unwrap();
            assert_eq!(said(&scene), *state);
        }
        assert!(history.undo(&mut scene).is_none());
        for state in states.iter().skip(1) {
            history.redo(&mut scene).unwrap().unwrap();
            assert_eq!(said(&scene), *state);
        }
    }
    assert!(done > 300 && refused > 50, "{done} done, {refused} refused");
}
