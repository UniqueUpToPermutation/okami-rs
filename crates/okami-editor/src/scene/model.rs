//! [`SceneModel`] and the [`Change`]s made to it.

use std::collections::{BTreeMap, BTreeSet};

use toml::{Table, Value};

/// An entity's number in its scene, for as long as the scene is open: its
/// place in the file when it was read, or the next free one. Never
/// another's, even once it's deleted (undo brings it back).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(transparent)]
pub struct SceneId(pub u32);

impl okami_ecs::Component for SceneId {}

/// An entity as the file has it, or would.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Authored {
    pub name: Option<String>,
    pub parent: Option<SceneId>,
    /// By registered name, in the file's order. `Behaviour` too, which is
    /// no component's.
    pub components: Vec<(String, Table)>,
}

impl okami_ecs::Component for Authored {}

impl Authored {
    pub fn component(&self, name: &str) -> Option<&Table> {
        self.components.iter().find(|(n, _)| n == name).map(|(_, table)| table)
    }

    fn place(&self, name: &str) -> Option<usize> {
        self.components.iter().position(|(n, _)| n == name)
    }
}

/// An entity to add ([`Change::Spawn`]).
#[derive(Debug, Clone, PartialEq)]
pub struct NewEntity {
    /// `None`: the next free one.
    pub id: Option<SceneId>,
    pub entity: Authored,
    /// Its place among the scene's entities: before this one (`None`: last).
    pub before: Option<SceneId>,
}

/// One thing an edit does.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// `entity`'s `component` is `value`, all of it (added if it had none;
    /// `at`: its place among the entity's, else last).
    Set { entity: SceneId, component: String, value: Table, at: Option<usize> },
    /// One value of a component: `path`, the keys down to it. `None`: not
    /// written any more, so the component's default.
    SetField { entity: SceneId, component: String, path: Vec<String>, value: Option<Value> },
    Remove { entity: SceneId, component: String },
    Spawn(NewEntity),
    /// The entity and everything under it, with their tracks.
    Despawn(SceneId),
    Rename { entity: SceneId, name: Option<String> },
    /// Under `parent` (`None`: at the top), as it stands in the scene's order.
    Reparent { entity: SceneId, parent: Option<SceneId> },
    /// A table of the scene's own (`track`, `behaviours`, `generators`...),
    /// all of it. `None`: none.
    SetPart { part: String, value: Option<Value> },
}

/// What [`SceneModel::apply`] did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Applied {
    /// What undoes it: apply them in this order.
    pub undo: Vec<Change>,
    /// The entities added.
    pub spawned: BTreeSet<SceneId>,
    pub despawned: BTreeSet<SceneId>,
    /// Those that are there and were, and changed: by entity, the
    /// components that did.
    pub components: BTreeMap<SceneId, BTreeSet<String>>,
    /// Those whose name or parent changed.
    pub heads: BTreeSet<SceneId>,
    pub parts: BTreeSet<String>,
}

/// A scene as its file would say it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SceneModel {
    pub entities: BTreeMap<SceneId, Authored>,
    /// The entities as the file lists them.
    pub order: Vec<SceneId>,
    /// The file's other tables, by name.
    pub parts: Table,
    /// The next free number.
    pub next: u32,
}

/// `name`, or it with the first number no `taken` has: `cube`, `cube 2`.
pub fn unique_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    let base = match name.rsplit_once(' ') {
        Some((base, n)) if !base.is_empty() && !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) => base,
        _ => name,
    };
    (2..).map(|n| format!("{base} {n}")).find(|n| !taken(n)).unwrap_or_default()
}

impl SceneModel {
    pub fn get(&self, id: SceneId) -> Result<&Authored, String> {
        self.entities.get(&id).ok_or_else(|| format!("there's no entity {}", id.0))
    }

    fn get_mut(&mut self, id: SceneId) -> Result<&mut Authored, String> {
        self.entities.get_mut(&id).ok_or_else(|| format!("there's no entity {}", id.0))
    }

    /// The entity named `name`.
    pub fn named(&self, name: &str) -> Option<SceneId> {
        self.entities.iter().find(|(_, e)| e.name.as_deref() == Some(name)).map(|(id, _)| *id)
    }

