//! [`Icons`]: sprites for what draws nothing of its own.

use std::collections::{HashMap, HashSet};

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{EditorOnly, Entity, Parent, Query, Store, WorldTransform};
use okami_preview::icons::EditorIcons;
use okami_sim::voxel::{PixelGrid, VoxelGrid};
use okami_visual::{Camera, CameraQuery, EditorIcon, Icon, Light, ParticleEmitter, glam::{Vec3, Vec4}, sprite::SpriteDraw};

use super::{EDITED, Edited, ICONS, PLAY_PHASE, PerTab, Play};

/// How near the view's eye (world units) a camera's icon isn't drawn: from
/// Home the view is the camera's, its icon all over it.
const CAMERA_ICON_NEAR: f32 = 1.5;

/// Cameras: where, their own icon, whether the editor's.
type Cameras = Query<(Camera, Option<WorldTransform>, Option<EditorIcon>, Option<EditorOnly>)>;

/// A voxel or pixel grid's icon, unless it has an `EditorIcon` of its own.
const GRID_ICON: EditorIcon = EditorIcon { icon: Icon::Table, color: Vec4::ONE, size: 0.6 };

/// A particle emitter's icon, unless it has an `EditorIcon` of its own:
/// sparks.
const EMITTER_ICON: EditorIcon = EditorIcon { icon: Icon::SparkleFilled, color: Vec4::new(1.0, 0.72, 0.25, 1.0), size: 0.6 };

/// Gives what has an [`EditorIcon`] its sprite (a character of the
/// Codicons font, camera-facing), and lights one without the component (a
/// sun, a bulb, in their colour), and voxel and pixel grids one (a grid, at their
/// corner), and particle emitters one (sparks; a light's is its bulb), and the scene's cameras one (their own `EditorIcon`, else a
/// camera), but not while its tab's view is where it is.
/// Only what has no sprite of its own; an edit of what an icon is of (a
/// light's colour) changes it; the sprite renderer draws them (and
/// picks them). Nothing while playing: the scene is made again from its
/// text on ▶, without them.
#[derive(Ports)]
pub struct Icons {
    icons: Option<EditorIcons>,
    /// The entities given a sprite here, and it.
    given: HashMap<Entity, SpriteDraw>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    /// Each tab's scene, to find the eye a scene's camera is seen from.
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub marked: In<Query<(EditorIcon,)>>,
    #[input]
    pub lights: In<Query<(Light,)>>,
    #[input]
    pub cameras: In<Cameras>,
    #[input]
    pub grids: In<Query<(VoxelGrid,)>>,
    #[input]
    pub pixel_grids: In<Query<(PixelGrid,)>>,
    #[input]
    pub emitters: In<Query<(ParticleEmitter,)>>,
    /// The sprites there are.
    #[input]
    pub drawn: In<Query<(SpriteDraw,)>>,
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
            given: HashMap::new(),
            phase: In::default(),
            edited: In::default(),
            parents: In::default(),
            marked: In::default(),
            lights: In::default(),
            cameras: In::default(),
            grids: In::default(),
            pixel_grids: In::default(),
            emitters: In::default(),
            drawn: In::default(),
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
        // Who has one, and which, if it hasn't a sprite of its own. (The
        // first said is the one: an `EditorIcon` before a light's.)
        let mut looks: HashMap<Entity, Option<SpriteDraw>> = HashMap::new();

        // The scene's cameras: shown but where the view is.
        for (entity, (_, world, own, editor)) in io.read(self.cameras).view().iter() {
            if editor.is_some() {
                continue;
            }
            let at = world.map_or(Vec3::ZERO, |w| w.matrix().w_axis.truncate());
            let near = at.distance(eye_of(entity)) < CAMERA_ICON_NEAR;
            let look = own.copied().unwrap_or(EditorIcon { icon: Icon::DeviceCameraVideo, ..EditorIcon::default() });
            looks.insert(entity, if near { None } else { icons.sprite(&look) });
        }
        for (entity, (icon,)) in io.read(self.marked).view().iter() {
            looks.entry(entity).or_insert_with(|| icons.sprite(icon));
        }
        for (entity, (light,)) in io.read(self.lights).view().iter() {
            looks.entry(entity).or_insert_with(|| icons.light_sprite(light));
        }
        let (grids, pixel_grids, emitters) = (io.read(self.grids), io.read(self.pixel_grids), io.read(self.emitters));
        for entity in grids.view().iter().map(|(e, _)| e).chain(pixel_grids.view().iter().map(|(e, _)| e)) {
            looks.entry(entity).or_insert_with(|| icons.sprite(&GRID_ICON));
        }
        for (entity, _) in emitters.view().iter() {
            looks.entry(entity).or_insert_with(|| icons.sprite(&EMITTER_ICON));
        }

        let mut sprites = io.write(self.sprites);
        let drawn = io.read(self.drawn);
        let drawn = drawn.view();
        let now = |entity| drawn.get(entity).map(|(sprite,)| sprite);
        // Edited since: one the scene gave a sprite of its own keeps it; one
        // that has no icon now (no light any more) loses its.
        self.given.retain(|&entity, given| {
            let ours = now(entity) == Some(&*given);
            let kept = ours && looks.get(&entity).is_some_and(Option::is_some);
            if ours && !kept {
                sprites.remove(entity);
            }
            kept
        });
        for (entity, look) in looks {
            let Some(look) = look else { continue };
            let changed = match self.given.get(&entity) {
                Some(given) => *given != look,
                None => now(entity).is_none(),
            };
            if changed {
                sprites.set(entity, look.clone());
                self.given.insert(entity, look);
            }
        }
        let mut given = io.write(self.icons_given);
        given.clear();
        given.extend(self.given.keys().copied());
    }
}
