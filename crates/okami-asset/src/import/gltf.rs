//! glTF scenes (`.glb`; a `.gltf` with its buffers and images embedded):
//! imported, not edited. A file compiles like a generator file, into
//! shared outputs and a redirect naming them:
//!
//! | Loaded as | Is |
//! |---|---|
//! | `models/chess.glb` (a [`Scene`](crate) of okami-ecs) | its default scene: an entity per node (`Transform`; `MeshDraw` for a mesh, a child per primitive when it has several), parented as the nodes are |
//! | `models/chess.glb#mesh.<m>.<p>` | mesh `m`'s primitive `p` (triangles; tangents made when the file has none) |
//! | `models/person.glb#mesh.<m>.<p>` of a mesh with a skin | the same, held by its skeleton's joints (drawn by a `SkinnedDraw`) |
//! | `models/person.glb#skin.<i>` | skin `i`'s [`Skeleton`](crate::Skeleton), its joints named as the nodes are |
//! | `models/person.glb#anim.<name>` | the animation of that name, a [`PoseClip`](crate::PoseClip) |
//! | `models/chess.glb#material.<i>` | material `i`: the engine's glTF material ([`GLTF_MATERIAL`](super::engine::GLTF_MATERIAL), Cook-Torrance) with its maps and factors |
//!
//! Its images become textures (`@textures/<key>.ktx2`), base colour sRGB,
//! the others linear, scaled down to [`GltfParams::max_texture_size`]
//! (uncompressed, a 2048² texture is 22 MB: a model's dozens add up).
//!
//! A material that skinned meshes wear is made once more for them,
//! `material.<i>.skinned` (a shader is for one kind of vertices).
//!
//! In the scene, a mesh with a skin is an entity at the top: where it is,
//! its joints say, not its node (glTF's rule). The joints aren't entities,
//! but for those a mesh without a skin hangs from (it stays where the rest
//! pose has it). The file's skins share one list of joints, so one
//! `Pose` on an entity above them moves everything a character wears.
//!
//! What isn't drawn yet: shape keys (morph targets), cameras and lights,
//! points and lines, the glass extensions (`KHR_materials_transmission`:
//! drawn opaque), emissive maps (a material binds four textures; its
//! emissive colour is kept).
//!
//! Placed in a scene by a `PrefabInstance` (`scene = "models/chess.glb"`), whose
//! entities are made from it: the editor shows them and can't change
//! them, there's no text of theirs to edit.

mod skin;

use std::collections::{HashMap, HashSet};

use glam::{Quat, Vec2, Vec3, Vec4};
use gltf::{Gltf, buffer, image, mesh::Mode};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::{
    CompileContext, ContentError, Importer, LoadContext,
    clip::{CLIPS, write_clip},
    generator::{MESHES, share_material},
    material::{ContextFunctions, compile_parsed},
    mesh::write_mesh,
    redirect_parts,
    skeleton::write_skeleton,
    texture::{TEXTURES, TextureImporter, TextureParams},
};
use okami_block::Tag;

use crate::{
    Asset, BlendMode, Loaded, LoadRequest, Release, ShaderKind,
    graph::{self, Constant, Domain, GeneratorFile, Library, MaterialGraph, ParamDefault, Split},
    mesh::{MeshData, MeshGeometry, Vertex},
};

/// glTF scenes: see the [module docs](self).
pub struct GltfImporter;

/// A glTF file's settings (`<file>.toml`, or `gltf.toml` for a folder).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct GltfParams {
    /// Its images scaled down, keeping the aspect ratio, so neither side
    /// exceeds this. 0: as they are.
    pub max_texture_size: u32,
    /// Its textures' mip chains (smaller copies for when they're drawn small).
    pub mips: bool,
    /// Its meshes get levels of detail (simpler versions, drawn far away).
    pub levels: bool,
}

impl Default for GltfParams {
    fn default() -> Self {
        Self { max_texture_size: 1024, mips: true, levels: true }
    }
}

/// A glTF file, loaded as itself: its parts (`mesh.0.0`, `material.3`)
/// and the shared files they are. What's drawn is loaded from it by part,
/// and its scene as the file itself (a `Scene`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Model {
    pub parts: Vec<(String, String)>,
}

impl Asset for Model {
    type Data = ();
    const KIND: &'static str = "gltf";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::gltf::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::gltf::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::gltf::release");
}

/// The shared folder of the scenes glTF files make.
pub const SCENES: &str = "@scenes";

