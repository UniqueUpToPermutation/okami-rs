//! Backends: the GPU side of each asset, kept in the render world's asset
//! section by [`AssetKey`](okami_asset::AssetKey) (render-blocks.md §2).
//! [`GpuUploader`](crate::GpuUploader) makes them from `Loaded<T>` and drops
//! them on `Release<T>`, through a [`BackendDelta`]; the passes read them
//! through `In<Assets<…Backend>>` pins. Every handle in them is a cheap,
//! shared clone (wgpu handles are reference-counted).

use std::sync::{Arc, OnceLock};

use okami_asset::{AssetKey, BlendMode, HeightPyramid, ShaderKind};
use okami_ecs::{Component, DatabaseDelta};

use crate::{
    ParamInfo, RenderContext, Variant,
    antialiasing::BySamples,
    params::{ParamLayout, ParamName, ParamValue},
    particles::ParticleBackend,
    skinned_mesh::Skeleton,
    text::FontLayout,
};

/// A texture on the GPU. A texture that failed to load gets the shared
/// magenta/black checker (`failed`), so it can't go unnoticed.
#[derive(Debug, Clone)]
pub struct TextureBackend {
    pub view: wgpu::TextureView,
    /// It failed to load: `view` is the checker.
    pub failed: bool,
}

/// A font: its atlas on the GPU (bound with its info) and its glyphs, to
/// lay text out.
#[derive(Debug, Clone)]
pub struct FontBackend {
    pub(crate) layout: Arc<FontLayout>,
    pub(crate) bind_group: wgpu::BindGroup,
}

/// A compiled shader: its module, what it is for, and its parameter
/// structs. Pipelines are per material (blend and culling are the
/// material's).
#[derive(Debug, Clone)]
pub struct ShaderBackend {
    pub kind: ShaderKind,
    pub(crate) label: Arc<str>,
    pub(crate) module: wgpu::ShaderModule,
    /// Its `struct Material`.
    pub(crate) material_layout: Arc<ParamLayout>,
    /// Its `struct Instance` (empty for the sky).
    pub(crate) instance_layout: Arc<ParamLayout>,
    /// Its fragment shader may `discard` (leaving pixels unwritten).
    pub(crate) discards: bool,
    /// It has the coverage and ID variants (`fs_coverage`, `fs_id`: the
    /// material compiler's, but not the sky's).
    pub(crate) variants: bool,
    /// It reads the time: what it draws changes by itself.
    pub(crate) reads_time: bool,
    /// It calls `okami_fade`: it can be drawn in part.
    pub(crate) fades: bool,
    /// Its pipelines draw in part what's [`Fade`](crate::Fade)d ([`Pipelines::fading`]).
    pub(crate) fading: bool,
    /// It calls `okami_tint`: it can be drawn in a colour of its instance's.
    pub(crate) tints: bool,
    /// Its pipelines draw so ([`Look::Tinted`]).
    pub(crate) tinted: bool,
}

/// How something is drawn, apart from its material: each by pipelines of its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Look {
    /// As its material says.
    #[default]
    Plain,
    /// In part: its instance's [`Fade`](crate::Fade).
    Fading,
    /// In its instance's colour, shaded as it was (and in part, if it's fading): *Mesh levels*.
    Tinted,
}

impl Look {
    /// How an instance with `fade` is drawn, `tint`ed or not.
    pub(crate) fn of(fade: crate::Fade, tint: bool) -> Self {
        if tint {
            Self::Tinted
        } else if fade != crate::Fade::WHOLE {
            Self::Fading
        } else {
            Self::Plain
        }
    }
}

impl ShaderBackend {
    /// The fields of its `struct Material` (what
    /// [`MaterialValues::set`](crate::MaterialValues::set) can set).
    pub fn material_params(&self) -> &[ParamInfo] {
        self.material_layout.infos()
    }

    /// The fields of its `struct Instance` (what
    /// [`InstanceValues::set`](crate::InstanceValues::set) can set).
    pub fn instance_params(&self) -> &[ParamInfo] {
        self.instance_layout.infos()
    }
}

