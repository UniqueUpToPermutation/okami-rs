//! [`Sculpt`]: brush mode on a terrain (docs/design/terrain-brushes.md §4 to §6).

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use okami_block::{Block, In, Inbox, Io, Out, Ports};
use okami_ecs::{Entity, Parent, PrefabIndex, Query, Store, WorldTransform};
use okami_geometry::{BRUSH, Collider as _, HeightField, Heights, Placement, Points, QueryContext, Ray};
use okami_protocol::scene::{ComponentText, GroundLayer, PlacedBrush, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent, SculptKind, SculptTip, TabCommand, TabEvent};
use okami_sim::brush::{Ground as Surface, ID, PointBrushes, PrefabBrush, ROTATION, SCALE};
use okami_visual::{
    CameraQuery, CollectionTexture, DebugDraw, DensityTexture, GroundCover, TextureCollection, WeightTexture,
    glam::{Mat4, Vec2, Vec3, Vec4},
    okami_asset::{Density, MAX_PLANTS, Tip, Weights},
    terrain::{Dab, SCULPTED, SculptTool, Sculpted, Stroke, Terrain},
};

use super::{COMMANDS, EDITED, EditedRoot, EditorTab, PLAY_PHASE, POINTER_LEFT, PerTab, Play, SAVED_PICTURES, SCENE_SAID, SIZE, SceneSaid, Selected, TEXTURES_SET, commands_for, paint::local_ray};
use crate::{
    pictures::{self, DENSITY, Picture, Unsaved, WEIGHTS},
    scene::{SceneId, points},
};

/// Dabs are this far apart, in the tip's radius.
const SPACING: f32 = 0.2;
/// At most so many dabs from one pointer event (a jump across the map).
const MOST_DABS: usize = 512;
/// What's let go and hasn't come back from the renderer by then (its tab
/// hidden, the GPU gone) is taken as far as it has.
const GIVE_UP: Duration = Duration::from_secs(3);
/// Held still, the tip goes on: a dab each so long.
const HOLD: Duration = Duration::from_millis(50);
/// Corners of the tip's circle.
const CIRCLE: u32 = 96;

/// Terrains: their heights, where they are.
pub(super) type Terrains = Query<(Terrain, TextureCollection, Option<WorldTransform>)>;

/// What grows on them.
pub(super) type Covers = Query<(GroundCover,)>;

/// What's placed on them.
pub(super) type Brushes = Query<(PointBrushes,)>;

/// The terrain brush mode sculpts in the scene rooted at `root`: the
/// selected one. (The view and the gizmo ask it too, of the same world.)
pub(super) fn sculpted_terrain(root: Option<Entity>, selected: &Query<(Selected,)>, parents: &Query<(Parent,)>, terrains: &Terrains) -> Option<Entity> {
    let active = super::hide_made::active_in(root?, selected, parents)?;
    terrains.view().get(active).filter(|(_, textures, _)| textures.height().is_some()).map(|_| active)
}

/// The layers `terrain`'s material has, for the palette.
pub(super) fn ground_layers(terrains: &Terrains, terrain: Entity) -> Vec<GroundLayer> {
    let terrains = terrains.view();
    let material = terrains.get(terrain).and_then(|(terrain, ..)| terrain.material.get());
    let layers = material.map(|m| m.layers.iter().map(|l| GroundLayer { name: l.name.clone(), image: l.color.path().to_owned() }));
    layers.into_iter().flatten().collect()
}

/// What grows on `terrain`, for the palette.
pub(super) fn ground_plants(covers: &Covers, terrain: Entity) -> Vec<GroundLayer> {
    let covers = covers.view();
    let kinds = covers.get(terrain).map(|(cover,)| &cover.kinds[..]).unwrap_or_default();
    kinds.iter().map(|kind| GroundLayer { name: kind.name.clone(), image: kind.mesh.path().to_owned() }).collect()
}

/// What can be placed on `terrain`, for the palette.
pub(super) fn ground_placed(brushes: &Brushes, terrain: Entity) -> Vec<PlacedBrush> {
    let brushes = brushes.view();
    let palette = brushes.get(terrain).map(|(set,)| &set.palette);
    let prefabs = palette.into_iter().flat_map(|palette| palette.iter()).filter_map(|(number, brush)| Some((number, PrefabBrush::of(brush)?)));
    prefabs.map(|(number, brush)| PlacedBrush { number, name: brush.name().to_owned(), image: brush.prefab }).collect()
}

/// A stroke that's over and changed something: an edit for `apply edits`.
#[derive(Debug, Clone)]
pub struct StrokeDone {
    /// The heights', the paint's or the plants' file, by its path in the content folder.
    pub file: String,
    pub before: Picture,
    pub after: Picture,
    /// The terrain.
    pub entity: Entity,
    /// What its `TextureCollection` has to say besides, if anything: where,
    /// and what (new paint, or another layer in its list).
    pub textures: Option<(Vec<String>, toml::Value)>,
}

/// Each tab's sculpting, on the tab ([`EditorTab`]'s entity).
#[derive(Debug, Clone, Default)]
pub struct SculptState {
    brush: bool,
    tip: SculptTip,
    /// Where the pointer is, and whether Ctrl/Cmd is held.
    hover: Option<(Vec2, bool)>,
    drag: Option<Drag>,
    painting: Option<Painting>,
    placing: Option<Placing>,
    /// Where the stroke being pulled has come to, in the terrain's own space, and when its last dab was.
    /// (Not where the pointer's ray meets the ground now: as it rises, that comes nearer.)
    held: Option<(Vec2, Instant)>,
    /// A press while the last stroke was on its way back, and the pointer since: for when it's there.
    queued: Vec<Pointer>,
    /// A stroke ended last step: `apply edits` takes it in this one, and VS
    /// Code is told before anything asked for after it is done.
    ended: bool,
    /// The strokes done so far (another number, another [`done`](Self::done)).
    pub count: u64,
    pub done: Option<StrokeDone>,
}

impl okami_ecs::Component for SculptState {}

impl SculptState {
    /// A stroke is being pulled, or on its way back from the renderer: what
    /// it makes isn't in the scene yet.
    pub fn is_busy(&self) -> bool {
        self.drag.is_some() || self.painting.is_some() || self.placing.is_some() || self.ended || !self.queued.is_empty()
    }