/// The shared folder of glTF files' skeletons.
pub const SKELETONS: &str = "@skeletons";

/// Whether `file` is one of this importer's (loaded through its redirect).
pub fn takes(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    GltfImporter::EXTENSIONS.iter().any(|ext| lower.ends_with(&format!(".{ext}")))
}

impl Importer for GltfImporter {
    type Params = GltfParams;
    type Asset = Model;

    const KIND: &'static str = "gltf";
    const CONFIG: &'static str = "gltf.toml";
    const EXTENSIONS: &'static [&'static str] = &["glb", "gltf"];
    const OUTPUT: &'static str = "model";
    /// 2: levels of detail; 3: `okami_fade`, `okami_tint`; 4: skins and animations. The shaders' own besides.
    const VERSION: u32 = 4 * 1000 + crate::graph::SHADER_VERSION;
    /// Its compiled file is the redirect: loading it lists its parts.
    const REDIRECTS: bool = false;

    fn compile(source: &[u8], params: &GltfParams) -> Result<Vec<u8>, ContentError> {
        Self::compile_in(source, params, &CompileContext::detached())
    }

    fn compile_in(source: &[u8], params: &GltfParams, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
        let file = Gltf::from_slice(source).map_err(|err| invalid(format!("not a glTF file: {err}")))?;
        let buffers = buffers(&file)?;
        let mut parts = Vec::new();
        let names = skin::node_names(&file);
        let skins = skin::Skins::read(&file, &buffers, &names).map_err(invalid)?;
        // The meshes worn with a skin, and (the first) which.
        let mut worn: HashMap<usize, gltf::Skin<'_>> = HashMap::new();
        for node in file.nodes() {
            if let (Some(mesh), Some(skin)) = (node.mesh(), node.skin()) {
                worn.entry(mesh.index()).or_insert(skin);
            }
        }

        // Meshes: a part per primitive, made (levels and all) in parallel.
        let mut drawn: HashMap<usize, Vec<(String, Option<usize>)>> = HashMap::new();
        let primitives: Vec<_> = file
            .meshes()
            .flat_map(|mesh| mesh.primitives().map(move |primitive| (mesh.index(), primitive)).collect::<Vec<_>>())
            .filter(|(_, primitive)| primitive.mode() == Mode::Triangles)
            .collect();
        let meshes: Vec<Result<Vec<u8>, String>> = primitives
            .par_iter()
            .map(|(mesh, primitive)| {
                let geometry = read_primitive(primitive, &buffers)?;
                let geometry = match worn.get(mesh) {
                    Some(skin) => MeshGeometry::Skinned(skins.skin(geometry, primitive, skin, &buffers)?),
                    None => MeshGeometry::Static(geometry),
                };
                Ok(write_mesh(&if params.levels { geometry.with_levels() } else { geometry }))
            })
            .collect();
        for ((mesh, primitive), bytes) in primitives.iter().zip(meshes) {
            let part = format!("mesh.{mesh}.{}", primitive.index());
            let bytes = bytes.map_err(|err| invalid(format!("`#{part}`: {err}")))?;
            let path = format!("{MESHES}/{:016x}.mesh", graph::fnv1a(&bytes));
            cx.share(&path, bytes)?;
            drawn.entry(*mesh).or_default().push((part.clone(), primitive.material().index()));
            parts.push((part, path));
        }

        // Skeletons, and the clips that move them.
        for (i, skeleton) in skins.skeletons.iter().enumerate() {
            let text = write_skeleton(skeleton)?;
            let path = format!("{SKELETONS}/{:016x}.skeleton", graph::fnv1a(text.as_bytes()));
            cx.share(&path, text.into_bytes())?;
            parts.push((format!("skin.{i}"), path));
        }
        for (name, clip) in skin::clips(&file, &buffers, &names).map_err(invalid)? {
            let bytes = write_clip(&clip);
            let path = format!("{CLIPS}/{:016x}.clip", graph::fnv1a(&bytes));
            cx.share(&path, bytes)?;
            parts.push((format!("anim.{name}"), path));
        }

        // Textures, made in parallel (each image once per colour space).
        let images = images(&file, &buffers)?;
        let mut wanted: Vec<(usize, bool)> = Vec::new();
        for material in file.materials() {
            let pbr = material.pbr_metallic_roughness();
            let mut want = |texture: Option<gltf::Texture<'_>>, srgb| {
                if let Some(t) = texture
                    && !wanted.contains(&(t.source().index(), srgb))
                {
                    wanted.push((t.source().index(), srgb));
                }
            };
            want(pbr.base_color_texture().map(|t| t.texture()), true);
            want(pbr.metallic_roughness_texture().map(|t| t.texture()), false);
            want(material.normal_texture().map(|t| t.texture()), false);
            want(material.occlusion_texture().map(|t| t.texture()), false);
        }
        let texture_params = |srgb| TextureParams { mips: params.mips, srgb, max_size: params.max_texture_size };
        let made: Vec<Result<(TextureUse, Vec<u8>), ContentError>> = wanted
            .par_iter()
            .map(|&(image, srgb)| {
                let bytes = images.get(image).ok_or_else(|| invalid(format!("no image {image}")))?;
                let ktx = TextureImporter::compile(bytes, &texture_params(srgb))
                    .map_err(|err| invalid(format!("image {image}: {err}")))?;
                Ok(((image, srgb), ktx))
            })
            .collect();
        let mut textures: HashMap<TextureUse, String> = HashMap::new();
        for made in made {
            let (key, ktx) = made?;
            let name = format!("{:016x}", graph::fnv1a(&ktx));
            cx.share(&format!("{TEXTURES}/{name}.ktx2"), ktx)?;
            textures.insert(key, format!("{TEXTURES}/{name}"));
        }

        // Materials: the engine's glTF material, filled in.
        let pbr = engine_material(cx)?;
        let mut make = |part: String, material: &gltf::Material<'_>, kind: ShaderKind| -> Result<(), ContentError> {
            let mut graph = fill(&pbr, material, &textures);
            graph.domain = Domain::Shader(kind);
            let mut compiled = compile_parsed(&graph, cx).map_err(|err| invalid(format!("`#{part}`: {err}")))?;
            compiled.double_sided = material.double_sided();
            if material.alpha_mode() == gltf::material::AlphaMode::Blend {
                compiled.blend = BlendMode::Alpha;
            }
            parts.push((part, share_material(&compiled, cx)?));
            Ok(())
        };
        for material in file.materials() {
            if let Some(index) = material.index() {
                make(material_part(Some(index), false), &material, ShaderKind::Mesh)?;
            }
        }
        let mut made = HashSet::new();
        for (_, primitive) in primitives.iter().filter(|(mesh, _)| worn.contains_key(mesh)) {
            let material = primitive.material();
            if made.insert(material.index()) {
                make(material_part(material.index(), true), &material, ShaderKind::Skinned)?;
            }
        }

        // The default scene, as a scene file of entities naming the parts.
        let scene = scene_text(&file, &drawn, &skins)?;
        let path = format!("{SCENES}/{:016x}.scene", graph::fnv1a(scene.as_bytes()));
        cx.share(&path, scene.into_bytes())?;
        Ok(redirect_parts(Some(&path), &parts))
    }

    /// Its parts (`mesh.0.0`, `material.3`) and the shared files they are.
    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Model, ()), ContentError> {
        let text = std::str::from_utf8(compiled).map_err(|_| invalid("not a glTF file's".into()))?;
        let parts = text
            .lines()
            .filter_map(|line| line.strip_prefix(super::REDIRECT)?.split_once(" #"))
            .map(|(path, name)| (name.trim().to_owned(), path.trim().to_owned()))
            .collect();
        Ok((Model { parts }, ()))
    }
}

