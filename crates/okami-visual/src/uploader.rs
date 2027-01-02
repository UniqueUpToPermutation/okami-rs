//! [`GpuUploader`]: from assets to backends (render-blocks.md §2).

use crate::terrain::LayerArrays;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Arc,
};

use okami_asset::{
    Asset, AssetKey, BlendMode, Contents, Font, Heightmap, HeightmapData, Loaded, Material, MaterialData, Mesh, MeshGeometry, ParticleSystem, Release, Shader,
    Skeleton as SkeletonAsset, Texture, TextureDimension, TextureFormat, mesh::SkinnedVertex,
};
use okami_block::{Block, In, Inbox, Io, Out, Ports, Waited};
use wgpu::util::DeviceExt;

use crate::{
    RenderContext, Variant,
    backend::{
        BackendDelta, FontBackend, HeightmapBackend, MaterialBackend, MeshBackend, Pipelines, ShaderBackend, SkeletonBackend,
        TextureBackend,
    },
    context::MAX_TEXTURES,
    params::{ParamLayout, ParamName, ParamValue},
    particles::{ParticleBackend, particle_backend},
    shader,
    skinned_mesh::Skeleton,
    runtime::NAMED_MESHES,
    target::CONTEXT,
    text::FontLayout,
};

/// Moves assets onto the graphics card: when content has loaded a mesh,
/// texture, font, shader or material, this makes the GPU's copy of it (a
/// *backend*) that the passes draw with, and frees it once nothing uses it.
///
/// Turns loaded assets into backends and released ones into nothing, in
/// the render workstream's Begin phase. Listens (by tag) to content's
/// `Loaded<T>` and `Release<T>` for textures, fonts, shaders, meshes,
/// skeletons, materials, particle systems and heightmaps; writes what changed to its `delta` (unlinked:
/// database load applies it to the render world's asset section, before the
/// passes read it).
///
/// - **Failed loads** are never retried: a texture gets the shared
///   magenta/black checker (assets.md A14); anything else gets no backend,
///   and its draws are skipped. Logged either way.
/// - **Materials** are built once their shader and every texture have
///   backends (they may load in any order), and rebuilt when one of those
///   is replaced (a shader loaded again: hot reload).
/// - **A shader that doesn't compile** (a particle system's too) is logged; if it replaced one, the
///   previous backend stays.
/// - **Before the GPU is open** (no context yet) mail waits in the inboxes
///   (they never drop anything).
/// - **Meshes on their way:** a mesh made in code (a CSG object's, made
///   again on every edit) is loaded at once, but its data comes through
///   content, often after the delta naming it; drawn then, the delta would
///   take the old entities away while the new have nothing to draw: a
///   frame of nothing, a flicker. So it waits (at most [`MESH_WAIT`]) for
///   the meshes this step's deltas name ([`NAMED_MESHES`]) that it hasn't
///   had. (It waits on its own inbox: an inbox gives a step only what had
///   come when the step began, or while it waited on it.)
#[derive(Ports, Default)]
pub struct GpuUploader {
    #[input(requests = CONTEXT)]
    pub context: In<Option<RenderContext>>,
    /// The loaded meshes this step's deltas name (from `AwaitDeltas`).
    #[input(requests = NAMED_MESHES)]
    pub named_meshes: In<Vec<AssetKey>>,
    #[inbox(capacity = 64, requests = Texture::LOADED)]
    pub textures: Inbox<Loaded<Texture>>,
    #[inbox(capacity = 64, requests = Texture::RELEASE)]
    pub texture_releases: Inbox<Release<Texture>>,
    #[inbox(capacity = 64, requests = Font::LOADED)]
    pub fonts: Inbox<Loaded<Font>>,
    #[inbox(capacity = 64, requests = Font::RELEASE)]
    pub font_releases: Inbox<Release<Font>>,
    #[inbox(capacity = 64, requests = Shader::LOADED)]
    pub shaders: Inbox<Loaded<Shader>>,
    #[inbox(capacity = 64, requests = Shader::RELEASE)]
    pub shader_releases: Inbox<Release<Shader>>,
    #[inbox(capacity = 64, requests = Mesh::LOADED)]
    pub meshes: Inbox<Loaded<Mesh>>,
    #[inbox(capacity = 64, requests = Mesh::RELEASE)]
    pub mesh_releases: Inbox<Release<Mesh>>,
    #[inbox(capacity = 64, requests = SkeletonAsset::LOADED)]
    pub skeletons: Inbox<Loaded<SkeletonAsset>>,
    #[inbox(capacity = 64, requests = SkeletonAsset::RELEASE)]
    pub skeleton_releases: Inbox<Release<SkeletonAsset>>,
    #[inbox(capacity = 64, requests = Material::LOADED)]
    pub materials: Inbox<Loaded<Material>>,
    #[inbox(capacity = 64, requests = Material::RELEASE)]
    pub material_releases: Inbox<Release<Material>>,
    #[inbox(capacity = 64, requests = ParticleSystem::LOADED)]
    pub particles: Inbox<Loaded<ParticleSystem>>,
    #[inbox(capacity = 64, requests = ParticleSystem::RELEASE)]
    pub particle_releases: Inbox<Release<ParticleSystem>>,
    #[inbox(capacity = 64, requests = Heightmap::LOADED)]
    pub heightmaps: Inbox<Loaded<Heightmap>>,
    #[inbox(capacity = 64, requests = Heightmap::RELEASE)]
    pub heightmap_releases: Inbox<Release<Heightmap>>,
    /// This step's changes. Unlinked: database load applies (and empties) it.
    #[output]
    pub delta: Out<BackendDelta>,
    /// What materials are built from, kept across rebuilds (the backends
    /// themselves live in the world).
    #[state]
    known: Known,
}

