//! The editor's camera: it turns around a point, moves closer or further,
//! and slides sideways; the scene's own cameras aren't looked through. In a
//! 2D scene it's flat ([`OrbitCamera::flat`]): looking down −Z,
//! orthographic, panning and zooming about the pointer, never turning. So
//! are the views from a side ([`OrbitCamera::from_side`]), each along its axis.
//!
//! Flying ([`CameraController::Fly`]) is the same camera moved otherwise:
//! turned, its eye stays and the point it turned around goes. So the view is
//! the same whichever moves it, and nothing is converted between them.

use okami_protocol::scene::{CameraController, Pointer, PointerButton, PointerKind, ViewSide};
use okami_visual::{
    Camera, PlacedCamera, Projection,
    glam::{Mat4, Quat, Vec2, Vec3},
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
    /// A 2D scene's view: straight down −Z at `target`, orthographic, as
    /// tall as a perspective view `distance` away would be at the target
    /// (so panning and zooming read the same); never turned.
    pub flat: bool,
    /// Straight at `target` from this side, orthographic and never turned,
    /// as a flat view is. [`ViewSide::Free`]: from where `yaw` and `pitch` say.
    pub side: ViewSide,
}

/// A flat view's eye: this far in front of the target (so what's
/// a little in front of the plane is still seen).
const FLAT_DEPTH: f32 = 500.0;