/// An image as a texture: its index, and whether it's sRGB colour.
type TextureUse = (usize, bool);

fn invalid(message: String) -> ContentError {
    ContentError::Invalid(message)
}

/// The file's buffers: a `.glb`'s own, or embedded (`data:` URIs).
fn buffers(file: &Gltf) -> Result<Vec<Vec<u8>>, ContentError> {
    file.buffers()
        .map(|buffer| match buffer.source() {
            buffer::Source::Bin => file.blob.clone().ok_or_else(|| invalid("a .glb without its binary chunk".into())),
            buffer::Source::Uri(uri) => embedded(uri),
        })
        .collect()
}

/// The file's images' bytes (PNG or JPEG), by index.
fn images(file: &Gltf, buffers: &[Vec<u8>]) -> Result<Vec<Vec<u8>>, ContentError> {
    file.images()
        .map(|image| match image.source() {
            image::Source::View { view, .. } => {
                let buffer = buffers.get(view.buffer().index()).ok_or_else(|| invalid("an image in no buffer".into()))?;
                buffer
                    .get(view.offset()..view.offset() + view.length())
                    .map(<[u8]>::to_vec)
                    .ok_or_else(|| invalid(format!("image {}: past its buffer's end", image.index())))
            }
            image::Source::Uri { uri, .. } => embedded(uri),
        })
        .collect()
}