    /// `id` and everything under it, in the scene's order.
    pub fn under(&self, id: SceneId) -> Vec<SceneId> {
        self.order.iter().copied().filter(|&e| self.is_under(e, id)).collect()
    }

    /// Whether `id` is `above`, or under it.
    fn is_under(&self, id: SceneId, above: SceneId) -> bool {
        let mut at = Some(id);
        for _ in 0..=self.entities.len() {
            match at {
                Some(e) if e == above => return true,
                Some(e) => at = self.entities.get(&e).and_then(|e| e.parent),
                None => return false,
            }
        }
        false
    }

    /// Do `changes`, in order: all of them, or none (the message: which
    /// couldn't be, and why).
    pub fn apply(&mut self, changes: &[Change]) -> Result<Applied, String> {
        let mut after = self.clone();
        let mut applied = Applied::default();
        for change in changes {
            // The last done is the first undone.
            let mut undo = after.change(change, &mut applied)?;
            undo.append(&mut applied.undo);
            applied.undo = undo;
        }
        // One added and deleted at once was never there; one deleted and
        // back is new to whoever shows it, all of it.
        let brief: Vec<SceneId> = applied.spawned.iter().copied().filter(|id| !after.entities.contains_key(id)).collect();
        for id in brief {
            applied.spawned.remove(&id);
            if !self.entities.contains_key(&id) {
                applied.despawned.remove(&id);
            }
        }
        applied.despawned.retain(|id| self.entities.contains_key(id));
        let (spawned, despawned) = (applied.spawned.clone(), applied.despawned.clone());
        let stays = |id: &SceneId| !spawned.contains(id) && !despawned.contains(id);
        applied.components.retain(|id, _| stays(id));
        applied.heads.retain(stays);
        *self = after;
        Ok(applied)
    }

    /// Do one change, or say why not; what undoes it.
    fn change(&mut self, change: &Change, applied: &mut Applied) -> Result<Vec<Change>, String> {
        match change {
            Change::Set { entity, component, value, at } => {
                if component.is_empty() || matches!(component.as_str(), "name" | "parent") {
                    return Err(format!("`{component}` isn't a component's name"));
                }
                let id = *entity;
                let entity = self.get_mut(id)?;
                let undo = match entity.place(component) {
                    Some(i) => {
                        let old = std::mem::replace(&mut entity.components[i].1, value.clone());
                        Change::Set { entity: id, component: component.clone(), value: old, at: None }
                    }
                    None => {
                        let at = at.unwrap_or(usize::MAX).min(entity.components.len());
                        entity.components.insert(at, (component.clone(), value.clone()));
                        Change::Remove { entity: id, component: component.clone() }
                    }
                };
                applied.components.entry(id).or_default().insert(component.clone());
                Ok(vec![undo])
            }
            Change::SetField { entity, component, path, value } => {
                let mut table = self.get(*entity)?.component(component).cloned().unwrap_or_default();
                set_path(&mut table, path, value.clone()).map_err(|err| format!("{component}: {err}"))?;
                self.change(&Change::Set { entity: *entity, component: component.clone(), value: table, at: None }, applied)
            }
            Change::Remove { entity: id, component } => {
                let entity = self.get_mut(*id)?;
                let at = entity.place(component).ok_or_else(|| format!("{} has no {component}", who(*id, entity)))?;
                let (component, value) = entity.components.remove(at);
                applied.components.entry(*id).or_default().insert(component.clone());
                Ok(vec![Change::Set { entity: *id, component, value, at: Some(at) }])
            }
            Change::Spawn(new) => self.spawn(new, applied),
            Change::Despawn(id) => self.despawn(*id, applied),
            Change::Rename { entity, name } => self.rename(*entity, name.as_deref(), applied),
            Change::Reparent { entity: id, parent } => {
                let before = self.get(*id)?.parent;
                if let Some(parent) = *parent {
                    self.get(parent)?;
                    if self.is_under(parent, *id) {
                        return Err("an entity can't go under itself or what's under it".into());
                    }
                }
                self.get_mut(*id)?.parent = *parent;
                applied.heads.insert(*id);
                let mut undo = vec![Change::Reparent { entity: *id, parent: before }];
                undo.extend(self.name_parent(*parent, applied)?);
                Ok(undo)
            }
            Change::SetPart { part, value } => {
                if part == "entity" {
                    return Err("entities are changed one by one".into());
                }
                let old = match value {
                    Some(value) => self.parts.insert(part.clone(), value.clone()),
                    None => self.parts.remove(part),
                };
                applied.parts.insert(part.clone());
                Ok(vec![Change::SetPart { part: part.clone(), value: old }])
            }
        }
    }

