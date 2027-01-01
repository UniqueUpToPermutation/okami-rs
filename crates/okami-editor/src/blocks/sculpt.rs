//! [`Sculpt`]: brush mode on a terrain (docs/design/terrain-brushes.md §4).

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
use okami_ecs::{Entity, Parent, Query, Store, WorldTransform};
use okami_geometry::{Collider as _, HeightField, Heights, Placement, QueryContext, Ray};
use okami_protocol::scene::{PointerButton, PointerKind, SceneCommand, SceneEvent, SculptKind, SculptTip, TabCommand, TabEvent};
use okami_visual::{
    CameraQuery, DebugDraw, TextureCollection,
    glam::{Mat4, Vec2, Vec3, Vec4},
    terrain::{Dab, SCULPTED, SculptTool, Sculpted, Stroke, Terrain},
};

use super::{COMMANDS, EDITED, EditedRoot, EditorTab, PLAY_PHASE, POINTER_LEFT, PerTab, Play, SAVED_PICTURES, SCENE_SAID, SIZE, SceneSaid, Selected, commands_for, paint::local_ray};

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

/// A stroke that's over and changed something: an edit for `apply edits`.
#[derive(Debug, Clone)]
pub struct StrokeDone {
    /// The heights' file, by its path in the content folder.
    pub file: String,
    pub before: Heights,
    pub after: Heights,
}

