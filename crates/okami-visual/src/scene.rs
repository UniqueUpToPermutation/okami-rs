//! The scene as the renderer reads it: components in an ECS, and the
//! queries it's drawn from.
//!
//! A scene is any ECS world holding these components: [`WorldTransform`]
//! (where a thing is; the sim computes it from the `Transform`s of the
//! hierarchy),
//! [`MeshDraw`], [`SkinnedDraw`] + [`Pose`], [`SpriteDraw`], [`TextDraw`] +
//! [`TextString`], [`InstanceValues`]; and, on one entity, what belongs to
//! the whole scene: [`RenderSceneGlobals`] (time, camera, clear colour, sky) and
//! [`MaterialValues`]. [`Light`]s are on entities of their own. Nothing in them is a GPU handle.
//!
//! **The sim keeps the scene in its ECS** and sends what changed in it, an
//! [`DatabaseDelta`] of [`RenderSet`] ([`RenderDelta`]), made by its database store.
//! The render workstream's database load applies each delta to the render ECS,
//! so the render ECS mirrors the sim's (with entities of its own).
//!
//! The passes read the scene through **queries**, one per kind of thing
//! drawn ([`MeshQuery`], ..): their query pins, fed by database load.

use std::collections::HashMap;

use okami_asset::{AssetKey, Material, Resource};
use okami_ecs::{Component, ComponentError, ComponentRegistry, DatabaseDelta, EvenDisabled, Query, Shown, WorldTransform};
use glam::Vec4;

use crate::{
    Ambient, Camera, CullCamera, EditorIcon, Layer, LayerCamera, Light, Param, ParamType, Transform,
    params::{ParamName, ParamValue},
    particles::ParticleEmitter,
    skinned_mesh::SkinnedDraw,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    terrain::{GroundCover, Terrain},
    textures::TextureCollection,
    text::TextDraw,
};

// ---- components ------------------------------------------------------------------


/// A skinned mesh's pose: the *local* transform of each joint, in skeleton
/// order, of every [`SkinnedDraw`] on the entity and under it, but for those
/// with a pose nearer to them (start from the skeleton's
/// [`rest_pose`](crate::skinned_mesh::SkeletonDesc::rest_pose) and change
/// what moves). Missing trailing joints use the rest pose; without a pose,
/// the rest pose is drawn.
///
/// In a scene file: `[entity.Pose]`, empty (the game fills it) or with
/// `joints = [{ translation = [..] }, ..]`.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(from = "PoseFile", into = "PoseFile")]
pub struct Pose(Vec<Transform>);

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct PoseFile {
    #[serde(default)]
    joints: Vec<Transform>,
}

impl From<PoseFile> for Pose {
    fn from(file: PoseFile) -> Self {
        Self(file.joints)
    }
}

impl From<Pose> for PoseFile {
    fn from(pose: Pose) -> Self {
        Self { joints: pose.0 }
    }
}

impl Pose {
    pub fn new(joints: Vec<Transform>) -> Self {
        Self(joints)
    }

    pub fn joints(&self) -> &[Transform] {
        &self.0
    }

    /// To change in place (keeps its memory).
    pub fn joints_mut(&mut self) -> &mut Vec<Transform> {
        &mut self.0
    }
}

impl From<&[Transform]> for Pose {
    fn from(joints: &[Transform]) -> Self {
        Self(joints.to_vec())
    }
}

impl Component for Pose {}

/// What a text says ([`TextDraw`] says how it looks): drawn once an entity
/// has both.
///
/// In a scene file: `[entity.TextString]` with `text = "..."`.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(from = "TextFile", into = "TextFile")]
pub struct TextString(String);

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct TextFile {
    text: String,
}

impl From<TextFile> for TextString {
    fn from(file: TextFile) -> Self {
        Self(file.text)
    }
}

impl From<TextString> for TextFile {
    fn from(text: TextString) -> Self {
        Self { text: text.0 }
    }
}

