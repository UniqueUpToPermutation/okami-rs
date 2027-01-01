//! The gizmo on the selected entity, in three modes ([`GizmoMode`]):
//! **translate** (arrows along the world's axes, a square between each
//! two for moving in their plane, and a box in the middle for moving in
//! the plane facing the camera), **rotate** (rings around
//! them) and **scale** (handles along the entity's own axes, and a box in
//! the middle). Drawn by the renderer as debug drawing on top of
//! everything ([`Gizmo::debug`]), the same size on screen however far
//! away, and hit-tested
//! against the pointer; the [`Editor`](crate::Editor) does the dragging.
//!
//! In a 2D scene it's flat ([`Gizmo::flat`]): moving has the X and Y
//! arrows and the XY square, turning the ring around Z, scaling the X and
//! Y handles and the middle box (which leaves Z's scale alone).

use okami_protocol::scene::GizmoMode;
use okami_visual::{
    DebugLayer, PlacedCamera,
    glam::{Mat4, Vec2, Vec3, Vec4, Vec4Swizzles},
};

/// X, Y, Z.
pub const AXES: [Vec3; 3] = [Vec3::X, Vec3::Y, Vec3::Z];

/// An arrow's or a scale handle's length on screen, in pixels.
const LENGTH: f32 = 80.0;
/// A ring's radius on screen, in pixels.
const RADIUS: f32 = 70.0;
/// Points on a ring.
const RING_POINTS: usize = 64;
/// An arrow shorter than this on screen (pointing at the camera) isn't drawn.
const SHORTEST: f32 = 12.0;
/// How near a handle the pointer must be to take it, in pixels.
const REACH: f32 = 10.0;
/// Lines, half their width (a line is `2·n + 1` pixels wide): as drawn, and
/// the handle under the pointer or dragged.
const THICKNESS: i32 = 2;
const THICKNESS_ACTIVE: i32 = 3;
/// A scale handle's tip: half its side, in pixels.
const TIP: i32 = 7;
/// An arrow's head, in pixels: how far it reaches past the arrow's end,
/// how far it starts before it, and half its width at the base.
const HEAD_AHEAD: f32 = 12.0;
const HEAD_BEHIND: f32 = 8.0;
const HEAD_HALF_WIDTH: f32 = 8.0;
/// The scale gizmo's middle box: half its side, in pixels.
const CENTRE_BOX: i32 = 9;
/// The move gizmo's middle box: half its side, in pixels.
const MOVE_BOX: i32 = 6;
/// The dot in the middle of the rotate gizmo: half its side, in pixels.
const CENTRE_DOT: i32 = 4;
/// A plane's square: from this far along each of its two axes to this far,
/// as parts of an arrow's length (from 0: two of its sides on the arrows).
const PLANE_NEAR: f32 = 0.0;
const PLANE_FAR: f32 = 0.5;
/// A square smaller than this on screen (seen edge on), in square pixels,
/// isn't drawn.
const SMALLEST_PLANE: f32 = 60.0;
/// How much of a square's colour covers what's under it: as drawn, and
/// under the pointer or dragged.
const PLANE_ALPHA: f32 = 0.45;
const PLANE_ALPHA_ACTIVE: f32 = 0.7;

/// A guide line ([`Gizmo::guides`]): its width in pixels, how much it covers.
const GUIDE_WIDTH: f32 = 1.5;
const GUIDE_ALPHA: f32 = 0.8;

const COLORS: [[u8; 3]; 3] = [[230, 70, 70], [100, 205, 85], [80, 130, 245]];
/// The handle under the pointer, or being dragged.
pub const ACTIVE: [u8; 3] = [255, 215, 60];
const CENTRE: [u8; 3] = [240, 240, 240];

/// The part of a gizmo the pointer takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    /// Axis 0, 1 or 2 of the gizmo's: its arrow, ring or scale handle.
    Axis(usize),
    /// The move gizmo's square for the plane across axis 0, 1 or 2 (the
    /// other two axes' plane: `Plane(2)` moves in X and Y).
    Plane(usize),
    /// The middle box: the scale gizmo's (scale evenly) or the move
    /// gizmo's (move in the plane facing the camera).
    Centre,
}