/// A `data:` URI's bytes; a file beside the `.gltf` can't be read (a
/// compile knows only its own file): pack it as a `.glb`.
fn embedded(uri: &str) -> Result<Vec<u8>, ContentError> {
    use base64::Engine;
    let data = uri
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))
        .map(|(_, data)| data)
        .ok_or_else(|| invalid(format!("`{uri}`: a file beside the .gltf isn't read; pack it all into a .glb (Blender, gltf-transform)")))?;
    base64::engine::general_purpose::STANDARD.decode(data).map_err(|err| invalid(format!("a data URI: {err}")))
}

/// A triangle primitive's geometry: its positions, normals (made from the
/// triangles if missing), first UVs and tangents (made if missing).
fn read_primitive(primitive: &gltf::Primitive<'_>, buffers: &[Vec<u8>]) -> Result<MeshData, String> {
    let reader = primitive.reader(|buffer| buffers.get(buffer.index()).map(Vec::as_slice));
    let positions: Vec<Vec3> = reader.read_positions().ok_or("no positions")?.map(Vec3::from).collect();
    let indices: Vec<u32> = match reader.read_indices() {
        Some(indices) => indices.into_u32().collect(),
        None => (0..positions.len() as u32).collect(),
    };
    if !indices.len().is_multiple_of(3) || indices.iter().any(|&i| i as usize >= positions.len()) {
        return Err("indices that aren't whole triangles of its vertices".into());
    }
    let normals: Vec<Vec3> = match reader.read_normals() {
        Some(normals) => normals.map(Vec3::from).collect(),
        None => smooth_normals(&positions, &indices),
    };
    let uvs: Vec<Vec2> = match reader.read_tex_coords(0) {
        Some(uvs) => uvs.into_f32().map(Vec2::from).collect(),
        None => vec![Vec2::ZERO; positions.len()],
    };
    let tangents: Option<Vec<[f32; 4]>> = reader.read_tangents().map(Iterator::collect);
    let mut mesh = MeshData {
        vertices: positions.iter().zip(&normals).zip(&uvs).map(|((&p, &n), &uv)| Vertex::new(p, n, uv)).collect(),
        indices,
        coarser: Vec::new(),
    };
    match tangents {
        Some(tangents) if tangents.len() == mesh.vertices.len() => {
            for (v, t) in mesh.vertices.iter_mut().zip(tangents) {
                v.tangent = t;
            }
        }
        _ => mesh.compute_tangents(),
    }
    Ok(mesh)
}

/// Each vertex's normal: its triangles' (weighted by their area), summed.
fn smooth_normals(positions: &[Vec3], indices: &[u32]) -> Vec<Vec3> {
    let mut normals = vec![Vec3::ZERO; positions.len()];
    for t in indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| i as usize);
        let n = (positions[b] - positions[a]).cross(positions[c] - positions[a]);
        for i in [a, b, c] {
            normals[i] += n;
        }
    }
    normals.into_iter().map(|n| n.normalize_or(Vec3::Y)).collect()
}

