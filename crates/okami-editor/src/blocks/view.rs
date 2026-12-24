//! [`View`]: where the scene is seen from.

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_ecs::{EditorOnly, Entity, Query, PrefabIndex, Store, WorldTransform};
use okami_protocol::scene::{GizmoMode, Pointer, PointerButton, PointerKind, SceneCommand, SceneEvent};
use okami_visual::{
    Camera, PlacedCamera, Transform,
    glam::{Mat4, Vec2, Vec3},
    skinned_mesh::SkinnedDraw,
    static_mesh::MeshDraw,
    text::TextDraw,
};

use super::{
    COMMANDS, EDITED, Edited, PICK_ASK, PLAY_PHASE, PLAYED_VIEW, POINTER_LEFT, PickAsk, PlayPhase, PlayedView, SIZE, Scenes2D,
    VIEW_HANDOVER, ViewHandover,
};
use crate::camera::{Looked, Looking, OrbitCamera};

/// Every camera: its lens, where it is, whether it's the file's (and
/// which), and whether it's the editor's own.
type SceneCameras = Query<(Camera, Option<WorldTransform>, Option<PrefabIndex>, Option<EditorOnly>)>;

/// What's placed in the world, for the view: everything with a world
/// transform, what it draws, and whether it's a camera or the editor's own.
type Placed = Query<(WorldTransform, Option<MeshDraw>, Option<SkinnedDraw>, Option<TextDraw>, Option<Camera>, Option<EditorOnly>)>;

/// Where the scene is seen from: the editor's camera (its `Camera` and
/// `Transform`, written here; `EditorOnly`, the camera the renderer looks
/// through), as the orbit camera has it (a drag turns it, Shift or the
/// middle button pans, the wheel zooms; Home: the scene's camera, else the
/// scene in view), or the scene's camera (`through`: its first, as the
/// playhead has it, else one in a scene nested in it), followed step by
/// step. The orbit camera takes the scene camera's exposure, tone mapping
/// and gamma (the picture looks as the game's does from anywhere). Says
/// `camera` (through, available) when that changes.
///
/// A left click (a press that barely moves) asks to pick what's there (while
/// painting, a left press and its drag are `paint`'s: the right button
/// still turns the view, Shift or the middle one pans); a
/// drop asks what's under it, and where it lands (the ground under the
/// pointer, else in front of the camera). While playing the view is the
/// scene's camera to start ([`PlayPhase::Handing`]: it hands its view to
/// Begin's [`PlayView`](super::PlayView), which has it during the play),
/// and after it where the play's view was.
///
/// In a 2D scene (the file has a `Scene2D`, [`Edited::is_2d`]) the orbit
/// camera is flat ([`OrbitCamera::flat`]): it pans and zooms about the
/// pointer, never turns; Home frames the scene, or the scene's camera, from
/// in front; a drop lands on the plane z = 0.
#[derive(Ports)]
pub struct View {
    camera: Entity,
    orbit: OrbitCamera,
    through: bool,
    /// Through again once the scene's camera is found (the scene was made
    /// again: on ▶, and after a play).
    through_pending: bool,
    /// Through before ▶: again after ■.
    through_before: bool,
    /// Home once the scene is placed (it was loaded, or Home asked).
    home_pending: bool,
    looking: Looking,
    /// The painting tool's in use: left presses are its.
    painting: bool,
    /// A left press of the painting tool's is held: its moves aren't the view's.
    paint_press: bool,
    /// The scene's camera, and where it is (as the step began).
    scene_camera: Option<(Entity, PlacedCamera)>,
    generation: u64,
    /// What the editor's camera was last given.
    written: Option<(Camera, Transform)>,
    said: Option<(bool, bool)>,
    /// The view now.
    view: PlacedCamera,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<SceneCommand>>,
    #[input(requests = POINTER_LEFT)]
    pub pointer_left: In<Vec<Pointer>>,
    #[input(requests = SIZE)]
    pub size: In<(u32, u32)>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<PlayPhase>,
    #[input(requests = EDITED)]
    pub edited: In<Edited>,
    /// Where the play's view was (read once it has stopped).
    #[input(requests = PLAYED_VIEW)]
    pub played: In<Option<PlayedView>>,
    #[input]
    pub cameras: In<SceneCameras>,
    #[input]
    pub placed: In<Placed>,
    #[input]
    pub entities: In<Query<(PrefabIndex,)>>,
    #[input]
    pub scenes_2d: In<Scenes2D>,
    #[output]
    pub lens: Out<Store<Camera>>,
    #[output]
    pub transform: Out<Store<Transform>>,
    #[output(provides = PICK_ASK)]
    pub ask: Out<Option<PickAsk>>,
    /// The view, to Play's view in Begin (as the play starts).
    #[outbox(requests = VIEW_HANDOVER)]
    pub handover: Outbox<ViewHandover>,
    #[output]
    pub events: Out<Vec<SceneEvent>>,
}