/// The gizmo on a point, seen through a camera.
#[derive(Debug, Clone, Copy)]
pub struct Gizmo {
    pub mode: GizmoMode,
    /// Where the entity is, in the world.
    pub origin: Vec3,
    /// Its axes, unit length in the world: the world's (translate, rotate),
    /// or the entity's own (scale).
    pub axes: [Vec3; 3],
    /// Where the camera is, and which way it looks (unit length).
    pub eye: Vec3,
    pub forward: Vec3,
    view_proj: Mat4,
    /// The frame, in pixels.
    size: Vec2,
    /// World units per pixel at the origin's depth.
    unit: f32,
    /// A 2D scene's: nothing that would change Z (see the module's docs).
    pub flat: bool,
}

impl Gizmo {
    pub fn new(mode: GizmoMode, origin: Vec3, axes: [Vec3; 3], camera: &PlacedCamera, size: Vec2) -> Self {
        let forward = camera.forward();
        let depth = (origin - camera.eye).dot(forward).max(1e-4);
        let unit = camera.camera.world_per_pixel(depth, size);
        let view_proj = camera.view_proj(size.x / size.y.max(1.0));
        Self { mode, origin, axes, eye: camera.eye, forward, view_proj, size, unit, flat: false }
    }

    /// Flat (a 2D scene's), or not.
    pub fn flat(self, flat: bool) -> Self {
        Self { flat, ..self }
    }

    /// Whether axis `axis`'s arrow, ring or handle is there: all of them,
    /// but flat only X's and Y's arrows and handles, and Z's ring.
    pub fn shows(&self, axis: usize) -> bool {
        !self.flat || (self.mode == GizmoMode::Rotate) == (axis == 2)
    }

    /// The frame it's drawn on, in pixels.
    pub fn size(&self) -> Vec2 {
        self.size
    }

    /// `point` in the frame's pixels (`None`: behind the camera).
    pub fn screen(&self, point: Vec3) -> Option<Vec2> {
        let clip = self.view_proj * point.extend(1.0);
        if clip.w <= 1e-5 {
            return None;
        }
        let ndc = clip.xy() / clip.w;
        Some(Vec2::new((ndc.x + 1.0) * 0.5 * self.size.x, (1.0 - ndc.y) * 0.5 * self.size.y))
    }

    /// Axis `axis`'s arrow or scale handle on screen, from the centre to
    /// its tip (`None`: pointing at the camera, or behind it).
    pub fn line(&self, axis: usize) -> Option<(Vec2, Vec2)> {
        if !self.shows(axis) {
            return None;
        }
        let centre = self.screen(self.origin)?;
        let tip = self.screen(self.origin + self.axes[axis] * LENGTH * self.unit)?;
        (centre.distance(tip) >= SHORTEST).then_some((centre, tip))
    }

    /// Axis `axis`'s ring on screen: points around it, the first again at
    /// the end (empty if any is behind the camera).
    pub fn ring(&self, axis: usize) -> Vec<Vec2> {
        if !self.shows(axis) {
            return Vec::new();
        }
        let (u, v) = (self.axes[(axis + 1) % 3], self.axes[(axis + 2) % 3]);
        let radius = RADIUS * self.unit;
        let points: Option<Vec<Vec2>> = (0..=RING_POINTS)
            .map(|i| {
                let t = i as f32 / RING_POINTS as f32 * std::f32::consts::TAU;
                self.screen(self.origin + (u * t.cos() + v * t.sin()) * radius)
            })
            .collect();
        points.unwrap_or_default()
    }

    /// The move gizmo's square for the plane across axis `axis`, on
    /// screen: its four corners in order (`None`: seen edge on, behind
    /// the camera, or not moving).
    pub fn plane(&self, axis: usize) -> Option<[Vec2; 4]> {
        if self.mode != GizmoMode::Translate || (self.flat && axis != 2) {
            return None;
        }
        let (u, v) = (self.axes[(axis + 1) % 3], self.axes[(axis + 2) % 3]);
        let length = LENGTH * self.unit;
        let corner = |a: f32, b: f32| self.screen(self.origin + (u * a + v * b) * length);
        let (n, f) = (PLANE_NEAR, PLANE_FAR);
        let corners = [corner(n, n)?, corner(f, n)?, corner(f, f)?, corner(n, f)?];
        (area(&corners) >= SMALLEST_PLANE).then_some(corners)
    }