/// The engine's glTF material's graph.
fn engine_material(cx: &CompileContext) -> Result<MaterialGraph, ContentError> {
    let text = super::engine::ENGINE_FILES
        .iter()
        .find(|(path, _)| *path == "materials/gltf.material.toml")
        .map(|(_, text)| *text)
        .ok_or_else(|| invalid("the engine has no glTF material".into()))?;
    let broken = |errors: Vec<graph::GeneratorError>| {
        invalid(format!("the engine's glTF material: {}", errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")))
    };
    let file = GeneratorFile::parse(text).map_err(broken)?;
    let functions = Library::new(ContextFunctions(cx));
    file.split(&functions)
        .map_err(broken)?
        .into_iter()
        .find_map(|output| match output.made {
            Split::Material(graph) => Some(graph),
            _ => None,
        })
        .ok_or_else(|| invalid("the engine's glTF material makes no material".into()))
}

/// The glTF material `material` as the engine's: its maps (shared
/// textures) and factors as the graph's parameters' defaults.
fn fill(pbr: &MaterialGraph, material: &gltf::Material<'_>, textures: &HashMap<TextureUse, String>) -> MaterialGraph {
    let mut graph = pbr.clone();
    let texture = |t: Option<gltf::Texture<'_>>, srgb| t.and_then(|t| textures.get(&(t.source().index(), srgb)).cloned());
    let pbr_part = material.pbr_metallic_roughness();
    let normal = material.normal_texture();
    let occlusion = material.occlusion_texture();
    let mask = material.alpha_mode() == gltf::material::AlphaMode::Mask;
    let set = |name: &str| -> Option<ParamDefault> {
        Some(match name {
            "base_color_map" => ParamDefault::Texture(texture(pbr_part.base_color_texture().map(|t| t.texture()), true)),
            "orm_map" => ParamDefault::Texture(texture(pbr_part.metallic_roughness_texture().map(|t| t.texture()), false)),
            "normal_map" => ParamDefault::Texture(texture(normal.as_ref().map(|t| t.texture()), false)),
            "occlusion_map" => ParamDefault::Texture(texture(occlusion.as_ref().map(|t| t.texture()), false)),
            "base_color" => ParamDefault::Value(Constant::Vec4(Vec4::from(pbr_part.base_color_factor()))),
            "metallic" => ParamDefault::Value(Constant::F32(pbr_part.metallic_factor())),
            "roughness" => ParamDefault::Value(Constant::F32(pbr_part.roughness_factor())),
            "normal_strength" => ParamDefault::Value(Constant::F32(normal.as_ref().map_or(0.0, |n| n.scale()))),
            "occlusion" => ParamDefault::Value(Constant::F32(occlusion.as_ref().map_or(0.0, |o| o.strength()))),
            "emissive" => ParamDefault::Value(Constant::Vec3(Vec3::from(material.emissive_factor()))),
            "alpha_cutoff" => ParamDefault::Value(Constant::F32(if mask { material.alpha_cutoff().unwrap_or(0.5) } else { 0.0 })),
            _ => return None,
        })
    };
    for parameter in &mut graph.parameters {
        if let Some(default) = set(&parameter.name) {
            parameter.default = default;
        }
    }
    graph
}

/// What its material `index` is called among the file's parts: as static
/// meshes wear it, or `skinned` ones (glTF's default, without one).
fn material_part(index: Option<usize>, skinned: bool) -> String {
    let index = index.map_or_else(|| "default".to_owned(), |i| i.to_string());
    format!("material.{index}{}", if skinned { ".skinned" } else { "" })
}

/// Whether a mesh without a skin is drawn at `node` or under it.
fn holds_static(node: &gltf::Node<'_>) -> bool {
    (node.mesh().is_some() && node.skin().is_none()) || node.children().any(|c| holds_static(&c))
}

/// The default scene (else the first) as a scene file: an entity per
/// node, named by it (made unique), parented as it is, its transform; a
/// mesh's primitives drawn on it (one) or on children of it (several).
///
/// Skinned meshes are entities at the top, and joints only entities if a
/// static mesh hangs from them (see the [module docs](self)).
fn scene_text(file: &Gltf, drawn: &HashMap<usize, Vec<(String, Option<usize>)>>, skins: &skin::Skins) -> Result<String, ContentError> {
    let scene = file.default_scene().or_else(|| file.scenes().next()).ok_or_else(|| invalid("no scene in it".into()))?;
    let mut table = toml::Table::new();
    let mut entities = Vec::new();
    let mut taken: HashMap<String, usize> = HashMap::new();
    let mut unique = |base: String| {
        let n = taken.entry(base.clone()).or_insert(0);
        *n += 1;
        if *n == 1 { base } else { format!("{base} {n}") }
    };
    // An entity with a mesh's primitives; `draw` the component that draws one.
    let mut add = |mut entity: toml::Table, name: &str, primitives: &[(String, Option<usize>)], component: &str, draw: &dyn Fn(&str, Option<usize>) -> toml::Value, unique: &mut dyn FnMut(String) -> String| {
        if let [(part, material)] = primitives {
            entity.insert(component.into(), draw(part, *material));
        }
        entities.push(toml::Value::Table(entity));
        if primitives.len() > 1 {
            for (i, (part, material)) in primitives.iter().enumerate() {
                let mut child = toml::Table::new();
                child.insert("name".into(), unique(format!("{name}.{i}")).into());
                child.insert("parent".into(), name.into());
                child.insert(component.into(), draw(part, *material));
                entities.push(toml::Value::Table(child));
            }
        }
    };
    // Each node, its parent's entity, and whether it hangs from a joint.
    let mut stack: Vec<(gltf::Node<'_>, Option<String>, bool)> = scene.nodes().map(|n| (n, None, false)).collect();
    stack.reverse();
    while let Some((node, parent, held)) = stack.pop() {
        let base = || node.name().map_or_else(|| format!("node {}", node.index()), str::to_owned);
        let primitives = node.mesh().and_then(|m| drawn.get(&m.index())).map(Vec::as_slice).unwrap_or_default();
        if let Some(skin) = node.skin() {
            let name = unique(base());
            let entity = toml::Table::from_iter([("name".to_owned(), name.clone().into())]);
            let draw = |part: &str, material| skinned_draw(part, material, skin.index());
            add(entity, &name, primitives, "SkinnedDraw", &draw, &mut unique);
        }
        let held = held || skins.moves(node.index());
        // An entity of its own, unless it's only a joint or a skinned mesh's.
        let mut parent = parent;
        if (!held && node.skin().is_none()) || holds_static(&node) {
            let name = unique(base());
            let (translation, rotation, scale) = node.transform().decomposed();
            let mut entity = toml::Table::new();
            entity.insert("name".into(), name.clone().into());
            if let Some(parent) = &parent {
                entity.insert("parent".into(), parent.clone().into());
            }
            let mut transform = toml::Table::new();
            transform.insert("translation".into(), floats(&translation));
            transform.insert("rotation".into(), floats(&Quat::from_array(rotation).normalize().to_array()));
            transform.insert("scale".into(), floats(&scale));
            entity.insert("Transform".into(), transform.into());
            let primitives = if node.skin().is_some() { &[] } else { primitives };
            add(entity, &name, primitives, "MeshDraw", &mesh_draw, &mut unique);
            parent = Some(name);
        }
        let children: Vec<_> = node.children().map(|c| (c, parent.clone(), held)).collect();
        stack.extend(children.into_iter().rev());
    }
    table.insert("entity".into(), toml::Value::Array(entities));
    toml::to_string(&table).map_err(|err| invalid(err.to_string()))
}

fn floats(values: &[f32]) -> toml::Value {
    toml::Value::Array(values.iter().map(|&v| toml::Value::Float(f64::from(v))).collect())
}

/// A `MeshDraw` of this file's part (`#mesh.0.0`) in its material (none:
/// the engine's default).
fn mesh_draw(part: &str, material: Option<usize>) -> toml::Value {
    let mut draw = toml::Table::new();
    draw.insert("mesh".into(), format!("#{part}").into());
    if let Some(material) = material {
        draw.insert("material".into(), format!("#{}", material_part(Some(material), false)).into());
    }
    draw.into()
}

/// A `SkinnedDraw` of this file's part, moved by skin `skin`.
fn skinned_draw(part: &str, material: Option<usize>, skin: usize) -> toml::Value {
    let values = [("mesh", part.to_owned()), ("skeleton", format!("skin.{skin}")), ("material", material_part(material, true))];
    toml::Table::from_iter(values.map(|(key, part)| (key.to_owned(), format!("#{part}").into()))).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::generator::MATERIALS;

    /// A glTF file of one triangle (embedded), its node moved up and
    /// turned; one material, red, half rough.
    fn triangle() -> Vec<u8> {
        use base64::Engine;
        let positions: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let bytes: Vec<u8> = positions.iter().flat_map(|f| f.to_le_bytes()).collect();
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[0]}}],
              "nodes":[{{"name":"tri","mesh":0,"translation":[0,2,0],"rotation":[0,0.7071068,0,0.7071068]}}],
              "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0}},"material":0}}]}}],
              "materials":[{{"pbrMetallicRoughness":{{"baseColorFactor":[1,0,0,1],"roughnessFactor":0.5}}}}],
              "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}}],
              "bufferViews":[{{"buffer":0,"byteLength":36}}],
              "buffers":[{{"byteLength":36,"uri":"data:application/octet-stream;base64,{data}"}}]}}"#
        )
        .into_bytes()
    }

    #[test]
    fn a_triangle_becomes_a_mesh_a_material_and_a_scene() {
        let cx = CompileContext::detached();
        let compiled = GltfImporter::compile_in(&triangle(), &GltfParams::default(), &cx).expect("compiles");
        let (listing, ()) = GltfImporter::load(&compiled, &LoadContext::new(crate::Registry::new())).unwrap();
        let names: Vec<_> = listing.parts.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(names, ["mesh.0.0", "material.0"]);
        // The whole file loads as its scene.
        let scene_path = super::super::redirect(&compiled, None).unwrap().expect("a scene");
        let shared = cx.shared();
        let scene = shared.iter().find(|(p, _)| *p == scene_path).map(|(_, b)| String::from_utf8(b.clone()).unwrap()).unwrap();
        assert!(scene.contains("name = \"tri\"") && scene.contains("mesh = \"#mesh.0.0\"") && scene.contains("material = \"#material.0\""), "{scene}");
        assert!(scene.contains("translation = [0.0, 2.0, 0.0]"), "{scene}");
        // The mesh: one triangle, its normal made (facing +z).
        let mesh = shared.iter().find(|(p, _)| p.starts_with(MESHES)).map(|(_, b)| super::super::mesh::read_mesh(b).unwrap()).unwrap();
        let MeshGeometry::Static(mesh) = mesh else { panic!("static") };
        assert_eq!((mesh.vertices.len(), mesh.indices.len()), (3, 3));
        assert!((Vec3::from(mesh.vertices[0].normal) - Vec3::Z).length() < 1e-5);
        // The material: the engine's, its factors set.
        let material = shared.iter().find(|(p, _)| p.starts_with(MATERIALS)).map(|(_, b)| String::from_utf8(b.clone()).unwrap()).unwrap();
        assert!(material.contains("shader = \"@shaders/"), "{material}");
    }

    /// A triangle held by two joints, in centimetres under an armature that
    /// makes them metres; one clip, `Bend`, a quarter turn of the second
    /// joint; a hat without a skin on that joint.
    fn puppet() -> Vec<u8> {
        use base64::Engine;
        let mut bytes: Vec<u8> = Vec::new();
        let mut views = Vec::new();
        let mut put = |part: Vec<u8>| {
            views.push(format!(r#"{{"buffer":0,"byteOffset":{},"byteLength":{}}}"#, bytes.len(), part.len()));
            bytes.extend(part);
        };
        let floats = |f: &[f32]| f.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        put(floats(&[0.0, 0.0, 0.0, 10.0, 100.0, 0.0, 0.0, 200.0, 0.0]));
        put(vec![0, 1, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0]); // which joints, of the skin's
        put(floats(&[1.0, 0.0, 0.0, 0.0, 0.5, 0.5, 0.0, 0.0, 2.0, 0.0, 0.0, 0.0])); // the last doesn't add up to 1
        // Inverse binds: from centimetres to each joint.
        let up = glam::Mat4::from_translation(Vec3::new(0.0, -100.0, 0.0));
        put(floats(&[glam::Mat4::IDENTITY.to_cols_array(), up.to_cols_array()].concat()));
        put(floats(&[0.0, 1.0]));
        put(floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.70710677, 0.70710677]));
        let data = base64::engine::general_purpose::STANDARD.encode(&bytes);
        format!(
            r#"{{"asset":{{"version":"2.0"}},"scene":0,"scenes":[{{"nodes":[3]}}],
              "nodes":[{{"name":"top","translation":[0,100,0],"children":[4]}},{{"name":"bottom","children":[0]}},{{"name":"body","mesh":0,"skin":0}},
                {{"name":"armature","scale":[0.01,0.01,0.01],"children":[1,2]}},{{"name":"hat","mesh":1}}],
              "meshes":[{{"primitives":[{{"attributes":{{"POSITION":0,"JOINTS_0":1,"WEIGHTS_0":2}},"material":0}}]}},{{"primitives":[{{"attributes":{{"POSITION":0}}}}]}}],
              "materials":[{{}}],
              "skins":[{{"joints":[1,0],"inverseBindMatrices":3}}],
              "animations":[{{"name":"Bend","channels":[{{"sampler":0,"target":{{"node":0,"path":"rotation"}}}}],"samplers":[{{"input":4,"output":5}}]}}],
              "accessors":[{{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[10,200,0]}},
                {{"bufferView":1,"componentType":5121,"count":3,"type":"VEC4"}},{{"bufferView":2,"componentType":5126,"count":3,"type":"VEC4"}},
                {{"bufferView":3,"componentType":5126,"count":2,"type":"MAT4"}},{{"bufferView":4,"componentType":5126,"count":2,"type":"SCALAR","min":[0],"max":[1]}},
                {{"bufferView":5,"componentType":5126,"count":2,"type":"VEC4"}}],
              "bufferViews":[{}],
              "buffers":[{{"byteLength":{},"uri":"data:application/octet-stream;base64,{data}"}}]}}"#,
            views.join(","),
            bytes.len()
        )
        .into_bytes()
    }

    #[test]
    fn a_skin_becomes_a_skeleton_its_clips_and_a_skinned_mesh() {
        let cx = CompileContext::detached();
        let compiled = GltfImporter::compile_in(&puppet(), &GltfParams::default(), &cx).expect("compiles");
        let shared = cx.shared();
        let part = |name: Option<&str>| {
            let path = super::super::redirect(&compiled, name).unwrap().expect("a part");
            shared.iter().find(|(p, _)| *p == path).map(|(_, b)| b.clone()).unwrap()
        };
        let load = LoadContext::new(crate::Registry::new());
        let (skeleton, data) = super::super::SkeletonImporter::load(&part(Some("skin.0")), &load).unwrap();
        // The armature too: it's above the joints.
        assert_eq!(skeleton.names, ["armature", "bottom", "top"]);
        assert_eq!(skeleton.parents, [None, Some(0), Some(1)]);

        // In metres, as it stands.
        let MeshGeometry::Skinned(mesh) = super::super::mesh::read_mesh(&part(Some("mesh.0.0"))).unwrap() else { panic!("skinned") };
        let corners: Vec<Vec3> = mesh.vertices.iter().map(|v| v.position.into()).collect();
        assert!(corners[2].abs_diff_eq(Vec3::new(0.0, 2.0, 0.0), 1e-5), "{corners:?}");
        assert_eq!((&mesh.vertices[1].joints[..2], mesh.vertices[1].weights), (&[1, 2][..], [0.5, 0.5, 0.0, 0.0]));
        assert_eq!((mesh.vertices[2].joints[0], mesh.vertices[2].weights), (2, [1.0, 0.0, 0.0, 0.0]));

        // Posed by its clip: the top corner goes round its joint, a metre up.
        let (clip, ()) = super::super::ClipImporter::load(&part(Some("anim.Bend")), &load).unwrap();
        assert_eq!(clip.length, 1.0);
        let corner = |time: f32| {
            let (mut pose, mut places) = (Vec::new(), Vec::new());
            clip.pose(time, &skeleton, &clip.bind(&skeleton), &mut pose);
            skeleton.model_space(&pose, &mut places);
            (places[2] * data.inverse_bind[2]).transform_point3(corners[2])
        };
        assert!(corner(0.0).abs_diff_eq(Vec3::new(0.0, 2.0, 0.0), 1e-4), "{}", corner(0.0));
        assert!(corner(1.0).abs_diff_eq(Vec3::new(-1.0, 1.0, 0.0), 1e-4), "{}", corner(1.0));

        // The scene: the body at the top; the joints only for the hat on them.
        let scene: toml::Table = String::from_utf8(part(None)).unwrap().parse().unwrap();
        let entities = scene["entity"].as_array().unwrap();
        let named = |name: &str| entities.iter().find(|e| e["name"].as_str() == Some(name)).unwrap();
        assert!(named("body").get("parent").is_none() && named("body").get("Transform").is_none());
        let draw = &named("body")["SkinnedDraw"];
        assert_eq!([&draw["mesh"], &draw["skeleton"], &draw["material"]].map(|v| v.as_str().unwrap()), ["#mesh.0.0", "#skin.0", "#material.0.skinned"]);
        assert!(!part(Some("material.0.skinned")).is_empty());
        assert_eq!(named("hat")["parent"].as_str(), Some("top"));
        assert!(named("hat").get("MeshDraw").is_some());
    }

    #[test]
    fn files_beside_a_gltf_are_refused_with_a_way_out() {
        let text = String::from_utf8(triangle()).unwrap().replace(&text_uri(&triangle()), "triangle.bin");
        let err = GltfImporter::compile(text.as_bytes(), &GltfParams::default()).unwrap_err().to_string();
        assert!(err.contains(".glb"), "{err}");
        assert!(GltfImporter::compile(b"not json", &GltfParams::default()).is_err());
        assert!(takes("models/Chess.GLB") && takes("a.gltf") && !takes("a.gltf.toml"));
    }

    /// The triangle file's data URI.
    fn text_uri(bytes: &[u8]) -> String {
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        let start = text.find("data:").unwrap();
        let end = start + text[start..].find('"').unwrap();
        text[start..end].to_owned()
    }
}