impl View {
    /// `camera`: the editor's camera, in the world already.
    pub fn new(camera: Entity) -> Self {
        Self {
            camera,
            orbit: OrbitCamera::default(),
            through: false,
            through_pending: false,
            through_before: false,
            home_pending: true,
            looking: Looking::default(),
            painting: false,
            paint_press: false,
            scene_camera: None,
            generation: 0,
            written: None,
            said: None,
            view: OrbitCamera::default().camera(),
            commands: In::default(),
            pointer_left: In::default(),
            size: In::default(),
            phase: In::default(),
            edited: In::default(),
            played: In::default(),
            cameras: In::default(),
            placed: In::default(),
            entities: In::default(),
            scenes_2d: In::default(),
            lens: Out::default(),
            transform: Out::default(),
            ask: Out::default(),
            handover: Outbox::default(),
            events: Out::default(),
        }
    }

    pub fn orbit(&self) -> OrbitCamera {
        self.orbit
    }

    /// Whether the view is the scene's camera now.
    pub fn through(&self) -> bool {
        self.through
    }

    /// Whether the scene has a camera to look through.
    pub fn has_camera(&self) -> bool {
        self.scene_camera.is_some()
    }

    /// The camera drawn through now.
    pub fn view(&self) -> PlacedCamera {
        self.view
    }

    /// The editor's camera entity.
    pub fn camera(&self) -> Entity {
        self.camera
    }

    /// Look through the scene's camera (`on`), or through the orbit
    /// camera, from where it was. Without a scene camera, stays off.
    fn set_through(&mut self, on: bool, placed: &Placed) {
        if !on && let Some((_, camera)) = self.scene_camera.filter(|_| self.through) {
            self.orbit = self.orbit_from(&camera, placed);
        }
        self.through = on && self.scene_camera.is_some();
        self.through_pending = false;
    }

    /// The orbit camera where `camera` is (flat, if the view is).
    fn orbit_from(&self, camera: &PlacedCamera, placed: &Placed) -> OrbitCamera {
        let ahead = self.distance_ahead(camera, placed);
        if self.orbit.flat { OrbitCamera::looking_flat(camera, ahead) } else { OrbitCamera::looking(camera, ahead) }
    }

    /// The camera drawn through: the scene's, or the orbit camera, which
    /// takes the scene camera's exposure, tone mapping and gamma.
    fn compute_view(&self) -> PlacedCamera {
        let orbit = self.orbit.camera();
        match self.scene_camera {
            Some((_, scene)) if self.through => scene,
            Some((_, scene)) => {
                let Camera { exposure, tonemap, gamma, .. } = scene.camera;
                PlacedCamera { camera: Camera { exposure, tonemap, gamma, ..orbit.camera }, ..orbit }
            }
            None => orbit,
        }
    }

    /// How far ahead of `camera` the scene is (the middle of what it draws,
    /// else of everything but cameras): what the view turns around from
    /// there. A camera doesn't say what it looks at. Nothing ahead: as far
    /// as the view's was.
    fn distance_ahead(&self, camera: &PlacedCamera, placed: &Placed) -> f32 {
        let placed = placed.view();
        let at = |w: &WorldTransform| w.matrix().w_axis.truncate();
        let mut points: Vec<Vec3> = placed
            .iter()
            .filter(|(_, (_, mesh, skinned, text, _, own))| own.is_none() && (mesh.is_some() || skinned.is_some() || text.is_some()))
            .map(|(_, (w, ..))| at(w))
            .collect();
        if points.is_empty() {
            points = placed.iter().filter(|(_, (_, _, _, _, cam, own))| cam.is_none() && own.is_none()).map(|(_, (w, ..))| at(w)).collect();
        }
        let middle = points.iter().sum::<Vec3>() / points.len().max(1) as f32;
        let ahead = (middle - camera.eye).dot(camera.forward());
        if points.is_empty() || ahead.is_nan() || ahead < 0.1 { self.orbit.distance } else { ahead }
    }

