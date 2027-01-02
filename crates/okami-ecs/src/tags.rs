//! Tags: words the project declares (`player`, `goal`) and puts on
//! entities, to find them by what they are rather than by name
//! (docs/design/tags.md).
//!
//! - [`declare_tags`]: the project's collection.
//! - [`Tags`]: an entity's, as a scene file has them.
//! - In the world, **a hash set of entities per tag**, which it keeps as
//!   `Tags` come and go ([`World::tagged`]): blocks read them through an
//!   `In<Tagged>` pin.

use std::{
    any::Any,
    collections::{BTreeMap, HashMap, HashSet, hash_map},
    sync::{Arc, RwLock},
};

use atomic_refcell::AtomicRef;
use okami_block::{Mark, Marked, PortType};
use serde::{Deserialize, Serialize};

use crate::{
    Component, ComponentRegistry, Ecs, Entity, World,
    query::{QueryInfo, QueryKind, Refresh},
};

/// The project's tags, in its order; `None`: nobody said (a tool without
/// the project's config), so any tag goes.
static DECLARED: RwLock<Option<Vec<Arc<str>>>> = RwLock::new(None);

/// Say which tags there are, replacing any said before: from now on a scene
/// with another one doesn't load (a misspelt tag would find nothing, and say
/// nothing). An error if one can't be a tag: letters, digits, `_` and `-`.
pub fn declare_tags<S: AsRef<str>>(tags: impl IntoIterator<Item = S>) -> Result<(), String> {
    let mut list: Vec<Arc<str>> = Vec::new();
    for tag in tags {
        let tag = tag.as_ref();
        if tag.is_empty() || !tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            return Err(format!("tag {tag:?}: a tag is letters, digits, `_` and `-`"));
        }
        if !list.iter().any(|t| **t == *tag) {
            list.push(tag.into());
        }
    }
    // What editors show for a `Tags`: every tag, not had.
    let defaults = list.iter().map(|t| (t.to_string(), toml::Value::Boolean(false))).collect();
    let mut registry = ComponentRegistry::global().write().unwrap_or_else(|p| p.into_inner());
    registry.set_defaults("Tags", defaults).map_err(|err| err.to_string())?;
    drop(registry);
    *DECLARED.write().unwrap_or_else(|p| p.into_inner()) = Some(list);
    Ok(())
}

/// The project's tags ([`declare_tags`]), in its order.
pub fn declared_tags() -> Vec<String> {
    let declared = DECLARED.read().unwrap_or_else(|p| p.into_inner());
    declared.iter().flatten().map(|t| t.to_string()).collect()
}

/// Whether `tag` is one of the project's, or why not.
pub fn check_tag(tag: &str) -> Result<(), String> {
    match &*DECLARED.read().unwrap_or_else(|p| p.into_inner()) {
        Some(list) if !list.iter().any(|t| **t == *tag) => Err(if list.is_empty() {
            format!("there's no tag `{tag}`: the project has none yet (`tags` in config/engine.toml)")
        } else {
            format!("there's no tag `{tag}`: the project's are {} (`tags` in config/engine.toml)", list.join(", "))
        }),
        _ => Ok(()),
    }
}

/// An entity's tags.
///
/// ```toml
/// [entity.Tags]
/// player = true
/// ```
///
/// Read-only once set (as [`Parent`](crate::Parent) is): the world keeps each
/// tag's entities from it, so an entity's tags change by giving it new ones.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "BTreeMap<String, bool>", into = "BTreeMap<String, bool>")]
pub struct Tags(HashSet<Arc<str>>);

impl Tags {
    pub fn new<S: AsRef<str>>(tags: impl IntoIterator<Item = S>) -> Self {
        Self(tags.into_iter().map(|t| t.as_ref().into()).collect())
    }

    pub fn has(&self, tag: &str) -> bool {
        self.0.contains(tag)
    }

    /// Its tags, in no order.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|t| &**t)
    }

    /// These and `other`'s.
    pub fn union(&self, other: &Tags) -> Tags {
        Tags(self.0.union(&other.0).cloned().collect())
    }
}

/// Each of the project's tags is a field, as in a file: had or not.
impl Component for Tags {
    fn has_field(name: &str) -> bool {
        check_tag(name).is_ok()
    }
    fn field(&self, name: &str) -> Option<crate::Value> {
        Some(crate::Value::bool(self.has(name)))
    }
    fn set_field(&mut self, name: &str, value: crate::Value) -> Result<(), crate::FieldError> {
        let on = value.as_bool().ok_or(crate::FieldError::Shape { takes: "true or false", given: "numbers" })?;
        if !Self::has_field(name) {
            return Err(crate::FieldError::Unknown);
        }
        if on {
            self.0.insert(name.into());
        } else {
            self.0.remove(name);
        }
        Ok(())
    }
}

