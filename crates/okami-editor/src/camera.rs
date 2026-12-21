//! The editor's camera: it turns around a point, moves closer or further,
//! and slides sideways; the scene's own cameras aren't looked through.

use okami_protocol::scene::{Pointer, PointerButton, PointerKind};
use okami_visual::{
    Camera, PlacedCamera,
    glam::{Mat4, Vec2, Vec3},
};

/// A camera turning around `target`, `distance` away, from `yaw` (around
/// the vertical, radians, 0 looking along −Z) and `pitch` (up, radians).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub fov_y: f32,
}

/// Turning: radians per pixel dragged.
const TURN: f32 = 0.008;
/// Zooming: the distance times this per wheel line.
const ZOOM: f32 = 1.12;
/// Not straight up or down (where "up" stops making sense).
const MAX_PITCH: f32 = 1.55;

impl Default for OrbitCamera {
    fn default() -> Self {
        let camera = PlacedCamera::default();
        Self::looking(&camera, camera.eye.length())
    }
}

impl OrbitCamera {
    /// Where `camera` is, looking where it looks (upright: a roll is lost),
    /// to turn around the point `distance` ahead of it.
    pub fn looking(camera: &PlacedCamera, distance: f32) -> Self {
        let (back, distance) = (-camera.forward(), distance.max(0.01));
        Self {
            target: camera.eye - back * distance,
            yaw: back.x.atan2(back.z),
            pitch: back.y.clamp(-1.0, 1.0).asin().clamp(-MAX_PITCH, MAX_PITCH),
            distance,
            fov_y: camera.camera.fov_y,
        }
    }

    /// The scene around `center`, `radius` across each way, in view.
    pub fn framing(center: Vec3, radius: f32) -> Self {
        let mut camera = Self { target: center, yaw: 0.6, pitch: 0.45, ..Self::default() };
        camera.distance = (radius.max(0.5) / (camera.fov_y / 2.0).tan()) * 1.2;
        camera
    }

    pub fn eye(&self) -> Vec3 {
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        self.target + self.distance * Vec3::new(cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw)
    }

    /// As the renderer's camera (near and far follow the distance).
    pub fn camera(&self) -> PlacedCamera {
        let lens = Camera {
            fov_y: self.fov_y,
            near: (self.distance * 0.01).clamp(0.001, 0.1),
            far: (self.distance * 20.0).max(100.0),
            ..Camera::default()
        };
        PlacedCamera::looking_at(lens, self.eye(), self.target)
    }

    /// World → clip space, for a frame `size` pixels.
    pub fn view_proj(&self, size: Vec2) -> Mat4 {
        self.camera().view_proj(size.x / size.y.max(1.0))
    }

