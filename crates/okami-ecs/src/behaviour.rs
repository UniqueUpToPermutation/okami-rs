//! An entity's behaviours (docs/design/behaviours.md): which of its scene's
//! `[behaviours]` graphs it runs (any number, each with its own variables,
//! started from the graph's values or the entity's own), and what they need
//! to find their scene's entities. Made by the scene importer from
//! `[entity.Behaviour] run = [{ graph = "<name>", <variable> = <value> }]`
//! (or one: `graph = "<name>"`); run by the sim's `RunBehaviours`.

use std::{
    any::TypeId,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use okami_asset::import::LoadContext;
use okami_behaviour::{Graph, Value};

use crate::{Component, DynamicValue, Entity, World, registry::EditFn};

/// An entity's behaviours: graphs of its scene, each run (in order) when a
/// signal reaches it that it handles. Their variables live here, written
/// (like any component) at the end of the step.
#[derive(Clone)]
pub struct Behaviour {
    scene: Arc<SceneBehaviours>,
    runs: Vec<Run>,
    /// This entity's place in its scene.
    me: usize,
    /// The instance it's in: the entity with its scene's `PrefabInstance` (the
    /// default scene is placed by one too). `None`: made without one.
    instance: Option<Entity>,
    /// The scene's entities, this instance's own.
    entities: Vec<Entity>,
}

/// A behaviour as the importer gives it: its graph (an index into the
/// scene's) and the variables the entity starts with its own values of
/// (each one's index, its value).
pub(crate) type RunStart = (usize, Vec<(usize, Value<()>)>);

/// One behaviour an entity runs: the graph (an index into the scene's) and
/// its variables.
#[derive(Clone, Debug)]
struct Run {
    graph: usize,
    variables: Vec<Value<Entity>>,
}

/// What every behaviour of every instance of a scene shares.
pub(crate) struct SceneBehaviours {
    pub graphs: Vec<(String, Graph)>,
    /// Each entity's name.
    pub names: Vec<Option<String>>,
    /// The components its graphs' `set` nodes set fields of.
    pub sets: Vec<SetComponent>,
    /// Where the scene was loaded, so an asset a behaviour names (a
    /// `MeshDraw`'s material) is found as the file's are.
    pub load: Option<(LoadContext, Option<String>)>,
}

/// A component behaviours set fields of.
pub(crate) struct SetComponent {
    pub name: String,
    pub component: TypeId,
    pub edit: EditFn,
    /// What each of the scene's entities gets if it hasn't the component when a field is
    /// set: the file's, else its defaults (`None`: it needs fields that have none).
    pub bases: Vec<Option<Arc<dyn DynamicValue>>>,
    /// Whether it has been said that one couldn't be set: once is enough.
    pub said: AtomicBool,
}

/// Fields of one component a behaviour sets ([`Behaviour::edit`]), for a
/// [`DynamicStore`](crate::DynamicStore).
pub struct FieldEdit {
    scene: Arc<SceneBehaviours>,
    /// Which of the scene's `sets`, on which of its entities.
    set: usize,
    target: usize,
    fields: Vec<(Arc<str>, Value<Entity>)>,
}

impl FieldEdit {
    pub(crate) fn component(&self) -> TypeId {
        self.scene.sets[self.set].component
    }

    /// Set them on `entity`'s component as it is now. Whether it could be.
    pub(crate) fn apply(&self, world: &mut World, entity: Entity) -> bool {
        let set = &self.scene.sets[self.set];
        let refused = |field: &str, why: &dyn std::fmt::Display| {
            if !set.said.swap(true, Ordering::Relaxed) {
                log::warn!("a behaviour couldn't set `{}.{field}`: {why}", set.name);
            }
        };
        let mut change = |value: &mut dyn DynamicValue| {
            let mut changed = false;
            for (field, to) in &self.fields {
                match set_field(value, field, to) {
                    Ok(()) => changed = true,
                    Err(why) => refused(field, &why),
                }
            }
            changed
        };
        let base = set.bases[self.target].as_deref();
        let mut apply = || (set.edit)(world, entity, base, &mut change);
        // Only a text can name an asset.
        let applied = match &self.scene.load {
            Some((cx, path)) if self.fields.iter().any(|(_, v)| matches!(v, Value::Text(_))) => cx.reenter(path.as_deref(), apply),
            _ => apply(),
        };
        if !applied && world.contains(entity) {
            refused(self.fields.first().map_or("", |(f, _)| f), &"its entity hasn't the component, which has no defaults for all its fields");
        }
        applied
    }
}

fn set_field(value: &mut dyn DynamicValue, field: &str, to: &Value<Entity>) -> Result<(), crate::FieldError> {
    use okami_animation::Value as Field;
    let numbers = |v: &[f32]| Field::vector(v).expect("3 or 4 numbers");
    let to = match to {
        Value::Text(text) => return value.set_field_text(field, text),
        Value::Bool(on) => Field::bool(*on),
        Value::Number(x) => Field::number(*x),
        Value::Vec3(v) => numbers(&v.to_array()),
        Value::Vec4(v) => numbers(&v.to_array()),
        // Nothing a component's field is set to.
        Value::None | Value::Entity(_) | Value::Points(_) => return Ok(()),
    };
    value.set_field_value(field, to)
}

impl Behaviour {
    /// `runs`: each graph (an index into the scene's) and the variables the
    /// entity starts with its own values of (each variable's index, its
    /// value: checked by the importer to be the graph's variable's kind).
    pub(crate) fn new(
        scene: Arc<SceneBehaviours>,
        runs: &[RunStart],
        me: usize,
        entities: Vec<Entity>,
    ) -> Self {
        let runs = runs
            .iter()
            .map(|(graph, own)| {
                let mut variables: Vec<Value<Entity>> = scene.graphs[*graph].1.variables().iter().map(|(_, v)| v.constant()).collect();
                for &(i, ref value) in own {
                    if let Some(v) = variables.get_mut(i) {
                        *v = value.constant();
                    }
                }
                Run { graph: *graph, variables }
            })
            .collect();
        Self { scene, runs, me, instance: None, entities }
    }

    /// How many behaviours it runs.
    pub fn len(&self) -> usize {
        self.runs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// The graph behaviour `run` runs (its place in the entity's list).
    pub fn graph(&self, run: usize) -> Option<&Graph> {
        Some(&self.scene.graphs[self.runs.get(run)?.graph].1)
    }

    /// Each behaviour's graph, in the entity's order.
    pub fn graphs(&self) -> impl Iterator<Item = &Graph> {
        self.runs.iter().map(|r| &self.scene.graphs[r.graph].1)
    }

    /// Whether any of its behaviours handles `event`.
    pub fn handles(&self, event: &okami_behaviour::Event) -> bool {
        self.graphs().any(|g| g.handles(event))
    }

    /// Behaviour `run`'s graph's name (`[behaviours.<name>]`).
    pub fn name(&self, run: usize) -> Option<&str> {
        Some(&self.scene.graphs[self.runs.get(run)?.graph].0)
    }

    /// The entity it's on.
    pub fn entity(&self) -> Entity {
        self.entities[self.me]
    }

    /// The instance of its scene it's in: the entity placing the scene
    /// (with the `PrefabInstance`). `None`: its entities were made without one.
    pub fn instance(&self) -> Option<Entity> {
        self.instance
    }

    /// Say it's in the instance `instance` ([`instance`](Self::instance)):
    /// whoever makes a scene's entities without a `PrefabInstance`.
    pub fn set_instance(&mut self, instance: Entity) {
        self.instance = Some(instance);
    }

    /// The entity of its scene (this instance's) called `name`.
    pub fn named(&self, name: &str) -> Option<Entity> {
        let i = self.scene.names.iter().position(|n| n.as_deref() == Some(name))?;
        Some(self.entities[i])
    }

    /// Behaviour `run`'s variable `i` (as it was when the step began).
    pub fn variable(&self, run: usize, i: usize) -> Value<Entity> {
        self.runs.get(run).and_then(|r| r.variables.get(i)).cloned().unwrap_or_default()
    }

    pub fn set_variable(&mut self, run: usize, i: usize, value: Value<Entity>) {
        if let Some(v) = self.runs.get_mut(run).and_then(|r| r.variables.get_mut(i)) {
            *v = value;
        }
    }

    /// `fields` of component `component` of `target` set, the rest as they are (as they are in the
    /// file, or their defaults, if `target` hasn't the component). `None` if `target` isn't an entity
    /// of this scene's instance, or no graph of the scene sets that component.
    pub fn edit(&self, target: Entity, component: &str, fields: Vec<(Arc<str>, Value<Entity>)>) -> Option<FieldEdit> {
        let target = self.entities.iter().position(|&e| e == target)?;
        let set = self.scene.sets.iter().position(|set| set.name == component)?;
        Some(FieldEdit { scene: self.scene.clone(), set, target, fields })
    }
}

impl Component for Behaviour {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        for entity in &mut self.entities {
            *entity = map(*entity);
        }
        for value in self.runs.iter_mut().flat_map(|r| r.variables.iter_mut()) {
            *value = std::mem::take(value).map(&mut *map);
        }
    }
}

impl std::fmt::Debug for Behaviour {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let runs: Vec<(&str, &[Value<Entity>])> =
            self.runs.iter().map(|r| (self.scene.graphs[r.graph].0.as_str(), r.variables.as_slice())).collect();
        f.debug_struct("Behaviour").field("runs", &runs).finish()
    }
}