    /// One is being pulled: the button is down.
    pub fn is_pulled(&self) -> bool {
        self.held.is_some()
    }

    /// The stroke being pulled, on to the places `to` says, given where its last dab on the way was and the tip's
    /// radius. Whether there were any.
    fn pull(&mut self, ground: &Ground, to: impl FnOnce(&mut Vec2, f32) -> Vec<Vec2>) -> bool {
        let mut places = Vec::new();
        if let Some(placing) = &mut self.placing {
            places = to(&mut placing.last, placing.tip.radius);
            placing.pull(ground, &places, false);
        } else if let Some(painting) = &mut self.painting {
            places = to(&mut painting.last, painting.tip.radius);
            painting.pull(ground, &places);
        } else if let Some(drag) = self.drag.as_mut().filter(|d| !d.stroke.done) {
            places = to(&mut drag.last, drag.tip.radius);
            drag.pull(ground, &places);
        }
        !places.is_empty()
    }
}

/// A stroke.
#[derive(Debug, Clone)]
struct Drag {
    terrain: Entity,
    file: String,
    before: Heights,
    /// As far as it has come back.
    now: Heights,
    stroke: Stroke,
    tip: SculptTip,
    /// Where the last dab is, in the terrain's own space.
    last: Vec2,
    /// The height it began at.
    level: f32,
    lower: bool,
    let_go: Option<Instant>,
}

/// What a stroke changes: how much of a layer there is, or of something growing.
#[derive(Debug, Clone)]
enum Ink {
    Layer { texture: WeightTexture, number: u8 },
    /// `others`: the planes of the kinds it takes the place of.
    Plant { texture: DensityTexture, plane: usize, others: Vec<usize>, less: bool },
}

/// A stroke of paint. It's worked out here, and the renderer sent the sections it changes.
#[derive(Debug, Clone)]
struct Painting {
    terrain: Entity,
    /// Its name in the collection (and whether the file has it), and what it's now.
    name: String,
    ink: Ink,
    before: Picture,
    /// The layers, or plants, listed before.
    listed: Option<usize>,
    tip: SculptTip,
    last: Vec2,
    /// Some of it couldn't be painted: four layers there already.
    full: bool,
}

/// At most so many places tried a dab.
const MOST_TRIES: f32 = 64.0;

/// A stroke placing things on it, or taking them away: its `Points`, live.
#[derive(Debug, Clone)]
struct Placing {
    terrain: Entity,
    /// Its place in the file.
    index: usize,
    brush: PrefabBrush,
    /// How far apart each of its brushes' are, by number.
    spacings: HashMap<u32, f32>,
    /// Their numbers when none is said.
    usual: u32,
    points: Points,
    changed: bool,
    tip: SculptTip,
    last: Vec2,
    erase: bool,
    /// The next point's lasting number.
    next: u32,
    /// The dabs so far: none falls where another stroke's did.
    random: u64,
}

impl Placing {
    /// From 0 to 1, another each time. (SplitMix64: the same stroke again places the same.)
    fn chance(&mut self) -> f32 {
        self.random = self.random.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.random;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }

    fn spacing(&self, number: u32) -> f32 {
        self.spacings.get(&number).copied().unwrap_or(0.0)
    }

    /// At the places `at`. `first`: where the stroke began, one goes right there.
    fn pull(&mut self, ground: &Ground, at: &[Vec2], first: bool) {
        let Some(surface) = Surface::of(ground.heights.clone(), ground.size).filter(|_| !at.is_empty()) else { return };
        let radius = self.tip.radius;
        let places: Vec<Vec2> = self.points.positions.iter().map(|p| Vec2::new(p.x, p.z)).collect();
        let numbers = self.points.channels.get::<u32>(BRUSH).unwrap_or_default();
        let number = |i: usize| numbers.get(i).copied().filter(|&n| n != 0).unwrap_or(self.usual);
        let own = self.tip.brush;
        if self.erase {
            let under = |i: u32| number(i as usize) == own && at.iter().any(|at| at.distance(places[i as usize]) <= radius);
            let left = points::without(&self.points, under);
            self.changed |= left.positions.len() != places.len();
            self.points = left;
            return;
        }
        let spacing = self.spacing(own);
        // Those anything new could be too near: around the dabs.
        let reach = Vec2::splat(radius + spacing);
        let (low, high) = at.iter().fold((at[0], at[0]), |(low, high), at| (low.min(*at), high.max(*at)));
        let (low, high) = (low - reach, high + reach);
        let around = places.iter().enumerate().filter(|(_, p)| p.cmpge(low).all() && p.cmple(high).all());
        // (Of two kinds, the lesser: bushes stand between trees.)
        let mut near: Vec<(Vec2, f32)> = around.map(|(i, p)| (*p, self.spacing(number(i)).min(spacing))).collect();
        let mut new: Vec<Vec2> = Vec::new();
        let few = radius <= spacing;
        for (dab, &middle) in at.iter().enumerate() {
            let tries = (self.tip.strength * (radius / spacing).powi(2)).min(MOST_TRIES);
            let tries = tries as usize + usize::from(self.chance() < tries.fract());
            for i in 0..=tries {
                let place = if i == 0 {
                    // Right there: where it began, or under a tip there's room for only one in.
                    if !few && !(first && dab == 0) {
                        continue;
                    }
                    middle
                } else {
                    let out = self.chance().sqrt();
                    let place = middle + Vec2::from_angle(self.chance() * std::f32::consts::TAU) * out * radius;
                    // Fewer towards its edge.
                    let fade = ((1.0 - out) / self.tip.softness.max(1e-3)).min(1.0);
                    if self.chance() > fade {
                        continue;
                    }
                    place
                };
                let place = (place * 1000.0).round() / 1000.0;
                let steep = || surface.normal(place).y.clamp(-1.0, 1.0).acos().to_degrees() > self.brush.steepest;
                if near.iter().any(|(other, least)| other.distance(place) < *least) || !surface.has(place) || steep() {
                    continue;
                }
                near.push((place, spacing));
                new.push(place);
            }
        }
        if !new.is_empty() {
            self.add(&new);
        }
    }