/// Moves an entity in the transparent pass's order, not on screen
/// (docs/design/render-stack.md §4). Blended things are drawn back to front
/// by the middles of their boxes, which says little for a large one: a water
/// plane whose middle is nearer than the smoke above its far end is drawn
/// over the smoke. Only blended materials heed it.
///
/// In a scene file: `[entity.SortOffset]` with `towards_camera = -5.0` (in
/// world units; below 0: drawn earlier, as if farther away).
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(default, deny_unknown_fields)]
pub struct SortOffset {
    pub towards_camera: f32,
}


/// Colours' default in scene files.
pub(crate) fn white() -> glam::Vec4 {
    glam::Vec4::ONE
}

/// Register the scene's components that scene files can hold
/// (`MeshDraw`, `SkinnedDraw`, `SpriteDraw`, `TextDraw`, `TextString`, `ParticleEmitter`, `Terrain`, `GroundCover`,
/// `Pose`, `Camera`, `CullCamera`, `Sky`, `SortOffset`, `Layer`, `LayerCamera`, `PostProcess`, `RenderProfile`, `EditorIcon`) in `registry`, under their type names. [`register`](crate::register)
/// does it for the global one.
pub fn register_components(registry: &mut ComponentRegistry) -> Result<(), ComponentError> {
    registry.add::<MeshDraw>("MeshDraw")?;
    registry.add::<SkinnedDraw>("SkinnedDraw")?;
    registry.add::<SpriteDraw>("SpriteDraw")?;
    registry.add::<TextDraw>("TextDraw")?;
    registry.add::<ParticleEmitter>("ParticleEmitter")?;
    registry.add::<Terrain>("Terrain")?;
    registry.add::<TextureCollection>("TextureCollection")?;
    registry.add::<GroundCover>("GroundCover")?;
    registry.add::<TextString>("TextString")?;
    registry.add::<Pose>("Pose")?;
    registry.add_state::<InstanceValues>("InstanceValues")?;
    registry.add_with_defaults::<Camera>("Camera")?;
    registry.add_with_defaults::<CullCamera>("CullCamera")?;
    registry.add::<Sky>("Sky")?;
    registry.add_with_defaults::<Light>("Light")?;
    registry.add_with_defaults::<Ambient>("Ambient")?;
    registry.add_with_defaults::<SortOffset>("SortOffset")?;
    registry.add_with_defaults::<Layer>("Layer")?;
    registry.add_with_defaults::<LayerCamera>("LayerCamera")?;
    registry.add_with_defaults::<crate::VisibleRange>("VisibleRange")?;
    registry.add_with_defaults::<crate::PostProcess>("PostProcess")?;
    registry.add_with_defaults::<crate::RenderProfile>("RenderProfile")?;
    registry.add_with_defaults::<EditorIcon>("EditorIcon")?;
    registry.set_icons(&[
        // As the asset browser shows what they draw.
        ("MeshDraw", "symbol-structure"),
        ("SpriteDraw", "file-media"),
        ("ParticleEmitter", "sparkle"),
        ("Terrain", "globe"),
        ("TextureCollection", "library"),
        ("GroundCover", "flame"),
        ("SkinnedDraw", "robot"),
        ("Pose", "type-hierarchy"),
        ("TextDraw", "text-size"),
        ("TextString", "symbol-string"),
        ("Camera", "device-camera-video"),
        ("CullCamera", "exclude"),
        ("Sky", "cloud"),
        ("Light", "lightbulb"),
        ("Ambient", "color-mode"),
        ("EditorIcon", "pin"),
        ("Layer", "layers"),
        ("LayerCamera", "device-camera"),
        ("SortOffset", "sort-precedence"),
        ("VisibleRange", "telescope"),
        ("PostProcess", "wand"),
        ("RenderProfile", "settings"),
    ])?;
    // What editors show for fields a file leaves out (the asset fields
    // have none): as the types' `Deserialize` fills them in
    // (`defaults_are_what_files_get`).
    for (name, defaults) in DRAW_DEFAULTS {
        let table = toml::from_str(defaults).map_err(|e| ComponentError::Invalid { name: (*name).into(), message: e.to_string() })?;
        registry.set_defaults(name, table)?;
    }
    // What editors draw them by (the Timeline's curves and gradients).
    for (name, field) in [
        ("MeshDraw", "color"),
        ("SkinnedDraw", "color"),
        ("SpriteDraw", "color"),
        ("TextDraw", "color"),
        ("Light", "color"),
        ("Ambient", "color"),
        ("EditorIcon", "color"),
    ] {
        registry.set_color(name, field)?;
    }
    // (Only where there's an end to it: a light's intensity has none.)
    registry.set_range("Camera", "fov_y", 0.0..=std::f32::consts::PI)?;
    registry.set_range("SpriteDraw", "anchor", 0.0..=1.0)?;
    registry.set_range("SpriteDraw", "uv_rect", 0.0..=1.0)?;
    Ok(())
}