    /// The camera with every entity of the file in view.
    fn framing(edited: &Edited, entities: &Query<(PrefabIndex,)>, placed: &Placed, flat: bool) -> OrbitCamera {
        let placed = placed.view();
        let points: Vec<Vec3> = (0..edited.entities)
            .filter_map(|i| edited.entity(entities, i))
            .filter_map(|e| placed.get(e).map(|(w, ..)| w.matrix().w_axis.truncate()))
            .collect();
        if points.is_empty() {
            let mut orbit = OrbitCamera::default();
            orbit.set_flat(flat);
            return orbit;
        }
        let centre = points.iter().sum::<Vec3>() / points.len() as f32;
        let radius = points.iter().map(|p| p.distance(centre)).fold(0.0, f32::max) + 1.0;
        OrbitCamera::framing(centre, radius, flat)
    }

    /// The scene's camera: the first in the file, else one in a scene
    /// nested in it; the same entity once found, while it has a camera.
    fn find_camera(
        &self,
        edited: &Edited,
        cameras: &SceneCameras,
    ) -> Option<(Entity, PlacedCamera)> {
        let cameras = cameras.view();
        let placed = |e: Entity| {
            let (camera, world, ..) = cameras.get(e)?;
            Some((e, PlacedCamera::new(*camera, world.map_or(Mat4::IDENTITY, |w| w.matrix()))))
        };
        if let Some((entity, _)) = self.scene_camera
            && let Some(found) = placed(entity)
        {
            return Some(found);
        }
        let root = edited.root?;
        let own = cameras
            .iter()
            .filter_map(|(e, (_, _, index, _))| index.filter(|i| i.instance == root && (i.index as usize) < edited.entities).map(|i| (i.index, e)))
            .min()
            .map(|(_, e)| e);
        let nested = || cameras.iter().filter(|(_, (_, _, _, editor))| editor.is_none()).map(|(e, _)| e).min();
        own.or_else(nested).and_then(placed)
    }

    /// Something dropped at pixel (`x`, `y`): where its ray meets the
    /// ground (y = 0; flat: the plane z = 0), else in front of the camera
    /// (as far as what it turns around).
    fn drop_point(&self, x: f32, y: f32, size: Vec2, placed: &Placed) -> Vec3 {
        let camera = self.view;
        let inverse = camera.view_proj(size.x / size.y.max(1.0)).inverse();
        let ndc = Vec2::new(x / size.x.max(1.0) * 2.0 - 1.0, 1.0 - y / size.y.max(1.0) * 2.0);
        let near = inverse.project_point3(ndc.extend(0.0));
        let ray = (inverse.project_point3(ndc.extend(1.0)) - near).normalize_or_zero();
        let distance = if self.through { self.distance_ahead(&camera, placed) } else { self.orbit.distance };
        let ahead = camera.eye + ray * distance;
        if self.orbit.flat && ray.z.abs() > 1e-3 {
            let on_plane = near + ray * (-near.z / ray.z);
            if on_plane.is_finite() {
                return on_plane;
            }
        }
        let ground =
            (ray.y < -1e-3).then(|| near + ray * (-near.y / ray.y)).filter(|p| p.is_finite() && p.distance(camera.eye) < 1e4);
        ground.unwrap_or(ahead)
    }
}