    /// Points at `places`, each turned some way, of some size, with a lasting number.
    fn add(&mut self, places: &[Vec2]) {
        self.changed = true;
        let count = self.points.positions.len();
        let picks: Vec<(u32, u32)> = (0..count as u32).map(|i| (0, i)).chain(places.iter().map(|_| (1, 0))).collect();
        let mut channels = okami_geometry::Channels::gathered(&[&self.points.channels], &picks);
        let positions = self.points.positions.iter().copied().chain(places.iter().map(|at| Vec3::new(at.x, 0.0, at.y))).collect();
        let (mut ids, mut numbers) = (channels.get::<u32>(ID).unwrap_or_default().to_vec(), channels.get::<u32>(BRUSH).unwrap_or_default().to_vec());
        let filled = |name: &str, usual: Vec3| channels.get::<Vec3>(name).map_or_else(|| vec![usual; picks.len()], <[Vec3]>::to_vec);
        let (mut rotations, mut scales) = (filled(ROTATION, Vec3::ZERO), filled(SCALE, Vec3::ONE));
        ids.resize(picks.len(), 0);
        numbers.resize(picks.len(), 0);
        let [least, most] = self.brush.size;
        for i in count..picks.len() {
            let size = ((least + (most - least) * self.chance()) * 100.0).round() / 100.0;
            (ids[i], numbers[i]) = (self.next, self.tip.brush);
            self.next += 1;
            rotations[i] = Vec3::Y * (self.chance() * 360.0).floor();
            scales[i] = Vec3::splat(if size > 0.0 { size } else { 1.0 });
        }
        // (A value for each: none is refused.)
        channels.set(ID, ids);
        channels.set(BRUSH, numbers);
        channels.set(ROTATION, rotations);
        channels.set(SCALE, scales);
        self.points = Points { positions, channels };
    }

    /// The edit it is, if it changed anything: `reshaped`, as the other tools'.
    fn done(&self) -> Option<SceneEvent> {
        let Some(toml::Value::Table(table)) = self.changed.then(|| toml::Value::try_from(&self.points).ok()).flatten() else { return None };
        let components = vec![ComponentText { name: "Points".into(), text: super::component_lines(&table) }];
        Some(SceneEvent::Reshaped { entity: self.index, components, more: false })
    }
}

/// A terrain as the tool sees it.
struct Ground {
    size: Vec3,
    world: Mat4,
    heights: Heights,
}

impl Ground {
    /// Where the ray through pixel `at` meets it, in its own space.
    fn hit(&self, view: &okami_visual::PlacedCamera, viewport: Vec2, at: Vec2) -> Option<Vec3> {
        let (origin, direction) = local_ray(self.world, view, viewport, at)?;
        let field = HeightField::new(self.heights.clone(), self.size)?;
        let ray = Ray { origin, dir: direction.normalize() };
        Some(field.raycast(&Placement::IDENTITY, ray, f32::INFINITY, &mut QueryContext::default())?.point)
    }

    /// Samples in a metre, across and down.
    fn per_metre(&self) -> Vec2 {
        (self.heights.size() - 1).as_vec2() / Vec2::new(self.size.x, self.size.z)
    }

    /// A place (x, z) in samples.
    fn sample(&self, at: Vec2) -> Vec2 {
        (at / Vec2::new(self.size.x, self.size.z) + 0.5) * (self.heights.size() - 1).as_vec2()
    }

    fn dab(&self, drag: &Drag, at: Vec2) -> Dab {
        let SculptTip { kind, radius, strength, softness, .. } = drag.tip;
        let metre = 65535.0 / self.size.y.max(1e-3);
        let amount = match kind {
            SculptKind::Raise => strong(strength) * radius * 0.04 * metre * if drag.lower { -1.0 } else { 1.0 },
            SculptKind::Noise => strong(strength) * radius * 0.03 * metre,
            SculptKind::Flatten => most(strength),
            SculptKind::Smooth => strength,
            SculptKind::Erode => strong(strength) * 1.5,
            SculptKind::Paint | SculptKind::Plant | SculptKind::Place => 0.0,
        };
        let level = match kind {
            // (Cells that aren't square: about.)
            SculptKind::Erode => metre / (self.per_metre().element_sum() * 0.5),
            _ => drag.level * metre,
        };
        Dab { middle: self.sample(at), radius: self.per_metre() * radius, softness, amount, level }
    }

    /// The tip, lying on it: where it ends, and, fainter, where it begins to fade out.
    fn draw(&self, draw: &mut DebugDraw, root: Entity, at: Vec2, tip: &SculptTip, color: Vec4) {
        self.circle(draw, root, at, tip.radius, 2.0, color);
        let whole = 1.0 - tip.softness;
        // (Too near the other, or to the middle, it's only a blot.)
        if (0.03..0.99).contains(&whole) {
            self.circle(draw, root, at, tip.radius * whole, 1.5, color.truncate().extend(color.w * 0.6));
        }
    }

    fn circle(&self, draw: &mut DebugDraw, root: Entity, at: Vec2, radius: f32, width: f32, color: Vec4) {
        let point = |i: u32| {
            let at = at + Vec2::from_angle(i as f32 / CIRCLE as f32 * std::f32::consts::TAU) * radius;
            let height = self.heights.between(self.sample(at)) * self.size.y;
            self.world.transform_point3(Vec3::new(at.x, height, at.y))
        };
        let layer = &mut draw.scene(root).on_top;
        for i in 0..CIRCLE {
            layer.line_width(point(i), point(i + 1), width, color);
        }
    }
}

/// How much a tip of `strength` does: fine at the low end, and at the top four times what an even
/// slider would.
fn strong(strength: f32) -> f32 {
    strength * (1.0 + 3.0 * strength * strength)
}

/// The same for what goes part of the way somewhere: all of it at the top, and no further.
fn most(strength: f32) -> f32 {
    strength * (0.5 + 0.5 * strength)
}

/// Places [`SPACING`] of the tip's `radius` apart from `last` on to `to`; `last` is then the last of them.
fn along(last: &mut Vec2, to: Vec2, radius: f32) -> impl Iterator<Item = Vec2> + use<> {
    let gap = (radius * SPACING).max(1e-3);
    let steps = ((to.distance(*last) / gap) as usize).min(MOST_DABS);
    let (from, step) = (*last, (to - *last).normalize_or_zero() * gap);
    *last += step * steps as f32;
    (1..=steps).map(move |i| from + step * i as f32)
}