/// The draw components' defaults, but for the assets they name.
const DRAW_DEFAULTS: &[(&str, &str)] = &[
    ("MeshDraw", "color = [1.0, 1.0, 1.0, 1.0]"),
    ("SkinnedDraw", "color = [1.0, 1.0, 1.0, 1.0]"),
    (
        "SpriteDraw",
        "size = [1.0, 1.0]\nanchor = [0.5, 0.5]\nspin = 0.0\nuv_rect = [0.0, 0.0, 1.0, 1.0]\ncolor = [1.0, 1.0, 1.0, 1.0]\nbillboard = \"fixed\"\nviews = \"front\"\ntop = false",
    ),
    ("TextDraw", "color = [1.0, 1.0, 1.0, 1.0]\nsize = 1.0\nalign = \"left\""),
    ("Terrain", "size = [1000.0, 1000.0]\nheight = 100.0\ndetail = 1.0"),
];

impl TextString {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Say something else, keeping the memory.
    pub fn set(&mut self, text: &str) {
        self.0.clear();
        self.0.push_str(text);
    }
}

/// In a file it's a table with a `text`.
impl Component for TextString {
    fn has_field(name: &str) -> bool {
        name == "text"
    }
    fn set_text(&mut self, name: &str, text: &str) -> Result<(), okami_ecs::FieldError> {
        if name != "text" {
            return Err(okami_ecs::FieldError::Unknown);
        }
        self.set(text);
        Ok(())
    }
}

/// An object's `struct Instance` field values, set by name. Fields never
/// set are 0.
///
/// ```ignore
/// world.insert(key, InstanceValues::new().with(velocity, 0.8).with(age, 0.1));
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InstanceValues(pub(crate) Vec<(ParamName, ParamValue)>);

impl InstanceValues {
    pub fn new() -> Self {
        Self::default()
    }

    /// With one field set.
    pub fn with<T: ParamType>(mut self, param: Param<T>, value: T) -> Self {
        self.set(param, value);
        self
    }

    /// Set one field, keeping the others.
    pub fn set<T: ParamType>(&mut self, param: Param<T>, value: T) {
        let (name, value) = param.value(value);
        match self.0.iter_mut().find(|(n, _)| *n == name) {
            Some((_, old)) => *old = value,
            None => self.0.push((name, value)),
        }
    }

    /// How many fields are set.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Every field back to 0.
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

impl Component for InstanceValues {}

/// Each field by its name, and its numbers (one to four): for the state sent to others.
impl serde::Serialize for InstanceValues {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(name, value)| (name.text(), &value.data[..value.kind.components()])))
    }
}