    /// A file names an entity's parent: `parent` gets a name if it has none.
    fn name_parent(&mut self, parent: Option<SceneId>, applied: &mut Applied) -> Result<Vec<Change>, String> {
        let Some(parent) = parent.filter(|p| self.entities.get(p).is_some_and(|e| e.name.is_none())) else { return Ok(Vec::new()) };
        let name = unique_name("entity", |n| self.named(n).is_some());
        self.rename(parent, Some(&name), applied)
    }

    fn spawn(&mut self, new: &NewEntity, applied: &mut Applied) -> Result<Vec<Change>, String> {
        let id = new.id.unwrap_or(SceneId(self.next));
        if self.entities.contains_key(&id) {
            return Err(format!("there's an entity {} already", id.0));
        }
        if let Some(name) = &new.entity.name {
            self.check_name(id, name)?;
        }
        if let Some(parent) = new.entity.parent {
            self.get(parent)?;
        }
        let at = match new.before {
            Some(before) => self.order.iter().position(|&e| e == before).ok_or_else(|| format!("there's no entity {}", before.0))?,
            None => self.order.len(),
        };
        self.order.insert(at, id);
        self.entities.insert(id, new.entity.clone());
        self.next = self.next.max(id.0.saturating_add(1));
        applied.spawned.insert(id);
        let mut undo = vec![Change::Despawn(id)];
        undo.extend(self.name_parent(new.entity.parent, applied)?);
        Ok(undo)
    }

    fn despawn(&mut self, id: SceneId, applied: &mut Applied) -> Result<Vec<Change>, String> {
        self.get(id)?;
        let gone = self.under(id);
        let names: BTreeSet<String> = gone.iter().filter_map(|e| self.entities[e].name.clone()).collect();
        if let Some((behaviour, name)) = self.named_by_behaviours().into_iter().find(|(_, name)| names.contains(name)) {
            return Err(format!("the behaviour `{behaviour}` names `{name}`: change it first"));
        }
        // Back in the order's: parents may come after their children, so
        // each comes back at the top, and then goes under its own.
        let mut undo = Vec::new();
        let mut parents = Vec::new();
        for &e in gone.iter().rev() {
            let at = self.order.iter().position(|&o| o == e).unwrap_or(self.order.len());
            let before = self.order.get(at + 1).copied();
            self.order.retain(|&o| o != e);
            let Some(mut entity) = self.entities.remove(&e) else { continue };
            applied.despawned.insert(e);
            if let Some(parent) = entity.parent.take() {
                parents.push(Change::Reparent { entity: e, parent: Some(parent) });
            }
            undo.insert(0, Change::Spawn(NewEntity { id: Some(e), entity, before }));
        }
        undo.extend(parents);
        let of_theirs = |track: &Value| track.get("entity").and_then(Value::as_str).is_some_and(|e| names.contains(e));
        if let Some(Value::Array(tracks)) = self.parts.get("track")
            && tracks.iter().any(of_theirs)
        {
            let kept: Vec<Value> = tracks.iter().filter(|t| !of_theirs(t)).cloned().collect();
            let value = (!kept.is_empty()).then_some(Value::Array(kept));
            undo.extend(self.change(&Change::SetPart { part: "track".into(), value }, applied)?);
        }
        Ok(undo)
    }

    fn check_name(&self, id: SceneId, name: &str) -> Result<(), String> {
        if name.trim().is_empty() {
            return Err("a name can't be empty".into());
        }
        match self.named(name) {
            Some(other) if other != id => Err(format!("the name `{name}` is taken")),
            _ => Ok(()),
        }
    }