impl Ink {
    /// What it is now.
    fn now(&self) -> Option<Picture> {
        match self {
            Self::Layer { texture, .. } => texture.weights().cloned().map(Picture::Weights),
            Self::Plant { texture, .. } => texture.density().cloned().map(Picture::Density),
        }
    }

    fn file(&self) -> &str {
        match self {
            Self::Layer { texture, .. } => texture.file.path(),
            Self::Plant { texture, .. } => texture.file.path(),
        }
    }

    /// What its file is used for (`use`), what it calls its list of names, and that.
    fn list(&self) -> (&'static str, &'static str, &[String]) {
        match self {
            Self::Layer { texture, .. } => ("weights", "layers", &texture.layers),
            Self::Plant { texture, .. } => ("density", "kinds", &texture.kinds),
        }
    }

    fn texture(self) -> CollectionTexture {
        match self {
            Self::Layer { texture, .. } => CollectionTexture::Weights(texture),
            Self::Plant { texture, .. } => CollectionTexture::Density(texture),
        }
    }
}

impl Painting {
    fn pull(&mut self, ground: &Ground, at: &[Vec2]) {
        let (radius, softness, strength) = (ground.per_metre() * self.tip.radius, self.tip.softness, self.tip.strength);
        let tips = at.iter().map(|&at| Tip { middle: ground.sample(at), radius, softness });
        match &mut self.ink {
            Ink::Layer { texture, number } => {
                let Some(mut weights) = texture.weights().cloned() else { return };
                for tip in tips {
                    self.full |= !weights.paint(&tip, *number, most(strength));
                }
                texture.set_changed(Some(weights));
            }
            Ink::Plant { texture, plane, others, less } => {
                let Some(mut density) = texture.density().cloned() else { return };
                let much = strength * (0.25 + 0.5 * strength) * if *less { -1.0 } else { 1.0 };
                for tip in tips {
                    density.paint(*plane, &tip, much);
                    for &other in others.iter() {
                        density.paint(other, &tip, -much);
                    }
                }
                texture.set_changed(Some(density));
            }
        }
    }

    /// The edit it is, if it changed anything.
    fn done(self) -> Option<StrokeDone> {
        let after = self.ink.now()?;
        if after.is(&self.before) {
            return None;
        }
        let file = self.ink.file().to_owned();
        let (usage, list, names) = self.ink.list();
        let listed = || toml::Value::Array(names.iter().cloned().map(toml::Value::String).collect());
        let textures = match self.listed {
            Some(before) if before == names.len() => None,
            Some(_) => Some((vec!["textures".into(), self.name.clone(), list.into()], listed())),
            None => {
                let text = |text: &str| toml::Value::String(text.into());
                let table = toml::Table::from_iter([("file".into(), text(&file)), ("use".into(), text(usage)), (list.into(), listed())]);
                Some((vec!["textures".into(), self.name.clone()], toml::Value::Table(table)))
            }
        };
        Some(StrokeDone { file, before: self.before, after, entity: self.terrain, textures })
    }
}

impl Drag {
    /// A dab at each of `places` (in the terrain's own space).
    fn pull(&mut self, ground: &Ground, places: &[Vec2]) {
        let dabs: Vec<Dab> = places.iter().map(|&at| ground.dab(self, at)).collect();
        if !dabs.is_empty() {
            Arc::make_mut(&mut self.stroke.dabs).extend(dabs);
        }
    }

    fn let_go(&mut self) {
        self.stroke.done = true;
        self.let_go.get_or_insert_with(Instant::now);
    }
}

/// Brush mode with a terrain selected: a left press and its drag pull the
/// tip over the ground (raise, Ctrl/Cmd lower; flatten, to the height it
/// began at; smooth; noise; erode), a dab each [`SPACING`] of it, and while it's
/// held still one each [`HOLD`]. The dabs go to
/// the renderer on the terrain's [`TextureCollection`], with the scene's
/// other changes; the GPU works them out, and the heights come back by
/// mail ([`SCULPTED`]): put on the collection as they come, and once the
/// stroke is over an edit of the scene's (`apply edits` takes it from the
/// [`SculptState`]), undone like any other.
///
/// Its tool `paint` changes the ground's layers instead (Ctrl/Cmd: back to the material's
/// first): worked out here, as its weights are small and every section's four have to agree
/// with its neighbours'. `plant` changes how much grows there (Ctrl/Cmd: less of it).
/// A terrain never painted gets a file for it, beside its heights'.
///
/// `place` puts things on it: trees, boulders, each a point of its [`Points`] (its
/// `PointBrushes` make a prefab there), at random under the tip but no nearer to each other than
/// their brush says; Ctrl/Cmd takes away what the chosen brush made. Live: the sim's point
/// brushes make them as the points come; once it's over, `reshaped`, an edit as the other tools'.
///
/// Every step each terrain is given its heights and paint as its scene has them
/// ([`SceneModel::pictures`](crate::scene::SceneModel)), the play's copy too: or as another
/// scene last saved them, if this one has changed none. A heightmap is one
/// open scene's to change at a time.
#[derive(Ports)]
pub struct Sculpt {
    /// The project's content folder: only its pictures can be changed.
    content: PathBuf,
    /// Paint named by scenes, whose files are made when they're saved.
    unsaved: Vec<Unsaved>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = POINTER_LEFT)]
    pub pointer: In<PerTab<Vec<Pointer>>>,
    #[input(requests = SIZE)]
    pub size: In<HashMap<String, (u32, u32)>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<super::Edited>>,
    #[input(requests = SCENE_SAID)]
    pub scenes: In<PerTab<SceneSaid>>,
    #[input(requests = SAVED_PICTURES)]
    pub saved: In<HashMap<String, Picture>>,
    #[input(requests = TEXTURES_SET)]
    pub set: In<Vec<Entity>>,
    /// Which of the scene's each entity is.
    #[input]
    pub indices: In<Query<(PrefabIndex,)>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<SculptState>)>>,
    #[input]
    pub roots: In<Query<(EditedRoot,)>>,
    #[input]
    pub selected: In<Query<(Selected,)>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[input]
    pub terrains: In<Terrains>,
    #[input]
    pub covers: In<Covers>,
    #[input]
    pub brushes: In<Brushes>,
    #[input]
    pub points: In<Query<(Points,)>>,
    #[input]
    pub collections: In<Query<(TextureCollection,)>>,
    #[input]
    pub cameras: In<CameraQuery>,
    #[inbox(requests = SCULPTED)]
    pub sculpted: Inbox<Sculpted>,
    #[output]
    pub states: Out<Store<SculptState>>,
    #[output]
    pub write: Out<Store<TextureCollection>>,
    #[output]
    pub write_points: Out<Store<Points>>,
    #[output]
    pub draw: Out<DebugDraw>,
    #[output]
    pub events: Out<Vec<TabEvent>>,
}