impl<'de> serde::Deserialize<'de> for InstanceValues {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // As files have them too: `lift = 1.5`, `lit = true`, `tint = [1.0, 0.5, 0.0]`.
        #[derive(serde::Deserialize)]
        #[serde(untagged)]
        enum Written {
            Number(f32),
            Flag(bool),
            Numbers(Vec<f32>),
        }
        let fields = std::collections::BTreeMap::<String, Written>::deserialize(deserializer)?;
        let field = |(name, written): (String, Written)| {
            let numbers = match written {
                Written::Number(x) => vec![x],
                Written::Flag(on) => vec![if on { 1.0 } else { 0.0 }],
                Written::Numbers(numbers) => numbers,
            };
            let value = ParamValue::from_numbers(&numbers).ok_or_else(|| serde::de::Error::invalid_length(numbers.len(), &"1 to 4 numbers"))?;
            Ok((ParamName::intern(&name), value))
        };
        fields.into_iter().map(field).collect::<Result<_, _>>().map(Self)
    }
}

/// What belongs to the whole scene, kept by the sim: one entity has it (a
/// scene without one draws with the defaults). The camera and the sky are
/// components of their own ([`Camera`], [`Sky`]), so a game sets them
/// without touching the time the sim sets each step.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderSceneGlobals {
    /// Simulation time, in seconds (`globals.time` in shaders).
    pub time: f64,
    /// What its materials and particles go by: `time`, or not.
    pub time_from: TimeFrom,
    /// Linear RGBA, visible wherever nothing is drawn. Unused while a sky
    /// covers the screen.
    pub clear_color: Vec4,
    /// Without a light of its own, it's drawn as if it had some: a prefab opened by itself (a tree, a
    /// boulder), or its picture, would be black. An editor's to say; never a game's.
    pub preview_lights: bool,
}

impl Default for RenderSceneGlobals {
    fn default() -> Self {
        Self { time: 0.0, time_from: TimeFrom::Scene, clear_color: Vec4::new(0.0, 0.0, 0.0, 1.0), preview_lights: false }
    }
}

impl Component for RenderSceneGlobals {}

/// Whose time a scene's materials and particles go by.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TimeFrom {
    /// The scene's ([`RenderSceneGlobals::time`]): they stand still while
    /// it does. A game's.
    #[default]
    Scene,
    /// The renderer's own clock: they play by themselves, in real time,
    /// whether or not anything steps the scene. For a scene being looked
    /// at, not played (the scene editor's, the preview's); an effect that
    /// is only a burst comes again and again.
    Renderer,
}

/// The sky: a material whose shader is of kind `sky`, drawn behind
/// everything (once it has a backend). The first entity's with one.
///
/// In a scene file: `[entity.Sky]` with `material = "..."`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(deny_unknown_fields)]
pub struct Sky {
    pub material: Resource<Material>,
}

impl Sky {
    pub fn new(material: Resource<Material>) -> Self {
        Self { material }
    }
}


/// Values set for materials' `struct Material` fields, by name (the rest
/// use the materials' defaults). On the entity with [`RenderSceneGlobals`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MaterialValues(pub(crate) HashMap<(AssetKey, ParamName), ParamValue>);

impl MaterialValues {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set a field of `material`'s `struct Material`, until changed again.
    pub fn set<T: ParamType>(&mut self, material: &Resource<Material>, param: Param<T>, value: T) {
        let (name, value) = param.value(value);
        self.0.insert((material.key(), name), value);
    }

