//! [`Sculpt`]: brush mode on a terrain (docs/design/terrain-brushes.md §4, §5).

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
use okami_geometry::{Collider as _, HeightField, Heights, Placement, QueryContext, Ray};
use okami_protocol::scene::{GroundLayer, PointerButton, PointerKind, SceneCommand, SceneEvent, SculptKind, SculptTip, TabCommand, TabEvent};
use okami_visual::{
    CameraQuery, CollectionTexture, DebugDraw, TextureCollection, WeightTexture,
    glam::{Mat4, Vec2, Vec3, Vec4},
    okami_asset::{Resource, Tip, Weights},
    terrain::{Dab, SCULPTED, SculptTool, Sculpted, Stroke, Terrain},
};

use super::{COMMANDS, EDITED, EditedRoot, EditorTab, PLAY_PHASE, POINTER_LEFT, PerTab, Play, SAVED_PICTURES, SCENE_SAID, SIZE, SceneSaid, Selected, TEXTURES_SET, commands_for, paint::local_ray};
use crate::{pictures::Picture, scene::SceneId};

/// Dabs are this far apart, in the tip's radius.
const SPACING: f32 = 0.2;
/// At most so many dabs from one pointer event (a jump across the map).
const MOST_DABS: usize = 512;
/// What's let go and hasn't come back from the renderer by then (its tab
/// hidden, the GPU gone) is taken as far as it has.
const GIVE_UP: Duration = Duration::from_secs(3);
/// Corners of the tip's circle.
const CIRCLE: u32 = 64;

/// Terrains: their heights, where they are.
pub(super) type Terrains = Query<(Terrain, TextureCollection, Option<WorldTransform>)>;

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

/// A stroke that's over and changed something: an edit for `apply edits`.
#[derive(Debug, Clone)]
pub struct StrokeDone {
    /// The heights' or the paint's file, by its path in the content folder.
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
        self.drag.is_some() || self.painting.is_some() || self.ended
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

/// A stroke of paint. It's worked out here, and the renderer sent the sections it changes.
#[derive(Debug, Clone)]
struct Painting {
    terrain: Entity,
    /// Its name in the collection (and whether the file has it), and what it's now.
    name: String,
    texture: WeightTexture,
    before: Weights,
    /// The layers listed before.
    listed: Option<usize>,
    number: u8,
    tip: SculptTip,
    last: Vec2,
    /// Some of it couldn't be painted: four layers there already.
    full: bool,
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
            SculptKind::Raise => strength * radius * 0.04 * metre * if drag.lower { -1.0 } else { 1.0 },
            SculptKind::Noise => strength * radius * 0.03 * metre,
            SculptKind::Flatten => strength * 0.5,
            SculptKind::Smooth => strength,
            SculptKind::Paint => 0.0,
        };
        Dab { middle: self.sample(at), radius: self.per_metre() * radius, softness, amount, level: drag.level / self.size.y.max(1e-3) * 65535.0 }
    }

    /// The tip, lying on it.
    fn draw(&self, draw: &mut DebugDraw, root: Entity, at: Vec2, radius: f32, color: Vec4) {
        let point = |i: u32| {
            let at = at + Vec2::from_angle(i as f32 / CIRCLE as f32 * std::f32::consts::TAU) * radius;
            let height = self.heights.between(self.sample(at)) * self.size.y;
            self.world.transform_point3(Vec3::new(at.x, height, at.y))
        };
        let layer = &mut draw.scene(root).on_top;
        for i in 0..CIRCLE {
            layer.line_width(point(i), point(i + 1), 2.0, color);
        }
    }
}

/// Places [`SPACING`] of the tip's `radius` apart from `last` on to `to`; `last` is then the last of them.
fn along(last: &mut Vec2, to: Vec2, radius: f32) -> impl Iterator<Item = Vec2> + use<> {
    let gap = (radius * SPACING).max(1e-3);
    let steps = ((to.distance(*last) / gap) as usize).min(MOST_DABS);
    let (from, step) = (*last, (to - *last).normalize_or_zero() * gap);
    *last += step * steps as f32;
    (1..=steps).map(move |i| from + step * i as f32)
}