impl Sculpt {
    pub fn new(content: PathBuf) -> Self {
        Self {
            content,
            unsaved: Vec::new(),
            commands: In::default(),
            pointer: In::default(),
            size: In::default(),
            phase: In::default(),
            edited: In::default(),
            scenes: In::default(),
            saved: In::default(),
            set: In::default(),
            indices: In::default(),
            tabs: In::default(),
            roots: In::default(),
            selected: In::default(),
            parents: In::default(),
            terrains: In::default(),
            covers: In::default(),
            brushes: In::default(),
            points: In::default(),
            collections: In::default(),
            cameras: In::default(),
            sculpted: Inbox::default(),
            states: Out::default(),
            write: Out::default(),
            write_points: Out::default(),
            draw: Out::default(),
            events: Out::default(),
        }
    }

    /// Why `file` can't be sculpted in `tab`, if so.
    fn refusal(&self, io: &Io, tab: Entity, file: &str) -> Option<String> {
        let (scenes, tabs) = (io.read(self.scenes), io.read(self.tabs));
        let own = scenes.get(&tab).is_some_and(|said| said.scene.pictures.contains_key(file)); // (there once it's saved)
        if !is_picture(&self.content, file) && !own {
            return Some(format!("{file} isn't a picture in this project's content folder: it can't be changed"));
        }
        let pulled = |other: Entity| {
            tabs.view().get(other).and_then(|(_, s)| s).is_some_and(|s| {
                s.drag.as_ref().is_some_and(|d| d.file == file) || s.painting.as_ref().is_some_and(|p| p.ink.file() == file)
            })
        };
        let taken = scenes.iter().any(|(&other, said)| other != tab && (said.scene.pictures.contains_key(file) || pulled(other)));
        taken.then(|| format!("{file} is being changed in another open scene: save and close that one first"))
    }

    /// A stroke of paint on `terrain`, beginning: `Err`, why it can't be. `fade`: Ctrl/Cmd is held.
    fn begin(&mut self, io: &Io, tab: Entity, root: Option<Entity>, terrain: Entity, tip: &SculptTip, fade: bool) -> Result<Painting, String> {
        let terrains = io.read(self.terrains);
        let terrains = terrains.view();
        let (ground, textures, _) = terrains.get(terrain).ok_or("the terrain is gone")?;
        let samples = textures.heights().ok_or("The terrain's heights haven't loaded")?.size();
        let (name, ink, listed) = if tip.kind == SculptKind::Plant {
            let covers = io.read(self.covers);
            let covers = covers.view();
            let kinds = covers.get(terrain).map(|(cover,)| &cover.kinds[..]).unwrap_or_default();
            if kinds.is_empty() {
                return Err("Nothing grows on this terrain: give it a GroundCover, with what can".into());
            }
            let Some(kind) = kinds.iter().find(|kind| kind.name == tip.plant) else {
                return Err("Choose what to plant: what grows on the terrain is in the Brush Palette".into());
            };
            let there = textures.textures.iter().find_map(|(name, t)| if let CollectionTexture::Density(t) = t { Some((name.clone(), t.clone())) } else { None });
            let (name, mut texture, listed) = match there {
                Some((name, texture)) => (name, texture.clone(), Some(texture.kinds.len())),
                None => {
                    let blank = Picture::Density(Density::new(samples).ok_or("The terrain is too big to plant")?);
                    let Some(Unsaved::Density(file)) = self.make(io, tab, textures, DENSITY, &blank)? else { return Err("no file for it".into()) };
                    (spare(textures, "density"), DensityTexture::new(file, Vec::new()), None)
                }
            };
            let plane = place(&mut texture.kinds, &tip.plant);
            // Those it takes the place of, if there can be any of them: planted, or growing by themselves.
            // (Less of it doesn't say which of them there's to be more of.)
            let mut others = Vec::new();
            for other in kinds.iter().filter(|other| !fade && !kind.group.is_empty() && other.group == kind.group && other.name != kind.name) {
                if !other.grows_on.is_empty() || texture.kinds.contains(&other.name) {
                    others.push(place(&mut texture.kinds, &other.name));
                }
            }
            if texture.kinds.len() > MAX_PLANTS {
                return Err(format!("This ground has been planted with {MAX_PLANTS} kinds: there's no room for another"));
            }
            (name, Ink::Plant { texture, plane, others, less: fade }, listed)
        } else {
            let material = ground.material.get().ok_or("The terrain's material hasn't loaded")?;
            let Some(first) = material.layers.first() else {
                return Err("This terrain's material has no layers to paint with: its generator's [[layers]] are".into());
            };
            let layer = if fade { &first.name } else { &tip.layer };
            if !material.layers.iter().any(|l| l.name == *layer) {
                return Err("Choose what to paint: one of the terrain's layers in the Brush Palette".into());
            }
            let there = textures.textures.iter().find_map(|(name, t)| if let CollectionTexture::Weights(t) = t { Some((name.clone(), t.clone())) } else { None });
            let (name, mut texture, listed) = match there {
                Some((name, texture)) => (name, texture.clone(), Some(texture.layers.len())),
                None => {
                    let blank = Picture::Weights(Weights::new(samples).ok_or("The terrain is too big to paint")?);
                    let Some(Unsaved::Weights(file)) = self.make(io, tab, textures, WEIGHTS, &blank)? else { return Err("no file for it".into()) };
                    (spare(textures, "weights"), WeightTexture::new(file, vec![first.name.clone()]), None)
                }
            };
            let number = u8::try_from(place(&mut texture.layers, layer) + 1);
            let number = number.map_err(|_| "This ground has been painted with 255 layers: there's no number for another")?;
            (name, Ink::Layer { texture, number }, listed)
        };
        let file = ink.file().to_owned();
        if let Some(refusal) = listed.and_then(|_| self.refusal(io, tab, &file)) {
            return Err(refusal);
        }
        let before = ink.now().ok_or_else(|| format!("{file} hasn't loaded"))?;
        let of = match &before {
            Picture::Weights(weights) => weights.samples(),
            Picture::Density(density) => density.samples(),
            Picture::Heights(heights) => heights.size(),
        };
        if of != samples {
            return Err(format!("{file} is paint for ground of {of} samples, and this has {samples}"));
        }
        if listed != Some(ink.list().2.len()) {
            // Something its `TextureCollection` is to say: the scene's file has to have it.
            let index = io.read(self.indices).view().get(terrain).filter(|(at,)| Some(at.instance) == root).map(|(at,)| SceneId(at.index));
            let scenes = io.read(self.scenes);
            let scene = scenes.get(&tab).zip(index).and_then(|(said, id)| said.scene.get(id).ok());
            if scene.is_none_or(|e| e.component("TextureCollection").is_none()) {
                return Err("This terrain is a prefab's: open that to paint it".into());
            }
        }
        Ok(Painting { terrain, name, ink, before, listed, tip: tip.clone(), last: Vec2::ZERO, full: false })
    }

