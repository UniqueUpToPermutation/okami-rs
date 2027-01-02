//! Describing importers' parameters for editors (the content browser's
//! property inspector): [`Importers::schema`], printed by
//! `okami-content-builder --describe`.

use okami_engine::{PropertiesExt, infer_properties};
use okami_protocol::content::{ContentKind, ContentSchema, PropertyEditor, PropertySchema};

use okami_asset::import::{
    BrushesImporter, FontImporter, GeneratorImporter, Importer, MaterialImporter, MeshImporter, ParticlesImporter, ShaderImporter, SkeletonImporter, SoundImporter,
    TextureImporter,
};

/// Nothing to set: the file says everything.
impl ImporterProperties for MaterialImporter {}
impl ImporterProperties for GeneratorImporter {}
impl ImporterProperties for ShaderImporter {}
impl ImporterProperties for MeshImporter {}
impl ImporterProperties for BrushesImporter {}
impl ImporterProperties for ParticlesImporter {}
impl ImporterProperties for SkeletonImporter {}
impl ImporterProperties for okami_asset::import::ClipImporter {}
impl ImporterProperties for okami_asset::import::AnimationImporter {}
impl ImporterProperties for okami_asset::import::HeightmapImporter {}
impl ImporterProperties for okami_asset::import::WeightsImporter {}
impl ImporterProperties for okami_asset::import::DensityImporter {}
impl ImporterProperties for okami_ecs::PrefabImporter {}

impl ImporterProperties for okami_asset::import::GltfImporter {
    fn properties() -> Vec<PropertySchema> {
        infer_properties(&Self::Params::default())
            .doc(
                "max_texture_size",
                "Its images scaled down, keeping their shape, so neither side is longer than this (0: as they are). Uncompressed, a 2048² texture is 22 MB.",
            )
            .doc("mips", "Make each texture's smaller copies, for when it's drawn small (a third more memory).")
            .doc("levels", "Make simpler versions of its meshes, drawn far away, where the difference can't be seen.")
            .editor("max_texture_size", PropertyEditor::Int { min: Some(0), max: Some(8192) })
    }
}

use crate::Importers;

/// An [`Importer`]'s parameters, described for editors (the content
/// browser): kept here, not in okami-asset, since they're protocol types.
/// `impl ImporterProperties for MyImporter {}` takes the default: the
/// fields of `Params::default()`, without docs.
pub trait ImporterProperties: Importer {
    /// Override to add docs and ranges:
    /// `infer_properties(&Self::Params::default()).doc("mips", "...")`.
    fn properties() -> Vec<PropertySchema> {
        infer_properties(&Self::Params::default())
    }
}

impl ImporterProperties for TextureImporter {
    fn properties() -> Vec<PropertySchema> {
        infer_properties(&<Self as Importer>::Params::default())
            .doc("mips", "Generate smaller copies, down to 1×1, for when the texture is drawn small.")
            .doc("srgb", "The pixels are sRGB colour. Turn off for data: normal maps, masks, noise.")
            .doc("max_size", "Scale down, keeping the aspect ratio, so neither side exceeds this. 0: no limit.")
            .label("srgb", "sRGB")
            .editor("max_size", PropertyEditor::Int { min: Some(0), max: Some(16384) })
    }
}

impl ImporterProperties for SoundImporter {
    fn properties() -> Vec<PropertySchema> {
        infer_properties(&<Self as Importer>::Params::default())
            .doc("mono", "Mix it down to one channel: half the memory. A bus with a listener filter hears every sound as one channel anyway.")
    }
}

impl ImporterProperties for FontImporter {
    fn properties() -> Vec<PropertySchema> {
        infer_properties(&<Self as Importer>::Params::default())
            .doc("chars", "Characters to put in the atlas. Characters the font lacks are skipped.")
            .doc("glyph_px", "Atlas pixels per em. Higher: sharper corners up close, bigger atlas.")
            .doc("range_px", "Distance range around each outline, in atlas pixels: how far outlines and glows can reach.")
            .editor("chars", PropertyEditor::Text { multiline: true })
            .editor("glyph_px", PropertyEditor::Float { min: Some(8.0), max: Some(256.0) })
            .editor("range_px", PropertyEditor::Float { min: Some(1.0), max: Some(32.0) })
    }
}


/// One importer, described.
pub(crate) fn describe<I: ImporterProperties>() -> ContentKind {
    ContentKind {
        kind: I::KIND.to_owned(),
        config: I::CONFIG.to_owned(),
        extensions: I::EXTENSIONS.iter().map(|e| (*e).to_owned()).collect(),
        output: I::OUTPUT.to_owned(),
        properties: I::properties(),
    }
}

impl Importers {
    /// What each importer takes and what can be set, for editors.
    pub fn schema(&self) -> ContentSchema {
        ContentSchema { kinds: self.list.iter().map(|i| i.describe()).collect() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every built-in property is documented, and docs name real fields.
    #[test]
    fn builtin_schema() {
        let schema = Importers::builtin().schema();
        let kinds: Vec<_> = schema.kinds.iter().map(|k| k.kind.as_str()).collect();
        assert_eq!(kinds, ["texture", "heightmap", "weights", "density", "font", "sound", "shader", "material", "generator", "mesh", "brushes", "particles", "skeleton", "clip", "animation", "scene", "gltf"]);
        for kind in &schema.kinds {
            for p in &kind.properties {
                assert!(!p.doc.is_empty(), "{}.{} has no doc", kind.kind, p.name);
            }
        }
        assert_eq!(schema.kind_for_file("a.heightmap.png").unwrap().kind, "heightmap");
        assert_eq!(schema.kind_for_file("heightmap.png").unwrap().kind, "texture");
        assert_eq!(schema.kind_for_extension("PNG").unwrap().config, "textures.toml");
        assert_eq!(schema.kind_for_file("rock.gen.toml").unwrap().kind, "generator");
        assert_eq!(schema.kind_for_file("models/Chess.glb").unwrap().config, "gltf.toml");
        assert_eq!(schema.kind_for_file("crate.mesh.toml").unwrap().kind, "generator", "meshes are generators' outputs");
        assert!(schema.kind_for_file("mesh.toml").is_none());
        assert!(schema.kind_for_file("generators.toml").is_none(), "a folder's settings");
        assert!(schema.kind_for_file("a.gen.toml.toml").is_none(), "a file's settings");
        assert!(schema.kind_for_extension("wgsl").is_none(), "shaders are generated, not sources");
    }
}
