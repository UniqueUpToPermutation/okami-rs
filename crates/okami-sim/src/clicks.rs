//! [`Clicks`]: the mouse's clicks and moves as rays into the scene, for
//! behaviours' `on_click` and `on_mouse_move` (docs/design/behaviours.md §8).

use glam::{UVec2, Vec2, Vec3};
use okami_behaviour::Button;
use okami_block::{Block, In, Inbox, Io, Out, Ports, Tag};
use okami_core::{MouseButton, PointerEvent, PointerEventKind, WindowEvent, WindowEventKind};
use okami_engine::input::{POINTER_INPUT, WINDOW_INPUT};
use okami_geometry::Ray;
use okami_visual::PlacedCamera;

/// This step's clicks ([`Clicks`]'s output).
pub const CLICKS: Tag<Vec<Click>> = Tag::named("okami_sim::clicks");

/// Set the steps where what the mouse points at may have changed
/// ([`Clicks`]'s output).
pub const MOUSE_MOVE: Tag<Option<MouseMove>> = Tag::named("okami_sim::mouse_move");

/// Where the mouse points, every step: the ray from the scene's camera through
/// it, its origin and direction (of length 1); `None` while it isn't over the
/// window ([`Clicks`]'s output, for behaviours' `mouse_ray`).
pub const MOUSE_RAY: Tag<Option<(Vec3, Vec3)>> = Tag::named("okami_sim::mouse_ray");

/// What the scene is seen through: its camera, and the window's inside in pixels
/// (`None`: no camera; [`Clicks`]'s output, for behaviours' `view_ray`).
pub const SEEN_THROUGH: Tag<Option<(PlacedCamera, UVec2)>> = Tag::named("okami_sim::seen_through");

/// The mouse moved, or the camera did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MouseMove {
    /// From the scene's camera through the pointer: origin and direction (of
    /// length 1). `None`: it isn't over the window any more.
    pub ray: Option<(Vec3, Vec3)>,
}

/// A button pressed: the ray from the scene's camera through the pointer.
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Click {
    pub button: Button,
    pub origin: Vec3,
    /// Of length 1.
    pub direction: Vec3,
}

/// Turns the window's mouse presses (or the scene editor's, while it plays
/// the scene) into rays through the scene's first camera, the one drawn
/// through. At most one per button a step, the last: behaviours read what
/// they wrote only the step after, so a second press would be taken as the
/// first was. Likewise one move a step at most: where the mouse ends up, if
/// its ray isn't what it was.
#[derive(Ports, Default)]
pub struct Clicks {
    #[inbox(capacity = 256, requests = POINTER_INPUT)]
    pub pointer: Inbox<PointerEvent>,
    #[inbox(capacity = 16, requests = WINDOW_INPUT)]
    pub window: Inbox<WindowEvent>,
    #[input]
    pub cameras: In<okami_visual::CameraQuery>,
    #[output(provides = CLICKS)]
    pub clicks: Out<Vec<Click>>,
    #[output(provides = MOUSE_MOVE)]
    pub moved: Out<Option<MouseMove>>,
    #[output(provides = MOUSE_RAY)]
    pub mouse_ray: Out<Option<(Vec3, Vec3)>>,
    #[output(provides = SEEN_THROUGH)]
    pub seen_through: Out<Option<(PlacedCamera, UVec2)>>,
    /// Where the pointer is (physical pixels), if over the window.
    #[state]
    cursor: Option<Vec2>,
    /// The window's inside (physical pixels).
    #[state]
    size: UVec2,
    /// The ray last told.
    #[state]
    ray: Option<(Vec3, Vec3)>,
}

#[okami_block::block]
impl Block for Clicks {
    fn process(&mut self, io: &Io) {
        let cameras = io.read(self.cameras);
        let camera = okami_visual::looked_through(&cameras);
        if cameras.view().world().is_some_and(|world| world.is_again()) {
            // Stepped again: the mouse waits for the next new step.
            io.write(self.clicks).clear();
            *io.write(self.moved) = None;
            *io.write(self.mouse_ray) = self.ray;
            *io.write(self.seen_through) = camera.map(|camera| (camera, self.size));
            return;
        }
        for event in io.receive(self.window) {
            if let WindowEventKind::Resized { width, height } = event.kind {
                self.size = UVec2::new(width, height);
            }
        }
        let mut clicks = io.write(self.clicks);
        clicks.clear();
        *io.write(self.seen_through) = camera.map(|camera| (camera, self.size));
        for event in io.receive(self.pointer) {
            match event.kind {
                PointerEventKind::Moved { x, y } => self.cursor = Some(Vec2::new(x, y)),
                PointerEventKind::Left => self.cursor = None,
                PointerEventKind::Button { button, pressed: true } => {
                    let button = match button {
                        MouseButton::Left => Button::Left,
                        MouseButton::Middle => Button::Middle,
                        MouseButton::Right => Button::Right,
                        _ => continue,
                    };
                    let (Some(camera), Some(ray)) = (camera, self.cursor) else {
                        continue;
                    };
                    if let Some((origin, direction)) = ray_through(&camera, ray, self.size) {
                        clicks.retain(|c: &Click| c.button != button);
                        clicks.push(Click { button, origin, direction });
                    }
                }
                _ => {}
            }
        }
        let ray = camera.zip(self.cursor).and_then(|(camera, at)| ray_through(&camera, at, self.size));
        // Compared with the last ray, not the last pointer: a camera moving
        // over a still mouse changes what's under it too.
        let moved = ray != self.ray;
        self.ray = ray;
        *io.write(self.mouse_ray) = ray;
        *io.write(self.moved) = moved.then_some(MouseMove { ray });
    }
}

/// The ray from `camera` through pixel `at` of a view `size` pixels big.
pub fn ray_through(camera: &PlacedCamera, at: Vec2, size: UVec2) -> Option<(Vec3, Vec3)> {
    if size.x == 0 || size.y == 0 {
        return None; // minimised
    }
    let size = size.as_vec2();
    let ndc = Vec2::new(at.x / size.x * 2.0 - 1.0, 1.0 - at.y / size.y * 2.0);
    let ray = Ray::from_ndc(camera.view_proj(size.x / size.y).inverse(), ndc);
    let direction = ray.dir.try_normalize()?;
    ray.origin.is_finite().then_some((ray.origin, direction))
}
