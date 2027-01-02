//! The cards prefabs ask for (`with_billboard`, docs/design/lod.md §7), drawn
//! once the prefab they're in is made: what each is to show is gathered, its placed prefabs
//! and glTF scenes gone into, each mesh and material made from what makes it (not read from
//! a build: a compile knows only sources), [drawn](super::capture), and shared as two textures
//! and a material showing them.

use std::{
    collections::HashMap,
    sync::Arc,
};

use glam::{Affine3A, Vec4};
use toml::{Table, Value as Toml};

use super::{
    CompileContext, ContentError, GeneratorBuild, GltfImporter, Importer, TextureImporter, apply_overrides,
    capture::{Capture, Mips, Shape, Surface, capture, levels_as_full},
    check_path, engine,
    generator::{Baked, Baker, MAX_DEPTH, share_material},
    gltf,
    ktx::{self, Rgba8},
    material::{ContextFunctions, MaterialFile, compile_parsed},
    mesh::read_mesh,
    redirect, split_part,
    texture::{TEXTURES, mip_levels},
};
use crate::{
    MeshGeometry,
    graph::{self, Entities, GeneratorFile, Library, MaterialGraph, Part, Split},
};

/// How deep placed prefabs may go.
const MAX_PLACED: usize = 32;

/// `entities`, with the cards they ask for drawn and shared. `baker` makes the prefab, and has
/// `baked` its file's textures.
pub(super) fn draw_cards(mut entities: Entities, baker: &Baker<'_>, baked: &HashMap<Part, Baked>) -> Result<Entities, String> {
    let cards = entities.cards()?;
    if cards.is_empty() {
        return Ok(entities);
    }
    if baker.depth >= MAX_DEPTH {
        return Err(format!("billboards of each other's prefabs more than {MAX_DEPTH} deep (a cycle?)"));
    }
    let mut sources = Sources { baker, baked, files: HashMap::new(), surfaces: HashMap::new(), meshes: HashMap::new() };
    // By what it shows: a wood's trees share a card.
    let mut drawn: HashMap<String, Table> = HashMap::new();
    for (at, asked, shown) in cards {
        let key = format!("{} {} {} {}", asked.views.name(), asked.top, asked.size, shown.to_scene()?);
        let sprite = match drawn.get(&key) {
            Some(sprite) => sprite.clone(),
            None => {
                let mut shapes = Vec::new();
                sources.gather(&shown, "", Affine3A::IDENTITY, 0, &mut shapes).map_err(|err| format!("a billboard: {err}"))?;
                if shapes.is_empty() {
                    return Err("a billboard of nothing: its prefab has no meshes (`MeshDraw`) to draw".into());
                }
                let picture = capture(&shapes, asked.views, asked.top, asked.size).map_err(|err| format!("a billboard: {err}"))?;
                let mut sprite = share(&picture, baker.cx).map_err(|err| format!("a billboard: {err}"))?;
                sprite.insert("views".into(), Toml::String(asked.views.name().into()));
                sprite.insert("top".into(), Toml::Boolean(asked.top));
                drawn.entry(key).or_insert(sprite).clone()
            }
        };
        entities.set_card(at, sprite);
    }
    for file in sources.files.values() {
        baker.cx.read_with(file.cx());
    }
    Ok(entities)
}

/// The card's `SpriteDraw`, its pictures and material shared.
fn share(picture: &Capture, cx: &CompileContext) -> Result<Table, ContentError> {
    let (width, height) = picture.color.dimensions();
    let texture = |levels: Vec<Vec<u8>>, srgb: bool| {
        let bytes = ktx::write(&Rgba8 { width, height, srgb, levels })?;
        let key = format!("{TEXTURES}/{:016x}", graph::fnv1a(&bytes));
        cx.share(&format!("{key}.ktx2"), bytes)?;
        Ok::<_, ContentError>(key)
    };
    let color = texture(levels_as_full(picture.color.clone()), true)?;
    let normals = texture(mip_levels(picture.normal.clone(), true), false)?;
    let mut file = engine_graph(engine::BILLBOARD_MATERIAL)?;
    for parameter in &mut file.parameters {
        let path = if parameter.name == "color" { &color } else { &normals };
        parameter.default = graph::ParamDefault::Texture(Some(path.clone()));
    }
    let material = share_material(&compile_parsed(&file, cx)?, cx)?;
    let pair = |v: glam::Vec2| Toml::Array(v.to_array().map(|v| Toml::Float(f64::from((v * 1e4).round()) / 1e4)).to_vec());
    Ok(Table::from_iter([
        ("material".to_owned(), Toml::String(material.trim_end_matches(".material").to_owned())),
        ("size".to_owned(), pair(picture.size)),
        ("anchor".to_owned(), pair(picture.anchor)),
        ("billboard".to_owned(), Toml::String("upright".into())),
    ]))
}

