//! [`Material`]: a shader plus its inputs. A generator's material output
//! (`.gen.toml`, loaded by [`MaterialImporter`](crate::import::MaterialImporter))
//! or made in code ([`Material::insert`]).

use okami_block::Tag;
use glam::{Vec2, Vec3, Vec4};

use crate::{Asset, AssetKey, ContentPort, LoadRequest, Loaded, Registry, Release, Resource, Shader, Texture};

/// How a shader's output combines with what is already on screen. In a
/// file: `"opaque"`, `"alpha"` or `"additive"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    /// Overwrites; writes depth. Drawn first.
    #[default]
    Opaque,
    /// Standard transparency using output alpha. No depth write.
    Alpha,
    /// As `Alpha`, but writes depth: nothing behind it that is drawn later
    /// (particles) covers it. Its shader discards where nothing shows. For
    /// materials made in code (the editor's icons), not in files.
    #[serde(skip)]
    AlphaDepth,
    /// Adds light: glows, particles, trails. No depth write.
    Additive,
}

/// How a texture looks in a material, drawn larger than it is: a texture
/// parameter's `filter`, `"linear"` or `"nearest"`. The renderer has one
/// sampler for each, which every material shares.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextureFilter {
    /// Smooth: between two texels, a mix of them.
    #[default]
    Linear,
    /// Each texel a square of its own colour: pixel art. (Drawn smaller than
    /// they are, still smooth: skipping texels would shimmer.)
    Nearest,
}

/// A value for a field of the shader's `struct Material`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamValue {
    F32(f32),
    Vec2(Vec2),
    Vec3(Vec3),
    Vec4(Vec4),
}

impl From<f32> for ParamValue {
    fn from(v: f32) -> Self {
        Self::F32(v)
    }
}

impl From<Vec2> for ParamValue {
    fn from(v: Vec2) -> Self {
        Self::Vec2(v)
    }
}

impl From<Vec3> for ParamValue {
    fn from(v: Vec3) -> Self {
        Self::Vec3(v)
    }
}

impl From<Vec4> for ParamValue {
    fn from(v: Vec4) -> Self {
        Self::Vec4(v)
    }
}

/// A shader plus its inputs. Holding a material keeps its shader and
/// textures alive; its data ([`MaterialData`]) names them by key, for the
/// backends.
///
/// ```ignore
/// let water = Material::new(shader)
///     .with_texture(ripples)
///     .with_blend(BlendMode::Alpha)
///     .with_param("tint", Vec3::new(0.2, 0.5, 0.9))
///     .insert(registry(), &port, "gen:water");
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Material {
    pub shader: Resource<Shader>,
    /// Bound to `texture0`.. in order; an empty slot (`None`) or a missing
    /// one is white.
    pub textures: Vec<Option<Resource<Texture>>>,
    pub blend: BlendMode,
    /// Draw back faces too (no culling).
    pub double_sided: bool,
    /// By slot, as `textures`; a slot not in it is `Linear`.
    pub filters: Vec<TextureFilter>,
    /// Values for `struct Material` fields when a frame doesn't set them,
    /// by name (a field's, or a parameter's). Checked against the shader by
    /// the renderer.
    pub defaults: Vec<(String, ParamValue)>,
    /// Values for `struct Instance` fields when a draw doesn't set them:
    /// a graph material's per-instance parameters (`per = "instance"`).
    pub instance_defaults: Vec<(String, ParamValue)>,
    /// A graph material's parameter names → the shared shader's fields
    /// (`tint` → `s0`, `sway` → `i0`, `albedo` → `texture0`): a value set by
    /// name reaches its field (materials.md §4.8). A name not listed is a
    /// field's own.
    pub parameters: Vec<(String, String)>,
    /// The fields whose values change at once, not shown on their way
    /// between a sim's fixed ticks (a parameter's `smooth = false`: which
    /// picture, when something began).
    pub at_once: Vec<String>,
    /// A terrain's: what its ground can be painted with, the first where nothing is.
    pub layers: Vec<GroundLayer>,
}

/// The most layers a terrain's material can have.
pub const MAX_LAYERS: usize = 32;

/// One of a terrain material's layers (docs/design/terrain-brushes.md §5). The textures of
/// all a material's layers of one sort (the colours, say) have the same size.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundLayer {
    /// What painted ground knows it by.
    pub name: String,
    pub color: Resource<Texture>,
    /// Its normal map (`None`: flat).
    pub normal: Option<Resource<Texture>>,
    /// Red how rough, green its occlusion, blue how high it is (the higher shows first
    /// where layers meet). `None`: 0.9, 1, 0.5.
    pub surface: Option<Resource<Texture>>,
    /// Metres (the terrain's own) its textures go before they repeat.
    pub scale: f32,
}

/// A [`GroundLayer`] as backends see it: its textures by key.
#[derive(Debug, Clone, PartialEq)]
pub struct GroundLayerData {
    pub name: String,
    /// Colour, normal, surface.
    pub textures: [Option<AssetKey>; 3],
    pub scale: f32,
}