/// A mesh's vertices and indices on the GPU.
#[derive(Debug, Clone)]
pub struct MeshBackend {
    pub(crate) vertex_buffer: wgpu::Buffer,
    pub(crate) index_buffer: wgpu::Buffer,
    /// Its finest level's: the index buffer's first.
    pub(crate) index_count: u32,
    /// Its levels of detail, finest first (never empty).
    pub(crate) levels: Vec<okami_asset::mesh::MeshLevel>,
    /// Skinned vertices (for skinned draws), or static ones.
    pub skinned: bool,
    /// The smallest box holding every vertex, in the mesh's own space (in
    /// the rest pose, if skinned): the mesh's `min` and `max`. What
    /// visibility culls by (`BoundsTree`), unless it's skinned.
    pub bounds: okami_geometry::Aabb,
    /// If it's skinned, each joint's own box: round the vertices it holds,
    /// however lightly. Each moved as its joint is, they hold the mesh in any pose
    /// (a vertex is somewhere between where its joints put it).
    pub(crate) held: Arc<[(u16, okami_geometry::Aabb)]>,
}

/// A heightmap as in its file, on the GPU, and what its terrains are made from.
#[derive(Debug, Clone)]
pub struct HeightmapBackend {
    pub(crate) heights: wgpu::Texture,
    pub(crate) slopes: wgpu::Texture,
    /// Of both, in that order.
    pub(crate) views: [wgpu::TextureView; 2],
    /// What they're of.
    pub(crate) now: okami_geometry::Heights,
    pub(crate) pyramid: Arc<HeightPyramid>,
}

impl HeightmapBackend {
    /// What a terrain that's as in the file is drawn from.
    pub(crate) fn textures(&self) -> crate::terrain::GroundTextures {
        let [heights, slopes] = self.views.clone();
        crate::terrain::GroundTextures { heights, slopes, tree: self.pyramid.tree().clone(), paint: None }
    }
}

/// A skeleton, checked, with its inverse bind matrices (skinning is done
/// on the CPU, per draw, by the skinned pass).
#[derive(Debug, Clone)]
pub struct SkeletonBackend {
    pub(crate) skeleton: Arc<Skeleton>,
}

/// A material on the GPU: its pipeline (its shader with its blend and
/// culling), its bind group (uniform buffer and textures), and what packing
/// its `struct Material` needs. Made once its shader and textures have
/// backends; remade when one of them changes.
#[derive(Debug, Clone)]
pub struct MaterialBackend {
    pub kind: ShaderKind,
    pub shader: AssetKey,
    pub blend: BlendMode,
    pub(crate) pipelines: Arc<Pipelines>,
    pub(crate) bind_group: wgpu::BindGroup,
    pub(crate) buffer: wgpu::Buffer,
    pub(crate) layout: Arc<ParamLayout>,
    pub(crate) instance_layout: Arc<ParamLayout>,
    /// Its `struct Material` with only the defaults set.
    pub(crate) default_bytes: Arc<Vec<u8>>,
    /// Its `struct Instance` with only the material's per-instance
    /// defaults set.
    pub(crate) instance_default_bytes: Arc<Vec<u8>>,
    /// Parameter name → the shader's field (a graph material's `tint` →
    /// `s0`): a value set by name goes to its field.
    pub(crate) names: Arc<Vec<(ParamName, ParamName)>>,
    /// The same as written (`tint`, `s0`), for [`params`](Self::params).
    pub(crate) parameters: Arc<Vec<(String, String)>>,
    /// The shader's fields whose values change at once, not shown on their
    /// way between two ticks.
    pub(crate) at_once: Arc<Vec<ParamName>>,
    /// A terrain's layers.
    pub(crate) layers: Arc<crate::terrain::LayerArrays>,
    /// Its shader may `discard` (the sky then can't skip the clear).
    pub(crate) discards: bool,
    /// Its shader reads the time ([`Animated`](crate::Animated)).
    pub(crate) reads_time: bool,
}

