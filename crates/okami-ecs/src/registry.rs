//! [`ComponentRegistry`]: component types by name, read from files
//! (docs/design/scenes.md S10).

use std::{
    any::{Any, TypeId},
    collections::{BTreeMap, HashMap},
    sync::{LazyLock, RwLock},
};

use serde::{Serialize, de::DeserializeOwned};

use crate::{Animator, Component, DynamicDelta, Entity, World, animation::SentAnimator};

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
    /// The entities it refers to replaced by what `map` gives
    /// ([`Component::map_entities`]).
    fn map_entities_in(&mut self, map: &mut dyn FnMut(Entity) -> Entity);
    /// A copy.
    fn boxed_clone(&self) -> Box<dyn DynamicValue>;
    /// [`Component::field`].
    fn field_value(&self, name: &str) -> Option<okami_animation::Value>;
    /// [`Component::set_field`].
    fn set_field_value(&mut self, name: &str, value: okami_animation::Value) -> Result<(), crate::FieldError>;
    /// [`Component::set_text`].
    fn set_field_text(&mut self, name: &str, text: &str) -> Result<(), crate::FieldError>;
    /// As `Any`, to take a known type out (`downcast`).
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
    /// As `Any`, to look at a known type (`downcast_ref`).
    fn as_any(&self) -> &dyn Any;
}