/// Turning: radians per pixel dragged.
const TURN: f32 = 0.008;
/// Looking around from the eye: radians per pixel (finer: what's seen moves
/// by all of it, near or far).
const LOOK: f32 = 0.0035;
/// Seen at least this far (world units), however near what the view turns around is.
const MIN_FAR: f32 = 1000.0;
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
            flat: false,
            side: ViewSide::Free,
        }
    }

    /// Flat, where `camera` is: the point `ahead` in front of it its
    /// target, as tall as it sees there (an orthographic camera: its
    /// `height`; how wide the view will be isn't known).
    pub fn looking_flat(camera: &PlacedCamera, ahead: f32) -> Self {
        let fov_y = Self::default().fov_y;
        let half = camera.camera.half_height_at(ahead.max(0.01), f32::INFINITY);
        let target = camera.eye + camera.forward() * ahead;
        Self { target, yaw: 0.0, pitch: 0.0, distance: (half / (fov_y / 2.0).tan()).max(0.01), fov_y, flat: true, side: ViewSide::Free }
    }

    /// Flat (`flat`: looking down −Z, the same distance), or not.
    pub fn set_flat(&mut self, flat: bool) {
        self.flat = flat;
        if flat {
            (self.yaw, self.pitch) = (0.0, 0.0);
        }
    }

    /// The same place, as big, from `side`.
    pub fn from_side(self, side: ViewSide) -> Self {
        Self { side, ..self }
    }

    /// Orthographic, along an axis: a 2D scene's, or from a side.
    pub fn is_flat(&self) -> bool {
        self.flat || self.side != ViewSide::Free
    }

    /// A flat view's right, up, and back (from the target to the eye).
    fn axes(&self) -> [Vec3; 3] {
        match self.side {
            ViewSide::Free => [Vec3::X, Vec3::Y, Vec3::Z],
            ViewSide::Top => [Vec3::X, Vec3::NEG_Z, Vec3::Y],
            ViewSide::Front => [Vec3::X, Vec3::Y, Vec3::Z],
            ViewSide::Side => [Vec3::NEG_Z, Vec3::Y, Vec3::X],
        }
    }

    /// Half the view's height at the target, in world units.
    pub fn half_height(&self) -> f32 {
        self.distance * (self.fov_y / 2.0).tan()
    }

    /// The scene around `center`, `radius` across each way, in view (flat:
    /// from straight in front).
    pub fn framing(center: Vec3, radius: f32, flat: bool) -> Self {
        let mut camera = Self { target: center, yaw: 0.6, pitch: 0.45, ..Self::default() };
        camera.set_flat(flat);
        camera.distance = (radius.max(0.5) / (camera.fov_y / 2.0).tan()) * 1.2;
        camera
    }

    pub fn eye(&self) -> Vec3 {
        if self.is_flat() {
            return self.target + self.axes()[2] * FLAT_DEPTH;
        }
        let (sin_yaw, cos_yaw) = self.yaw.sin_cos();
        let (sin_pitch, cos_pitch) = self.pitch.sin_cos();
        self.target + self.distance * Vec3::new(cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw)
    }

    /// As the renderer's camera (near and far follow the distance; flat:
    /// orthographic, as tall as [`half_height`](Self::half_height) says).
    pub fn camera(&self) -> PlacedCamera {
        if self.is_flat() {
            let lens = Camera {
                fov_y: self.fov_y,
                projection: Projection::Orthographic,
                height: 2.0 * self.half_height(),
                near: 0.1,
                far: 2.0 * FLAT_DEPTH,
                ..Camera::default()
            };
            // (Not `looking_at`: along Y it can't tell which way is up.)
            let [right, up, back] = self.axes().map(|axis| axis.extend(0.0));
            return PlacedCamera::new(lens, Mat4::from_cols(right, up, back, self.eye().extend(1.0)));
        }
        let lens = Camera {
            fov_y: self.fov_y,
            near: (self.distance * 0.01).clamp(0.001, 0.1),
            far: (self.distance * 20.0).max(MIN_FAR),
            ..Camera::default()
        };
        PlacedCamera::looking_at(lens, self.eye(), self.target)
    }

    /// World → clip space, for a frame `size` pixels.
    pub fn view_proj(&self, size: Vec2) -> Mat4 {
        self.camera().view_proj(size.x / size.y.max(1.0))
    }

    /// Dragged by `delta` pixels: turned (flat: never).
    pub fn turn(&mut self, delta: Vec2) {
        if self.is_flat() {
            return;
        }
        self.turn_by(delta * TURN);
    }

    /// Turned around the target by `angles` (radians: right, down).
    fn turn_by(&mut self, angles: Vec2) {
        self.yaw -= angles.x;
        self.pitch = (self.pitch + angles.y).clamp(-MAX_PITCH, MAX_PITCH);
    }

    /// Dragged by `delta` pixels: looks around, the eye where it was (flat:
    /// never).
    pub fn look(&mut self, delta: Vec2) {
        if self.is_flat() {
            return;
        }
        let eye = self.eye();
        self.turn_by(delta * LOOK);
        self.target += eye - self.eye();
    }

    /// Moved by `by` (world units): right, up the world's Y, and forward,
    /// where it looks (flat: never).
    pub fn travel(&mut self, by: Vec3) {
        if self.is_flat() {
            return;
        }
        let forward = (self.target - self.eye()).normalize_or_zero();
        self.target += travelled(forward, by);
    }

    /// Dragged by `delta` pixels in a frame `height` pixels tall: the
    /// target slid with the pointer.
    pub fn pan(&mut self, delta: Vec2, height: f32) {
        let (right, up) = if self.is_flat() {
            let [right, up, _] = self.axes();
            (right, up)
        } else {
            let forward = (self.target - self.eye()).normalize_or_zero();
            let right = forward.cross(Vec3::Y).normalize_or_zero();
            (right, right.cross(forward))
        };
        // World units per pixel at the target's distance.
        let scale = 2.0 * self.half_height() / height.max(1.0);
        self.target += (-right * delta.x + up * delta.y) * scale;
    }

    /// The wheel turned `lines` (positive: out).
    pub fn zoom(&mut self, lines: f32) {
        self.distance = (self.distance * ZOOM.powf(lines)).clamp(0.01, 10_000.0);
    }

    /// The wheel turned `lines` with the pointer at `at` (pixels, in a
    /// frame `size`): flat, what's under the pointer stays under it; else
    /// as [`zoom`](Self::zoom).
    pub fn zoom_at(&mut self, lines: f32, at: Vec2, size: Vec2) {
        if !self.is_flat() {
            return self.zoom(lines);
        }
        // From the middle, in world units: right and up.
        let offset = |camera: &Self| {
            let per_pixel = 2.0 * camera.half_height() / size.y.max(1.0);
            Vec2::new(at.x - size.x / 2.0, size.y / 2.0 - at.y) * per_pixel
        };
        let before = offset(self);
        self.zoom(lines);
        let moved = before - offset(self);
        let [right, up, _] = self.axes();
        self.target += right * moved.x + up * moved.y;
    }
}