/// The graph of the engine's material at `path`.
fn engine_graph(path: &str) -> Result<MaterialGraph, ContentError> {
    let text = engine::text_of(path, path)?;
    let part = GeneratorFile::parse(text).ok().and_then(|file| file.main_output());
    let part = part.ok_or_else(|| ContentError::Invalid(format!("{path}: it makes no one thing")))?;
    match GeneratorBuild::new(text, CompileContext::detached(), Vec::new())?.made(&part)? {
        Split::Material(graph) => Ok(graph),
        _ => Err(ContentError::Invalid(format!("{path}: not a material"))),
    }
}

/// A file things are made from, opened once.
enum File {
    Generators(Box<GeneratorBuild>),
    /// A glTF file, built: what its parts are, and the shared files they are.
    Model { compiled: Vec<u8>, cx: Box<CompileContext> },
}

impl File {
    fn cx(&self) -> &CompileContext {
        match self {
            Self::Generators(build) => &build.cx,
            Self::Model { cx, .. } => cx,
        }
    }
}

/// What meshes, materials and prefabs are made from, by their paths: a file's (`""`: the one the
/// prefab is in) and a part of it.
struct Sources<'a> {
    baker: &'a Baker<'a>,
    baked: &'a HashMap<Part, Baked>,
    files: HashMap<String, File>,
    surfaces: HashMap<(String, String), Arc<Surface>>,
    meshes: HashMap<(String, String), Arc<MeshGeometry>>,
}

/// `path` as named in the file `base`: its file and its part (`""`: the file's own).
fn named(path: &str, base: &str) -> (String, String) {
    let (file, part) = split_part(path);
    (if file.is_empty() { base } else { file }.to_owned(), part.unwrap_or_default().to_owned())
}

