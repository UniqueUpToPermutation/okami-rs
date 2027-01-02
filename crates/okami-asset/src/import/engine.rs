//! Assets embedded in the engine, loaded by `engine:` paths (as the
//! engine's functions are named, `engine:functions/lambert`): generator
//! files every project can name without a copy in its content folder.
//! The first load of an output builds it (no content build has it) and
//! keeps what it made for the rest of the process. Prefabs too
//! (`engine:prefabs/first_person.prefab.toml`), whose components are
//! whichever crate's registered them.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use super::{CompileContext, ContentError, GeneratorBuild, Importer, LoadContext, MaterialImporter, material::with_texture, split_part};
use crate::graph::{ENGINE, GeneratorFile, Part};

/// The engine's generator files and prefabs, by path (without `engine:`).
pub static ENGINE_FILES: &[(&str, &str)] = &[
    ("materials/default.material.toml", include_str!("../../content/materials/default.material.toml")),
    ("materials/gltf.material.toml", include_str!("../../content/materials/gltf.material.toml")),
    ("materials/billboard.material.toml", include_str!("../../content/materials/billboard.material.toml")),
    ("materials/sprite.material.toml", include_str!("../../content/materials/sprite.material.toml")),
    ("meshes/ball.mesh.toml", include_str!("../../content/meshes/ball.mesh.toml")),
    ("prefabs/first_person.prefab.toml", include_str!("../../content/prefabs/first_person.prefab.toml")),
    ("prefabs/third_person.prefab.toml", include_str!("../../content/prefabs/third_person.prefab.toml")),
];

/// The material every glTF scene's materials are made from (its textures
/// and factors set per material: [`super::gltf`]).
pub const GLTF_MATERIAL: &str = "engine:materials/gltf.material.toml";

/// The default material: what a mesh with no material of its own is drawn
/// in (a purple and orange checker).
pub const DEFAULT_MATERIAL: &str = "engine:materials/default.material.toml";

/// What a sprite with no material of its own is drawn in: its texture
/// tinted by its colour, see-through where the texture is
/// ([`sprite_material`]); with no texture, a plain square.
pub const SPRITE_MATERIAL: &str = "engine:materials/sprite.material.toml";

/// What the cards `with_billboard` makes are drawn in: their picture, lit by the scene by their
/// picture of normals.
pub const BILLBOARD_MATERIAL: &str = "engine:materials/billboard.material.toml";

/// Before a texture's path, that texture's [`sprite_material`].
const SPRITE_OF: &str = "engine:sprite/";

/// The path of [`SPRITE_MATERIAL`] showing `texture` (its path in the
/// content folder, in full: not a `#part`). There's no such file: loading
/// it fills the texture in, so sprites of one texture share a material,
/// and those of all of them a shader.
pub fn sprite_material(texture: &str) -> String {
    format!("{SPRITE_OF}{texture}")
}

/// The texture `material` shows, if it's a [`sprite_material`].
pub fn sprite_texture(material: &str) -> Option<&str> {
    material.strip_prefix(SPRITE_OF)
}

/// The first person character (okami-character), to place in a scene.
pub const FIRST_PERSON: &str = "engine:prefabs/first_person.prefab.toml";

/// The third person character (okami-character), to place in a scene, and a model under it.
pub const THIRD_PERSON: &str = "engine:prefabs/third_person.prefab.toml";

/// Whether `path` names something embedded in the engine.
pub fn is_engine(path: &str) -> bool {
    path.starts_with(ENGINE)
}

/// What building an output made: the shared files (path, bytes) and the
/// one that is the output.
type Made = (Arc<Vec<(String, Arc<[u8]>)>>, String);

/// Load the engine's `path` (`engine:<file>`, with `#<generator>.<output>` if it makes several) as an
/// `I`: built the first time (cached), its shared files added to `cx`
/// (a material's shader is one, loaded through `cx` by its `@` path).
pub fn load<I: Importer>(path: &str, cx: &LoadContext) -> Result<(I::Asset, <I::Asset as crate::Asset>::Data), ContentError> {
    let (file, part) = split_part(path);
    // A prefab is the file itself, not something a generator in it makes.
    if part.is_none() && super::SCENE_EXTENSIONS.iter().any(|ext| file.ends_with(&format!(".{ext}"))) {
        return I::load(&I::compile(text_of(path, file)?.as_bytes(), &I::Params::default())?, cx);
    }
    let sprite = sprite_texture(path);
    if sprite.is_some() && I::KIND != MaterialImporter::KIND {
        return Err(ContentError::Invalid(format!("{path}: a material, not a {}", I::KIND)));
    }
    let (shared, target) = built(if sprite.is_some() { SPRITE_MATERIAL } else { path })?;
    for (p, bytes) in shared.iter() {
        if cx.generated(p).is_none() {
            cx.add_generated(p, bytes.clone());
        }
    }
    let bytes = cx.generated(&target).ok_or_else(|| ContentError::Invalid(format!("{path}: {target} not made")))?;
    match sprite {
        Some(texture) => I::load(&with_texture(&bytes, "image", texture)?, cx),
        None => I::load(&bytes, cx),
    }
}

