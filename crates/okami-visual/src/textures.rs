//! [`TextureCollection`]: an entity's textures as data brushes run on
//! (docs/design/terrain-brushes.md §2): what each is for, which file it
//! comes from, and what it is now.

use std::collections::BTreeMap;

use glam::UVec2;
use okami_asset::{Density, Heightmap, Resource, Weights};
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

/// One texture of a [`TextureCollection`], by what it's for (`use`): its
/// format, and what can be done to it, follow.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "use", rename_all = "snake_case")]
pub enum CollectionTexture {
    /// How high the ground is: a sample at each corner of its cells.
    Height(HeightTexture),
    /// How much of which of its material's layers the ground is.
    Weights(WeightTexture),
    /// How much of what grows on it.
    Density(DensityTexture),
}

/// A terrain's heights.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeightTexture {
    /// What it is until it's changed.
    pub file: Resource<Heightmap>,
    /// What it is since.
    #[serde(skip)]
    changed: Option<Heights>,
    /// A brush being pulled over it (the scene editor's): the GPU works it out,
    /// and mails back what it makes ([`SCULPTED`](crate::terrain::SCULPTED)). While there is one,
    /// what's drawn is the stroke's, not `changed`.
    #[serde(skip)]
    pub stroke: Option<Stroke>,
}

/// A terrain's paint:
///
/// ```toml
/// textures.weights = { file = "terrain/hills.weights.ktx2", use = "weights", layers = ["grass", "rock"] }
/// ```
///
/// It has a sample for each of the heights'. One of another size isn't drawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WeightTexture {
    /// What it is until it's changed.
    pub file: Resource<Weights>,
    /// The layers its numbers mean, by their names in the terrain's material: 1 is the
    /// first. By name, so that the material's may come, go and change places.
    pub layers: Vec<String>,
    /// What it is since.
    #[serde(skip)]
    changed: Option<Weights>,
}

/// A terrain's plants, as painted:
///
/// ```toml
/// textures.density = { file = "terrain/hills.density.ktx2", use = "density", kinds = ["grass", "flowers"] }
/// ```
///
/// It has a sample for each of the heights'. One of another size is as if there were none.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DensityTexture {
    /// What it is until it's changed.
    pub file: Resource<Density>,
    /// What each of its planes is for, by name: kinds of the
    /// [`GroundCover`](crate::GroundCover) beside it.
    pub kinds: Vec<String>,
    /// What it is since.
    #[serde(skip)]
    changed: Option<Density>,
}

impl Component for TextureCollection {}

impl HeightTexture {
    pub fn new(file: Resource<Heightmap>) -> Self {
        Self { file, changed: None, stroke: None }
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

impl WeightTexture {
    pub fn new(file: Resource<Weights>, layers: Vec<String>) -> Self {
        Self { file, layers, changed: None }
    }

    /// As it is now (`None`: its file hasn't loaded).
    pub fn weights(&self) -> Option<&Weights> {
        self.changed.as_ref().or_else(|| self.file.get())
    }

    /// As it is now, if that isn't what's in its file.
    pub fn changed(&self) -> Option<&Weights> {
        self.changed.as_ref()
    }

    /// Makes it `weights` (`None`: its file's again).
    pub fn set_changed(&mut self, weights: Option<Weights>) {
        self.changed = weights;
    }
}

impl DensityTexture {
    pub fn new(file: Resource<Density>, kinds: Vec<String>) -> Self {
        Self { file, kinds, changed: None }
    }

    /// As it is now (`None`: its file hasn't loaded).
    pub fn density(&self) -> Option<&Density> {
        self.changed.as_ref().or_else(|| self.file.get())
    }

    /// As it is now, if that isn't what's in its file.
    pub fn changed(&self) -> Option<&Density> {
        self.changed.as_ref()
    }

    /// Makes it `density` (`None`: its file's again).
    pub fn set_changed(&mut self, density: Option<Density>) {
        self.changed = density;
    }
}

impl TextureCollection {
    /// Just the heights in `file`, named `height`.
    pub fn of_heights(file: Resource<Heightmap>) -> Self {
        Self { textures: BTreeMap::from([("height".into(), CollectionTexture::Height(HeightTexture::new(file)))]) }
    }

    /// And the paint `weights`, named `weights`.
    pub fn with_weights(mut self, weights: WeightTexture) -> Self {
        self.textures.insert("weights".into(), CollectionTexture::Weights(weights));
        self
    }

    /// And the plants `density`, named `density`.
    pub fn with_density(mut self, density: DensityTexture) -> Self {
        self.textures.insert("density".into(), CollectionTexture::Density(density));
        self
    }

    /// The plants: the first by name, if there are several.
    pub fn density(&self) -> Option<&DensityTexture> {
        self.textures.values().find_map(|t| if let CollectionTexture::Density(t) = t { Some(t) } else { None })
    }

    /// The same, to change.
    pub fn density_mut(&mut self) -> Option<&mut DensityTexture> {
        self.textures.values_mut().find_map(|t| if let CollectionTexture::Density(t) = t { Some(t) } else { None })
    }

    /// The texture of heights: the first by name, if there are several.
    pub fn height(&self) -> Option<&HeightTexture> {
        self.textures.values().find_map(|t| if let CollectionTexture::Height(t) = t { Some(t) } else { None })
    }

    /// The same, to change.
    pub fn height_mut(&mut self) -> Option<&mut HeightTexture> {
        self.textures.values_mut().find_map(|t| if let CollectionTexture::Height(t) = t { Some(t) } else { None })
    }

    /// The paint: the first by name, if there are several.
    pub fn weights(&self) -> Option<&WeightTexture> {
        self.textures.values().find_map(|t| if let CollectionTexture::Weights(t) = t { Some(t) } else { None })
    }

    /// The same, to change.
    pub fn weights_mut(&mut self) -> Option<&mut WeightTexture> {
        self.textures.values_mut().find_map(|t| if let CollectionTexture::Weights(t) = t { Some(t) } else { None })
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