impl Sources<'_> {
    /// The meshes among `entities` (of the file `base`) and what they place, at `place`.
    fn gather(&mut self, entities: &Entities, base: &str, place: Affine3A, depth: usize, shapes: &mut Vec<Shape>) -> Result<(), String> {
        if depth > MAX_PLACED {
            return Err(format!("prefabs placed in each other more than {MAX_PLACED} deep"));
        }
        for (entity, at) in entities.near()? {
            let at = place * at;
            if let Some(draw) = entity.get("MeshDraw") {
                let text = |key: &str| draw.get(key).and_then(Toml::as_str);
                let mesh = self.mesh(&named(text("mesh").ok_or("a `MeshDraw` with no `mesh`")?, base))?;
                let surface = self.surface(&named(text("material").unwrap_or(engine::DEFAULT_MATERIAL), base))?;
                let color = draw.get("color").cloned().map(Toml::try_into::<Vec4>).transpose();
                let color = color.map_err(|err| format!("a `MeshDraw`'s color: {}", err.message()))?.unwrap_or(Vec4::ONE);
                shapes.push(Shape { mesh, surface, place: at, color });
            }
            if let Some(path) = entity.get("PrefabInstance").and_then(|i| i.get("prefab")).and_then(Toml::as_str) {
                let (file, part) = named(path, base);
                let inside = self.entities(&file, &part).map_err(|err| format!("`{path}`: {err}"))?;
                self.gather(&inside, &file, at, depth + 1, shapes)?;
            }
        }
        Ok(())
    }

    /// The file `path`, opened.
    fn file(&mut self, path: &str) -> Result<&mut File, ContentError> {
        if !self.files.contains_key(path) {
            let cx = self.baker.cx.beside();
            let file = if gltf::takes(path) {
                let source = cx.read(path)?;
                let params = params_of::<GltfImporter>(&cx, path)?;
                // (Its simpler versions aren't drawn.)
                let params = super::GltfParams { levels: false, ..params };
                File::Model { compiled: GltfImporter::compile_in(&source, &params, &cx)?, cx: Box::new(cx) }
            } else {
                let mut build = if path.is_empty() {
                    GeneratorBuild::new(self.baker.text, cx, self.baker.values.to_vec())?
                } else if engine::is_engine(path) {
                    GeneratorBuild::new(engine::text_of(path, path)?, CompileContext::detached(), Vec::new())?
                } else {
                    let source = cx.read(path)?;
                    let text = String::from_utf8(source).map_err(|_| ContentError::Invalid("not UTF-8".into()))?;
                    GeneratorBuild::new(&text, cx, Vec::new())?
                };
                if path.is_empty() {
                    build.baked = self.baked.clone();
                }
                build.depth = self.baker.depth + 1;
                File::Generators(Box::new(build))
            };
            self.files.insert(path.to_owned(), file);
        }
        self.files.get_mut(path).ok_or_else(|| ContentError::Invalid("not opened".into()))
    }

    /// What makes the output `part` of a file of generators (`""`: its main one).
    fn made(build: &mut GeneratorBuild, part: &str) -> Result<Split, ContentError> {
        let part = match part.split_once('.') {
            Some((generator, output)) => Part::here(generator, output),
            None => build.main_output().ok_or_else(|| ContentError::Invalid("it makes several: name one".into()))?,
        };
        build.made(&part)
    }

    fn mesh(&mut self, at: &(String, String)) -> Result<Arc<MeshGeometry>, String> {
        if let Some(mesh) = self.meshes.get(at) {
            return Ok(mesh.clone());
        }
        let (path, part) = at;
        let made = self.file(path).and_then(|file| match file {
            File::Generators(build) => match Self::made(build, part)? {
                Split::Mesh(graph) => build.mesh_plan(&graph)?.build().map_err(ContentError::Invalid),
                _ => Err(ContentError::Invalid("not a mesh".into())),
            },
            File::Model { compiled, cx } => read_mesh(&shared(compiled, part, cx)?),
        });
        let mesh = Arc::new(made.map_err(|err| format!("`{path}#{part}`: {err}"))?);
        self.meshes.insert(at.clone(), mesh.clone());
        Ok(mesh)
    }

    fn surface(&mut self, at: &(String, String)) -> Result<Arc<Surface>, String> {
        if let Some(surface) = self.surfaces.get(at) {
            return Ok(surface.clone());
        }
        let surface = self.make_surface(&at.0, &at.1).and_then(|s| s.check().map(|()| s).map_err(ContentError::Invalid));
        let surface = Arc::new(surface.map_err(|err| format!("`{}#{}`: {err}", at.0, at.1))?);
        self.surfaces.insert(at.clone(), surface.clone());
        Ok(surface)
    }

    fn make_surface(&mut self, path: &str, part: &str) -> Result<Surface, ContentError> {
        let compile = |graph: &MaterialGraph, cx: &CompileContext| {
            graph::compile_material(graph, &Library::new(ContextFunctions(cx))).map_err(|errors| {
                ContentError::Invalid(errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
            })
        };
        let (compiled, double_sided, blend) = match self.file(path)? {
            File::Generators(build) => {
                let Split::Material(graph) = Self::made(build, part)? else {
                    return Err(ContentError::Invalid("not a material".into()));
                };
                (compile(&graph, &build.cx)?, graph.double_sided, graph.blend)
            }
            File::Model { compiled, cx } => {
                // The engine's, with this one's values and textures (its graph isn't kept).
                let file = MaterialFile::read(&shared(compiled, part, cx)?)?;
                let mut made = compile(&engine_graph(engine::GLTF_MATERIAL)?, &CompileContext::detached())?;
                for slot in &mut made.uniforms {
                    if let Some(value) = file.defaults.get(&slot.field) {
                        slot.value = constant(value, slot.value);
                    }
                }
                for (slot, texture) in made.textures.iter_mut().enumerate() {
                    texture.default = file.textures.get(slot).filter(|t| !t.is_empty()).cloned();
                }
                (made, file.double_sided, file.blend)
            }
        };
        let paths: Vec<Option<String>> = compiled.textures.iter().map(|t| t.default.clone()).collect();
        let textures = paths.iter().map(|p| p.as_ref().map(|p| self.texture(p, path)).transpose()).collect::<Result<_, _>>()?;
        Ok(Surface { compiled, double_sided, blend, textures })
    }

    /// The texture at `texture`, as a material of the file `base` names it.
    fn texture(&mut self, texture: &str, base: &str) -> Result<Arc<Mips>, ContentError> {
        let bad = || ContentError::Invalid(format!("`{texture}`: not a picture to draw with"));
        let of_ktx = |bytes: &[u8]| ktx::read(bytes).and_then(|t| Mips::of_rgba8(&t).ok_or_else(bad)).map(Arc::new);
        if let Some(key) = texture.strip_prefix(TEXTURES) {
            let key = key.trim_start_matches('/');
            let file = self.file(base)?;
            if let File::Generators(build) = file
                && let Some(baked) = build.baked.values().find(|b| b.key == key)
            {
                return Ok(Arc::new(Mips::new(baked.field.clone())));
            }
            return of_ktx(&file.cx().shared_at(&format!("{texture}.ktx2")).ok_or_else(bad)?);
        }
        let (path, part) = named(texture, base);
        if !part.is_empty() || GeneratorFile::is_library(&path) {
            let File::Generators(build) = self.file(&path)? else { return Err(bad()) };
            let part = match part.split_once('.') {
                Some((generator, output)) => Part::here(generator, output),
                None => build.main_output().ok_or_else(bad)?,
            };
            let built = build.build(&part)?;
            return of_ktx(&build.cx.shared_at(&built.path).ok_or_else(bad)?);
        }
        let cx = self.baker.cx;
        of_ktx(&TextureImporter::compile(&cx.read(&path)?, &params_of::<TextureImporter>(cx, &path)?)?)
    }

    /// The entities of the scene or prefab `part` of the file `path` (`""`: the file itself).
    fn entities(&mut self, path: &str, part: &str) -> Result<Entities, ContentError> {
        let scene = |bytes: &[u8]| {
            let text = std::str::from_utf8(bytes).map_err(|_| ContentError::Invalid("not UTF-8".into()))?;
            Entities::of_scene(text, None).map_err(ContentError::Invalid)
        };
        if part.is_empty() && super::is_scene(path) {
            return match engine::is_engine(path) {
                true => scene(engine::text_of(path, path)?.as_bytes()),
                false => scene(&self.baker.cx.read(path)?),
            };
        }
        match self.file(path)? {
            File::Generators(build) => match Self::made(build, part)? {
                Split::Prefab(graph) => build.entities(&graph),
                _ => Err(ContentError::Invalid("not a prefab".into())),
            },
            File::Model { compiled, cx } => scene(&shared(compiled, part, cx)?),
        }
    }
}