impl MaterialBackend {
    /// Opaque draws go first and write depth; blended ones after.
    pub fn blended(&self) -> bool {
        self.blend != BlendMode::Opaque
    }

    /// The shader's field a value named `name` goes to: a parameter's, or
    /// the field of that name.
    pub(crate) fn field(&self, name: ParamName) -> ParamName {
        field(&self.names, name)
    }

    /// This frame's `struct Material` bytes: the defaults, overwritten by
    /// `values` (unknown names and other types are skipped).
    pub(crate) fn pack<'a>(&self, values: impl Iterator<Item = (ParamName, &'a ParamValue)>, out: &mut Vec<u8>) {
        out.clone_from(&self.default_bytes);
        for (name, value) in values {
            self.write(&self.layout, out, name, value);
        }
    }

    /// Append one draw's `struct Instance` block to `out`: the material's
    /// per-instance defaults, overwritten by `values` (by name, as
    /// [`pack`](Self::pack)).
    pub(crate) fn pack_instance(&self, values: &[(ParamName, ParamValue)], out: &mut Vec<u8>) {
        let start = out.len();
        out.extend_from_slice(&self.instance_default_bytes);
        let block = &mut out[start..];
        for (name, value) in values {
            self.write(&self.instance_layout, block, *name, value);
        }
    }

    fn write(&self, layout: &ParamLayout, block: &mut [u8], name: ParamName, value: &ParamValue) {
        let field = self.field(name);
        if self.at_once.contains(&field) {
            layout.write(block, field, &value.newest());
        } else {
            layout.write(block, field, value);
        }
    }
}

/// A material's pipelines: the main one (made with the backend), and the
/// other [`Variant`]s, made the first time a pass asks for one (the ID
/// variant only once someone picks). A material made again (its shader or
/// a texture changed) gets new ones.
#[derive(Debug)]
pub struct Pipelines {
    main: wgpu::RenderPipeline,
    context: RenderContext,
    shader: ShaderBackend,
    blend: BlendMode,
    double_sided: bool,
    /// Coverage, ID, shadow: `None` if it failed (said once).
    variants: [OnceLock<Option<wgpu::RenderPipeline>>; 3],
    /// The picture's: main (but [`main`](Self::main), for one sample a
    /// pixel) and wire, by how many samples a pixel has (MSAA).
    picture: [BySamples<OnceLock<Option<wgpu::RenderPipeline>>>; 2],
    /// The same for what's drawn in part, and for what's tinted, made when something first is.
    looks: [OnceLock<Option<Arc<Pipelines>>>; 2],
}

impl Pipelines {
    pub(crate) fn new(
        main: wgpu::RenderPipeline,
        context: RenderContext,
        shader: ShaderBackend,
        blend: BlendMode,
        double_sided: bool,
    ) -> Self {
        let (variants, picture, looks) = Default::default();
        Self { main, context, shader, blend, double_sided, variants, picture, looks }
    }

    /// Whether its shader can be drawn in part: the material compiler's can.
    pub(crate) fn fades(&self) -> bool {
        self.shader.fades
    }

    /// Whether its shader can be drawn in a colour of its instance's: the same can.
    pub(crate) fn tints(&self) -> bool {
        self.shader.tints
    }

    /// Those drawing a batch that looks so. Apart for what's in part, since
    /// a shader that can `discard` keeps the GPU from skipping what's hidden
    /// before shading it. (These, if they can't be made.)
    pub(crate) fn of(self: &Arc<Self>, look: Look) -> &Arc<Self> {
        let slot = match look {
            Look::Plain => return self,
            Look::Fading => &self.looks[0],
            Look::Tinted => &self.looks[1],
        };
        let other = slot.get_or_init(|| {
            let shader = ShaderBackend { fading: self.shader.fades, tinted: look == Look::Tinted, ..self.shader.clone() };
            let main = crate::shader::pipeline(&self.context, &shader, self.blend, self.double_sided, Variant::Main, 1)
                .inspect_err(|e| log::error!("render: {e}"))
                .ok()?;
            Some(Arc::new(Self::new(main, self.context.clone(), shader, self.blend, self.double_sided)))
        });
        other.as_ref().unwrap_or(self)
    }

