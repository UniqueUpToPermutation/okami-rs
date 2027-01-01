//! [`PlayView`]: the view during Play, in Begin.

use okami_block::{Block, In, Inbox, Io, Out, Ports};
use okami_engine::input::{CURSOR_CAPTURE, CursorCapture};
use okami_protocol::scene::{CameraController, SceneCommand, SceneEvent, TabCommand, TabEvent};
use okami_sim::play::{EditorLook, EditorView};
use okami_visual::{Camera, PlacedCamera};

use super::{
    COMMANDS, GAME_POINTER, GamePointer, PLAY_EVENTS, PLAY_PHASE, PLAY_VIEW, PLAYED_CAMERA, PLAYED_VIEW, Play, PlayPhase, PlayedView, SIZE, commands_for,
    VIEW_HANDOVER, ViewHandover,
};
use crate::camera::{Looked, Looking, OrbitCamera};

/// The view while the world is lent to the play (the editor's Parallel
/// phase, with [`View`](super::View), doesn't run then): it takes the
/// view as `view` had it when the play started, and orbits it as `view`
/// does (a drag turns, the wheel zooms; nothing picks) or looks through
/// the scene's camera (`through`, the scene's camera to start). It never
/// touches the world: what to show is mailed to the play ([`EditorView`],
/// by End), which places the editor's camera, or has the renderer look
/// through the scene's (as the game moves it). The pointer is the game's
/// while the view is the scene's camera, and so is the cursor, if the game
/// asks for it ([`CURSOR_CAPTURE`]: the page captures it). Where it ends up goes back to
/// `view` once the play has stopped ([`PlayedView`]).
#[derive(Ports, Default)]
pub struct PlayView {
    /// The view as `view` handed it over; `None` when not playing.
    state: Option<ViewHandover>,
    looking: Looking,
    /// The scene's camera, where it was last (the play says each step).
    scene_camera: Option<PlacedCamera>,
    sent: Option<EditorView>,
    said: Option<bool>,
    /// The game wants the cursor, and what the page was told.
    wants_cursor: bool,
    said_capture: bool,
    #[inbox(provides = CURSOR_CAPTURE)]
    pub capture: Inbox<CursorCapture>,
    #[inbox(provides = VIEW_HANDOVER)]
    pub handover: Inbox<ViewHandover>,
    #[input(requests = COMMANDS)]
    pub commands: In<Vec<TabCommand>>,
    #[input(requests = PLAY_PHASE)]
    pub phase: In<Play>,
    #[input(requests = PLAYED_CAMERA)]
    pub played: In<Option<PlacedCamera>>,
    #[input(requests = SIZE)]
    pub size: In<std::collections::HashMap<String, (u32, u32)>>,
    /// What to show, if it changed: mailed to the play by End.
    #[output(provides = PLAY_VIEW)]
    pub view: Out<Option<EditorView>>,
    /// The pointer's events that are the game's (the view is the scene's
    /// camera), in order, and where it lost it.
    #[output(provides = GAME_POINTER)]
    pub game_pointer: Out<Vec<GamePointer>>,
    #[output(provides = PLAYED_VIEW)]
    pub played_view: Out<Option<PlayedView>>,
    #[output(provides = PLAY_EVENTS)]
    pub events: Out<Vec<TabEvent>>,
}

impl PlayView {
    /// What to show: through the scene's camera, or the orbit camera (with
    /// the scene camera's exposure, tone mapping and gamma).
    fn look(state: &ViewHandover) -> EditorLook {
        match state.scene_camera {
            Some((entity, _)) if state.through => EditorLook::Through(entity),
            scene => {
                let orbit = state.orbit.camera();
                let camera = match scene {
                    Some((_, scene)) => {
                        let Camera { exposure, tonemap, gamma, .. } = scene.camera;
                        Camera { exposure, tonemap, gamma, ..orbit.camera }
                    }
                    None => orbit.camera,
                };
                EditorLook::At { camera, transform: orbit.transform() }
            }
        }
    }
}