/// A left press that moves less than this (pixels) before it's let go is
/// a click (it picks); further, a drag (it turns the view).
pub(crate) const CLICK_SLOP: f32 = 4.0;

/// What a drag on the viewport does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    Turn,
    Pan,
    /// Nothing (a flat view's plain left drag: it may still be a click).
    Hold,
}

/// What the pointer did to the view (see [`Looking::pointer`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Looked {
    Nothing,
    /// Turn by this many pixels.
    Turn(Vec2),
    /// Pan by this many pixels.
    Pan(Vec2),
    /// Zoom by this many wheel lines, the pointer here.
    Zoom { lines: f32, at: Vec2 },
    /// Fly this far (world units): right, up, forward.
    Travel(Vec3),
    /// A click at this pixel (`toggle`: Ctrl/Cmd held).
    Click { x: u32, y: u32, toggle: bool },
}

/// The pointer's gestures on the viewport, for the orbit camera: a drag
/// turns (Shift, Space or the middle button: pans), the wheel zooms, a
/// left press that barely moves is a click. A flat view's ([`flat`](Self::flat)):
/// the middle or right button pans, or Space (or Shift) with the left; a
/// plain left drag does nothing. The editing view's and Play's.
#[derive(Debug, Clone, Copy, Default)]
pub struct Looking {
    /// The view is flat (a 2D scene's).
    pub flat: bool,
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
                let panning = pointer.shift || pointer.space;
                self.drag = Some(match (pointer.button, panning, self.flat) {
                    (PointerButton::Middle, ..) | (_, true, _) | (PointerButton::Right, _, true) => Drag::Pan,
                    (_, _, true) => Drag::Hold,
                    _ => Drag::Turn,
                });
                self.click = (pointer.button == PointerButton::Left && !panning).then_some(at);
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
                    Drag::Hold => Looked::Nothing,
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
            PointerKind::Wheel => Looked::Zoom { lines: pointer.delta, at },
        }
    }
}

impl OrbitCamera {
    /// Apply a gesture (turn, pan or zoom; `size`: the viewport's, in
    /// pixels) as `controller` has it. Whether it moved. Flat, both do the same.
    pub fn apply(&mut self, controller: CameraController, looked: Looked, size: Vec2) -> bool {
        let fly = controller == CameraController::Fly && !self.is_flat();
        match looked {
            Looked::Turn(delta) if fly => self.look(delta),
            Looked::Turn(delta) => self.turn(delta),
            Looked::Pan(delta) => self.pan(delta, size.y),
            // As far as zooming would go, but on past the target.
            Looked::Zoom { lines, .. } if fly => self.travel(Vec3::Z * closer(self.distance, lines)),
            Looked::Zoom { lines, at } => self.zoom_at(lines, at, size),
            Looked::Travel(by) => self.travel(by),
            Looked::Nothing | Looked::Click { .. } => return false,
        }
        true
    }
}

/// How much closer the wheel turned `lines` brings a camera to what's
/// `distance` ahead.
fn closer(distance: f32, lines: f32) -> f32 {
    distance - (distance * ZOOM.powf(lines)).clamp(0.01, 10_000.0)
}

/// `by` (right, up, forward) in the world, for a camera looking `forward`.
fn travelled(forward: Vec3, by: Vec3) -> Vec3 {
    let right = forward.cross(Vec3::Y).normalize_or_zero();
    right * by.x + Vec3::Y * by.y + forward * by.z
}

