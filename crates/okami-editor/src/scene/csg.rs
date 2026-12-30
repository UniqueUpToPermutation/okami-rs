//! Pieces that change CSG object (docs/design/data-and-brushes.md §4): their
//! faces' brush numbers are of the object's `BrushSets`, so moved or pasted
//! into another object they get the numbers of the same brushes there,
//! added to its palette if it hasn't them.

use std::collections::{BTreeMap, BTreeSet};

use toml::{Table, Value};

use super::{Change, SceneId, SceneModel};

const CSG: &str = "Csg";
/// What has an object's palette.
const BRUSHES: &str = "BrushSets";
const FACES: &str = "FaceTopology";

/// The CSG object `id` is a piece of.
fn object_of_piece(scene: &SceneModel, id: SceneId) -> Option<SceneId> {
    let entity = scene.entities.get(&id)?;
    entity.component(CSG)?;
    let above = entity.parent.filter(|parent| scene.entities.get(parent).is_some_and(|parent| parent.component(CSG).is_some()));
    above.filter(|&above| object_of_piece(scene, above).is_none())
}

/// `id`'s faces' brush numbers.
fn numbers(scene: &SceneModel, id: SceneId) -> Vec<i64> {
    let brush = scene.entities.get(&id).and_then(|entity| entity.component(FACES)?.get("brush")?.as_array());
    brush.into_iter().flatten().map(|number| number.as_integer().unwrap_or(0)).collect()
}

fn palette(scene: &SceneModel, object: SceneId) -> Table {
    let palette = scene.entities.get(&object).and_then(|entity| entity.component(BRUSHES)?.get("palette")?.as_table());
    palette.cloned().unwrap_or_default()
}

/// The brushes `id`'s faces have, by number, if it's a piece.
pub(super) fn brushes(scene: &SceneModel, id: SceneId) -> Option<Table> {
    let all = palette(scene, object_of_piece(scene, id)?);
    let used: Table = numbers(scene, id).iter().filter_map(|n| all.get_key_value(&n.to_string())).map(|(n, b)| (n.clone(), b.clone())).collect();
    (!used.is_empty()).then_some(used)
}

/// What gives `piece` the numbers its object has for the brushes `source`
/// numbers as its faces do. (A number `source` lacks stays.)
fn renumber(scene: &SceneModel, piece: SceneId, source: &Table) -> Vec<Change> {
    let Some(object) = object_of_piece(scene, piece) else { return Vec::new() };
    let mut palette = palette(scene, object);
    // Numbers something says already, there or not.
    let own = scene.entities[&object].component(CSG).and_then(|csg| csg.get("brush")?.as_integer());
    let pieces = scene.entities.iter().filter(|(id, entity)| entity.parent == Some(object) && **id != piece);
    let mut said: BTreeSet<i64> = pieces.flat_map(|(&id, _)| numbers(scene, id)).chain(own).collect();
    let before = numbers(scene, piece);
    // (One it keeps, `source` lacking it, too.)
    said.extend(before.iter().filter(|number| !source.contains_key(&number.to_string())));
    let mut changes = Vec::new();
    let mut to: BTreeMap<i64, i64> = BTreeMap::new();
    for &number in &before {
        let Some(brush) = source.get(&number.to_string()).filter(|_| !to.contains_key(&number)) else { continue };
        let same = palette.iter().find(|(_, there)| *there == brush).and_then(|(number, _)| number.parse().ok());
        let new = same.unwrap_or_else(|| {
            let free = (1..).find(|n: &i64| !palette.contains_key(&n.to_string()) && !said.contains(n)).unwrap_or(number);
            palette.insert(free.to_string(), brush.clone());
            let path = vec!["palette".to_owned(), free.to_string()];
            changes.push(Change::SetField { entity: object, component: BRUSHES.into(), path, value: Some(brush.clone()) });
            free
        });
        to.insert(number, new);
    }
    let after: Vec<i64> = before.iter().map(|number| to.get(number).copied().unwrap_or(*number)).collect();
    if after != before {
        let value = Value::Array(after.into_iter().map(Value::Integer).collect());
        changes.push(Change::SetField { entity: piece, component: FACES.into(), path: vec!["brush".into()], value: Some(value) });
    }
    changes
}

/// `changes`, and what gives each of `pieces` (with the brushes it had, by
/// number) its numbers where they leave it.
pub(super) fn with_brushes(scene: &SceneModel, mut changes: Vec<Change>, pieces: Vec<(SceneId, Table)>) -> Result<Vec<Change>, String> {
    if pieces.is_empty() {
        return Ok(changes);
    }
    let mut after = scene.clone();
    after.apply(&changes)?;
    for (piece, source) in pieces {
        let more = renumber(&after, piece, &source);
        after.apply(&more)?;
        changes.extend(more);
    }
    Ok(changes)
}

/// `changes` to `scene`, those pieces they put under another object keeping their brushes.
pub fn carrying(scene: &SceneModel, changes: Vec<Change>) -> Result<Vec<Change>, String> {
    let moved = |change: &Change| match change {
        Change::Reparent { entity, parent } if scene.entities.get(entity)?.parent != *parent => Some((*entity, brushes(scene, *entity)?)),
        _ => None,
    };
    let pieces = changes.iter().filter_map(moved).collect();
    with_brushes(scene, changes, pieces)
}

#[cfg(test)]
mod tests {
    use super::super::{file, wire};
    use super::*;

    const SCENE: &str = r#"
[[entity]]
name = "a"
[entity.Csg]
[entity.BrushSets]
palette.1 = { type = "material", material = "stone" }
palette.2 = { type = "lamp" }
[[entity]]
name = "block"
parent = "a"
[entity.Csg]
[entity.FaceTopology]
brush = [2, 0, 1, 2, 7]
[[entity]]
name = "b"
[entity.Csg]
brush = 2
[entity.BrushSets]
palette.1 = { type = "lamp" }
[[entity]]
name = "beam"
parent = "b"
[entity.Csg]
[entity.FaceTopology]
brush = [3]
"#;

    fn check(scene: &SceneModel, block: SceneId, b: SceneId) {
        // The lamp is there already; stone gets the first number nothing says.
        assert_eq!(numbers(scene, block), [1, 0, 4, 1, 7]);
        let palette = palette(scene, b);
        assert_eq!(palette.keys().collect::<Vec<_>>(), ["1", "4"]);
        assert_eq!(palette["4"]["material"].as_str(), Some("stone"));
    }

    #[test]
    fn a_piece_under_another_object_keeps_its_brushes() {
        let mut scene = file::read(SCENE).unwrap();
        let id = |scene: &SceneModel, name| scene.named(name).unwrap();
        let (a, b, block) = (id(&scene, "a"), id(&scene, "b"), id(&scene, "block"));
        let there = Change::Reparent { entity: block, parent: Some(b) };

        // Copied there: from the text alone, whatever scene it's pasted in.
        let text = wire::copy(&scene, &[block]).unwrap();
        let mut other = file::read(SCENE).unwrap();
        other.apply(&[Change::Despawn(a)]).unwrap();
        let pasted = wire::paste(&other, &text, Some(b)).unwrap();
        other.apply(&pasted).unwrap();
        check(&other, id(&other, "block"), b);

        // Moved there, and to where there's no object: its numbers stay.
        let changes = carrying(&scene, vec![there]).unwrap();
        scene.apply(&changes).unwrap();
        check(&scene, block, b);
        let out = vec![Change::Reparent { entity: block, parent: None }];
        assert_eq!(carrying(&scene, out.clone()).unwrap().len(), out.len());
    }
}
