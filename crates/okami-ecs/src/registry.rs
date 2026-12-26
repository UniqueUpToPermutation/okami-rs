//! [`ComponentRegistry`]: component types by name, read from files
//! (docs/design/scenes.md S10).

use std::{
    any::{Any, TypeId},
    collections::{BTreeMap, HashMap},
    sync::{LazyLock, RwLock},
};

use serde::{Serialize, de::DeserializeOwned};

use crate::{Component, DynamicDelta, Entity, World};

/// Reads a value of one registered type into a delta.
type SetFn = fn(&mut DynamicDelta, Entity, toml::Value) -> Result<(), toml::de::Error>;

fn set<T: Component + Clone + DeserializeOwned>(
    delta: &mut DynamicDelta,
    entity: Entity,
    value: toml::Value,
) -> Result<(), toml::de::Error> {
    delta.set(entity, value.try_into::<T>()?);
    Ok(())
}

/// A component of a type chosen at run time ([`ComponentRegistry::make`]),
/// ready to give to an entity (staged in a [`DynamicStore`](crate::DynamicStore)).
pub trait DynamicValue: Any + Send + Sync {
    /// Give it to `entity` (`false`: the world has no such entity).
    fn insert_into(self: Box<Self>, world: &mut World, entity: Entity) -> bool;
    /// As `Any`, to take a known type out (`downcast`).
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
    /// As `Any`, to look at a known type (`downcast_ref`).
    fn as_any(&self) -> &dyn Any;
}

impl<T: Component> DynamicValue for T {
    fn insert_into(self: Box<Self>, world: &mut World, entity: Entity) -> bool {
        world.insert(entity, *self)
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Writes `entity`'s value of one registered type as a file writes it
/// (`None`: it has none; the message: why it can't be written).
pub type WriteFn = fn(&World, Entity) -> Option<Result<toml::Value, String>>;

fn write<T: Component + Serialize>(world: &World, entity: Entity) -> Option<Result<toml::Value, String>> {
    world.get::<T>(entity).map(|value| toml::Value::try_from(value).map_err(|e| e.to_string()))
}

/// Makes a value of one registered type from TOML (the message: why not).
pub type MakeFn = fn(toml::Value) -> Result<Box<dyn DynamicValue>, String>;

fn make<T: Component + DeserializeOwned>(value: toml::Value) -> Result<Box<dyn DynamicValue>, String> {
    value.try_into::<T>().map(|v| Box::new(v) as Box<dyn DynamicValue>).map_err(|e| e.message().to_owned())
}

struct Entry {
    component: TypeId,
    type_name: &'static str,
    set: SetFn,
    make: MakeFn,
    write: WriteFn,
    /// A dump leaves it out: what it makes is in the world already
    /// ([`set_generates`](ComponentRegistry::set_generates)).
    generates: bool,
    choices: fn() -> BTreeMap<String, Vec<String>>,
    /// Its newtype fields' type names (`field_types`).
    types: fn() -> BTreeMap<String, &'static str>,
    /// Its field names in its order (`field_names`).
    fields: fn() -> Vec<&'static str>,
    /// Its fields' defaults as a file writes them, for editors to show
    /// what a file leaves out ([`set_defaults`](ComponentRegistry::set_defaults)).
    defaults: Option<toml::Table>,
    /// Its fields a tool writes, not a person: editors don't show them
    /// ([`set_tool_fields`](ComponentRegistry::set_tool_fields)).
    tool_fields: Vec<String>,
}

/// What went wrong reading a component by name.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ComponentError {
    #[error("no component type is registered as `{0}`")]
    Unknown(String),
    #[error("`{name}`: {message}")]
    Invalid { name: String, message: String },
    #[error("`{name}` is registered already, for {registered}")]
    NameTaken { name: String, registered: &'static str },
}

/// Component types by name, so a file can hold them: each registered type
/// is read from a TOML value with serde (`Deserialize`), into a
/// [`DynamicDelta`].
///
/// One registry serves the process ([`global`](Self::global)): crates
/// register their own types at startup (okami-ecs registers `Transform`;
/// okami-visual its draws), and a project registers its game's.
///
/// ```
/// use okami_ecs::{Component, ComponentRegistry, DynamicDelta};
///
/// #[derive(Clone, serde::Deserialize, serde::Serialize)]
/// struct Speed(f32);
/// impl Component for Speed {}
///
/// let mut registry = ComponentRegistry::new();
/// registry.add::<Speed>("Speed").unwrap();
/// let mut delta = DynamicDelta::new();
/// let entity = delta.spawn();
/// registry.set(&mut delta, entity, "Speed", toml::Value::Float(2.5)).unwrap();
/// assert_eq!(delta.get::<Speed>(entity).map(|s| s.0), Some(2.5));
/// ```
#[derive(Default)]
pub struct ComponentRegistry {
    by_name: HashMap<String, Entry>,
}

static GLOBAL: LazyLock<RwLock<ComponentRegistry>> = LazyLock::new(|| RwLock::new(ComponentRegistry::with_builtins()));

impl ComponentRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// okami-ecs's own types: `Transform`, `PrefabInstance`, `Tags`, `Client`, `Predicted`, `PlayedBy`, `Disabled`.
    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        registry.add::<okami_asset::Transform>("Transform").expect("an empty registry");
        let transform = toml::from_str("translation = [0.0, 0.0, 0.0]\nrotation_degrees = [0.0, 0.0, 0.0]\nscale = 1.0")
            .expect("the defaults are TOML");
        registry.set_defaults("Transform", transform).expect("registered just now");
        registry.add::<crate::PrefabInstance>("PrefabInstance").expect("an empty registry");
        registry.add::<crate::Tags>("Tags").expect("an empty registry");
        registry.add_with_defaults::<crate::Client>("Client").expect("an empty registry");
        registry.add_with_defaults::<crate::Predicted>("Predicted").expect("an empty registry");
        registry.add_with_defaults::<crate::PlayedBy>("PlayedBy").expect("an empty registry");
        registry.add_with_defaults::<crate::Disabled>("Disabled").expect("an empty registry");
        registry
    }