/// Apply a gesture to a scene's camera itself, looked through: turned around
/// the point `ahead` in front of it, slid with the pointer, or moved closer to
/// that point or further (`ahead` follows; an orthographic camera stays:
/// closer looks the same). As [`OrbitCamera::apply`], but it keeps its roll.
/// Flying, turning keeps its eye and the wheel keeps `ahead`. Whether it moved.
pub fn move_camera(camera: &mut PlacedCamera, ahead: &mut f32, controller: CameraController, looked: Looked, size: Vec2) -> bool {
    let fly = controller == CameraController::Fly;
    match looked {
        Looked::Turn(delta) => {
            let target = camera.eye + camera.forward() * *ahead;
            let forward = camera.forward();
            // Level, so its roll stays what it is (straight up or down: its own right).
            let right = forward.cross(Vec3::Y).try_normalize().unwrap_or(camera.rotation * Vec3::X);
            let pitch = (-forward.y).clamp(-1.0, 1.0).asin();
            let angles = delta * if fly { LOOK } else { TURN };
            let pitched = (pitch + angles.y).clamp(-MAX_PITCH, MAX_PITCH) - pitch;
            let turn = Quat::from_rotation_y(-angles.x) * Quat::from_axis_angle(right, -pitched);
            camera.rotation = (turn * camera.rotation).normalize();
            if !fly {
                camera.eye = target - camera.forward() * *ahead;
            }
        }
        Looked::Pan(delta) => {
            let scale = camera.camera.world_per_pixel(*ahead, size);
            camera.eye += camera.rotation * Vec3::new(-delta.x, delta.y, 0.0) * scale;
        }
        Looked::Zoom { lines, .. } => {
            if camera.camera.projection == Projection::Orthographic {
                return false;
            }
            let closer = closer(*ahead, lines);
            camera.eye += camera.forward() * closer;
            if !fly {
                *ahead -= closer;
            }
        }
        Looked::Travel(by) => camera.eye += travelled(camera.forward(), by),
        Looked::Nothing | Looked::Click { .. } => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A camera looked through moves as the orbit camera there would, and
    /// keeps its roll.
    #[test]
    fn a_camera_moves_as_the_orbit_camera_does() {
        let target = Vec3::new(0.5, 0.5, 0.0);
        let upright = PlacedCamera::looking_at(Camera::default(), Vec3::new(3.0, 2.0, 5.0), target);
        let size = Vec2::new(400.0, 200.0);
        let rolled = PlacedCamera { rotation: upright.rotation * Quat::from_rotation_z(0.4), ..upright };
        let gestures = [
            Looked::Turn(Vec2::new(30.0, 20.0)),
            Looked::Turn(Vec2::new(-10.0, 1e4)),
            Looked::Pan(Vec2::new(12.0, -7.0)),
            Looked::Zoom { lines: 2.0, at: Vec2::ZERO },
            Looked::Travel(Vec3::new(1.0, 2.0, 3.0)),
        ];
        let both = [CameraController::Orbit, CameraController::Fly];
        for (controller, looked) in both.into_iter().flat_map(|c| gestures.map(|g| (c, g))) {
            let mut ahead = upright.eye.distance(target);
            let mut orbit = OrbitCamera::looking(&upright, ahead);
            let mut camera = upright;
            let apply = |orbit: &mut OrbitCamera, camera: &mut PlacedCamera, ahead: &mut f32, looked| {
                orbit.apply(controller, looked, size) && move_camera(camera, ahead, controller, looked, size)
            };
            assert!(apply(&mut orbit, &mut camera, &mut ahead, looked));
            assert!(camera.eye.distance(orbit.eye()) < 1e-3, "{looked:?}: {} or {}", camera.eye, orbit.eye());
            assert!(camera.forward().abs_diff_eq(orbit.camera().forward(), 1e-3), "{looked:?}");
            assert!((ahead - orbit.distance).abs() < 1e-3, "{looked:?}");
            if matches!(looked, Looked::Turn(_)) {
                let (mut ahead, mut tilted) = (upright.eye.distance(target), rolled);
                move_camera(&mut tilted, &mut ahead, controller, looked, size);
                let roll = camera.rotation.inverse() * tilted.rotation;
                assert!(roll.abs_diff_eq(Quat::from_rotation_z(0.4), 1e-3), "{looked:?}: {roll}");
            }
        }
        let mut flat = PlacedCamera { camera: Camera { projection: Projection::Orthographic, ..Camera::default() }, ..upright };
        assert!(!move_camera(&mut flat, &mut 5.0, CameraController::Orbit, Looked::Zoom { lines: 2.0, at: Vec2::ZERO }, size));
    }

    /// Flying, turning keeps the eye and the wheel goes past what was the
    /// target; a flat view does as it ever does.
    #[test]
    fn flying_looks_around_from_the_eye() {
        let size = Vec2::new(400.0, 200.0);
        let start = OrbitCamera::framing(Vec3::new(1.0, 2.0, 3.0), 4.0, false);
        let mut camera = start;
        camera.apply(CameraController::Fly, Looked::Turn(Vec2::new(200.0, -50.0)), size);
        assert!(camera.eye().distance(start.eye()) < 1e-4, "{} or {}", camera.eye(), start.eye());
        // The mouse to the right looks right, up looks up.
        let (was, now) = (start.camera(), camera.camera());
        assert!(now.forward().dot(was.rotation * Vec3::X) > 0.1 && now.forward().y > was.forward().y);
        // Forward is where it looks; up is the world's.
        let eye = camera.eye();
        camera.apply(CameraController::Fly, Looked::Travel(Vec3::new(0.0, 0.0, 2.0)), size);
        assert!((camera.eye() - eye).abs_diff_eq(now.forward() * 2.0, 1e-4));
        camera.apply(CameraController::Fly, Looked::Travel(Vec3::new(0.0, 1.0, 0.0)), size);
        assert!((camera.eye() - eye).abs_diff_eq(now.forward() * 2.0 + Vec3::Y, 1e-4));
        // The wheel: on past the target, however often.
        for _ in 0..40 {
            camera.apply(CameraController::Fly, Looked::Zoom { lines: -1.0, at: Vec2::ZERO }, size);
        }
        assert!(camera.eye().distance(eye) > 3.0 * start.distance && camera.distance == start.distance);
        // Flat: no turning, no travelling.
        let flat = OrbitCamera::framing(Vec3::ZERO, 4.0, true);
        let mut moved = flat;
        moved.apply(CameraController::Fly, Looked::Turn(Vec2::splat(50.0)), size);
        moved.apply(CameraController::Fly, Looked::Travel(Vec3::ONE), size);
        assert_eq!(moved, flat);
    }

    #[test]
    fn looking_through_a_camera_keeps_where_it_is() {
        let target = Vec3::new(0.0, 0.5, 0.0);
        let camera = PlacedCamera::looking_at(Camera::default(), Vec3::new(3.0, 2.0, 5.0), target);
        let orbit = OrbitCamera::looking(&camera, camera.eye.distance(target));
        assert!(orbit.eye().distance(camera.eye) < 1e-4, "{:?}", orbit.eye());
        assert!(orbit.target.distance(target) < 1e-4);
        assert!(orbit.camera().view().abs_diff_eq(camera.view(), 1e-4));
    }

    /// Flat: straight down −Z, orthographic, never turned; panning moves
    /// in X and Y; zooming keeps the point under the pointer.
    #[test]
    fn a_flat_view_pans_and_zooms_about_the_pointer() {
        let mut orbit = OrbitCamera::framing(Vec3::new(3.0, 2.0, 0.0), 4.0, true);
        let camera = orbit.camera();
        assert_eq!(camera.camera.projection, Projection::Orthographic);
        assert!(camera.forward().abs_diff_eq(Vec3::NEG_Z, 1e-5), "{}", camera.forward());
        let size = Vec2::new(400.0, 200.0);
        // Where pixel `at` lands on the plane z = 0.
        let on_plane = |orbit: &OrbitCamera, at: Vec2| {
            let inverse = orbit.view_proj(size).inverse();
            let ndc = Vec2::new(at.x / size.x * 2.0 - 1.0, 1.0 - at.y / size.y * 2.0);
            inverse.project_point3(ndc.extend(0.5)).truncate()
        };
        let at = Vec2::new(300.0, 40.0);
        let under = on_plane(&orbit, at);
        orbit.zoom_at(-3.0, at, size);
        assert!(on_plane(&orbit, at).distance(under) < 1e-3, "still under the pointer");
        let (target, eye) = (orbit.target, orbit.eye());
        orbit.turn(Vec2::new(40.0, 30.0));
        assert_eq!(orbit.eye(), eye, "never turned");
        orbit.pan(Vec2::new(10.0, -5.0), size.y);
        let moved = orbit.target - target;
        assert!(moved.x < 0.0 && moved.y < 0.0 && moved.z == 0.0, "{moved}");
        // From an orthographic camera: as tall as it sees.
        let lens = Camera { projection: Projection::Orthographic, height: 12.0, ..Camera::default() };
        let scene = PlacedCamera::looking_at(lens, Vec3::new(5.0, 4.0, 10.0), Vec3::new(5.0, 4.0, 0.0));
        let flat = OrbitCamera::looking_flat(&scene, 10.0);
        assert!((flat.half_height() - 6.0).abs() < 1e-4 && flat.target.truncate().distance(Vec2::new(5.0, 4.0)) < 1e-4);
    }

    /// From each side: straight at the target, which stays in the middle, what's
    /// to the right and what's up as they should be; panning and zooming
    /// stay across the way it looks.
    #[test]
    fn sides_look_along_their_axis() {
        let target = Vec3::new(3.0, 2.0, -1.0);
        let size = Vec2::new(400.0, 200.0);
        for (side, forward, right, up) in [
            (ViewSide::Top, Vec3::NEG_Y, Vec3::X, Vec3::NEG_Z),
            (ViewSide::Front, Vec3::NEG_Z, Vec3::X, Vec3::Y),
            (ViewSide::Side, Vec3::NEG_X, Vec3::NEG_Z, Vec3::Y),
        ] {
            let mut orbit = OrbitCamera::framing(target, 4.0, false).from_side(side);
            assert_eq!(orbit.camera().camera.projection, Projection::Orthographic);
            assert!(orbit.camera().forward().abs_diff_eq(forward, 1e-5), "{side:?}: {}", orbit.camera().forward());
            let on_screen = |orbit: &OrbitCamera, point: Vec3| orbit.view_proj(size).project_point3(point).truncate();
            assert!(on_screen(&orbit, target).length() < 1e-4, "{side:?}");
            assert!(on_screen(&orbit, target + right).x > 0.05 && on_screen(&orbit, target + up).y > 0.05, "{side:?}");
            // What's under the pointer stays under it, zooming and panning.
            let point = target + right * 1.5 + up;
            let ndc = on_screen(&orbit, point);
            let at = Vec2::new((ndc.x + 1.0) * 0.5 * size.x, (1.0 - ndc.y) * 0.5 * size.y);
            orbit.zoom_at(-3.0, at, size);
            assert!(on_screen(&orbit, point).distance(ndc) < 1e-3, "{side:?}");
            orbit.pan(Vec2::new(40.0, 20.0), size.y);
            let moved = on_screen(&orbit, point) - ndc;
            assert!(moved.distance(Vec2::new(0.2, -0.2)) < 1e-3, "{side:?}: {moved}");
            assert!((orbit.target - target).dot(forward).abs() < 1e-4, "{side:?}");
        }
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