    /// Drawn by the transparent pass, not the colour pass. (The sky and
    /// effects ignore their material's blend: they cover everything.)
    pub(crate) fn blended(&self) -> bool {
        self.blend != BlendMode::Opaque && !self.fullscreen()
    }

    /// A sky's or an effect's: they cover the picture.
    pub(crate) fn fullscreen(&self) -> bool {
        self.shader.kind.fullscreen()
    }

    /// A wireframe view draws it as edges: a mesh's, the ground's (its
    /// patches). Quads (sprites, text, particles) and what covers the picture
    /// (the sky, effects) are drawn there as anywhere.
    pub(crate) fn wired(&self) -> bool {
        // Every kind named: a new one is decided here.
        use okami_asset::ShaderKind as Kind;
        match self.shader.kind {
            Kind::Mesh | Kind::Skinned | Kind::Terrain => true,
            Kind::Sprite | Kind::Text | Kind::Sky | Kind::Post => false,
        }
    }

    /// The pipeline drawing as `variant`, if the shader has it
    /// ([`Variant::Wire`]: the main one's of what isn't [`wired`](Self::wired)),
    /// into an image with `samples` samples a pixel: 1, or, for the picture's
    /// variants (main, wire), one of [`MSAA_SAMPLES`](crate::MSAA_SAMPLES).
    pub(crate) fn get(&self, variant: Variant, samples: u32) -> Option<&wgpu::RenderPipeline> {
        let slot = match variant {
            Variant::Main if samples == 1 => return Some(&self.main),
            Variant::Main => self.picture[0].get(samples),
            Variant::Coverage => &self.variants[0],
            Variant::Id => &self.variants[1],
            Variant::Shadow => &self.variants[2],
            Variant::Wire if !self.wired() => return self.get(Variant::Main, samples),
            Variant::Wire => self.picture[1].get(samples),
        };
        if !matches!(variant, Variant::Main | Variant::Wire) && !self.shader.variants {
            return None;
        }
        slot
            .get_or_init(|| {
                crate::shader::pipeline(&self.context, &self.shader, self.blend, self.double_sided, variant, samples)
                    .inspect_err(|e| log::error!("render: {e}"))
                    .ok()
            })
            .as_ref()
    }
}

/// The field `name` goes to in `names` (parameter → field), or `name`.
pub(crate) fn field(names: &[(ParamName, ParamName)], name: ParamName) -> ParamName {
    names.iter().find(|(n, _)| *n == name).map_or(name, |(_, f)| *f)
}

impl MaterialBackend {
    /// Its parameters by name: a graph material's names (for its slots),
    /// then the fields no name stands for. What
    /// [`MaterialValues::set`](crate::MaterialValues::set) and
    /// [`InstanceValues::set`](crate::InstanceValues::set) can set.
    pub fn params(&self) -> Vec<ParamInfo> {
        let mut out = Vec::new();
        for layout in [&self.layout, &self.instance_layout] {
            for info in layout.infos() {
                match self.parameters.iter().find(|(_, field)| *field == info.name) {
                    Some((name, _)) => out.push(ParamInfo { name: name.clone(), kind: info.kind }),
                    None => out.push(info.clone()),
                }
            }
        }
        out
    }
}

impl Component for TextureBackend {}
impl Component for FontBackend {}
impl Component for ShaderBackend {}
impl Component for MeshBackend {}
impl Component for HeightmapBackend {}
impl Component for SkeletonBackend {}
impl Component for MaterialBackend {}

/// Every backend: what GpuUploader's delta carries.
pub type Backends =
    (TextureBackend, FontBackend, ShaderBackend, MeshBackend, SkeletonBackend, MaterialBackend, ParticleBackend, HeightmapBackend);

/// Backends made and dropped this frame, by asset key: from GpuUploader to
/// database load (applied before the scene's delta's queries are refreshed).
pub type BackendDelta = DatabaseDelta<Backends>;
