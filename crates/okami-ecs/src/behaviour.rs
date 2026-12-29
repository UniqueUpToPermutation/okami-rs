//! An entity's behaviours (docs/design/behaviours.md): which of its scene's
//! `[behaviours]` graphs it runs (any number, each with its own variables,
//! started from the graph's values or the entity's own), and what they need
//! to find their scene's entities. Made by the scene importer from
//! `[entity.Behaviour] run = [{ graph = "<name>", <variable> = <value> }]`
//! (or one: `graph = "<name>"`); run by the sim's `RunBehaviours`.

use std::sync::Arc;

use okami_asset::import::LoadContext;
use okami_behaviour::{Graph, Value};

use crate::{Component, ComponentRegistry, DynamicValue, Entity, animation::set_field};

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
    /// Each entity's components as the file has them: what `set` writes
    /// over, as an animation track does.
    pub bases: Vec<Vec<(String, toml::Table)>>,
    /// Where the scene was loaded, so a component naming assets (a
    /// `MeshDraw`'s mesh) is made the same way again.
    pub load: Option<(LoadContext, Option<String>)>,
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

    /// Component `component` of `target`, made from the file's value with
    /// `fields` set over it: `None` if `target` isn't an entity of this
    /// scene's instance or nobody registered the component; an error if it
    /// refuses the values.
    pub fn make(
        &self,
        target: Entity,
        component: &str,
        fields: &[(&str, toml::Value)],
    ) -> Option<Result<Box<dyn DynamicValue>, String>> {
        let at = self.entities.iter().position(|&e| e == target)?;
        let make = ComponentRegistry::global().read().unwrap_or_else(|p| p.into_inner()).maker(component)?;
        let mut table = self.scene.bases[at].iter().find(|(c, _)| c == component).map(|(_, t)| t.clone()).unwrap_or_default();
        for (field, value) in fields {
            set_field(&mut table, field, value.clone());
        }
        let made = || make(toml::Value::Table(table));
        Some(match &self.scene.load {
            Some((cx, path)) => cx.reenter(path.as_deref(), made),
            None => made(),
        })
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