impl Painting {
    fn pull(&mut self, ground: &Ground, at: impl Iterator<Item = Vec2>) {
        let Some(mut weights) = self.texture.weights().cloned() else { return };
        for at in at {
            let tip = Tip { middle: ground.sample(at), radius: ground.per_metre() * self.tip.radius, softness: self.tip.softness };
            self.full |= !weights.paint(&tip, self.number, self.tip.strength * 0.5);
        }
        self.texture.set_changed(Some(weights));
    }

    /// The edit it is, if it changed anything.
    fn done(self) -> Option<StrokeDone> {
        let after = self.texture.weights()?.clone();
        if after.changed(&self.before).is_some_and(|sections| sections.is_empty()) {
            return None;
        }
        let file = self.texture.file.path().to_owned();
        let layers = || toml::Value::Array(self.texture.layers.iter().cloned().map(toml::Value::String).collect());
        let textures = match self.listed {
            Some(listed) if listed == self.texture.layers.len() => None,
            Some(_) => Some((vec!["textures".into(), self.name.clone(), "layers".into()], layers())),
            None => {
                let text = |text: &str| toml::Value::String(text.into());
                let table = toml::Table::from_iter([("file".into(), text(&file)), ("use".into(), text("weights")), ("layers".into(), layers())]);
                Some((vec!["textures".into(), self.name.clone()], toml::Value::Table(table)))
            }
        };
        Some(StrokeDone { file, before: Picture::Weights(self.before), after: Picture::Weights(after), entity: self.terrain, textures })
    }
}