/// What GpuUploader remembers between steps: the backends materials are
/// built from, and every live material's data.
#[derive(Default)]
struct Known {
    textures: HashMap<AssetKey, TextureBackend>,
    shaders: HashMap<AssetKey, ShaderBackend>,
    materials: HashMap<AssetKey, Arc<MaterialData>>,
    /// Materials with a backend.
    built: HashSet<AssetKey>,
    /// Materials that couldn't be built (tried again only if a dependency
    /// changes).
    broken: HashSet<AssetKey>,
    /// By shader, blend and culling (with their variants, made when asked
    /// for: shared by every material drawn the same way).
    pipelines: HashMap<(AssetKey, BlendMode, bool), Arc<Pipelines>>,
    /// Meshes that came (made, or failed), not released since.
    meshes: HashSet<AssetKey>,
}

/// The longest a step waits for the meshes its deltas name. They exist
/// already (made in code, loaded): only their mail is on its way, a few
/// milliseconds on its own, so this is reached only on a machine so busy a
/// slow frame is better than a frame with a hole in it. (It was 100 ms:
/// CI's small macOS runners, every test an engine of its own beside the
/// others, took longer, and the CSG floor blinked out for a frame.)
pub const MESH_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

#[okami_block::block]
impl Block for GpuUploader {
    fn process(&mut self, io: &Io) {
        let Some(ctx) = io.read(self.context).clone() else { return };
        let mut delta = io.write(self.delta);
        let known = &mut self.known;
        // Dependencies that appeared or changed this step: their materials
        // are (re)built below.
        let mut changed = HashSet::new();

        for loaded in io.receive(self.textures) {
            let backend = texture_backend(&ctx, &loaded);
            known.textures.insert(loaded.key, backend.clone());
            delta.set_asset(loaded.key, backend);
            changed.insert(loaded.key);
        }
        for release in io.receive(self.texture_releases) {
            known.textures.remove(&release.key);
            delta.remove_asset::<TextureBackend>(release.key);
        }

        for loaded in io.receive(self.fonts) {
            match &loaded.result {
                Ok(contents) => match font_backend(&ctx, contents) {
                    Ok(backend) => {
                        delta.set_asset(loaded.key, backend);
                    }
                    Err(err) => log::error!("render: font {}: {err}", loaded.path),
                },
                Err(err) => log::error!("render: font {} failed to load: {err}", loaded.path),
            }
        }
        for release in io.receive(self.font_releases) {
            delta.remove_asset::<FontBackend>(release.key);
        }

        for loaded in io.receive(self.shaders) {
            let contents = match &loaded.result {
                Ok(contents) => contents,
                Err(err) => {
                    log::error!("render: shader {} failed to load: {err}", loaded.path);
                    continue;
                }
            };
            match shader::build_shader(&ctx, contents.front.kind, &loaded.path, &contents.data.source) {
                Ok(backend) => {
                    known.pipelines.retain(|(shader, ..), _| *shader != loaded.key);
                    known.shaders.insert(loaded.key, backend.clone());
                    delta.set_asset(loaded.key, backend);
                    changed.insert(loaded.key);
                }
                Err(err) if known.shaders.contains_key(&loaded.key) => {
                    log::error!("render: {err}\n(keeping the previous version)");
                }
                Err(err) => log::error!("render: {err}"),
            }
        }
        for release in io.receive(self.shader_releases) {
            known.shaders.remove(&release.key);
            known.pipelines.retain(|(shader, ..), _| *shader != release.key);
            delta.remove_asset::<ShaderBackend>(release.key);
        }

        // The meshes, and those this step draws still on their way waited for.
        let deadline = okami_core::Instant::now() + MESH_WAIT;
        loop {
            for loaded in io.receive(self.meshes) {
                known.meshes.insert(loaded.key);
                match &loaded.result {
                    Ok(contents) => match mesh_backend(&ctx, &contents.data, &contents.front) {
                        Ok(backend) => {
                            delta.set_asset(loaded.key, backend);
                        }
                        Err(err) => log::error!("render: mesh {}: {err}", loaded.path),
                    },
                    Err(err) => log::error!("render: mesh {} failed to load: {err}", loaded.path),
                }
            }
            let named = io.read(self.named_meshes);
            if named.iter().all(|key| known.meshes.contains(key)) {
                break;
            }
            let left = deadline.saturating_duration_since(okami_core::Instant::now());
            if left.is_zero() || io.wait(self.meshes, Some(left)) != Waited::Ready {
                break; // drawn without them (as before)
            }
        }
        for release in io.receive(self.mesh_releases) {
            known.meshes.remove(&release.key);
            delta.remove_asset::<MeshBackend>(release.key);
        }

        for loaded in io.receive(self.skeletons) {
            match &loaded.result {
                Ok(contents) => match Skeleton::new(&contents.front) {
                    Ok(skeleton) => {
                        delta.set_asset(loaded.key, SkeletonBackend { skeleton: Arc::new(skeleton) });
                    }
                    Err(err) => log::error!("render: skeleton {}: {err}", loaded.path),
                },
                Err(err) => log::error!("render: skeleton {} failed to load: {err}", loaded.path),
            }
        }
        for release in io.receive(self.skeleton_releases) {
            delta.remove_asset::<SkeletonBackend>(release.key);
        }

        for loaded in io.receive(self.materials) {
            match &loaded.result {
                // The data only: the front end holds its shader and
                // textures, and must not be kept here.
                Ok(contents) => {
                    known.materials.insert(loaded.key, contents.data.clone());
                    known.built.remove(&loaded.key);
                    known.broken.remove(&loaded.key);
                }
                Err(err) => log::error!("render: material {} failed to load: {err}", loaded.path),
            }
        }
        for release in io.receive(self.material_releases) {
            known.materials.remove(&release.key);
            known.built.remove(&release.key);
            known.broken.remove(&release.key);
            delta.remove_asset::<MaterialBackend>(release.key);
        }

        // An effect's compute shader. (Its material is looked up when it's
        // drawn: it may come later.)
        for loaded in io.receive(self.particles) {
            match &loaded.result {
                Ok(contents) => match particle_backend(&ctx, &loaded.path, &contents.data) {
                    Ok(backend) => {
                        delta.set_asset(loaded.key, backend);
                    }
                    Err(err) => log::error!("render: {err}"),
                },
                Err(err) => log::error!("render: particles {} failed to load: {err}", loaded.path),
            }
        }
        for release in io.receive(self.particle_releases) {
            delta.remove_asset::<ParticleBackend>(release.key);
        }

        for loaded in io.receive(self.heightmaps) {
            match &loaded.result {
                Ok(contents) => match heightmap_backend(&ctx, contents) {
                    Ok(backend) => {
                        delta.set_asset(loaded.key, backend);
                    }
                    Err(err) => log::error!("render: heightmap {}: {err}", loaded.path),
                },
                Err(err) => log::error!("render: heightmap {} failed to load: {err}", loaded.path),
            }
        }
        for release in io.receive(self.heightmap_releases) {
            delta.remove_asset::<HeightmapBackend>(release.key);
        }

        // Materials to (re)build: new ones, and those whose shader or a
        // texture changed.
        let todo: Vec<AssetKey> = known
            .materials
            .iter()
            .filter(|(key, data)| {
                let depends = changed.contains(&data.shader) || textures(data).any(|t| changed.contains(&t));
                depends || (!known.built.contains(key) && !known.broken.contains(key))
            })
            .map(|(key, _)| *key)
            .collect();
        for key in todo {
            let data = known.materials[&key].clone();
            let Some(shader) = known.shaders.get(&data.shader).cloned() else { continue }; // not yet
            if textures(&data).any(|t| !known.textures.contains_key(&t)) {
                continue; // not yet
            }
            match material_backend(&ctx, known, &data, &shader) {
                Ok(backend) => {
                    known.built.insert(key);
                    known.broken.remove(&key);
                    delta.set_asset(key, backend);
                }
                Err(err) => {
                    log::error!("render: material {key:?}: {err}");
                    known.built.remove(&key);
                    known.broken.insert(key);
                    delta.remove_asset::<MaterialBackend>(key);
                }
            }
        }
    }
}