    /// A stroke placing things on `terrain`, beginning: `Err`, why it can't be.
    fn begin_placing(&self, io: &Io, tab: Entity, root: Option<Entity>, terrain: Entity, tip: &SculptTip, erase: bool) -> Result<Placing, String> {
        let brushes = io.read(self.brushes);
        let brushes = brushes.view();
        let (set,) = brushes.get(terrain).ok_or("Nothing can be placed on this terrain yet: add a prefab in the Brush Palette")?;
        let brush = set.palette.get(tip.brush).ok_or("Choose what to place: what can be is in the Brush Palette")?;
        let brush = PrefabBrush::of(brush).ok_or("Only brushes of the type `prefab` are placed by hand")?;
        let index = io.read(self.indices).view().get(terrain).filter(|(at,)| Some(at.instance) == root).map(|(at,)| at.index);
        let scenes = io.read(self.scenes);
        let scene = &scenes.get(&tab).ok_or("the scene isn't open")?.scene;
        let index = index.filter(|&i| scene.get(SceneId(i)).is_ok_and(|e| e.component("Terrain").is_some()));
        let index = index.ok_or("This terrain is a prefab's: open that to place things on it")?;
        let spacings = set.palette.iter().filter_map(|(number, brush)| Some((number, PrefabBrush::of(brush)?.spacing)));
        let spacings = spacings.map(|(number, spacing)| (number, if spacing.is_finite() { spacing.max(0.05) } else { 1.0 })).collect();
        let mut points = io.read(self.points).view().get(terrain).map(|(points,)| points.clone()).unwrap_or_default();
        let count = points.positions.len() as u32;
        if points.channels.get::<u32>(ID).is_none() {
            points.channels.set(ID, (1..=count).collect::<Vec<_>>());
        }
        let ids = points.channels.get::<u32>(ID).unwrap_or_default().iter().copied();
        let named = points::overrides(scene, SceneId(index)).map(|(_, point)| point);
        let next = ids.chain(named).max().unwrap_or(0).saturating_add(1);
        Ok(Placing {
            terrain,
            index: index as usize,
            brush,
            spacings,
            usual: set.brush,
            points,
            changed: false,
            tip: tip.clone(),
            last: Vec2::ZERO,
            erase,
            next,
            random: u64::from(next),
        })
    }

    /// A file for `blank`, beside the terrain's heights', whose name ends in `ending`: one nobody has, on disk
    /// or about to. It's written once the scene is saved.
    fn make(&mut self, io: &Io, tab: Entity, textures: &TextureCollection, ending: &str, blank: &Picture) -> Result<Option<Unsaved>, String> {
        let heights = textures.height().map(|t| t.file.path()).unwrap_or_default();
        let stem = heights.strip_suffix(".heightmap.png").filter(|_| !heights.contains(['#', ':'])).ok_or("The terrain's heights aren't in a .heightmap.png")?;
        let scenes = io.read(self.scenes);
        let elsewhere = |file: &str| scenes.iter().any(|(&other, said)| other != tab && said.scene.pictures.contains_key(file));
        let names = std::iter::once(format!("{stem}{ending}")).chain((2..).map(|n| format!("{stem}_{n}{ending}")));
        let file = names.into_iter().find(|file| !self.content.join(file).exists() && !elsewhere(file)).unwrap_or_default();
        let made = Unsaved::new(&file, blank);
        self.unsaved.extend(made.clone());
        Ok(made)
    }