    /// The handle under `pointer`, if any: a middle box, else a square the
    /// pointer is in, else the nearest arrow, ring or handle.
    pub fn hit(&self, pointer: Vec2) -> Option<Handle> {
        let centre_box = match self.mode {
            GizmoMode::Scale => Some(CENTRE_BOX),
            GizmoMode::Translate => Some(MOVE_BOX),
            GizmoMode::Rotate => None,
        };
        if let Some(half) = centre_box
            && let Some(centre) = self.screen(self.origin)
            && (pointer - centre).abs().max_element() <= half as f32 + 2.0
        {
            return Some(Handle::Centre);
        }
        if let Some(axis) = (0..3).find(|&axis| self.plane(axis).is_some_and(|q| inside(pointer, &q))) {
            return Some(Handle::Plane(axis));
        }
        (0..3)
            .filter_map(|axis| {
                let distance = match self.mode {
                    GizmoMode::Rotate => distance_to_polyline(pointer, &self.ring(axis)),
                    _ => self.line(axis).map(|(a, b)| distance_to_segment(pointer, a, b)),
                }?;
                (distance <= REACH).then_some((axis, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(axis, _)| Handle::Axis(axis))
    }

    /// Where along the line through the origin in `direction` (world
    /// units from the origin) the pointer's ray passes nearest (`None`: the
    /// ray runs along it).
    pub fn along(&self, direction: Vec3, pointer: Vec2) -> Option<f32> {
        let (from, ray) = self.ray(pointer)?;
        // The nearest points of two lines: origin + direction·s, from + ray·t.
        let w = self.origin - from;
        let (a, b, c) = (direction.dot(direction), direction.dot(ray), ray.dot(ray));
        let (d, e) = (direction.dot(w), ray.dot(w));
        let denominator = a * c - b * b;
        (denominator.abs() > 1e-6 * a * c).then_some((b * e - c * d) / denominator)
    }

    /// Where the pointer's ray meets the plane through the origin across
    /// `normal` (`None`: it runs along the plane, nearly, or meets it
    /// behind the camera).
    pub fn on_plane(&self, normal: Vec3, pointer: Vec2) -> Option<Vec3> {
        let (from, ray) = self.ray(pointer)?;
        let facing = ray.dot(normal);
        // Nearly along it, a pixel moves the point a long way off.
        if facing.abs() < 0.02 {
            return None;
        }
        let t = (self.origin - from).dot(normal) / facing;
        (t >= 0.0).then(|| from + ray * t)
    }

    /// The ray through `pointer`: where it starts (the near plane) and its
    /// direction.
    fn ray(&self, pointer: Vec2) -> Option<(Vec3, Vec3)> {
        let ndc = Vec2::new(pointer.x / self.size.x * 2.0 - 1.0, 1.0 - pointer.y / self.size.y * 2.0);
        let inverse = self.view_proj.inverse();
        let near = inverse.project_point3(ndc.extend(0.0));
        let far = inverse.project_point3(ndc.extend(1.0));
        let direction = far - near;
        (direction.is_finite() && direction.length_squared() > 0.0).then_some((near, direction.normalize()))
    }

    /// The lines a transform by keys keeps to: `axes`, right across the view.
    pub fn guides(&self, layer: &mut DebugLayer, axes: impl IntoIterator<Item = usize>) {
        let half = 4.0 * self.unit * self.size.max_element();
        for axis in axes {
            let along = self.axes[axis] * half;
            layer.line_width(self.origin - along, self.origin + along, GUIDE_WIDTH, linear(COLORS[axis], GUIDE_ALPHA));
        }
    }

    /// Draw it as debug drawing (`layer`: the renderer's on-top layer, so
    /// over everything), `active` highlighted (drawn last, so on top).
    /// Lines, boxes and arrowheads are as many pixels across whatever the
    /// distance; arrowheads, shaped on screen, are put back on the plane
    /// facing the camera through the origin.
    pub fn debug(&self, layer: &mut DebugLayer, active: Option<Handle>) {
        let on = |axis: usize| active == Some(Handle::Axis(axis));
        let color = |axis: usize| linear(if on(axis) { ACTIVE } else { COLORS[axis] }, 1.0);
        let width = |axis: usize| (2 * if on(axis) { THICKNESS_ACTIVE } else { THICKNESS } + 1) as f32;
        let length = LENGTH * self.unit;
        let mut order = [0, 1, 2];
        order.sort_by_key(|&axis| active == Some(Handle::Plane(axis)));
        for axis in order {
            if self.plane(axis).is_none() {
                continue;
            }
            let fill = match active == Some(Handle::Plane(axis)) {
                true => linear(ACTIVE, PLANE_ALPHA_ACTIVE),
                false => linear(COLORS[axis], PLANE_ALPHA),
            };
            let (u, v) = (self.axes[(axis + 1) % 3], self.axes[(axis + 2) % 3]);
            let corner = |a: f32, b: f32| self.origin + (u * a + v * b) * length;
            let (n, f) = (PLANE_NEAR, PLANE_FAR);
            let [a, b, c, d] = [corner(n, n), corner(f, n), corner(f, f), corner(n, f)];
            layer.triangle(a, b, c, fill).triangle(a, c, d, fill);
        }
        order.sort_by_key(|&axis| active == Some(Handle::Axis(axis)));
        for axis in order {
            if !self.shows(axis) {
                continue;
            }
            let tip = self.origin + self.axes[axis] * length;
            match self.mode {
                GizmoMode::Translate => {
                    let Some((from, to)) = self.line(axis) else { continue };
                    let along = (to - from).normalize();
                    let base = to - along * HEAD_BEHIND;
                    let side = along.perp() * HEAD_HALF_WIDTH;
                    let head = [to + along * HEAD_AHEAD, base + side, base - side].map(|p| self.on_plane(self.forward, p));
                    let (Some(base), [Some(a), Some(b), Some(c)]) = (self.on_plane(self.forward, base), head) else { continue };
                    layer.line_width(self.origin, base, width(axis), color(axis));
                    layer.triangle(a, b, c, color(axis));
                }
                GizmoMode::Scale => {
                    if self.line(axis).is_none() {
                        continue;
                    }
                    layer.line_width(self.origin, tip, width(axis), color(axis));
                    layer.square(tip, (2 * TIP + 1) as f32, color(axis));
                }
                GizmoMode::Rotate => {
                    let (u, v) = (self.axes[(axis + 1) % 3], self.axes[(axis + 2) % 3]);
                    let radius = RADIUS * self.unit;
                    for i in 0..RING_POINTS {
                        let at = |i: usize| {
                            let t = i as f32 / RING_POINTS as f32 * std::f32::consts::TAU;
                            self.origin + (u * t.cos() + v * t.sin()) * radius
                        };
                        layer.line_width(at(i), at(i + 1), width(axis), color(axis));
                    }
                }
            }
        }
        let fill = linear(if active == Some(Handle::Centre) { ACTIVE } else { CENTRE }, 1.0);
        let half = match self.mode {
            GizmoMode::Scale => CENTRE_BOX,
            GizmoMode::Translate => MOVE_BOX,
            GizmoMode::Rotate => CENTRE_DOT,
        };
        let fill = if self.mode == GizmoMode::Rotate { linear(CENTRE, 1.0) } else { fill };
        layer.square(self.origin, (2 * half + 1) as f32, fill);
    }
}

/// An sRGB colour (as the gizmo's are given) in linear RGBA, as debug
/// drawing takes it.
fn linear(color: [u8; 3], alpha: f32) -> Vec4 {
    let channel = |c: u8| {
        let c = c as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    Vec4::new(channel(color[0]), channel(color[1]), channel(color[2]), alpha)
}

/// A polygon's area on screen (its corners in order, either way round).
fn area(corners: &[Vec2]) -> f32 {
    let n = corners.len();
    (0..n).map(|i| corners[i].perp_dot(corners[(i + 1) % n])).sum::<f32>().abs() / 2.0
}

/// Whether `p` is inside a convex polygon (corners in order, either way
/// round): on the same side of every edge.
fn inside(p: Vec2, corners: &[Vec2]) -> bool {
    let n = corners.len();
    let sides = (0..n).map(|i| (corners[(i + 1) % n] - corners[i]).perp_dot(p - corners[i]));
    let (mut left, mut right) = (false, false);
    for side in sides {
        left |= side > 0.0;
        right |= side < 0.0;
    }
    !(left && right)
}

fn distance_to_segment(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

fn distance_to_polyline(p: Vec2, points: &[Vec2]) -> Option<f32> {
    points.windows(2).map(|pair| distance_to_segment(p, pair[0], pair[1])).min_by(f32::total_cmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(300.0, 200.0);

    fn gizmo(mode: GizmoMode) -> Gizmo {
        let camera = PlacedCamera::looking_at(Default::default(), Vec3::new(4.0, 3.0, 6.0), Vec3::ZERO);
        Gizmo::new(mode, Vec3::ZERO, AXES, &camera, SIZE)
    }

    #[test]
    fn the_origin_is_at_the_centre_and_each_arrow_is_taken_at_its_tip() {
        let gizmo = gizmo(GizmoMode::Translate);
        assert!(gizmo.screen(Vec3::ZERO).unwrap().distance(Vec2::new(150.0, 100.0)) < 1e-3);
        for axis in 0..3 {
            let (centre, tip) = gizmo.line(axis).expect("every arrow seen from here");
            assert!((centre.distance(tip) - LENGTH).abs() < 15.0, "about {LENGTH} px: {}", centre.distance(tip));
            assert_eq!(gizmo.hit(tip), Some(Handle::Axis(axis)));
        }
        assert_eq!(gizmo.hit(Vec2::new(5.0, 5.0)), None);
    }

    #[test]
    fn the_pointer_on_a_point_of_an_axis_finds_that_point() {
        let gizmo = gizmo(GizmoMode::Translate);
        for (axis, direction) in AXES.iter().enumerate() {
            let point = gizmo.screen(*direction * 1.5).unwrap();
            let along = gizmo.along(*direction, point).unwrap();
            assert!((along - 1.5).abs() < 1e-3, "axis {axis}: {along}");
        }
    }

    #[test]
    fn rings_are_taken_on_their_line_and_the_scale_box_in_the_middle() {
        let rotate = gizmo(GizmoMode::Rotate);
        for axis in 0..3 {
            let ring = rotate.ring(axis);
            assert_eq!(ring.len(), RING_POINTS + 1);
            // A point of the ring nearer to it than to the other two.
            let point = ring
                .iter()
                .copied()
                .max_by(|a, b| {
                    let spare = |p: Vec2| {
                        (0..3).filter(|&o| o != axis).map(|o| distance_to_polyline(p, &rotate.ring(o)).unwrap()).fold(f32::MAX, f32::min)
                    };
                    spare(*a).total_cmp(&spare(*b))
                })
                .unwrap();
            assert_eq!(rotate.hit(point), Some(Handle::Axis(axis)));
        }
        assert_eq!(rotate.hit(Vec2::new(150.0, 100.0)), None, "nothing in the middle of the rings");
        let scale = gizmo(GizmoMode::Scale);
        assert_eq!(scale.hit(Vec2::new(151.0, 99.0)), Some(Handle::Centre));
        assert_eq!(scale.hit(scale.line(0).unwrap().1), Some(Handle::Axis(0)));
    }

    #[test]
    fn the_squares_are_taken_inside_and_the_middle_box_moves_too() {
        let mover = gizmo(GizmoMode::Translate);
        for axis in 0..3 {
            let corners = mover.plane(axis).expect("every square seen from here");
            let middle = corners.iter().sum::<Vec2>() / 4.0;
            assert_eq!(mover.hit(middle), Some(Handle::Plane(axis)));
        }
        assert_eq!(mover.hit(Vec2::new(151.0, 99.0)), Some(Handle::Centre));
        assert!(gizmo(GizmoMode::Rotate).plane(0).is_none() && gizmo(GizmoMode::Scale).plane(0).is_none());
        // Where the pointer's ray meets a plane is on it.
        let at = mover.on_plane(Vec3::Y, Vec2::new(170.0, 120.0)).unwrap();
        assert!(at.y.abs() < 1e-4, "{at}");
    }

    #[test]
    fn a_square_seen_edge_on_isnt_there() {
        let camera = PlacedCamera::looking_at(Default::default(), Vec3::new(0.0, 0.0, 6.0), Vec3::ZERO);
        let gizmo = Gizmo::new(GizmoMode::Translate, Vec3::ZERO, AXES, &camera, SIZE);
        assert!(gizmo.plane(0).is_none() && gizmo.plane(1).is_none(), "the YZ and XZ planes are edge on");
        assert!(gizmo.plane(2).is_some(), "the XY plane faces the camera");
    }

    /// Flat: X and Y arrows and the XY square; only Z's ring; X and Y
    /// scale handles; nothing else taken or drawn.
    #[test]
    fn a_flat_gizmo_changes_nothing_along_z() {
        let lens = okami_visual::Camera { projection: okami_visual::Projection::Orthographic, height: 4.0, ..Default::default() };
        let camera = PlacedCamera::looking_at(lens, Vec3::new(0.0, 0.0, 6.0), Vec3::ZERO);
        let flat = |mode| Gizmo::new(mode, Vec3::ZERO, AXES, &camera, SIZE).flat(true);
        let mover = flat(GizmoMode::Translate);
        assert!(mover.line(0).is_some() && mover.line(1).is_some() && mover.line(2).is_none());
        assert!(mover.plane(2).is_some() && mover.plane(0).is_none() && mover.plane(1).is_none());
        let turner = flat(GizmoMode::Rotate);
        assert!(turner.ring(0).is_empty() && turner.ring(1).is_empty() && !turner.ring(2).is_empty());
        let point = turner.ring(2)[5];
        assert_eq!(turner.hit(point), Some(Handle::Axis(2)));
        let mut layer = DebugLayer::default();
        turner.debug(&mut layer, None);
        assert_eq!(layer.counts(), (1, RING_POINTS, 0), "one ring");
        let scaler = flat(GizmoMode::Scale);
        let mut layer = DebugLayer::default();
        scaler.debug(&mut layer, None);
        assert_eq!(layer.counts(), (3, 2, 0), "two handles and the box");
    }

    #[test]
    fn drawn_as_lines_triangles_and_boxes_where_it_is_taken() {
        // Each arrow: a line and a head; three planes of two triangles; a box.
        let translate = gizmo(GizmoMode::Translate);
        let mut layer = DebugLayer::default();
        translate.debug(&mut layer, Some(Handle::Axis(1)));
        let (points, lines, triangles) = layer.counts();
        assert_eq!((points, lines), (1, 3));
        assert!(triangles >= 3, "the arrowheads at least: {triangles}");
        // The active arrow last (on top), in the active colour.
        let (_, _, width, color) = layer.line_segments().last().unwrap();
        assert_eq!((width, color), ((2 * THICKNESS_ACTIVE + 1) as f32, linear(ACTIVE, 1.0)));
        // Each arrowhead's tip where the arrow is taken, on screen.
        for axis in 0..3 {
            let tip = translate.line(axis).unwrap().1;
            let near_tip = layer.triangle_corners().any(|p| translate.screen(p).is_some_and(|s| s.distance(tip) <= HEAD_AHEAD + 0.5));
            assert!(near_tip, "axis {axis}'s head");
        }
        // A ring of segments per axis, and the dot.
        let mut layer = DebugLayer::default();
        gizmo(GizmoMode::Rotate).debug(&mut layer, None);
        assert_eq!(layer.counts(), (1, 3 * RING_POINTS, 0));
        // Scale: a handle per axis on its tip, and the box.
        let scale = gizmo(GizmoMode::Scale);
        let mut layer = DebugLayer::default();
        scale.debug(&mut layer, None);
        assert_eq!(layer.counts(), (4, 3, 0));
        let tips: Vec<Vec2> = layer.point_positions().filter_map(|p| scale.screen(p)).collect();
        for axis in 0..3 {
            assert!(tips.iter().any(|t| t.distance(scale.line(axis).unwrap().1) < 0.01), "axis {axis}'s handle");
        }
    }
}