// ---- making backends ---------------------------------------------------------------

/// A texture's backend: uploaded with every mip, or, if it failed or can't
/// be uploaded, the checker.
fn texture_backend(ctx: &RenderContext, loaded: &Loaded<Texture>) -> TextureBackend {
    let upload = loaded.result.as_ref().map_err(|err| err.to_string()).and_then(|contents| upload_texture(ctx, contents));
    match upload {
        Ok(view) => TextureBackend { view, failed: false },
        Err(err) => {
            log::error!("render: texture {}: {err} (drawn as a magenta/black checker)", loaded.path);
            TextureBackend { view: ctx.checker.clone(), failed: true }
        }
    }
}

fn upload_texture(ctx: &RenderContext, contents: &Contents<Texture>) -> Result<wgpu::TextureView, String> {
    let (texture, data) = (&*contents.front, &*contents.data);
    data.check(texture)?;
    if texture.dimension != TextureDimension::D2 {
        return Err("only 2D textures can be drawn (for now)".into());
    }
    let format = match texture.format {
        TextureFormat::Rgba8Unorm => wgpu::TextureFormat::Rgba8Unorm,
        TextureFormat::Rgba8UnormSrgb => wgpu::TextureFormat::Rgba8UnormSrgb,
    };
    let gpu = ctx.gpu();
    // Level after level, rows tightly packed: what `TextureData` holds.
    let bytes: Vec<u8> = data.levels.concat();
    let gpu_texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: texture.width, height: texture.height, depth_or_array_layers: 1 },
            mip_level_count: texture.mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            // (Copied into a terrain's layers.)
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &bytes,
    );
    Ok(gpu_texture.create_view(&Default::default()))
}