    /// The process's registry, with the builtins. Read it to load a file,
    /// write it to register (at startup: loading waits while it's written).
    pub fn global() -> &'static RwLock<ComponentRegistry> {
        &GLOBAL
    }

    /// Register `T` as `name`. Registering the same type under the same
    /// name again changes nothing; another type under a taken name is an
    /// error.
    ///
    /// `Serialize` must write what `Deserialize` reads: a dump of a world
    /// ([`dump_world`](crate::dump_world)) writes each component with it.
    pub fn add<T: Component + Clone + DeserializeOwned + Serialize>(&mut self, name: &str) -> Result<(), ComponentError> {
        if let Some(entry) = self.by_name.get(name) {
            return if entry.component == TypeId::of::<T>() {
                Ok(())
            } else {
                Err(ComponentError::NameTaken { name: name.into(), registered: entry.type_name })
            };
        }
        let entry = Entry {
            component: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            set: set::<T>,
            make: make::<T>,
            write: write::<T>,
            generates: false,
            choices: crate::field_choices::<T>,
            types: crate::field_types::<T>,
            fields: crate::choices::field_names::<T>,
            defaults: None,
            tool_fields: Vec::new(),
        };
        self.by_name.insert(name.into(), entry);
        Ok(())
    }

    /// Register `T` as `name` ([`add`](Self::add)) with its `Default`
    /// as its defaults ([`set_defaults`](Self::set_defaults)): for a type
    /// whose `Serialize` writes what its `Deserialize` reads.
    pub fn add_with_defaults<T: Component + Clone + DeserializeOwned + Default + Serialize>(
        &mut self,
        name: &str,
    ) -> Result<(), ComponentError> {
        self.add::<T>(name)?;
        let invalid = |message: String| ComponentError::Invalid { name: name.into(), message };
        match toml::Value::try_from(T::default()).map_err(|e| invalid(e.to_string()))? {
            toml::Value::Table(defaults) => self.set_defaults(name, defaults),
            _ => Err(invalid("its default isn't written as a table".into())),
        }
    }

    /// Mark `name` as making entities of its own when the game starts (the
    /// maze demo's `Maze` builds its walls): a dump of the world, which
    /// writes those entities, leaves it out, or loading the dump would
    /// make them twice.
    pub fn set_generates(&mut self, name: &str) -> Result<(), ComponentError> {
        let entry = self.by_name.get_mut(name).ok_or_else(|| ComponentError::Unknown(name.into()))?;
        entry.generates = true;
        Ok(())
    }

    /// The registered names a dump writes, sorted, each with the function
    /// that writes it: every one but those that
    /// [`generate`](Self::set_generates).
    pub fn writers(&self) -> Vec<(&str, WriteFn)> {
        let mut writers: Vec<(&str, WriteFn)> =
            self.by_name.iter().filter(|(_, e)| !e.generates).map(|(n, e)| (n.as_str(), e.write)).collect();
        writers.sort_unstable_by_key(|(n, _)| *n);
        writers
    }

    /// What `name`'s fields are when a file leaves them out, written as a
    /// file writes them (`Transform`: `rotation_degrees`, not the
    /// quaternion). Only for editors, to show them: reading a file
    /// doesn't use it. Fields that name assets have none.
    pub fn set_defaults(&mut self, name: &str, defaults: toml::Table) -> Result<(), ComponentError> {
        let entry = self.by_name.get_mut(name).ok_or_else(|| ComponentError::Unknown(name.into()))?;
        entry.defaults = Some(defaults);
        Ok(())
    }

    /// Mark `fields` of `name` as written by a tool, never by hand (a voxel
    /// grid's palette and cells, painted in the viewport): editors leave
    /// them out of what they show (the scene editor's Properties).
    pub fn set_tool_fields(&mut self, name: &str, fields: &[&str]) -> Result<(), ComponentError> {
        let entry = self.by_name.get_mut(name).ok_or_else(|| ComponentError::Unknown(name.into()))?;
        entry.tool_fields = fields.iter().map(|&f| f.to_owned()).collect();
        Ok(())
    }

    /// `name`'s fields a tool writes ([`set_tool_fields`](Self::set_tool_fields)).
    pub fn tool_fields(&self, name: &str) -> &[String] {
        self.by_name.get(name).map_or(&[], |entry| &entry.tool_fields)
    }

    /// `name`'s defaults ([`set_defaults`](Self::set_defaults)), in its
    /// fields' order (the rest after, by name); empty if it has none.
    pub fn defaults(&self, name: &str) -> Vec<(String, toml::Value)> {
        let Some(entry) = self.by_name.get(name) else { return Vec::new() };
        let Some(defaults) = &entry.defaults else { return Vec::new() };
        let order = (entry.fields)();
        let place = |field: &str| order.iter().position(|&f| f == field).unwrap_or(usize::MAX);
        let mut fields: Vec<(String, toml::Value)> = defaults.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        fields.sort_by(|(a, _), (b, _)| place(a).cmp(&place(b)).then_with(|| a.cmp(b)));
        fields
    }

    pub fn contains(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    /// The name `T` is registered under.
    pub fn name_of<T: Component>(&self) -> Option<&str> {
        self.by_name.iter().find(|(_, e)| e.component == TypeId::of::<T>()).map(|(name, _)| name.as_str())
    }

    /// The type registered as `name`.
    pub fn type_of(&self, name: &str) -> Option<TypeId> {
        self.by_name.get(name).map(|entry| entry.component)
    }

    /// The function making `name`'s type from TOML, to keep and call
    /// without the registry (each step, for an animated component).
    pub fn maker(&self, name: &str) -> Option<MakeFn> {
        self.by_name.get(name).map(|entry| entry.make)
    }

    /// Every registered name, sorted.
    pub fn names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self.by_name.keys().map(String::as_str).collect();
        names.sort_unstable();
        names
    }

    /// The words a file may write for each of `name`'s enum fields
    /// ([`field_choices`](crate::field_choices)); empty for an unknown name.
    pub fn choices(&self, name: &str) -> BTreeMap<String, Vec<String>> {
        self.by_name.get(name).map(|entry| (entry.choices)()).unwrap_or_default()
    }

    /// The type names of `name`'s newtype fields ([`field_types`](crate::field_types));
    /// empty for an unknown name.
    pub fn field_types(&self, name: &str) -> BTreeMap<String, &'static str> {
        self.by_name.get(name).map(|entry| (entry.types)()).unwrap_or_default()
    }

    /// Read `value` as the type registered as `name` and give it to
    /// `entity` in `delta`.
    pub fn set(
        &self,
        delta: &mut DynamicDelta,
        entity: Entity,
        name: &str,
        value: toml::Value,
    ) -> Result<(), ComponentError> {
        let entry = self.by_name.get(name).ok_or_else(|| ComponentError::Unknown(name.into()))?;
        (entry.set)(delta, entity, value)
            .map_err(|e| ComponentError::Invalid { name: name.into(), message: e.message().into() })
    }
}