impl Material {
    /// Opaque, single-sided, smooth, no textures, no defaults.
    pub fn new(shader: Resource<Shader>) -> Self {
        Self {
            shader,
            textures: Vec::new(),
            blend: BlendMode::Opaque,
            double_sided: false,
            filters: Vec::new(),
            defaults: Vec::new(),
            instance_defaults: Vec::new(),
            parameters: Vec::new(),
            at_once: Vec::new(),
            layers: Vec::new(),
        }
    }

    /// Another layer of ground.
    pub fn with_layer(mut self, layer: GroundLayer) -> Self {
        self.layers.push(layer);
        self
    }

    /// `texture` in the next slot.
    pub fn with_texture(mut self, texture: Resource<Texture>) -> Self {
        self.textures.push(Some(texture));
        self
    }

    /// `texture` for the texture parameter `name` (a graph material's
    /// `albedo`, or a slot: `texture1`). A name that is neither changes
    /// nothing.
    pub fn with_texture_named(mut self, name: &str, texture: Resource<Texture>) -> Self {
        let field = self.parameters.iter().find(|(n, _)| n == name).map_or(name, |(_, f)| f.as_str());
        if let Some(slot) = field.strip_prefix("texture").and_then(|n| n.parse::<usize>().ok()) {
            if self.textures.len() <= slot {
                self.textures.resize(slot + 1, None);
            }
            self.textures[slot] = Some(texture);
        }
        self
    }

    pub fn with_blend(mut self, blend: BlendMode) -> Self {
        self.blend = blend;
        self
    }

    pub fn with_double_sided(mut self, yes: bool) -> Self {
        self.double_sided = yes;
        self
    }

    /// How the textures look magnified, by slot.
    pub fn with_filters(mut self, filters: Vec<TextureFilter>) -> Self {
        self.filters = filters;
        self
    }

    /// Set a default (replacing an earlier one of the same name).
    pub fn with_param(mut self, name: &str, value: impl Into<ParamValue>) -> Self {
        let value = value.into();
        match self.defaults.iter_mut().find(|(n, _)| n == name) {
            Some((_, old)) => *old = value,
            None => self.defaults.push((name.to_owned(), value)),
        }
        self
    }

    /// Set a per-instance default (replacing an earlier one of the same
    /// name).
    pub fn with_instance_param(mut self, name: &str, value: impl Into<ParamValue>) -> Self {
        let value = value.into();
        match self.instance_defaults.iter_mut().find(|(n, _)| n == name) {
            Some((_, old)) => *old = value,
            None => self.instance_defaults.push((name.to_owned(), value)),
        }
        self
    }

    /// Name parameter `name` for the shader's field `field`.
    pub fn with_parameter(mut self, name: &str, field: &str) -> Self {
        self.parameters.retain(|(n, _)| n != name);
        self.parameters.push((name.to_owned(), field.to_owned()));
        self
    }

    /// Values of the shader's field `field` change at once
    /// ([`at_once`](Self::at_once)).
    pub fn with_at_once(mut self, field: &str) -> Self {
        self.at_once.push(field.to_owned());
        self
    }

    /// What the backends need: the same, by key.
    pub fn data(&self) -> MaterialData {
        MaterialData {
            shader: self.shader.key(),
            textures: self.textures.iter().map(|t| t.as_ref().map(Resource::key)).collect(),
            blend: self.blend,
            double_sided: self.double_sided,
            filters: self.filters.clone(),
            defaults: self.defaults.clone(),
            instance_defaults: self.instance_defaults.clone(),
            parameters: self.parameters.clone(),
            at_once: self.at_once.clone(),
            layers: self
                .layers
                .iter()
                .map(|l| GroundLayerData {
                    name: l.name.clone(),
                    textures: [Some(l.color.key()), l.normal.as_ref().map(Resource::key), l.surface.as_ref().map(Resource::key)],
                    scale: l.scale,
                })
                .collect(),
        }
    }

    /// `self` as the material at `path` (`gen:water`). If `path` is live,
    /// that material is returned (the first wins).
    pub fn insert(self, registry: &Registry, port: &ContentPort<Material>, path: &str) -> Resource<Material> {
        let data = self.data();
        registry.insert(port, path, self, data)
    }
}

/// A [`Material`] as backends see it, mailed once in
/// [`Loaded<Material>`](crate::Loaded): its shader and textures by key
/// (uncounted: the front end keeps them alive), and the rest as is.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialData {
    pub shader: AssetKey,
    /// By slot; `None`: white.
    pub textures: Vec<Option<AssetKey>>,
    pub blend: BlendMode,
    pub double_sided: bool,
    pub filters: Vec<TextureFilter>,
    pub defaults: Vec<(String, ParamValue)>,
    pub instance_defaults: Vec<(String, ParamValue)>,
    pub parameters: Vec<(String, String)>,
    pub at_once: Vec<String>,
    pub layers: Vec<GroundLayerData>,
}

impl Asset for Material {
    type Data = MaterialData;
    const KIND: &'static str = "material";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::material::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::material::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::material::release");
}