fn heightmap_backend(ctx: &RenderContext, contents: &Contents<Heightmap>) -> Result<HeightmapBackend, String> {
    let (map, data): (&Heightmap, &HeightmapData) = (&contents.front, &contents.data);
    let gpu = ctx.gpu();
    let upload = |label, (width, height): (u32, u32), mips: usize, format, bytes: &[u8]| {
        let most = gpu.device.limits().max_texture_dimension_2d;
        if width.max(height) > most {
            return Err(format!("{width} × {height} texels, this GPU takes {most} a side"));
        }
        let texture = gpu.device.create_texture_with_data(
            &gpu.queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                mip_level_count: mips as u32,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytes,
        );
        Ok(texture)
    };
    let finest = data.levels.first().ok_or("no heights")?;
    let texels: Vec<u16> = data.levels.iter().flat_map(|level| &level.texels).copied().collect();
    let heights =
        upload("heights", (finest.width, finest.height), data.levels.len(), wgpu::TextureFormat::R16Uint, bytemuck::cast_slice(&texels))?;
    let samples = map.heights().size();
    let steep = data.slopes.concat();
    let slopes =
        upload("slopes", (samples.x, samples.y), data.slopes.len(), wgpu::TextureFormat::Rg16Float, bytemuck::cast_slice(&steep))?;
    let views = [&heights, &slopes].map(|texture| texture.create_view(&Default::default()));
    Ok(HeightmapBackend { heights, slopes, views, now: map.heights().clone(), pyramid: data.pyramid.clone() })
}