    /// The tab's strokes in this step. One that's over: its terrain, as it
    /// left it.
    fn sculpt_tab(&mut self, io: &Io, tab: Entity, id: &str, mail: &[Sculpted], state: &mut SculptState, events: &mut Vec<SceneEvent>) -> Option<(Entity, Over)> {
        let mut finished = None;
        state.ended = false;
        for command in commands_for(&io.read(self.commands), id) {
            match command {
                SceneCommand::Brush { on } => state.brush = *on,
                SceneCommand::Sculpt(tip) => state.tip = tip.clone().sane(),
                _ => {}
            }
        }
        // What came back.
        if let Some(drag) = &mut state.drag {
            let mut over = drag.let_go.is_some_and(|at| at.elapsed() > GIVE_UP);
            for made in mail.iter().filter(|made| made.stroke == drag.stroke.id) {
                drag.now = made.heights.clone();
                over |= made.done;
            }
            if over && let Some(drag) = state.drag.take() {
                // (By section: one only touched is the one it was.)
                if drag.now.changed(&drag.before).is_none_or(|sections| !sections.is_empty()) {
                    state.count += 1;
                    state.ended = true;
                    finished = Some((drag.terrain, Over::Heights(drag.now.clone())));
                    let (before, after) = (Picture::Heights(drag.before), Picture::Heights(drag.now));
                    state.done = Some(StrokeDone { file: drag.file, before, after, entity: drag.terrain, textures: None });
                }
            }
        }

        let phase = io.read(self.phase).of(id);
        let edited = io.read(self.edited).get(&tab).copied().unwrap_or_default();
        let terrains = io.read(self.terrains);
        let active = (state.brush && !phase.playing() && io.read(self.scenes).contains_key(&tab))
            .then(|| sculpted_terrain(edited.root, &io.read(self.selected), &io.read(self.parents), &terrains))
            .flatten();
        let target = state.drag.as_ref().map(|d| d.terrain).or(state.painting.as_ref().map(|p| p.terrain)).or(state.placing.as_ref().map(|p| p.terrain)).or(active);
        let ground = target.and_then(|entity| {
            let terrains = terrains.view();
            let (terrain, textures, world) = terrains.get(entity)?;
            let heights = state.drag.as_ref().map_or_else(|| textures.heights().cloned(), |d| Some(d.now.clone()))?;
            let size = Vec3::new(terrain.size.x, terrain.height, terrain.size.y);
            (size.is_finite() && size.min_element() > 0.0).then(|| {
                let file = textures.height().map(|t| t.file.path().to_owned()).unwrap_or_default();
                (entity, file, Ground { size, world: world.map_or(Mat4::IDENTITY, |w| w.matrix()), heights })
            })
        });
        // Brush mode off, playing, the terrain gone: no more of it.
        let stopped = !state.brush || phase.playing() || ground.is_none();
        let mut painted = state.painting.is_some() && stopped;
        let mut placed = state.placing.is_some() && stopped;
        let mut pulled = false;
        if let Some(drag) = state.drag.as_mut().filter(|_| stopped) {
            drag.let_go();
        }
        let (width, height) = io.read(self.size).get(id).copied().unwrap_or(crate::module::SIZE);
        let viewport = Vec2::new(width as f32, height as f32);
        let view = super::tab_view(&io.read(self.cameras), tab);
        let pointers = io.read(self.pointer);
        let queued = std::mem::take(&mut state.queued);
        if stopped {
            state.held = None;
        }
        let mut dabbed = false;
        for pointer in queued.iter().filter(|_| !stopped).chain(pointers.get(&tab).into_iter().flatten()) {
            let at = Vec2::new(pointer.x, pointer.y);
            state.hover = match pointer.kind {
                PointerKind::Leave => None,
                PointerKind::Wheel => state.hover,
                _ => Some((at, pointer.ctrl)),
            };
            let Some((entity, file, ground)) = &ground else { continue };
            let presses = pointer.kind == PointerKind::Down && pointer.button == PointerButton::Left && !pointer.shift && !pointer.space && active.is_some();
            // One still on its way back: this one begins once that's there.
            if !state.queued.is_empty() || presses && state.is_busy() {
                state.queued.push(*pointer);
                continue;
            }
            match pointer.kind {
                PointerKind::Down if presses => {
                    let Some(hit) = ground.hit(&view, viewport, at) else { continue };
                    let here = Vec2::new(hit.x, hit.z);
                    if state.tip.kind == SculptKind::Place {
                        match self.begin_placing(io, tab, edited.root, *entity, &state.tip, pointer.ctrl) {
                            Ok(mut placing) => {
                                placing.last = here;
                                placing.pull(ground, &[here], true);
                                pulled = true;
                                state.held = Some((here, Instant::now()));
                                state.placing = Some(placing);
                            }
                            Err(message) => events.push(SceneEvent::Refused { message }),
                        }
                        continue;
                    }
                    if matches!(state.tip.kind, SculptKind::Paint | SculptKind::Plant) {
                        match self.begin(io, tab, edited.root, *entity, &state.tip, pointer.ctrl) {
                            Ok(mut painting) => {
                                painting.last = here;
                                painting.pull(ground, &[here]);
                                state.held = Some((here, Instant::now()));
                                state.painting = Some(painting);
                            }
                            Err(message) => events.push(SceneEvent::Refused { message }),
                        }
                        continue;
                    }
                    if let Some(message) = self.refusal(io, tab, file) {
                        events.push(SceneEvent::Refused { message });
                        continue;
                    }
                    static STROKES: AtomicU64 = AtomicU64::new(1);
                    let tool = match state.tip.kind {
                        SculptKind::Raise | SculptKind::Paint | SculptKind::Plant | SculptKind::Place => SculptTool::Raise,
                        SculptKind::Flatten => SculptTool::Flatten,
                        SculptKind::Smooth => SculptTool::Smooth,
                        SculptKind::Noise => SculptTool::Noise,
                        SculptKind::Erode => SculptTool::Erode,
                    };
                    let mut drag = Drag {
                        terrain: *entity,
                        file: file.clone(),
                        before: ground.heights.clone(),
                        now: ground.heights.clone(),
                        stroke: Stroke { id: STROKES.fetch_add(1, Ordering::Relaxed), tool, dabs: Arc::default(), done: false },
                        tip: state.tip.clone(),
                        last: here,
                        level: hit.y,
                        lower: pointer.ctrl,
                        let_go: None,
                    };
                    let first = ground.dab(&drag, drag.last);
                    Arc::make_mut(&mut drag.stroke.dabs).push(first);
                    state.drag = Some(drag);
                    state.held = Some((here, Instant::now()));
                }
                PointerKind::Move => {
                    if let Some((_, when)) = state.held
                        && let Some(hit) = ground.hit(&view, viewport, at)
                    {
                        let here = Vec2::new(hit.x, hit.z);
                        let any = state.pull(ground, |last, radius| along(last, here, radius).collect());
                        dabbed |= any;
                        pulled |= any;
                        state.held = Some((here, when));
                    }
                }
                PointerKind::Up | PointerKind::Leave => {
                    state.held = None;
                    painted |= state.painting.is_some();
                    placed |= state.placing.is_some();
                    if let Some(drag) = &mut state.drag {
                        drag.let_go();
                    }
                }
                _ => {}
            }
        }

        // Held still: on, where it is.
        if let (Some((here, when)), Some((_, _, ground))) = (state.held, &ground) {
            if !dabbed && when.elapsed() >= HOLD {
                dabbed = state.pull(ground, |_, _| vec![here]);
                pulled |= dabbed;
            }
            if dabbed {
                state.held = Some((here, Instant::now()));
            }
        }

        if let Some(placing) = state.placing.as_ref().filter(|placing| pulled && placing.changed) {
            io.write(self.write_points).set(placing.terrain, placing.points.clone());
        }
        if placed && let Some(placing) = state.placing.take() {
            state.ended = placing.changed;
            events.extend(placing.done());
        }
        if painted && let Some(painting) = state.painting.take() {
            if painting.full {
                let message = "Some of this ground has four layers already, as many as a section can: paint over one of them first".into();
                events.push(SceneEvent::Refused { message });
            }
            let (terrain, name, texture) = (painting.terrain, painting.name.clone(), painting.ink.clone().texture());
            if let Some(done) = painting.done() {
                state.count += 1;
                state.ended = true;
                finished = Some((terrain, Over::Paint(name, texture)));
                state.done = Some(done);
            }
        }

        // The tip, on the ground under the pointer.
        if let (Some((at, ctrl)), Some((_, _, ground)), Some(root), Some(_)) = (state.hover, &ground, edited.root, active)
            && let Some(hit) = ground.hit(&view, viewport, at)
        {
            let lower = state.drag.as_ref().map(|d| d.lower).or(state.placing.as_ref().map(|p| p.erase)).unwrap_or(ctrl);
            let lower = lower && !matches!(state.tip.kind, SculptKind::Flatten | SculptKind::Smooth | SculptKind::Noise | SculptKind::Erode);
            let color = if lower { Vec4::new(1.0, 0.35, 0.2, 1.0) } else { Vec4::new(0.3, 0.8, 1.0, 1.0) };
            ground.draw(&mut io.write(self.draw), root, Vec2::new(hit.x, hit.z), &state.tip, color);
        }
        finished
    }
}

