//! **Layers** (docs/design/render-stack.md §2, §3): which passes of the
//! project's stack draw an entity ([`Layer`]), through which camera
//! ([`LayerCamera`]); and the project's list of them ([`Layers`]).

use std::sync::Arc;

use okami_ecs::{Component, Entity, QueryView, World};

use crate::{LayerCameraQuery, PlacedCamera};

/// The most layers a project can have.
pub const MAX_LAYERS: usize = 16;

/// The layer an entity is drawn in, and everything under it, until one below
/// says another: put on a weapon, it covers the weapon's parts and its muzzle
/// flash. Without one: the project's first layer.
///
/// The passes that draw each layer, and what they clear, are the project's
/// (`passes` in `config/render.toml`): a weapon in a layer of its own, whose pass
/// clears the depth below it, never disappears into a wall. A layer the
/// project hasn't got is as the first one (the log says so).
///
/// In a scene file: `[entity.Layer]` with `name = "weapon"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Layer {
    /// Empty: the first.
    pub name: String,
}

impl Layer {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into() }
    }
}

impl Component for Layer {}

/// Beside a [`Camera`](crate::Camera): that camera is one layer's, not the
/// scene's. Without one a layer is seen as the scene is. The first layer is
/// always seen by the scene's camera.
///
/// Its `exposure`, `tonemap` and `gamma` aren't used: they're the whole
/// picture's, so the scene's camera's.
///
/// In a scene file: `[entity.LayerCamera]` with `layer = "weapon"` and
/// `place = "view"` or `"entity"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayerCamera {
    pub layer: String,
    pub place: LayerPlace,
}

impl Component for LayerCamera {}

/// Where a [`LayerCamera`] stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerPlace {
    /// Where the scene's camera is: only the lens is its own (a weapon's
    /// narrower field of view).
    #[default]
    View,
    /// Where its entity is: what it sees stays put on the screen (a HUD).
    /// Its layer gets no shadows: the maps are for what's before the scene's
    /// camera.
    Entity,
}

/// The project's layers (`layers` in `config/render.toml`), in order, to look
/// [`Layer`]s up in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layers(Arc<[String]>);

impl Default for Layers {
    /// One.
    fn default() -> Self {
        crate::RenderStack::default().layers().into()
    }
}

impl From<&[String]> for Layers {
    fn from(names: &[String]) -> Self {
        Self(names.into())
    }
}

impl Layers {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The layer called `name`, by index.
    pub fn index(&self, name: &str) -> Option<usize> {
        self.0.iter().position(|layer| layer == name)
    }

    /// The layers called `names`, a bit each (those it hasn't got left out).
    pub fn mask<'a>(&self, names: impl IntoIterator<Item = &'a String>) -> u64 {
        names.into_iter().filter_map(|name| self.index(name)).fold(0, |mask, layer| mask | 1 << layer)
    }

    /// The layer `entity` is in: its [`Layer`]'s, or the nearest above it.
    pub fn of(&self, world: &World, entity: Entity) -> usize {
        self.named(world, entity).and_then(|name| self.index(name)).unwrap_or(0)
    }

    /// What the scene calls the layer `entity` is in (empty: the first).
    pub fn name_of<'w>(&self, world: &'w World, entity: Entity) -> &'w str {
        self.named(world, entity).filter(|name| self.index(name).is_some()).unwrap_or_default()
    }

    fn named<'w>(&self, world: &'w World, entity: Entity) -> Option<&'w str> {
        let layer = world.get::<Layer>(world.marked_by::<Layer>(entity)?)?;
        Some(&layer.name)
    }

    /// The camera layer `layer` is seen through where the scene is seen from
    /// `view`, if it has one of its own: the first in `cameras` that's in the
    /// scene. And where that stands.
    pub fn camera(
        &self,
        layer: usize,
        cameras: &QueryView<'_, okami_ecs::EvenDisabled<LayerCameraData>>,
        in_scene: impl Fn(Entity) -> bool,
        view: &PlacedCamera,
    ) -> Option<(PlacedCamera, LayerPlace)> {
        if layer == 0 {
            return None;
        }
        let (_, (own, lens, world)) =
            cameras.iter().find(|(e, (own, ..))| self.index(&own.layer) == Some(layer) && in_scene(*e))?;
        let placed = match own.place {
            LayerPlace::View => PlacedCamera { camera: *lens, ..*view },
            LayerPlace::Entity => PlacedCamera::new(*lens, world.map_or(glam::Mat4::IDENTITY, |w| w.matrix())),
        };
        Some((placed, own.place))
    }
}