fn font_backend(ctx: &RenderContext, contents: &Contents<Font>) -> Result<FontBackend, String> {
    let (font, data) = (&*contents.front, &*contents.data);
    font.check(data)?;
    let size = (font.width, font.height);
    let bind_group = font_bind_group(ctx, size, wgpu::TextureFormat::Rgba8Unorm, &data.pixels, font.px_range);
    Ok(FontBackend { layout: Arc::new(FontLayout::new(font.glyphs.clone(), font.line_height)), bind_group })
}

/// A font's atlas on the GPU, bound with its distance range
/// (`RenderContext::font_layout`). `pixels` are distances, not colours: a
/// `format` without sRGB conversion.
pub(crate) fn font_bind_group(
    ctx: &RenderContext,
    (width, height): (u32, u32),
    format: wgpu::TextureFormat,
    pixels: &[u8],
    px_range: f32,
) -> wgpu::BindGroup {
    let gpu = ctx.gpu();
    let texture = gpu.device.create_texture_with_data(
        &gpu.queue,
        &wgpu::TextureDescriptor {
            label: Some("font atlas"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        pixels,
    );
    let view = texture.create_view(&Default::default());
    let info = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("font info"),
        contents: bytemuck::cast_slice(&[px_range, 0.0, 0.0, 0.0]),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("font"),
        layout: &ctx.font_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&ctx.font_sampler) },
            wgpu::BindGroupEntry { binding: 2, resource: info.as_entire_binding() },
        ],
    })
}

fn mesh_backend(ctx: &RenderContext, geometry: &MeshGeometry, mesh: &Mesh) -> Result<MeshBackend, String> {
    geometry.check()?;
    let (vertices, indices, skinned): (&[u8], &[u32], bool) = match geometry {
        MeshGeometry::Static(m) => (bytemuck::cast_slice(&m.vertices), &m.indices, false),
        MeshGeometry::Skinned(m) => (bytemuck::cast_slice(&m.vertices), &m.indices, true),
    };
    let device = &ctx.gpu().device;
    let buffer = |label, contents, usage| {
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some(label), contents, usage })
    };
    // Every level's indices, one after another ([`Mesh::levels`]).
    let all: Vec<u32>;
    let index_data = match geometry.coarser() {
        [] => indices,
        coarser => {
            all = indices.iter().chain(coarser.iter().flat_map(|l| &l.indices)).copied().collect();
            &all
        }
    };
    Ok(MeshBackend {
        vertex_buffer: buffer("mesh vertices", vertices, wgpu::BufferUsages::VERTEX),
        index_buffer: buffer("mesh indices", bytemuck::cast_slice(index_data), wgpu::BufferUsages::INDEX),
        index_count: indices.len() as u32,
        levels: mesh.levels.clone(),
        skinned,
        bounds: okami_geometry::Aabb::new(mesh.min, mesh.max),
        held: match geometry {
            MeshGeometry::Static(_) => Arc::default(),
            MeshGeometry::Skinned(m) => held(&m.vertices),
        },
    })
}

/// Each joint that holds any vertex, and the box round those it holds.
fn held(vertices: &[SkinnedVertex]) -> Arc<[(u16, okami_geometry::Aabb)]> {
    let mut boxes: BTreeMap<u16, okami_geometry::Aabb> = BTreeMap::new();
    for v in vertices {
        let at = v.position.into();
        for (joint, _) in v.joints.into_iter().zip(v.weights).filter(|&(_, weight)| weight > 0.0) {
            let round = boxes.entry(joint).or_insert(okami_geometry::Aabb::EMPTY);
            *round = round.union(okami_geometry::Aabb::new(at, at));
        }
    }
    boxes.into_iter().collect()
}

/// Every texture a material is built from, its layers' too.
fn textures(data: &MaterialData) -> impl Iterator<Item = AssetKey> + '_ {
    data.textures.iter().take(MAX_TEXTURES).chain(data.layers.iter().flat_map(|l| &l.textures)).flatten().copied()
}

/// Uniform buffers are sized in multiples of 16 bytes.
fn uniform_size(layout: &ParamLayout) -> usize {
    (layout.size as usize).next_multiple_of(16).max(16)
}