/// The text of the engine's `file` (named by `path`, for the error).
pub(super) fn text_of(path: &str, file: &str) -> Result<&'static str, ContentError> {
    let name = file.strip_prefix(ENGINE).unwrap_or(file);
    let found = ENGINE_FILES.iter().find(|(p, _)| *p == name).map(|(_, text)| *text);
    found.ok_or_else(|| ContentError::Invalid(format!("{path}: the engine has no file `{name}`")))
}

/// `path`'s output built, or as built before.
fn built(path: &str) -> Result<Made, ContentError> {
    static BUILT: OnceLock<Mutex<HashMap<String, Made>>> = OnceLock::new();
    let cache = BUILT.get_or_init(Default::default);
    if let Some(made) = cache.lock().unwrap_or_else(|p| p.into_inner()).get(path) {
        return Ok(made.clone());
    }
    let (file, part) = split_part(path);
    let text = text_of(path, file)?;
    let mut build = GeneratorBuild::new(text, CompileContext::detached(), Vec::new())?;
    let part = match part {
        Some(part) => part.split_once('.').map(|(generator, output)| Part::here(generator, output)),
        None => GeneratorFile::parse(text).ok().and_then(|file| file.main_output()),
    }
    .ok_or_else(|| ContentError::Invalid(format!("{path}: name an output of it (`#generator.output`)")))?;
    let made = build.build(&part)?;
    let shared: Vec<(String, Arc<[u8]>)> = build.shared().into_iter().map(|(p, b)| (p, b.into())).collect();
    let made = (Arc::new(shared), made.path);
    cache.lock().unwrap_or_else(|p| p.into_inner()).insert(path.to_owned(), made.clone());
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Registry;

    #[test]
    fn the_default_material_builds_from_the_engine_alone() {
        let cx = LoadContext::new(Registry::new());
        cx.set_port(crate::ContentPort::<crate::Shader>::direct_in::<super::super::ShaderImporter>(std::path::Path::new("."), &cx, |_| {}));
        let (material, _) = load::<MaterialImporter>(DEFAULT_MATERIAL, &cx).expect("builds and loads");
        assert!(material.shader.path().contains("@shaders/"), "{}", material.shader.path());
        assert!(load::<MaterialImporter>("engine:nothing.gen.toml#a.b", &cx).is_err());
        assert!(is_engine(DEFAULT_MATERIAL) && !is_engine("materials/a.gen.toml"));
        // The glTF material too: its five maps, its factors as parameters.
        let (gltf, _) = load::<MaterialImporter>(GLTF_MATERIAL, &cx).expect("the glTF material builds");
        assert_eq!(gltf.parameters.iter().filter(|(_, slot)| slot.starts_with("texture")).count(), 4, "{:?}", gltf.parameters);
        let names: Vec<_> = gltf.parameters.iter().map(|(n, _)| n.as_str()).collect();
        for name in ["base_color_map", "normal_map", "base_color", "roughness", "alpha_cutoff"] {
            assert!(names.contains(&name), "no {name} in {names:?}");
        }
    }

    #[test]
    fn a_sprite_material_shows_the_texture_it_names() {
        let cx = LoadContext::new(Registry::new());
        cx.set_port(crate::ContentPort::<crate::Shader>::from_fn(|_| {}));
        cx.set_port(crate::ContentPort::<crate::Texture>::from_fn(|_| {}));
        let shown = |path: &str| {
            let (material, _) = load::<MaterialImporter>(path, &cx).expect("loads");
            let textures: Vec<_> = material.textures.iter().flatten().map(|t| t.path().to_owned()).collect();
            (material.shader.path().to_owned(), textures)
        };
        // (A generator's output, and a scene's own, as any texture.)
        let (shader, icon) = shown(&sprite_material("icons/a.png"));
        assert_eq!(icon, ["icons/a.png"]);
        assert_eq!(shown(&sprite_material("rock.scene.toml#rock.albedo")), (shader.clone(), vec!["rock.scene.toml#rock.albedo".to_owned()]));
        assert_eq!(shown(SPRITE_MATERIAL), (shader, vec![]), "none: white");
        assert_eq!(sprite_texture(&sprite_material("icons/a.png")), Some("icons/a.png"));
        assert_eq!(sprite_texture(SPRITE_MATERIAL), None);
        assert!(load::<MaterialImporter>(&sprite_material("../a.png"), &cx).is_err());
        assert!(load::<super::super::ShaderImporter>(&sprite_material("a.png"), &cx).is_err(), "it's a material");
    }
}