    /// Back to the material's default.
    pub fn reset<T: ParamType>(&mut self, material: &Resource<Material>, param: Param<T>) {
        self.0.remove(&(material.key(), param.name));
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Component for MaterialValues {}

// ---- what the sim sends ----------------------------------------------------------

/// Every component the renderer reads: what a sim watches and sends
/// ([`RenderDelta`]). Applied in this order, despawns last.
pub type RenderSet = (
    // First: the hierarchy (which scene each entity is in) before the rest.
    okami_ecs::Parent,
    WorldTransform,
    MeshDraw,
    SkinnedDraw,
    Pose,
    SpriteDraw,
    TextDraw,
    TextString,
    InstanceValues,
    RenderSceneGlobals,
    MaterialValues,
    Camera,
    crate::View,
    crate::Presented,
    okami_ecs::Disabled,
    okami_ecs::Hidden,
    // A player nobody plays isn't drawn.
    okami_ecs::PlayedBy,
    okami_ecs::Editing,
    CullCamera,
    Sky,
    Light,
    Ambient,
    okami_ecs::Jump,
    // What the host put right, to ease.
    okami_ecs::Corrections,
    ParticleEmitter,
    SortOffset,
    Layer,
    LayerCamera,
    crate::VisibleRange,
    crate::PostProcess,
    Terrain,
    TextureCollection,
    GroundCover,
    crate::RenderProfile,
);

/// What changed in the scene since the previous frame: the message from
/// the sim to the renderer (tag [`FRAME_DELTA`](crate::runtime::FRAME_DELTA)).
/// A generic [`DatabaseDelta`]: see it for how deltas are made and applied.
pub type RenderDelta = DatabaseDelta<RenderSet>;

// ---- what the renderer reads ----------------------------------------------------
//
// What moves or fades is read as it's `Shown`: between a sim's last two ticks, if they're
// fixed (docs/design/multiplayer.md §1). Else, and in any other world, as it is.
// What's disabled is still seen, and through its cameras too.

/// The scene-wide values (one match: the entity with them).
pub type GlobalsQuery = Query<(Shown<RenderSceneGlobals>, Option<Shown<MaterialValues>>)>;
/// Scenes' cameras, where their entities are, and which is chosen to look
/// through ([`looked_through`](crate::looked_through)): not layers' own.
pub type CameraQuery = Query<EvenDisabled<(Shown<Camera>, Option<Shown<WorldTransform>>, Option<crate::View>, Option<crate::Presented>, okami_ecs::Without<LayerCamera>)>>;
/// Layers' own cameras, and where their entities are.
pub type LayerCameraQuery = Query<EvenDisabled<crate::layers::LayerCameraData>>;
/// Cameras culled from instead of the scene's (the first is used).
pub type CullCameraQuery = Query<EvenDisabled<(CullCamera, Option<Shown<WorldTransform>>)>>;
/// Skies (the first is drawn).
pub type SkyQuery = Query<EvenDisabled<(Sky,)>>;
/// The render profiles scenes ask for (a scene's first is used).
pub type ProfileQuery = Query<EvenDisabled<(crate::RenderProfile,)>>;
/// Ambient lights (the first is used).
pub type AmbientQuery = Query<EvenDisabled<(Ambient,)>>;
/// Lights, where their entities are.
pub type LightQuery = Query<EvenDisabled<(Light, Option<Shown<WorldTransform>>)>>;
/// Static meshes.
pub type MeshQuery = Query<EvenDisabled<(Shown<MeshDraw>, Option<Shown<WorldTransform>>, Option<Shown<InstanceValues>>)>>;
/// What's moved in the transparent pass's order.
pub type SortOffsetQuery = Query<EvenDisabled<(SortOffset,)>>;
/// Skinned meshes. Which [`Pose`] is theirs: `world.marked_by::<Pose>(entity)`.
pub type SkinnedQuery = Query<EvenDisabled<(Shown<SkinnedDraw>, Option<Shown<WorldTransform>>, Option<Shown<InstanceValues>>)>>;
/// Poses, for the skinned meshes on their entities and under them.
pub type PoseQuery = Query<EvenDisabled<(Shown<Pose>,)>>;
/// Sprites.
pub type SpriteQuery = Query<EvenDisabled<(Shown<SpriteDraw>, Option<Shown<WorldTransform>>, Option<Shown<InstanceValues>>)>>;
/// What gives off particles.
pub type EmitterQuery = Query<EvenDisabled<(ParticleEmitter, Option<Shown<WorldTransform>>, Option<Shown<InstanceValues>>)>>;
/// The ground.
pub type TerrainQuery = Query<EvenDisabled<(Terrain, TextureCollection, Option<Shown<WorldTransform>>, Option<Shown<InstanceValues>>)>>;
/// What grows on it.
pub type CoverQuery = Query<EvenDisabled<(GroundCover, Terrain, TextureCollection, Option<Shown<WorldTransform>>)>>;
/// Texts (those that have a string).
pub type TextQuery = Query<EvenDisabled<(Shown<TextDraw>, TextString, Option<Shown<WorldTransform>>, Option<Shown<InstanceValues>>)>>;

#[cfg(test)]
mod tests {
    use super::*;

    /// Each draw's defaults, with its assets named, read as its own
    /// `Deserialize` reads a file that leaves them out.
    #[test]
    fn defaults_are_what_files_get() {
        let mut registry = ComponentRegistry::new();
        register_components(&mut registry).unwrap();
        let with = |name: &str, assets: &str| -> toml::Value {
            let mut table: toml::Table = toml::from_str(assets).unwrap();
            table.extend(registry.defaults(name));
            toml::Value::Table(table)
        };
        let bare = |assets: &str| -> toml::Value { toml::from_str::<toml::Table>(assets).unwrap().into() };
        // Asset paths read only inside a context, through a port (these
        // load nothing).
        let cx = okami_asset::import::LoadContext::new(okami_asset::Registry::new());
        cx.set_port(okami_asset::ContentPort::<okami_asset::Mesh>::made_in_code(|_| {}));
        cx.set_port(okami_asset::ContentPort::<Material>::made_in_code(|_| {}));
        cx.set_port(okami_asset::ContentPort::<okami_asset::ParticleSystem>::made_in_code(|_| {}));
        cx.set_port(okami_asset::ContentPort::<okami_asset::Font>::made_in_code(|_| {}));
        cx.enter(|| {
            let mesh = "mesh = \"a.mesh\"\nmaterial = \"a.material\"";
            assert_eq!(with("MeshDraw", mesh).try_into::<MeshDraw>().unwrap(), bare(mesh).try_into::<MeshDraw>().unwrap());
            let sprite = "material = \"a.material\"";
            // One with a texture is written with it again, not with the material showing it.
            for sprite in ["texture = \"a.png\"", ""] {
                let read = bare(sprite).try_into::<SpriteDraw>().unwrap();
                assert_eq!(with("SpriteDraw", sprite).try_into::<SpriteDraw>().unwrap(), read);
                let written = toml::Value::try_from(&read).unwrap();
                assert_eq!((written.get("texture").and_then(|t| t.as_str()), written.get("material")), ((!sprite.is_empty()).then_some("a.png"), None));
                assert_eq!(written.try_into::<SpriteDraw>().unwrap(), read);
            }
            assert_eq!(with("SpriteDraw", sprite).try_into::<SpriteDraw>().unwrap(), bare(sprite).try_into::<SpriteDraw>().unwrap());
            let embers = "particles = \"embers.particles.toml\"\nvalues = { lift = 2, tint = [1.0, 0.5, 0.0] }";
            let emitter = bare(embers).try_into::<ParticleEmitter>().unwrap();
            let numbers: Vec<usize> = emitter.values.0.iter().map(|(_, v)| v.kind.components()).collect();
            assert_eq!((emitter.rate, numbers.iter().sum::<usize>()), (None, 4));
            // As it's written (a dump, another player's program), read again.
            assert_eq!(toml::Value::try_from(&emitter).unwrap().try_into::<ParticleEmitter>().unwrap(), emitter);
            let text = "font = \"a.font\"\nmaterial = \"a.material\"";
            assert_eq!(with("TextDraw", text).try_into::<TextDraw>().unwrap(), bare(text).try_into::<TextDraw>().unwrap());
        });
        let camera: Camera = toml::Value::Table(registry.defaults("Camera").into_iter().collect()).try_into().unwrap();
        assert_eq!(camera, Camera::default());
        let light: Light = toml::Value::Table(registry.defaults("Light").into_iter().collect()).try_into().unwrap();
        assert_eq!(light, Light::default());
        let names: Vec<String> = registry.defaults("Camera").into_iter().map(|(f, _)| f).collect();
        assert_eq!(names, ["fov_y", "near", "far", "exposure", "tonemap", "gamma", "projection", "height", "width"]);
    }
}