#[okami_block::block]
impl Block for PlayView {
    fn process(&mut self, io: &Io) {
        // The played tab's: its commands, its picture's size.
        let play = io.read(self.phase).clone();
        let phase = play.phase;
        let tab = play.tab.clone().unwrap_or_default();
        *io.write(self.view) = None;
        if let Some(CursorCapture(wanted)) = io.receive(self.capture).last() {
            self.wants_cursor = wanted;
        }
        for handover in io.receive(self.handover) {
            // A new play: its game hasn't said.
            self.wants_cursor = false;
            self.scene_camera = handover.scene_camera.map(|(_, c)| c);
            self.state = Some(handover);
            self.looking.reset();
            self.sent = None;
            self.said = None;
        }
        if phase == PlayPhase::Off {
            self.state = None;
        }
        if let Some(camera) = *io.read(self.played) {
            self.scene_camera = Some(camera);
        }
        io.write(self.game_pointer).clear();
        let (width, height) = io.read(self.size).get(&tab).copied().unwrap_or(crate::module::SIZE);
        let size = okami_visual::glam::Vec2::new(width as f32, height as f32);
        let scene_camera = self.scene_camera;
        let Some(state) = self.state.as_mut().filter(|_| phase.away()) else {
            *io.write(self.played_view) = self.state.map(|s| PlayedView { orbit: s.orbit, through: s.through });
            self.wants_cursor = false;
            if std::mem::take(&mut self.said_capture) {
                io.write(self.events).push(TabEvent::new(tab, SceneEvent::Capture { on: false }));
            }
            return;
        };
        // Leaving the scene's camera: the orbit camera from where it is.
        let leave = |state: &mut ViewHandover| {
            if state.through
                && let Some(camera) = scene_camera
            {
                state.orbit = match state.orbit.flat {
                    true => OrbitCamera::looking_flat(&camera, (camera.eye - state.orbit.target).length()),
                    false => OrbitCamera::looking(&camera, state.orbit.distance),
                };
            }
            state.through = false;
        };
        let mut game = io.write(self.game_pointer);
        for command in commands_for(&io.read(self.commands), &tab) {
            match command {
                SceneCommand::Through { on: true, entity: None } => state.through = state.scene_camera.is_some(),
                SceneCommand::Through { on: false, entity: None } => {
                    if state.through {
                        game.push(GamePointer::Lost);
                    }
                    leave(state);
                }
                // The game's while the view is its camera.
                SceneCommand::Pointer(pointer) if state.through => {
                    self.looking.reset();
                    game.push(GamePointer::Event(*pointer));
                }
                SceneCommand::Motion { dx, dy } if state.through => game.push(GamePointer::Motion { dx: *dx, dy: *dy }),
                SceneCommand::Pointer(pointer) => {
                    self.looking.flat = state.orbit.flat;
                    let looked = self.looking.pointer(pointer);
                    if !matches!(looked, Looked::Nothing | Looked::Click { .. }) {
                        state.orbit.apply(CameraController::Orbit, looked, size);
                    }
                }
                _ => {}
            }
        }
        drop(game);
        let view = EditorView { camera: state.camera, look: Self::look(state) };
        if self.sent != Some(view) {
            self.sent = Some(view);
            *io.write(self.view) = Some(view);
        }
        if self.said.replace(state.through) != Some(state.through) {
            io.write(self.events).push(TabEvent::new(tab.clone(), SceneEvent::Camera { through: state.through, available: state.scene_camera.is_some(), entity: None, flat: state.orbit.flat }));
        }
        let capture = self.wants_cursor && state.through;
        if std::mem::replace(&mut self.said_capture, capture) != capture {
            io.write(self.events).push(TabEvent::new(tab.clone(), SceneEvent::Capture { on: capture }));
        }
        *io.write(self.played_view) = Some(PlayedView { orbit: state.orbit, through: state.through });
    }
}