/// Whether `file` (its path in a content folder) is a picture there.
fn is_picture(content: &Path, file: &str) -> bool {
    !file.contains(['#', ':']) && content.join(file).is_file()
}

/// Where `name` is in `names`: at the end, if it wasn't there.
fn place(names: &mut Vec<String>, name: &str) -> usize {
    names.iter().position(|n| n == name).unwrap_or_else(|| {
        names.push(name.to_owned());
        names.len() - 1
    })
}

/// A name for another texture in `textures`: `name`, if it can be.
fn spare(textures: &TextureCollection, name: &str) -> String {
    let mut name = name.to_owned();
    while textures.textures.contains_key(&name) {
        name.push('_');
    }
    name
}

/// What a stroke that's over left.
enum Over {
    Heights(Heights),
    Paint(String, CollectionTexture),
}

#[okami_block::block]
impl Block for Sculpt {
    fn process(&mut self, io: &Io) {
        let mail: Vec<Sculpted> = io.receive(self.sculpted).collect();
        let tabs = io.read(self.tabs);
        // Terrains being pulled, or let go just now (the scene has it from the next step).
        let mut strokes: HashMap<Entity, (Option<Stroke>, Over)> = HashMap::new();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let mut events = Vec::new();
            if let Some((terrain, over)) = self.sculpt_tab(io, tab, id, &mail, &mut state, &mut events) {
                strokes.insert(terrain, (None, over));
            }
            if let Some(drag) = &state.drag {
                strokes.insert(drag.terrain, (Some(drag.stroke.clone()), Over::Heights(drag.now.clone())));
            }
            if let Some(painting) = &state.painting {
                strokes.insert(painting.terrain, (None, Over::Paint(painting.name.clone(), painting.ink.clone().texture())));
            }
            io.write(self.events).extend(events.into_iter().map(|event| TabEvent::new(id.clone(), event)));
            io.write(self.states).set(tab, state);
        }

        let (scenes, saved, parents, roots) = (io.read(self.scenes), io.read(self.saved), io.read(self.parents), io.read(self.roots));
        let (parents, roots, set) = (parents.view(), roots.view(), io.read(self.set));
        for (entity, (collection,)) in io.read(self.collections).view().iter().filter(|(entity, _)| !set.contains(entity)) {
            let Some((root,)) = roots.get(parents.scene_of(entity)) else { continue };
            let scene = scenes.get(&root.tab);
            let now = crate::pictures::shown(collection, |file| scene.and_then(|said| said.scene.pictures.get(file)).or_else(|| saved.get(file)));
            let mut now = now.unwrap_or_else(|| collection.clone());
            let stroke = match strokes.remove(&entity) {
                Some((stroke, over)) => {
                    match over {
                        Over::Heights(heights) => now.height_mut().into_iter().for_each(|t| t.set_changed(Some(heights.clone()))),
                        Over::Paint(name, texture) => _ = now.textures.insert(name, texture),
                    }
                    stroke
                }
                None => None,
            };
            if let Some(texture) = now.height_mut() {
                texture.stroke = stroke;
            }
            if !same(&now, collection) {
                io.write(self.write).set(entity, now);
            }
        }
    }
}

/// The same, their pictures sharing every section.
fn same(a: &TextureCollection, b: &TextureCollection) -> bool {
    a.textures.len() == b.textures.len()
        && a.textures.iter().zip(&b.textures).all(|((a_name, a), (b_name, b))| {
            let alike = |a: Option<Picture>, b: Option<Picture>| match (&a, &b) {
                (None, None) => true,
                (Some(a), Some(b)) => a.is(b),
                _ => false,
            };
            let ((a_file, a_now), (b_file, b_now)) = (pictures::now(a), pictures::now(b));
            let listed = match (a, b) {
                (CollectionTexture::Height(a), CollectionTexture::Height(b)) => a.stroke == b.stroke,
                (CollectionTexture::Weights(a), CollectionTexture::Weights(b)) => a.layers == b.layers,
                (CollectionTexture::Density(a), CollectionTexture::Density(b)) => a.kinds == b.kinds,
                _ => false,
            };
            a_name == b_name && a_file == b_file && listed && alike(a_now, b_now)
        })
}