/// What a [`LayerCameraQuery`] reads.
pub type LayerCameraData = (LayerCamera, okami_ecs::Shown<crate::Camera>, Option<okami_ecs::Shown<okami_ecs::WorldTransform>>);

/// Where `entity` of the scene whose root is `scene` is seen from, in a
/// picture of the scene seen from `view`: its layer's camera. What works on
/// an entity on the screen (the editor's gizmo) looks through.
pub fn seen_from(layers: &Layers, world: &World, cameras: &LayerCameraQuery, scene: Entity, entity: Entity, view: PlacedCamera) -> PlacedCamera {
    let layer = layers.of(world, entity);
    layers.camera(layer, &cameras.view(), |e| world.scene_of(e) == scene, &view).map_or(view, |(camera, _)| camera)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Camera;
    use glam::{Mat4, Vec3};
    use okami_ecs::{Ecs, Parent, WorldTransform};

    fn layers() -> Layers {
        ["scene", "weapon", "hud"].map(String::from).as_slice().into()
    }

    /// The nearest above wins; none, or one there isn't: the first.
    #[test]
    fn a_layer_is_for_everything_under_it() {
        let mut world = World::new();
        let [root, weapon, part, flash, lost] = std::array::from_fn(|_| world.spawn());
        for (e, parent) in [(weapon, root), (part, weapon), (flash, part), (lost, root)] {
            world.insert(e, Parent::new(parent));
        }
        let of = |world: &World, e| (layers().of(world, e), layers().name_of(world, e).to_owned());
        assert_eq!(of(&world, part), (0, "".into()));
        world.insert(weapon, Layer::new("weapon"));
        world.insert(lost, Layer::new("wepaon"));
        assert_eq!(of(&world, root).0, 0);
        assert_eq!(of(&world, flash), (1, "weapon".into()));
        assert_eq!(of(&world, lost), (0, "".into()));
        world.insert(part, Layer::new("hud"));
        assert_eq!((of(&world, part).0, of(&world, flash).0, of(&world, weapon).0), (2, 2, 1));
    }

    #[test]
    fn a_layers_camera_stands_with_the_view_or_at_its_entity() {
        let ecs = Ecs::new();
        let (root, thing) = {
            let mut world = ecs.world_mut();
            let [root, other, thing, weapon, hud, theirs] = std::array::from_fn(|_| world.spawn());
            world.insert(thing, Parent::new(root));
            world.insert(thing, Layer::new("weapon"));
            for (e, scene, layer, place, fov_y) in [
                (theirs, other, "weapon", LayerPlace::View, 0.1),
                (weapon, root, "weapon", LayerPlace::View, 0.5),
                (hud, root, "hud", LayerPlace::Entity, 0.7),
            ] {
                world.insert(e, Parent::new(scene));
                world.insert(e, LayerCamera { layer: layer.into(), place });
                world.insert(e, Camera { fov_y, ..Camera::default() });
                world.insert(e, WorldTransform(Mat4::from_translation(Vec3::X * 9.0)));
            }
            (root, thing)
        };
        let mut cameras = LayerCameraQuery::default();
        cameras.refresh_from(&ecs);
        let view = PlacedCamera::looking_at(Camera::default(), Vec3::Z * 5.0, Vec3::ZERO);
        let world = ecs.world();
        let camera = |layer| layers().camera(layer, &cameras.view(), |e| world.scene_of(e) == root, &view);
        assert!(camera(0).is_none(), "the scene's own");
        let (weapon, _) = camera(1).unwrap();
        assert_eq!((weapon.eye, weapon.rotation, weapon.camera.fov_y), (view.eye, view.rotation, 0.5));
        let (hud, place) = camera(2).unwrap();
        assert_eq!((hud.eye, hud.camera.fov_y, place), (Vec3::X * 9.0, 0.7, LayerPlace::Entity));
        assert_eq!(seen_from(&layers(), &world, &cameras, root, thing, view), weapon);
        assert_eq!(seen_from(&layers(), &world, &cameras, root, root, view), view);
    }
}