#[okami_block::block]
impl Block for View {
    fn process(&mut self, io: &Io) {
        let phase = *io.read(self.phase);
        let edited = *io.read(self.edited);
        let (width, height) = *io.read(self.size);
        let size = Vec2::new(width as f32, height as f32);
        let (cameras, placed, entities) = (io.read(self.cameras), io.read(self.placed), io.read(self.entities));
        let mut ask = io.write(self.ask);
        *ask = None;

        // The scene's camera: found again for a new text (but while the
        // play has the world: the one it started with).
        if std::mem::replace(&mut self.generation, edited.generation) != edited.generation {
            if self.generation == 1 {
                self.home_pending = true; // the first text
            }
            self.scene_camera = None;
        }
        self.scene_camera = self.find_camera(&edited, &cameras);
        // The file's entities in the world (a new text's are made a step or
        // so after it comes: until then nothing can be told from them).
        let placed_yet = edited.root.is_some() && (edited.entities == 0 || edited.entity(&entities, 0).is_some());
        // A 2D scene: flat (a scene that became one, or stopped being one:
        // Home again). Only asked once its entities are there: mid-reload
        // (a paint stroke's text, say) the `Scene2D` is missing for a step,
        // and asking then flipped the view to 3D and back, homing it.
        let flat = edited.is_2d(&io.read(self.scenes_2d));
        if placed_yet && flat != self.orbit.flat && !phase.playing() {
            self.orbit.set_flat(flat);
            self.home_pending = true;
        }
        self.looking.flat = self.orbit.flat;
        match phase {
            PlayPhase::Starting => {
                self.through_before = self.through;
                self.through_pending = true;
                self.looking.reset();
            }
            // The orbit camera where the play's view left it; through the
            // scene's camera if it was before ▶ (once the scene made
            // again has one).
            PlayPhase::Stopped => {
                self.through = false;
                self.through_pending = self.through_before;
                if let Some(played) = *io.read(self.played) {
                    self.orbit = played.orbit;
                }
            }
            _ => {}
        }
        if self.through_pending && self.scene_camera.is_some() && !matches!(phase, PlayPhase::Starting | PlayPhase::Stopped) {
            self.through = true;
            self.through_pending = false;
        }
        self.through &= self.scene_camera.is_some();

        for command in io.read(self.commands).iter() {
            match *command {
                SceneCommand::Home => self.home_pending = true,
                SceneCommand::Gizmo { mode } => self.painting = mode == GizmoMode::Paint,
                SceneCommand::Through { on } => self.set_through(on, &placed),
                SceneCommand::Place { x, y } if !phase.playing() => {
                    let point = self.drop_point(x, y, size, &placed);
                    *ask = Some(PickAsk::Place { x: x.max(0.0) as u32, y: y.max(0.0) as u32, point });
                }
                _ => {}
            }
        }

        for pointer in io.read(self.pointer_left).iter() {
            // Painting: a left press, its drag and its release are `paint`'s.
            let painting = self.painting && !phase.playing();
            if pointer.kind == PointerKind::Down && pointer.button == PointerButton::Left && !pointer.shift && painting {
                self.paint_press = true;
            }
            if self.paint_press {
                if matches!(pointer.kind, PointerKind::Up | PointerKind::Leave) {
                    self.paint_press = false;
                }
                if pointer.kind != PointerKind::Wheel {
                    continue;
                }
            }
            match self.looking.pointer(pointer) {
                Looked::Click { x, y, toggle } if !phase.playing() => *ask = Some(PickAsk::Click { x, y, toggle }),
                Looked::Nothing | Looked::Click { .. } => {}
                looked => {
                    self.set_through(false, &placed);
                    self.orbit.apply(looked, size);
                }
            }
        }

        // Home, once there's something to go home to.
        if self.home_pending && (placed_yet || edited.generation == 0) && !phase.playing() {
            self.home_pending = false;
            self.orbit = match &self.scene_camera {
                Some((_, camera)) => self.orbit_from(camera, &placed),
                None => Self::framing(&edited, &entities, &placed, self.orbit.flat),
            };
        }

        // The editor's camera, as the view is.
        self.view = self.compute_view();
        let now = (self.view.camera, self.view.transform());
        if self.written != Some(now) {
            self.written = Some(now);
            io.write(self.lens).set(self.camera, now.0);
            io.write(self.transform).set(self.camera, now.1);
        }
        if phase == PlayPhase::Handing {
            io.send(
                self.handover,
                ViewHandover { camera: self.camera, orbit: self.orbit, through: self.through, scene_camera: self.scene_camera },
            );
        }
        let said = (self.through, self.scene_camera.is_some());
        if self.said.replace(said) != Some(said) {
            io.write(self.events).push(SceneEvent::Camera { through: said.0, available: said.1 });
        }
    }
}