impl<T: Component> DynamicValue for T {
    fn insert_into(self: Box<Self>, world: &mut World, entity: Entity) -> bool {
        world.insert(entity, *self)
    }
    fn map_entities_in(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.map_entities(map);
    }
    fn boxed_clone(&self) -> Box<dyn DynamicValue> {
        Box::new(self.clone())
    }
    fn field_value(&self, name: &str) -> Option<okami_animation::Value> {
        self.field(name)
    }
    fn set_field_value(&mut self, name: &str, value: okami_animation::Value) -> Result<(), crate::FieldError> {
        self.set_field(name, value)
    }
    fn set_field_text(&mut self, name: &str, text: &str) -> Result<(), crate::FieldError> {
        self.set_text(name, text)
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

/// Changes an entity's value of one registered type, or gives it the changed second (`None`: it has
/// neither). The function says whether it changed anything. Whether the entity has the value now.
pub(crate) type EditFn = fn(&mut World, Entity, Option<&dyn DynamicValue>, &mut dyn FnMut(&mut dyn DynamicValue) -> bool) -> bool;

fn edit<T: Component>(
    world: &mut World,
    entity: Entity,
    base: Option<&dyn DynamicValue>,
    change: &mut dyn FnMut(&mut dyn DynamicValue) -> bool,
) -> bool {
    let base = || base?.as_any().downcast_ref::<T>();
    let Some(mut value) = world.get::<T>(entity).or_else(base).cloned() else { return false };
    // (Put back whole, not changed in place: the world keeps track of some, like `Tags`.)
    !change(&mut value) || world.insert(entity, value)
}

/// Takes away an entity's value of one registered type
/// ([`ComponentRegistry::remover`]).
#[derive(Clone, Copy)]
pub struct RemoveFn {
    pub(crate) component: TypeId,
    pub(crate) remove: fn(&mut World, Entity),
}

fn remove<T: Component>(world: &mut World, entity: Entity) {
    world.remove::<T>(entity);
}

/// Writes `entity`'s value of one type for others, the entities it refers to replaced
/// by what the function gives.
type SendFn = fn(&World, Entity, &mut dyn FnMut(Entity) -> Entity) -> Option<Result<toml::Value, String>>;

fn send<T: Component + Serialize>(
    world: &World,
    entity: Entity,
    map: &mut dyn FnMut(Entity) -> Entity,
) -> Option<Result<toml::Value, String>> {
    let mut value = world.get::<T>(entity)?.clone();
    value.map_entities(map);
    Some(toml::Value::try_from(value).map_err(|e| e.to_string()))
}

/// Gives `entity` a value another program sent, likewise.
type ReceiveFn = fn(&mut World, Entity, toml::Value, &mut dyn FnMut(Entity) -> Entity) -> Result<(), String>;

/// As [`write`], but nothing for an entity that has a `By`.
fn write_unless<T: Component + Serialize, By: Component>(world: &World, entity: Entity) -> Option<Result<toml::Value, String>> {
    world.get::<By>(entity).is_none().then(|| write::<T>(world, entity))?
}

/// As [`send`], likewise.
fn send_unless<T: Component + Serialize, By: Component>(
    world: &World,
    entity: Entity,
    map: &mut dyn FnMut(Entity) -> Entity,
) -> Option<Result<toml::Value, String>> {
    world.get::<By>(entity).is_none().then(|| send::<T>(world, entity, map))?
}

fn receive<T: Component + DeserializeOwned>(
    world: &mut World,
    entity: Entity,
    value: toml::Value,
    map: &mut dyn FnMut(Entity) -> Entity,
) -> Result<(), String> {
    let mut value = value.try_into::<T>().map_err(|e| e.message().to_owned())?;
    value.map_entities(map);
    world.insert(entity, value);
    Ok(())
}

/// A type whose values are sent to others playing ([`crate::state`]).
#[derive(Clone)]
pub(crate) struct SentType {
    pub name: String,
    pub component: TypeId,
    type_name: &'static str,
    /// [`Component::GOES_BACK`].
    pub goes_back: bool,
    pub write: SendFn,
    pub read: ReceiveFn,
    /// A value by itself, of this type, as TOML (`None`: it isn't of it); and back. (None of an `Animator`.)
    pub to: fn(&dyn DynamicValue) -> Option<toml::Value>,
    make: MakeFn,
    pub remove: fn(&mut World, Entity),
    /// For what changes by itself every tick (an animation runs on): what a value of `Entity`'s is
    /// some ticks later, each so many seconds, if nothing else happens to it. Only what
    /// it isn't by then is sent.
    pub runs_on: Option<RunOnFn>,
}

/// (`Entity`: `None` if it isn't here yet. Any entity in the value stays as it is.)
type RunOnFn = fn(&World, Option<Entity>, toml::Value, u64, f32) -> Option<toml::Value>;

impl SentType {
    fn of<T: Component + Serialize + DeserializeOwned>(name: &str) -> Self {
        Self {
            name: name.into(),
            component: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
            goes_back: T::GOES_BACK,
            write: send::<T>,
            read: receive::<T>,
            to: |value| toml::Value::try_from(value.as_any().downcast_ref::<T>()?).ok(),
            make: make::<T>,
            remove: |world, entity| {
                world.remove::<T>(entity);
            },
            runs_on: None,
        }
    }

    /// Where animations and state machines are. A scene file's [`Animator`] every program has, so that's
    /// all; one made while playing (a timeline) is sent with all it is.
    fn of_animators() -> Self {
        Self {
            name: "Animator".into(),
            component: TypeId::of::<Animator>(),
            type_name: std::any::type_name::<Animator>(),
            goes_back: false,
            write: |world, entity, map| {
                let mut sent = world.get::<Animator>(entity)?.sent()?;
                sent.1.iter_mut().for_each(|made| made.0 = map(made.0));
                Some(toml::Value::try_from(sent).map_err(|e| e.to_string()))
            },
            read: |world, entity, value, map| {
                let mut sent: SentAnimator = value.try_into().map_err(|e| e.message().to_owned())?;
                sent.1.iter_mut().for_each(|made| made.0 = map(made.0));
                let animator = Animator::received(sent, world.get(entity)).ok_or("it isn't the same scene's")?;
                world.insert(entity, animator);
                Ok(())
            },
            to: |_| None,
            make: |_| Err("an animator isn't made by itself".into()),
            remove: |_, _| {},
            runs_on: Some(|world, entity, value, ticks, dt| {
                let mut animator = Animator::received(value.try_into().ok()?, entity.and_then(|e| world.get(e)))?;
                // (One by one, as they were: to the last digit. Not for ever, whatever comes.)
                let steps = ticks.min(1000);
                (0..steps).for_each(|_| animator.advance(dt));
                animator.advance(dt * (ticks - steps) as f32);
                toml::Value::try_from(animator.sent()?).ok()
            }),
        }
    }
}

/// What a field's numbers mean, for editors to show them by
/// ([`ComponentRegistry::set_range`], [`set_color`](ComponentRegistry::set_color)).
/// Only for showing: any value still loads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldMark {
    /// A colour: linear RGB, or RGBA with its opacity.
    Color,
    /// Normally from `min` to `max` (each of its numbers, if it has several).
    Range { min: f32, max: f32 },
}

struct Entry {
    component: TypeId,
    type_name: &'static str,
    set: SetFn,
    make: MakeFn,
    edit: EditFn,
    /// [`Component::has_field`].
    has_field: fn(&str) -> bool,
    remove: fn(&mut World, Entity),
    write: WriteFn,
    /// A dump leaves it out: what it makes is in the world already
    /// ([`set_generates`](ComponentRegistry::set_generates)).
    generates: bool,
    /// Each program's own: not sent to others playing.
    own: bool,
    sent: SentType,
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
    /// What its fields' numbers mean, those marked.
    marks: BTreeMap<String, FieldMark>,
    /// Its icon in editors ([`set_icon`](ComponentRegistry::set_icon)).
    icon: Option<String>,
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
    /// The types only made while playing ([`add_state`](Self::add_state)).
    state: BTreeMap<String, SentType>,
}

static GLOBAL: LazyLock<RwLock<ComponentRegistry>> = LazyLock::new(|| RwLock::new(ComponentRegistry::with_builtins()));

impl ComponentRegistry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// okami-ecs's own types: `Transform`, `PrefabInstance`, `Tags`, `Client`, `Server`, `PlayedBy`, `Disabled`, `Hidden`.
    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        registry.add::<okami_asset::Transform>("Transform").expect("an empty registry");
        let transform = toml::from_str("translation = [0.0, 0.0, 0.0]\nrotation_degrees = [0.0, 0.0, 0.0]\nscale = 1.0")
            .expect("the defaults are TOML");
        registry.set_defaults("Transform", transform).expect("registered just now");
        registry.add::<crate::PrefabInstance>("PrefabInstance").expect("an empty registry");
        registry.add::<crate::Tags>("Tags").expect("an empty registry");
        registry.add_with_defaults::<crate::Client>("Client").expect("an empty registry");
        registry.add_with_defaults::<crate::Server>("Server").expect("an empty registry");
        registry.add_with_defaults::<crate::PlayedBy>("PlayedBy").expect("an empty registry");
        registry.add_with_defaults::<crate::Disabled>("Disabled").expect("an empty registry");
        registry.add_with_defaults::<crate::Hidden>("Hidden").expect("an empty registry");
        if let Some(hidden) = registry.by_name.get_mut("Hidden") {
            hidden.own = true;
        }
        let icons = [
            ("Transform", "move"),
            ("PrefabInstance", "extensions"),
            ("Tags", "tag"),
            ("Client", "vm"),
            ("Server", "server"),
            ("PlayedBy", "person"),
            ("Disabled", "circle-slash"),
            ("Hidden", "eye-closed"),
        ];
        registry.set_icons(&icons).expect("registered just now");
        registry.add_state::<crate::Jump>("Jump").expect("an empty registry");
        registry.state.insert("Animator".into(), SentType::of_animators());
        registry
    }

    /// Register `T`, a component that's made while playing (how a jump goes, who's been
    /// hit), so that it's sent to others playing with the rest of a shared entity
    /// ([`Server`](crate::Server)). Scene files can't hold it, and editors don't list it;
    /// a type registered with [`add`](Self::add) is sent anyway. It may refer to entities, if its
    /// [`map_entities`](Component::map_entities) says which.
    ///
    /// `Serialize` must write what `Deserialize` reads, exactly.
    pub fn add_state<T: Component + Serialize + DeserializeOwned>(&mut self, name: &str) -> Result<(), ComponentError> {
        let taken = self.by_name.get(name).map(|e| &e.sent).or(self.state.get(name));
        match taken {
            Some(taken) if taken.component != TypeId::of::<T>() => {
                Err(ComponentError::NameTaken { name: name.into(), registered: taken.type_name })
            }
            Some(_) => Ok(()),
            None => {
                self.state.insert(name.into(), SentType::of::<T>(name));
                Ok(())
            }
        }
    }

    /// Every type the process's registry has that's sent, in the order of their names: the
    /// same in every program of the same build.
    pub(crate) fn sent() -> Vec<SentType> {
        let registry = Self::global().read().unwrap_or_else(|p| p.into_inner());
        let mut all: Vec<SentType> = registry.by_name.values().filter(|e| !e.own).map(|e| &e.sent).chain(registry.state.values()).cloned().collect();
        all.sort_by(|a, b| a.name.cmp(&b.name));
        all
    }

    /// `value` as others are sent it: its type's registered name (by [`add`](Self::add) or
    /// [`add_state`](Self::add_state)), and the value. `None`: it isn't registered. For a component kept
    /// inside another's; it mustn't refer to entities.
    pub fn sent_value(value: &dyn DynamicValue) -> Option<(String, toml::Value)> {
        let registry = Self::global().read().unwrap_or_else(|p| p.into_inner());
        let ty = value.as_any().type_id();
        let mut all = registry.by_name.values().map(|e| &e.sent).chain(registry.state.values());
        let sent = all.find(|sent| sent.component == ty)?;
        Some((sent.name.clone(), (sent.to)(value)?))
    }

    /// What makes a value of the type `name` out of what [`sent_value`](Self::sent_value) gave.
    pub fn sent_maker(name: &str) -> Option<MakeFn> {
        let registry = Self::global().read().unwrap_or_else(|p| p.into_inner());
        registry.by_name.get(name).map(|e| &e.sent).or(registry.state.get(name)).map(|sent| sent.make)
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
            edit: edit::<T>,
            has_field: T::has_field,
            remove: remove::<T>,
            write: write::<T>,
            generates: false,
            own: false,
            sent: SentType::of::<T>(name),
            choices: crate::field_choices::<T>,
            types: crate::field_types::<T>,
            fields: crate::choices::field_names::<T>,
            defaults: None,
            tool_fields: Vec::new(),
            marks: BTreeMap::new(),
            icon: None,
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

    /// Mark `T`, registered as `name`, as worked out wherever the entity has
    /// a `By` too (a CSG object's mesh, combined from its children's): there it's
    /// neither written nor sent, as every program works it out for itself.
    pub fn set_worked_out_by<T: Component + Serialize, By: Component>(&mut self, name: &str) -> Result<(), ComponentError> {
        let entry = self.by_name.get_mut(name).filter(|entry| entry.component == TypeId::of::<T>());
        let entry = entry.ok_or_else(|| ComponentError::Unknown(name.into()))?;
        entry.write = write_unless::<T, By>;
        entry.sent.write = send_unless::<T, By>;
        Ok(())
    }

    /// Whether `name` makes entities of its own
    /// ([`set_generates`](Self::set_generates)).
    pub fn generates(&self, name: &str) -> bool {
        self.by_name.get(name).is_some_and(|entry| entry.generates)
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

    /// Give `name` an icon, shown beside it in editors (the scene editor's
    /// Properties, and its *Add component*): one of VS Code's, by its name
    /// there ([Codicons](https://microsoft.github.io/vscode-codicons/dist/codicon.html)).
    /// Without one, or with a name the font lacks, it gets a plain one.
    ///
    /// ```
    /// # use okami_ecs::{Component, ComponentRegistry};
    /// # #[derive(Clone, serde::Deserialize, serde::Serialize)]
    /// # struct Speed(f32);
    /// # impl Component for Speed {}
    /// # let mut registry = ComponentRegistry::new();
    /// registry.add::<Speed>("Speed").unwrap();
    /// registry.set_icon("Speed", "dashboard").unwrap();
    /// ```
    pub fn set_icon(&mut self, name: &str, icon: &str) -> Result<(), ComponentError> {
        let entry = self.by_name.get_mut(name).ok_or_else(|| ComponentError::Unknown(name.into()))?;
        entry.icon = Some(icon.to_owned());
        Ok(())
    }

    /// [`set_icon`](Self::set_icon) for each `(name, icon)`.
    pub fn set_icons(&mut self, icons: &[(&str, &str)]) -> Result<(), ComponentError> {
        icons.iter().try_for_each(|(name, icon)| self.set_icon(name, icon))
    }

    /// `name`'s icon ([`set_icon`](Self::set_icon)), if it was given one.
    pub fn icon(&self, name: &str) -> Option<&str> {
        self.by_name.get(name)?.icon.as_deref()
    }

    /// `name`'s fields a tool writes ([`set_tool_fields`](Self::set_tool_fields)).
    pub fn tool_fields(&self, name: &str) -> &[String] {
        self.by_name.get(name).map_or(&[], |entry| &entry.tool_fields)
    }

    /// Mark `name`'s field `field` as normally within `range` (`0.0..=1.0`):
    /// the Timeline draws its animation as a curve between the two (a number not marked, between its
    /// lowest and highest in the animation), and Properties shows a slider. A value
    /// outside still loads. A setting in a table is `table.setting`.
    pub fn set_range(&mut self, name: &str, field: &str, range: std::ops::RangeInclusive<f32>) -> Result<(), ComponentError> {
        self.set_mark(name, field, FieldMark::Range { min: *range.start(), max: *range.end() })
    }

    /// Mark `name`'s field `field` (3 or 4 numbers) as a colour, linear: the
    /// Timeline draws its animation as a gradient, and Properties a swatch.
    /// (One with `color` in its name is taken for one unmarked.)
    pub fn set_color(&mut self, name: &str, field: &str) -> Result<(), ComponentError> {
        self.set_mark(name, field, FieldMark::Color)
    }

    /// Mark `name`'s field `field`: [`set_range`](Self::set_range), [`set_color`](Self::set_color).
    pub fn set_mark(&mut self, name: &str, field: &str, mark: FieldMark) -> Result<(), ComponentError> {
        let entry = self.by_name.get_mut(name).ok_or_else(|| ComponentError::Unknown(name.into()))?;
        let invalid = |message: String| Err(ComponentError::Invalid { name: name.into(), message });
        if let FieldMark::Range { min, max } = mark
            && !(min.is_finite() && max.is_finite() && min < max)
        {
            return invalid(format!("`{field}`'s range {min}..={max} isn't from a number to a greater one"));
        }
        let (known, first) = ((entry.fields)(), field.split('.').next().unwrap_or(field));
        if !known.is_empty() && !known.contains(&first) {
            return invalid(format!("no field `{first}` to mark (it has {})", known.join(", ")));
        }
        entry.marks.insert(field.into(), mark);
        Ok(())
    }

    /// `name`'s fields marked ([`set_mark`](Self::set_mark)).
    pub fn marks(&self, name: &str) -> BTreeMap<String, FieldMark> {
        self.by_name.get(name).map(|entry| entry.marks.clone()).unwrap_or_default()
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

    /// Whether `name`'s defaults are known: with none in
    /// [`defaults`](Self::defaults), that it has no fields.
    pub fn has_defaults(&self, name: &str) -> bool {
        self.by_name.get(name).is_some_and(|entry| entry.defaults.is_some())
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
    /// without the registry.
    pub fn maker(&self, name: &str) -> Option<MakeFn> {
        self.by_name.get(name).map(|entry| entry.make)
    }

    /// What changes fields of `name`'s type on an entity.
    pub(crate) fn editor(&self, name: &str) -> Option<EditFn> {
        self.by_name.get(name).map(|entry| entry.edit)
    }

    /// Whether `name`'s type has a field `field` that can be set by name ([`Component::has_field`]).
    pub fn has_field(&self, name: &str, field: &str) -> bool {
        self.by_name.get(name).is_some_and(|entry| (entry.has_field)(field))
    }

    /// What takes `name`'s type off an entity ([`DynamicStore::remove`](crate::DynamicStore::remove)).
    pub fn remover(&self, name: &str) -> Option<RemoveFn> {
        self.by_name.get(name).map(|entry| RemoveFn { component: entry.component, remove: entry.remove })
    }

    /// The type registered as `name`.
    pub fn component_type(&self, name: &str) -> Option<TypeId> {
        self.by_name.get(name).map(|entry| entry.component)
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