/// The shared file that part `part` (`""`: itself) of what was compiled to `compiled` is.
fn shared(compiled: &[u8], part: &str, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
    let path = redirect(compiled, (!part.is_empty()).then_some(part))?;
    path.and_then(|path| cx.shared_at(&path)).ok_or_else(|| ContentError::Invalid("it has no such part".into()))
}

/// A material file's value, of the type `like` has.
fn constant(value: &Toml, like: graph::Constant) -> graph::Constant {
    use graph::Constant::{Bool, F32, Vec2, Vec3, Vec4};
    let number = |v: &Toml| v.as_float().or(v.as_integer().map(|i| i as f64)).unwrap_or(0.0) as f32;
    let at = |i: usize| value.as_array().and_then(|a| a.get(i)).map_or(0.0, number);
    match like {
        Bool(_) => Bool(number(value) > 0.5),
        F32(_) => F32(number(value)),
        Vec2(_) => Vec2(glam::Vec2::new(at(0), at(1))),
        Vec3(_) => Vec3(glam::Vec3::new(at(0), at(1), at(2))),
        Vec4(_) => Vec4(glam::Vec4::new(at(0), at(1), at(2), at(3))),
    }
}

/// What the content build compiles `file` with ([`params_for`](super::params_for)), its
/// settings' files read through `cx`: changing them changes what's made here.
fn params_of<I: Importer>(cx: &CompileContext, file: &str) -> Result<I::Params, ContentError> {
    check_path(file)?;
    let mut params = I::Params::default();
    let Some(content) = cx.content() else { return Ok(params) };
    let folders = file.match_indices('/').map(|(at, _)| format!("{}/{}", &file[..at], I::CONFIG));
    for toml in std::iter::once(I::CONFIG.to_owned()).chain(folders).chain([format!("{file}.toml")]) {
        if !content.join(&toml).is_file() {
            continue;
        }
        let named = |err: String| ContentError::Invalid(format!("{toml}: {err}"));
        let text = String::from_utf8(cx.read(&toml)?).map_err(|_| named("not UTF-8".into()))?;
        let overrides = text.parse::<Table>().map_err(|err| named(err.message().to_owned()))?;
        params = apply_overrides(&params, &overrides).map_err(named)?;
    }
    Ok(params)
}