/// Each tab's sculpting, on the tab ([`EditorTab`]'s entity).
#[derive(Debug, Clone, Default)]
pub struct SculptState {
    brush: bool,
    tip: SculptTip,
    /// Where the pointer is, and whether Ctrl/Cmd is held.
    hover: Option<(Vec2, bool)>,
    drag: Option<Drag>,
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
        self.drag.is_some() || self.ended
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
        let SculptTip { kind, radius, strength, softness } = drag.tip;
        let metre = 65535.0 / self.size.y.max(1e-3);
        let amount = match kind {
            SculptKind::Raise => strength * radius * 0.04 * metre * if drag.lower { -1.0 } else { 1.0 },
            SculptKind::Noise => strength * radius * 0.03 * metre,
            SculptKind::Flatten => strength * 0.5,
            SculptKind::Smooth => strength,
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

impl Drag {
    /// On to `to` (in the terrain's own space): dabs on the way there.
    fn pull(&mut self, ground: &Ground, to: Vec2) {
        let gap = (self.tip.radius * SPACING).max(1e-3);
        let steps = ((to.distance(self.last) / gap) as usize).min(MOST_DABS);
        if steps == 0 {
            return;
        }
        let along = (to - self.last).normalize_or_zero() * gap;
        let dabs: Vec<Dab> = (1..=steps).map(|i| ground.dab(self, self.last + along * i as f32)).collect();
        self.last += along * steps as f32;
        Arc::make_mut(&mut self.stroke.dabs).extend(dabs);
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
/// Every step each terrain is given its heights as its scene has them
/// ([`SceneModel::pictures`](crate::scene::SceneModel)), the play's copy too: or as another
/// scene last saved them, if this one has changed none. A heightmap is one
/// open scene's to change at a time.
#[derive(Ports)]
pub struct Sculpt {
    /// The project's content folder: only its pictures can be changed.
    content: PathBuf,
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
    pub saved: In<HashMap<String, Heights>>,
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
            commands: In::default(),
            pointer: In::default(),
            size: In::default(),
            phase: In::default(),
            edited: In::default(),
            scenes: In::default(),
            saved: In::default(),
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
        if !is_picture(&self.content, file) {
            return Some(format!("{file} isn't a picture in this project's content folder: it can't be sculpted"));
        }
        let (scenes, tabs) = (io.read(self.scenes), io.read(self.tabs));
        let pulled = |other: Entity| tabs.view().get(other).and_then(|(_, s)| s?.drag.as_ref()).is_some_and(|d| d.file == file);
        let taken = scenes.iter().any(|(&other, said)| other != tab && (said.scene.pictures.contains_key(file) || pulled(other)));
        taken.then(|| format!("{file} is being sculpted in another open scene: save and close that one first"))
    }

    /// The tab's strokes in this step. One that's over: its terrain, as it
    /// left it.
    fn sculpt_tab(&self, io: &Io, tab: Entity, id: &str, mail: &[Sculpted], state: &mut SculptState, events: &mut Vec<SceneEvent>) -> Option<(Entity, Heights)> {
        let mut finished = None;
        state.ended = false;
        for command in commands_for(&io.read(self.commands), id) {
            match *command {
                SceneCommand::Brush { on } => state.brush = on,
                SceneCommand::Sculpt(tip) => state.tip = tip.sane(),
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
                    finished = Some((drag.terrain, drag.now.clone()));
                    state.done = Some(StrokeDone { file: drag.file, before: drag.before, after: drag.now });
                }
            }
        }

        let phase = io.read(self.phase).of(id);
        let edited = io.read(self.edited).get(&tab).copied().unwrap_or_default();
        let terrains = io.read(self.terrains);
        let active = (state.brush && !phase.playing() && io.read(self.scenes).contains_key(&tab))
            .then(|| sculpted_terrain(edited.root, &io.read(self.selected), &io.read(self.parents), &terrains))
            .flatten();
        let target = state.drag.as_ref().map(|d| d.terrain).or(active);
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
                PointerKind::Down if pointer.button == PointerButton::Left && !pointer.shift && !pointer.space && active.is_some() && state.drag.is_none() => {
                    let Some(hit) = ground.hit(&view, viewport, at) else { continue };
                    if let Some(message) = self.refusal(io, tab, file) {
                        events.push(SceneEvent::Refused { message });
                        continue;
                    }
                    static STROKES: AtomicU64 = AtomicU64::new(1);
                    let tool = match state.tip.kind {
                        SculptKind::Raise => SculptTool::Raise,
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
                        tip: state.tip,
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
                    if let Some(drag) = state.drag.as_mut().filter(|d| !d.stroke.done)
                        && let Some(hit) = ground.hit(&view, viewport, at)
                    {
                        drag.pull(ground, Vec2::new(hit.x, hit.z));
                    }
                }
                PointerKind::Up | PointerKind::Leave => {
                    if let Some(drag) = &mut state.drag {
                        drag.let_go();
                    }
                }
                _ => {}
            }
        }

        // The tip, on the ground under the pointer.
        if let (Some((at, ctrl)), Some((_, _, ground)), Some(root), Some(_)) = (state.hover, &ground, edited.root, active)
            && let Some(hit) = ground.hit(&view, viewport, at)
        {
            let lower = state.drag.as_ref().map_or(ctrl, |d| d.lower) && state.tip.kind == SculptKind::Raise;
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

/// The same, sharing every section.
fn same(a: Option<&Heights>, b: Option<&Heights>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.changed(b).is_some_and(|sections| sections.is_empty()),
        _ => false,
    }
}

#[okami_block::block]
impl Block for Sculpt {
    fn process(&mut self, io: &Io) {
        let mail: Vec<Sculpted> = io.receive(self.sculpted).collect();
        let tabs = io.read(self.tabs);
        let mut strokes: HashMap<Entity, (Option<Stroke>, Heights)> = HashMap::new();
        for (tab, (EditorTab { id }, state)) in tabs.view().iter() {
            let mut state = state.cloned().unwrap_or_default();
            let mut events = Vec::new();
            if let Some((terrain, heights)) = self.sculpt_tab(io, tab, id, &mail, &mut state, &mut events) {
                strokes.insert(terrain, (None, heights)); // the scene has it from the next step
            }
            if let Some(drag) = &state.drag {
                strokes.insert(drag.terrain, (Some(drag.stroke.clone()), drag.now.clone()));
            }
            io.write(self.events).extend(events.into_iter().map(|event| TabEvent::new(id.clone(), event)));
            io.write(self.states).set(tab, state);
        }

        let (scenes, saved, parents, roots) = (io.read(self.scenes), io.read(self.saved), io.read(self.parents), io.read(self.roots));
        let (parents, roots) = (parents.view(), roots.view());
        for (entity, (collection,)) in io.read(self.collections).view().iter() {
            let Some(texture) = collection.height() else { continue };
            let (heights, stroke) = match strokes.get(&entity) {
                Some((stroke, now)) => (Some(now), stroke.as_ref()),
                None => {
                    let Some((root,)) = roots.get(parents.scene_of(entity)) else { continue };
                    let file = texture.file.path();
                    let own = scenes.get(&root.tab).and_then(|said| said.scene.pictures.get(file));
                    (own.or_else(|| saved.get(file)), None)
                }
            };
            if !same(texture.changed(), heights) || texture.stroke.as_ref() != stroke {
                io.write(self.write).set(entity, with(collection, heights.cloned(), stroke.cloned()));
            }
        }
    }
}

/// `collection` with other heights and another stroke on them.
fn with(collection: &TextureCollection, heights: Option<Heights>, stroke: Option<Stroke>) -> TextureCollection {
    let mut collection = collection.clone();
    if let Some(texture) = collection.height_mut() {
        texture.set_changed(heights);
        texture.stroke = stroke;
    }
    collection
}