    /// `id` named `name`, and the tracks and behaviours naming it, too.
    fn rename(&mut self, id: SceneId, name: Option<&str>, applied: &mut Applied) -> Result<Vec<Change>, String> {
        let old = self.get(id)?.name.clone();
        if let Some(name) = name {
            self.check_name(id, name)?;
        }
        let mut undo = Vec::new();
        let used = |scene: &Self, old: &str| {
            scene.named_by_behaviours().iter().any(|(_, n)| n == old)
                || tracks(&scene.parts).any(|t| t.get("entity").and_then(Value::as_str) == Some(old))
        };
        if let Some(old) = old.as_deref().filter(|old| Some(*old) != name) {
            match name {
                None if used(self, old) => return Err(format!("`{old}` is named by a track or a behaviour")),
                None if self.entities.values().any(|e| e.parent == Some(id)) => return Err(format!("`{old}` has entities under it")),
                None => {}
                Some(name) => {
                    for part in ["track", "behaviours"] {
                        let Some(mut value) = self.parts.get(part).cloned() else { continue };
                        match part {
                            "track" => rename_in_tracks(&mut value, old, name),
                            _ => each_entity_node(&mut value, &mut |_, named| {
                                if named.as_str() == Some(old) {
                                    *named = Value::String(name.to_owned());
                                }
                            }),
                        }
                        if self.parts.get(part) != Some(&value) {
                            undo.extend(self.change(&Change::SetPart { part: part.into(), value: Some(value) }, applied)?);
                        }
                    }
                }
            }
        }
        self.get_mut(id)?.name = name.map(str::to_owned);
        applied.heads.insert(id);
        // The tracks go back with the name, once: put back as they were
        // after it (undoing the name renames them, too).
        undo.insert(0, Change::Rename { entity: id, name: old });
        Ok(undo)
    }

    /// The entities behaviours name (their `entity` nodes): each behaviour, a name.
    fn named_by_behaviours(&self) -> Vec<(String, String)> {
        let mut names = Vec::new();
        if let Some(mut behaviours) = self.parts.get("behaviours").cloned() {
            each_entity_node(&mut behaviours, &mut |behaviour, named| {
                if let Some(name) = named.as_str() {
                    names.push((behaviour.to_owned(), name.to_owned()));
                }
            });
        }
        names
    }
}

fn tracks(parts: &Table) -> impl Iterator<Item = &Value> {
    parts.get("track").and_then(Value::as_array).into_iter().flatten()
}

fn rename_in_tracks(tracks: &mut Value, old: &str, name: &str) {
    for track in tracks.as_array_mut().into_iter().flatten() {
        if let Some(entity) = track.get_mut("entity").filter(|e| e.as_str() == Some(old)) {
            *entity = Value::String(name.to_owned());
        }
    }
}

/// Every `{ op = "entity", name = ... }` of the behaviours: which, and the name.
fn each_entity_node(behaviours: &mut Value, f: &mut impl FnMut(&str, &mut Value)) {
    fn within(value: &mut Value, f: &mut impl FnMut(&mut Value)) {
        match value {
            Value::Array(items) => items.iter_mut().for_each(|v| within(v, f)),
            Value::Table(table) => {
                if table.get("op").and_then(Value::as_str) == Some("entity")
                    && let Some(name) = table.get_mut("name")
                {
                    f(name);
                }
                table.iter_mut().for_each(|(_, v)| within(v, f));
            }
            _ => {}
        }
    }
    for (behaviour, value) in behaviours.as_table_mut().into_iter().flatten() {
        within(value, &mut |name| f(behaviour, name));
    }
}

/// How messages call an entity: by its name, if it has one.
fn who(id: SceneId, entity: &Authored) -> String {
    entity.name.as_ref().map_or_else(|| format!("entity {}", id.0), |name| format!("`{name}`"))
}

/// Set the value at `path` in `table`, making the tables on the way;
/// `None`: take it away, and the tables that leaves empty.
fn set_path(table: &mut Table, path: &[String], value: Option<Value>) -> Result<(), String> {
    let Some((key, rest)) = path.split_first() else { return Err("which value?".into()) };
    if rest.is_empty() {
        match value {
            Some(value) => table.insert(key.clone(), value),
            None => table.remove(key),
        };
        return Ok(());
    }
    if value.is_none() && !table.contains_key(key) {
        return Ok(());
    }
    let inner = table.entry(key.clone()).or_insert_with(|| Value::Table(Table::new()));
    let Value::Table(inner) = inner else { return Err(format!("`{key}` isn't a table")) };
    let gone = value.is_none();
    set_path(inner, rest, value)?;
    if gone && inner.is_empty() {
        table.remove(key);
    }
    Ok(())
}
