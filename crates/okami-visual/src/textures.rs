//! [`TextureCollection`]: an entity's textures as data brushes run on
//! (docs/design/terrain-brushes.md §2): what each is for, which file it
//! comes from, and what it is now.

use std::collections::BTreeMap;

use glam::UVec2;
use okami_asset::{Heightmap, Resource};
use okami_ecs::Component;
use okami_geometry::Heights;
use serde::{Deserialize, Serialize};

use crate::terrain::Stroke;

/// Textures by name, each with what it's used for:
///
/// ```toml
/// [entity.TextureCollection]
/// textures.height = { file = "terrain/hills.heightmap.png", use = "height" }
/// ```
///
/// A [`Terrain`](crate::Terrain) beside it is the brush that turns them into ground.
/// Plain data, cheap to copy and to change a part of: where a texture is (the
/// GPU, the CPU) follows from who reads it. A change is only in the world,
/// never in the file, and a dump or others playing have the file's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextureCollection {
    #[serde(default)]
    pub textures: BTreeMap<String, CollectionTexture>,
}

/// One texture of a [`TextureCollection`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionTexture {
    /// What it is until it's changed.
    pub file: Resource<Heightmap>,
    #[serde(rename = "use")]
    pub usage: TextureUse,
    /// What it is since.
    #[serde(skip)]
    changed: Option<Heights>,
    /// A brush being pulled over it (the scene editor's): the GPU works it out,
    /// and mails back what it makes ([`SCULPTED`](crate::terrain::SCULPTED)). While there is one,
    /// what's drawn is the stroke's, not `changed`.
    #[serde(skip)]
    pub stroke: Option<Stroke>,
}

/// What a texture is for: its format, and what can be done to it, follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextureUse {
    /// How high the ground is: a sample at each corner of its cells.
    Height,
}

impl Component for TextureCollection {}

impl CollectionTexture {
    pub fn new(file: Resource<Heightmap>, usage: TextureUse) -> Self {
        Self { file, usage, changed: None, stroke: None }
    }

    /// As it is now (`None`: its file hasn't loaded).
    pub fn heights(&self) -> Option<&Heights> {
        self.changed.as_ref().or_else(|| self.file.get().map(Heightmap::heights))
    }

    /// As it is now, if that isn't what's in its file.
    pub fn changed(&self) -> Option<&Heights> {
        self.changed.as_ref()
    }

    /// Makes it `heights` (`None`: its file's again).
    pub fn set_changed(&mut self, heights: Option<Heights>) {
        self.changed = heights;
    }
}

impl TextureCollection {
    /// Just the heights in `file`, named `height`.
    pub fn of_heights(file: Resource<Heightmap>) -> Self {
        Self { textures: BTreeMap::from([("height".into(), CollectionTexture::new(file, TextureUse::Height))]) }
    }

    /// The texture of heights: the first by name, if there are several.
    pub fn height(&self) -> Option<&CollectionTexture> {
        self.textures.values().find(|texture| texture.usage == TextureUse::Height)
    }

    /// The same, to change.
    pub fn height_mut(&mut self) -> Option<&mut CollectionTexture> {
        self.textures.values_mut().find(|texture| texture.usage == TextureUse::Height)
    }

    /// Its heights as they are now (`None`: it has none, or they haven't loaded).
    pub fn heights(&self) -> Option<&Heights> {
        self.height()?.heights()
    }

    /// Changes the heights of the samples from `from` up to, not with, `to`:
    /// `f` is given where each is and its height, and answers the new one
    /// ([`Heights::edit`]). `false`: there are none to change.
    pub fn edit_heights(&mut self, from: UVec2, to: UVec2, f: impl FnMut(UVec2, u16) -> u16) -> bool {
        let Some(texture) = self.height_mut() else { return false };
        let Some(mut heights) = texture.heights().cloned() else { return false };
        heights.edit(from, to, f);
        texture.changed = Some(heights);
        true
    }
}
