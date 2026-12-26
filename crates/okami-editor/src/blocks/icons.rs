//! [`Icons`]: sprites for what draws nothing of its own.

use std::collections::HashSet;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{EditorOnly, Entity, Parent, Query, Store, WorldTransform};
use okami_preview::icons::EditorIcons;
use okami_sim::voxel::{PixelGrid, VoxelGrid};
use okami_visual::{Camera, CameraQuery, EditorIcon, Icon, Light, glam::Vec3, sprite::SpriteDraw};

use super::{EDITED, Edited, ICONS, PLAY_PHASE, PerTab, Play};

/// How near the view's eye (world units) a camera's icon isn't drawn: from
/// Home the view is the camera's, its icon all over it.
const CAMERA_ICON_NEAR: f32 = 1.5;

/// What has an `EditorIcon`: whether it has a sprite, whether it's a camera.
type Marked = Query<(EditorIcon, Option<SpriteDraw>, Option<Camera>)>;
/// Lights: whether they have a sprite, or an `EditorIcon` of their own.
type Lights = Query<(Light, Option<SpriteDraw>, Option<EditorIcon>)>;
/// Cameras: where, their own icon, their sprite, whether the editor's.
type Cameras = Query<(Camera, Option<WorldTransform>, Option<EditorIcon>, Option<SpriteDraw>, Option<EditorOnly>)>;
/// Voxel grids: whether they have a sprite, or an `EditorIcon` of their own.
type Grids = Query<(VoxelGrid, Option<SpriteDraw>, Option<EditorIcon>)>;
/// Pixel grids, the same.
type PixelGrids = Query<(PixelGrid, Option<SpriteDraw>, Option<EditorIcon>)>;

/// A voxel or pixel grid's icon, unless it has an `EditorIcon` of its own.
const GRID_ICON: EditorIcon = EditorIcon { icon: Icon::Table, color: okami_visual::glam::Vec4::ONE, size: 0.6 };

/// Gives what has an [`EditorIcon`] its sprite (a character of the
/// Codicons font, camera-facing), and lights one without the component (a
/// sun, a bulb, in their colour), and voxel and pixel grids one (a grid, at their
/// corner), and the scene's cameras one (their own `EditorIcon`, else a
/// camera), but not while its tab's view is where it is.
/// Only what has no sprite of its own; the sprite renderer draws them (and
/// picks them). Nothing while playing: the scene is made again from its
/// text on ▶, without them.
#[derive(Ports)]
pub struct Icons {
    icons: Option<EditorIcons>,
    /// The entities given a sprite here.
    given: HashSet<Entity>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    /// Each tab's scene, to find the eye a scene's camera is seen from.
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub marked: In<Marked>,
    #[input]
    pub lights: In<Lights>,
    #[input]
    pub cameras: In<Cameras>,
    #[input]
    pub grids: In<Grids>,
    #[input]
    pub pixel_grids: In<PixelGrids>,
    #[input]
    pub view: In<CameraQuery>,
    #[output]
    pub sprites: Out<Store<SpriteDraw>>,
    /// The entities whose sprite is an icon given here, not the scene's.
    #[output(provides = ICONS)]
    pub icons_given: Out<HashSet<Entity>>,
}

impl Icons {
    /// `icons`: what they're drawn with (`None`: no content to make them).
    pub fn new(icons: Option<EditorIcons>) -> Self {
        Self {
            icons,
            given: HashSet::new(),
            phase: In::default(),
            edited: In::default(),
            parents: In::default(),
            marked: In::default(),
            lights: In::default(),
            cameras: In::default(),
            grids: In::default(),
            pixel_grids: In::default(),
            view: In::default(),
            sprites: Out::default(),
            icons_given: Out::default(),
        }
    }
}

#[okami_block::block]
impl Block for Icons {
    fn process(&mut self, io: &Io) {
        let playing = io.read(self.phase).playing();
        let Some(icons) = &mut self.icons else { return };
        if playing {
            self.given.clear();
            io.write(self.icons_given).clear();
            return;
        }
        // Each tab's eye, by its scene's root.
        let view = io.read(self.view);
        let eyes: Vec<(Entity, Vec3)> =
            io.read(self.edited).iter().filter_map(|(&tab, edited)| Some((edited.root?, super::tab_view(&view, tab).eye))).collect();
        let parents = io.read(self.parents);
        let parents = parents.view();
        let eye_of = |entity: Entity| {
            let root = parents.scene_of(entity);
            eyes.iter().find(|(r, _)| *r == root).map_or(Vec3::splat(f32::INFINITY), |(_, eye)| *eye)
        };
        let mut sprites = io.write(self.sprites);
        let mut seen = HashSet::new();

        // The scene's cameras: shown but where the view is.
        let cameras = io.read(self.cameras);
        for (entity, (_, world, own, sprite, editor)) in cameras.view().iter() {
            if editor.is_some() {
                continue;
            }
            seen.insert(entity);
            let at = world.map_or(Vec3::ZERO, |w| w.matrix().w_axis.truncate());
            let near = at.distance(eye_of(entity)) < CAMERA_ICON_NEAR;
            let given = self.given.contains(&entity);
            if near && given {
                sprites.remove(entity);
                self.given.remove(&entity);
            } else if !near && sprite.is_none() {
                let look = own.copied().unwrap_or(EditorIcon { icon: Icon::DeviceCameraVideo, ..EditorIcon::default() });
                if let Some(sprite) = icons.sprite(&look) {
                    sprites.set(entity, sprite);
                    self.given.insert(entity);
                }
            }
        }
        // What has an EditorIcon (cameras' are above).
        let marked = io.read(self.marked);
        for (entity, (icon, sprite, camera)) in marked.view().iter() {
            seen.insert(entity);
            if sprite.is_none() && camera.is_none()
                && let Some(sprite) = icons.sprite(icon)
            {
                sprites.set(entity, sprite);
                self.given.insert(entity);
            }
        }
        // Lights without one.
        let lights = io.read(self.lights);
        for (entity, (light, sprite, icon)) in lights.view().iter() {
            seen.insert(entity);
            if sprite.is_none() && icon.is_none()
                && let Some(sprite) = icons.light_sprite(light)
            {
                sprites.set(entity, sprite);
                self.given.insert(entity);
            }
        }
        // Voxel and pixel grids without one.
        let (grids, pixel_grids) = (io.read(self.grids), io.read(self.pixel_grids));
        let voxels = grids.view().iter().map(|(e, (_, sprite, icon))| (e, sprite.is_some(), icon.is_some())).collect::<Vec<_>>();
        let pixels = pixel_grids.view().iter().map(|(e, (_, sprite, icon))| (e, sprite.is_some(), icon.is_some())).collect::<Vec<_>>();
        for (entity, sprite, icon) in voxels.into_iter().chain(pixels) {
            seen.insert(entity);
            if !sprite && !icon
                && let Some(sprite) = icons.sprite(&GRID_ICON)
            {
                sprites.set(entity, sprite);
                self.given.insert(entity);
            }
        }
        self.given.retain(|e| seen.contains(e));
        io.write(self.icons_given).clone_from(&self.given);
    }
}