fn material_backend(
    ctx: &RenderContext,
    known: &mut Known,
    data: &MaterialData,
    shader: &ShaderBackend,
) -> Result<MaterialBackend, crate::RenderError> {
    let pipelines = match known.pipelines.get(&(data.shader, data.blend, data.double_sided)) {
        Some(pipelines) => pipelines.clone(),
        None => {
            let main = shader::pipeline(ctx, shader, data.blend, data.double_sided, Variant::Main, 1)?;
            let pipelines = Arc::new(Pipelines::new(main, ctx.clone(), shader.clone(), data.blend, data.double_sided));
            known.pipelines.insert((data.shader, data.blend, data.double_sided), pipelines.clone());
            pipelines
        }
    };
    if data.textures.len() > MAX_TEXTURES {
        log::warn!("render: a material takes at most {MAX_TEXTURES} textures; the rest are ignored");
    }
    let mut views: [wgpu::TextureView; MAX_TEXTURES] = std::array::from_fn(|_| ctx.white.clone());
    // A slot without a texture stays white.
    for (slot, key) in views.iter_mut().zip(&data.textures) {
        if let Some(key) = key {
            *slot = known.textures[key].view.clone();
        }
    }

    // Parameter names → the shared shader's fields (a graph material's).
    let names: Vec<(ParamName, ParamName)> =
        data.parameters.iter().map(|(name, field)| (ParamName::intern(name), ParamName::intern(field))).collect();

    // Defaults that name no field of the shader's struct, or with another
    // type, are left out (and said so).
    let defaults = |layout: &ParamLayout, values: &[(String, okami_asset::ParamValue)], bytes: &mut Vec<u8>, what| {
        for (name, value) in values {
            let value = ParamValue::from(*value);
            let param = crate::backend::field(&names, ParamName::intern(name));
            match layout.kind_of(param) {
                Some(kind) if kind == value.kind => layout.write(bytes, param, &value),
                Some(kind) => log::warn!("render: material default `{name}` is {:?}, the shader's is {kind:?}", value.kind),
                None => log::warn!("render: material default `{name}`: the shader's `struct {what}` has no such field"),
            }
        }
    };
    let layout = shader.material_layout.clone();
    let mut default_bytes = vec![0; uniform_size(&layout)];
    defaults(&layout, &data.defaults, &mut default_bytes, "Material");
    let mut instance_default_bytes = vec![0; shader.instance_layout.size as usize];
    defaults(&shader.instance_layout, &data.instance_defaults, &mut instance_default_bytes, "Instance");

    let device = &ctx.gpu().device;
    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("material params"),
        contents: &default_bytes,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let sampler = |i: usize| wgpu::BindingResource::Sampler(ctx.sampler(data.filters.get(i).copied().unwrap_or_default()));
    let view = |i: usize| wgpu::BindingResource::TextureView(&views[i]);
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("material"),
        layout: &ctx.material_layout,
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 1, resource: sampler(0) },
            wgpu::BindGroupEntry { binding: 2, resource: view(0) },
            wgpu::BindGroupEntry { binding: 3, resource: view(1) },
            wgpu::BindGroupEntry { binding: 4, resource: view(2) },
            wgpu::BindGroupEntry { binding: 5, resource: view(3) },
            wgpu::BindGroupEntry { binding: 6, resource: sampler(1) },
            wgpu::BindGroupEntry { binding: 7, resource: sampler(2) },
            wgpu::BindGroupEntry { binding: 8, resource: sampler(3) },
        ],
    });
    let layers = match data.layers.is_empty() {
        true => ctx.no_layers.clone(),
        false => Arc::new(LayerArrays::new(ctx.gpu(), &data.layers, |key| known.textures.get(&key).cloned())),
    };
    Ok(MaterialBackend {
        layers,
        kind: shader.kind,
        shader: data.shader,
        blend: data.blend,
        pipelines,
        bind_group,
        buffer,
        layout,
        instance_layout: shader.instance_layout.clone(),
        default_bytes: Arc::new(default_bytes),
        instance_default_bytes: Arc::new(instance_default_bytes),
        names: Arc::new(names),
        parameters: Arc::new(data.parameters.clone()),
        at_once: Arc::new(data.at_once.iter().map(|field| ParamName::intern(field)).collect()),
        discards: shader.discards,
        reads_time: shader.reads_time,
    })
}