impl TryFrom<BTreeMap<String, bool>> for Tags {
    type Error = String;
    fn try_from(table: BTreeMap<String, bool>) -> Result<Self, String> {
        for tag in table.keys() {
            check_tag(tag)?;
        }
        Ok(Self(table.into_iter().filter(|(_, on)| *on).map(|(tag, _)| tag.into()).collect()))
    }
}

impl From<Tags> for BTreeMap<String, bool> {
    fn from(tags: Tags) -> Self {
        tags.iter().map(|t| (t.to_owned(), true)).collect()
    }
}

/// Each tag's entities, as the world keeps them.
#[derive(Default, Clone)]
pub(crate) struct TagSets(HashMap<Arc<str>, HashSet<Entity>>);

impl TagSets {
    pub fn add(&mut self, entity: Entity, tags: &Tags) {
        for tag in &tags.0 {
            self.0.entry(tag.clone()).or_default().insert(entity);
        }
    }

    pub fn remove(&mut self, entity: Entity, tags: &Tags) {
        for tag in &tags.0 {
            if let hash_map::Entry::Occupied(mut set) = self.0.entry(tag.clone()) {
                set.get_mut().remove(&entity);
                if set.get().is_empty() {
                    set.remove();
                }
            }
        }
    }

    pub fn get(&self, tag: &str) -> Option<&HashSet<Entity>> {
        self.0.get(tag)
    }
}

/// The value of a tags pin, `In<Tagged>`: each tag's entities, as the world
/// was at the start of the step. Left unlinked in the Parallel phase, database
/// load provides it, like a query.
///
/// ```ignore
/// let tagged = io.read(self.tagged);
/// let tagged = tagged.view();
/// if tagged.has(entity, "goal") { ... }
/// for &player in tagged.all("player") { ... }   // in no order
/// ```
#[derive(Default)]
pub struct Tagged {
    ecs: Option<Ecs>,
}

impl Tagged {
    /// Borrow the world to read them. Empty if the pin isn't fed by an ECS.
    pub fn view(&self) -> TaggedView<'_> {
        TaggedView { world: self.ecs.as_ref().map(Ecs::world) }
    }
}

/// A [`Tagged`] pin's sets, with the world borrowed to read them.
pub struct TaggedView<'a> {
    world: Option<AtomicRef<'a, World>>,
}

impl TaggedView<'_> {
    /// Whether `entity` has `tag`: one look-up (none in a scene left out,
    /// [`World::exclude_scenes`]).
    pub fn has(&self, entity: Entity, tag: &str) -> bool {
        self.set(tag).is_some_and(|set| set.contains(&entity)) && !self.left_out(entity)
    }

    /// Every entity with `tag`, in no order (so nothing a step does may hang
    /// on it: sort them, or go through [`Children`](crate::Children)); none
    /// of a scene left out.
    pub fn all(&self, tag: &str) -> impl Iterator<Item = &Entity> {
        self.set(tag).into_iter().flatten().filter(|&&e| !self.left_out(e))
    }

    /// Every entity with `tag` in the scene whose root is `scene`, in no
    /// order (docs/design/scene-forest.md step 4: a scene's own).
    pub fn in_scene(&self, tag: &str, scene: Entity) -> impl Iterator<Item = &Entity> {
        self.all(tag).filter(move |&&e| self.scene_of(e) == scene)
    }

    /// The scene `entity` is in: its root.
    pub fn scene_of(&self, entity: Entity) -> Entity {
        self.world.as_deref().map_or(entity, |w| w.scene_of(entity))
    }

    /// The entities with `tag`, every scene's (those left out too); `None`:
    /// there are none.
    pub fn set(&self, tag: &str) -> Option<&HashSet<Entity>> {
        self.world.as_deref()?.tagged(tag)
    }

    fn left_out(&self, entity: Entity) -> bool {
        self.world.as_deref().is_some_and(|w| w.is_left_out(entity))
    }
}

fn refresh(value: &mut dyn Any, ecs: &Ecs, _world: &World) -> bool {
    if let Some(tagged) = value.downcast_mut::<Tagged>()
        && tagged.ecs.as_ref().is_none_or(|own| !Arc::ptr_eq(&own.0, &ecs.0))
    {
        tagged.ecs = Some(ecs.clone());
    }
    false
}

/// The same kind of mark as queries: database load feeds it, database store
/// runs after its readers.
impl Marked for Tagged {
    fn mark() -> Mark {
        let info = QueryInfo { port: PortType::of::<Tagged>(), refresh: Refresh { is_stale: refresh, list: |_, _| {} } };
        Mark { kind: std::any::TypeId::of::<QueryKind>(), info: Arc::new(info) }
    }
}