    /// Dragged by `delta` pixels: turned.
    pub fn turn(&mut self, delta: Vec2) {
        self.yaw -= delta.x * TURN;
        self.pitch = (self.pitch + delta.y * TURN).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Dragged by `delta` pixels in a frame `height` pixels tall: the
    /// target slid with the pointer.
    pub fn pan(&mut self, delta: Vec2, height: f32) {
        let forward = (self.target - self.eye()).normalize_or_zero();
        let right = forward.cross(Vec3::Y).normalize_or_zero();
        let up = right.cross(forward);
        // World units per pixel at the target's distance.
        let scale = 2.0 * self.distance * (self.fov_y / 2.0).tan() / height.max(1.0);
        self.target += (-right * delta.x + up * delta.y) * scale;
    }

    /// The wheel turned `lines` (positive: out).
    pub fn zoom(&mut self, lines: f32) {
        self.distance = (self.distance * ZOOM.powf(lines)).clamp(0.01, 10_000.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looking_through_a_camera_keeps_where_it_is() {
        let target = Vec3::new(0.0, 0.5, 0.0);
        let camera = PlacedCamera::looking_at(Camera::default(), Vec3::new(3.0, 2.0, 5.0), target);
        let orbit = OrbitCamera::looking(&camera, camera.eye.distance(target));
        assert!(orbit.eye().distance(camera.eye) < 1e-4, "{:?}", orbit.eye());
        assert!(orbit.target.distance(target) < 1e-4);
        assert!(orbit.camera().view().abs_diff_eq(camera.view(), 1e-4));
    }

    #[test]
    fn turning_keeps_the_distance_and_zooming_changes_it() {
        let mut orbit = OrbitCamera::default();
        let distance = orbit.eye().distance(orbit.target);
        orbit.turn(Vec2::new(40.0, -25.0));
        assert!((orbit.eye().distance(orbit.target) - distance).abs() < 1e-4);
        orbit.zoom(1.0);
        assert!(orbit.distance > distance);
        let target = orbit.target;
        orbit.pan(Vec2::new(10.0, 0.0), 100.0);
        assert_ne!(orbit.target, target);
    }
}

/// A left press that moves less than this (pixels) before it's let go is
/// a click (it picks); further, a drag (it turns the view).
const CLICK_SLOP: f32 = 4.0;

/// What a drag on the viewport does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    Turn,
    Pan,
}

/// What the pointer did to the view (see [`Looking::pointer`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Looked {
    Nothing,
    /// Turn by this many pixels.
    Turn(Vec2),
    /// Pan by this many pixels.
    Pan(Vec2),
    /// Zoom by this many wheel lines.
    Zoom(f32),
    /// A click at this pixel (`toggle`: Ctrl/Cmd held).
    Click { x: u32, y: u32, toggle: bool },
}

/// The pointer's gestures on the viewport, for the orbit camera: a drag
/// turns (Shift or the middle button: pans), the wheel zooms, a left press
/// that barely moves is a click. The editing view's and Play's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Looking {
    drag: Option<Drag>,
    /// Where a left press began that may still be a click (it hasn't
    /// moved [`CLICK_SLOP`] yet): the view doesn't turn until it has.
    click: Option<Vec2>,
    /// Ctrl/Cmd held at that press.
    toggle: bool,
    pointer: Vec2,
}

impl Looking {
    /// Forget any press (the pointer went elsewhere).
    pub fn reset(&mut self) {
        self.drag = None;
        self.click = None;
    }

    /// What `pointer` does.
    pub fn pointer(&mut self, pointer: &Pointer) -> Looked {
        let at = Vec2::new(pointer.x, pointer.y);
        let delta = at - self.pointer;
        self.pointer = at;
        match pointer.kind {
            PointerKind::Down => {
                self.drag = Some(match (pointer.button, pointer.shift) {
                    (PointerButton::Middle, _) | (_, true) => Drag::Pan,
                    _ => Drag::Turn,
                });
                self.click = (pointer.button == PointerButton::Left && !pointer.shift).then_some(at);
                self.toggle = pointer.ctrl;
                Looked::Nothing
            }
            PointerKind::Move => {
                let Some(drag) = self.drag else { return Looked::Nothing };
                // Still a click: the view holds. Past it, the view turns
                // by all the pointer moved.
                let delta = match self.click {
                    Some(start) if at.distance(start) < CLICK_SLOP => return Looked::Nothing,
                    Some(start) => {
                        self.click = None;
                        at - start
                    }
                    None => delta,
                };
                match drag {
                    Drag::Turn => Looked::Turn(delta),
                    Drag::Pan => Looked::Pan(delta),
                }
            }
            PointerKind::Up | PointerKind::Leave => {
                self.drag = None;
                match self.click.take() {
                    Some(start) if pointer.kind == PointerKind::Up => {
                        Looked::Click { x: start.x.max(0.0).round() as u32, y: start.y.max(0.0).round() as u32, toggle: self.toggle }
                    }
                    _ => Looked::Nothing,
                }
            }
            PointerKind::Wheel => Looked::Zoom(pointer.delta),
        }
    }
}

impl OrbitCamera {
    /// Apply a gesture (turn, pan or zoom; `height`: the viewport's, in
    /// pixels). Whether it moved.
    pub fn apply(&mut self, looked: Looked, height: f32) -> bool {
        match looked {
            Looked::Turn(delta) => self.turn(delta),
            Looked::Pan(delta) => self.pan(delta, height),
            Looked::Zoom(lines) => self.zoom(lines),
            Looked::Nothing | Looked::Click { .. } => return false,
        }
        true
    }
}