impl Drag {
    /// On to `to` (in the terrain's own space): dabs on the way there.
    fn pull(&mut self, ground: &Ground, to: Vec2) {
        let places = along(&mut self.last, to, self.tip.radius);
        let dabs: Vec<Dab> = places.map(|at| ground.dab(self, at)).collect();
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
/// began at; smooth; noise), a dab each [`SPACING`] of it. The dabs go to
/// the renderer on the terrain's [`TextureCollection`], with the scene's
/// other changes; the GPU works them out, and the heights come back by
/// mail ([`SCULPTED`]): put on the collection as they come, and once the
/// stroke is over an edit of the scene's (`apply edits` takes it from the
/// [`SculptState`]), undone like any other.
///
/// Its tool `paint` changes the ground's layers instead (Ctrl/Cmd: back to the material's
/// first): worked out here, as its weights are small and every section's four have to agree
/// with its neighbours'. A terrain never painted gets a file for it, beside its heights'.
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
    unsaved: Vec<Resource<Weights>>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = POINTER_LEFT)]
    pub pointer: In<PerTab<Vec<okami_protocol::scene::Pointer>>>,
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
            collections: In::default(),
            cameras: In::default(),
            sculpted: Inbox::default(),
            states: Out::default(),
            write: Out::default(),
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
                s.drag.as_ref().is_some_and(|d| d.file == file) || s.painting.as_ref().is_some_and(|p| p.texture.file.path() == file)
            })
        };
        let taken = scenes.iter().any(|(&other, said)| other != tab && (said.scene.pictures.contains_key(file) || pulled(other)));
        taken.then(|| format!("{file} is being changed in another open scene: save and close that one first"))
    }

    /// A stroke of paint on `terrain`, beginning: `Err`, why it can't be.
    fn begin(&mut self, io: &Io, tab: Entity, root: Option<Entity>, terrain: Entity, tip: &SculptTip, fade: bool) -> Result<Painting, String> {
        let terrains = io.read(self.terrains);
        let terrains = terrains.view();
        let (ground, textures, _) = terrains.get(terrain).ok_or("the terrain is gone")?;
        let material = ground.material.get().ok_or("The terrain's material hasn't loaded")?;
        let Some(first) = material.layers.first() else {
            return Err("This terrain's material has no layers to paint with: its generator's [[layers]] are".into());
        };
        let layer = if fade { &first.name } else { &tip.layer };
        if !material.layers.iter().any(|l| l.name == *layer) {
            return Err("Choose what to paint: one of the terrain's layers in the Brush Palette".into());
        }
        let samples = textures.heights().ok_or("The terrain's heights haven't loaded")?.size();
        let scenes = io.read(self.scenes);

        let there = textures.textures.iter().find_map(|(name, t)| if let CollectionTexture::Weights(t) = t { Some((name.clone(), t.clone())) } else { None });
        let (name, mut texture, listed) = match there {
            Some((name, texture)) => {
                let listed = texture.layers.len();
                (name, texture, Some(listed))
            }
            None => {
                let heights = textures.height().map(|t| t.file.path()).unwrap_or_default();
                let stem = heights.strip_suffix(".heightmap.png").filter(|_| !heights.contains(['#', ':'])).ok_or("The terrain's heights aren't in a .heightmap.png")?;
                // One nobody has: not on disk, nor about to be.
                let elsewhere = |file: &str| scenes.iter().any(|(&other, said)| other != tab && said.scene.pictures.contains_key(file));
                let names = std::iter::once(format!("{stem}.weights.ktx2")).chain((2..).map(|n| format!("{stem}_{n}.weights.ktx2")));
                let file = names.into_iter().find(|file| !self.content.join(file).exists() && !elsewhere(file)).unwrap_or_default();
                let blank = Weights::new(samples).ok_or("The terrain is too big to paint")?;
                let resource = crate::pictures::unsaved(&file, blank);
                self.unsaved.push(resource.clone());
                let mut name = "weights".to_owned();
                while textures.textures.contains_key(&name) {
                    name.push('_');
                }
                (name, WeightTexture::new(resource, vec![first.name.clone()]), None)
            }
        };
        let file = texture.file.path().to_owned();
        if let Some(refusal) = listed.and_then(|_| self.refusal(io, tab, &file)) {
            return Err(refusal);
        }
        let before = texture.weights().ok_or_else(|| format!("{file} hasn't loaded"))?.clone();
        if before.samples() != samples {
            return Err(format!("{file} is paint for ground of {} samples, and this has {samples}", before.samples()));
        }
        let place = texture.layers.iter().position(|l| l == layer).unwrap_or_else(|| {
            texture.layers.push(layer.clone());
            texture.layers.len() - 1
        });
        let number = u8::try_from(place + 1).map_err(|_| "This ground has been painted with 255 layers: there's no number for another")?;
        if listed != Some(texture.layers.len()) {
            // Something its `TextureCollection` is to say: the scene's file has to have it.
            let index = io.read(self.indices).view().get(terrain).filter(|(at,)| Some(at.instance) == root).map(|(at,)| SceneId(at.index));
            let scene = scenes.get(&tab).zip(index).and_then(|(said, id)| said.scene.get(id).ok());
            if scene.is_none_or(|e| e.component("TextureCollection").is_none()) {
                return Err("This terrain is a prefab's: open that to paint it".into());
            }
        }
        Ok(Painting { terrain, name, texture, before, listed, number, tip: tip.clone(), last: Vec2::ZERO, full: false })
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
        let target = state.drag.as_ref().map(|d| d.terrain).or(state.painting.as_ref().map(|p| p.terrain)).or(active);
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
        let mut painted = state.painting.is_some() && (!state.brush || phase.playing() || ground.is_none());
        if let Some(drag) = state.drag.as_mut().filter(|_| !state.brush || phase.playing() || ground.is_none()) {
            drag.let_go();
        }
        let (width, height) = io.read(self.size).get(id).copied().unwrap_or(crate::module::SIZE);
        let viewport = Vec2::new(width as f32, height as f32);
        let view = super::tab_view(&io.read(self.cameras), tab);
        let pointers = io.read(self.pointer);
        for pointer in pointers.get(&tab).into_iter().flatten() {
            let at = Vec2::new(pointer.x, pointer.y);
            state.hover = match pointer.kind {
                PointerKind::Leave => None,
                PointerKind::Wheel => state.hover,
                _ => Some((at, pointer.ctrl)),
            };
            let Some((entity, file, ground)) = &ground else { continue };
            match pointer.kind {
                // (One still on its way back: let it arrive.)
                PointerKind::Down if pointer.button == PointerButton::Left && !pointer.shift && !pointer.space && active.is_some() && !state.is_busy() => {
                    let Some(hit) = ground.hit(&view, viewport, at) else { continue };
                    if state.tip.kind == SculptKind::Paint {
                        match self.begin(io, tab, edited.root, *entity, &state.tip, pointer.ctrl) {
                            Ok(mut painting) => {
                                painting.last = Vec2::new(hit.x, hit.z);
                                painting.pull(ground, std::iter::once(painting.last));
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
                        SculptKind::Raise | SculptKind::Paint => SculptTool::Raise,
                        SculptKind::Flatten => SculptTool::Flatten,
                        SculptKind::Smooth => SculptTool::Smooth,
                        SculptKind::Noise => SculptTool::Noise,
                    };
                    let mut drag = Drag {
                        terrain: *entity,
                        file: file.clone(),
                        before: ground.heights.clone(),
                        now: ground.heights.clone(),
                        stroke: Stroke { id: STROKES.fetch_add(1, Ordering::Relaxed), tool, dabs: Arc::default(), done: false },
                        tip: state.tip.clone(),
                        last: Vec2::new(hit.x, hit.z),
                        level: hit.y,
                        lower: pointer.ctrl,
                        let_go: None,
                    };
                    let first = ground.dab(&drag, drag.last);
                    Arc::make_mut(&mut drag.stroke.dabs).push(first);
                    state.drag = Some(drag);
                }
                PointerKind::Move => {
                    if let Some(painting) = state.painting.as_mut().filter(|_| !painted)
                        && let Some(hit) = ground.hit(&view, viewport, at)
                    {
                        let places = along(&mut painting.last, Vec2::new(hit.x, hit.z), painting.tip.radius);
                        painting.pull(ground, places);
                    }
                    if let Some(drag) = state.drag.as_mut().filter(|d| !d.stroke.done)
                        && let Some(hit) = ground.hit(&view, viewport, at)
                    {
                        drag.pull(ground, Vec2::new(hit.x, hit.z));
                    }
                }
                PointerKind::Up | PointerKind::Leave => {
                    painted |= state.painting.is_some();
                    if let Some(drag) = &mut state.drag {
                        drag.let_go();
                    }
                }
                _ => {}
            }
        }

        if painted && let Some(painting) = state.painting.take() {
            if painting.full {
                let message = "Some of this ground has four layers already, as many as a section can: paint over one of them first".into();
                events.push(SceneEvent::Refused { message });
            }
            let (terrain, name, texture) = (painting.terrain, painting.name.clone(), painting.texture.clone());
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
            let lower = state.drag.as_ref().map_or(ctrl, |d| d.lower) && matches!(state.tip.kind, SculptKind::Raise | SculptKind::Paint);
            let color = if lower { Vec4::new(1.0, 0.35, 0.2, 1.0) } else { Vec4::new(0.3, 0.8, 1.0, 1.0) };
            ground.draw(&mut io.write(self.draw), root, Vec2::new(hit.x, hit.z), state.tip.radius, color);
        }
        finished
    }
}

/// Whether `file` (its path in a content folder) is a picture there.
fn is_picture(content: &Path, file: &str) -> bool {
    !file.contains(['#', ':']) && content.join(file).is_file()
}

/// What a stroke that's over left.
enum Over {
    Heights(Heights),
    Paint(String, WeightTexture),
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
                strokes.insert(painting.terrain, (None, Over::Paint(painting.name.clone(), painting.texture.clone())));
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
                        Over::Paint(name, texture) => _ = now.textures.insert(name, CollectionTexture::Weights(texture)),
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
            a_name == b_name
                && match (a, b) {
                    (CollectionTexture::Height(a), CollectionTexture::Height(b)) => {
                        a.stroke == b.stroke && alike(a.changed().cloned().map(Picture::Heights), b.changed().cloned().map(Picture::Heights))
                    }
                    (CollectionTexture::Weights(a), CollectionTexture::Weights(b)) => {
                        a.file == b.file && a.layers == b.layers && alike(a.changed().cloned().map(Picture::Weights), b.changed().cloned().map(Picture::Weights))
                    }
                    _ => false,
                }
        })
}
