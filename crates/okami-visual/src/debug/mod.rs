//! Immediate-mode debug drawing (design/debug-draw.md): points, lines,
//! triangles and text any block draws **anew every step**, gathered by
//! one block and mailed to the renderer, never kept in the scene.
//!
//! ```text
//!  sim Parallel:  game blocks ── Out<DebugDraw> ──┐  (linked by the late DebugDrawLinks)
//!                                                 ▼
//!                 CollectDebugDraw: drains them all into one ──DEBUG_DRAW──▶ render
//!  render Begin:  AwaitDebugDraw: the newest, every step ─▶ Parallel: DebugPrep ─▶ HdrPasses
//! ```
//!
//! A game block writes what it wants drawn this step:
//!
//! ```ignore
//! #[output]
//! pub debug: Out<DebugDraw>,
//! // in process:
//! let mut debug = io.write(self.debug);
//! let draw = debug.scene(scene);
//! draw.line(a, b, Vec4::new(1.0, 0.0, 0.0, 1.0));
//! draw.on_top.point(target, 8.0, Vec4::ONE);
//! draw.text(target, "target", Vec4::ONE);
//! draw.screen.text(Vec2::new(8.0, 8.0), format!("speed {speed:.1}"), Vec4::ONE);
//! ```
//!
//! Lines and points are sized in screen pixels; colours are linear RGBA,
//! blended by their alpha. The depth-tested layer hides behind what's
//! drawn; [`on_top`](DebugDraw::on_top) shows through everything, and
//! [`screen`](SceneDraw::screen) is text at a place on the screen, over it all.

mod font;
mod prep;
mod renderer;

use std::{
    any::TypeId,
    ops::{Deref, DerefMut},
    sync::Arc,
};

use okami_block::{
    Block, In, Inbox, InterfaceKind, Io, Mark, Marked, Merge, MergeMode, Out, Outbox, Phase, PortType, Ports, Registrar,
    Tag, Unlinked,
};
use glam::{Mat4, Vec2, Vec3, Vec4};

pub use prep::DebugPrep;
pub use renderer::{DEBUG_COLOR, DebugBundles, DebugColorPass, DebugRenderer};

/// The collected drawing of a step, mailed from [`CollectDebugDraw`] to
/// the renderer's [`AwaitDebugDraw`].
pub const DEBUG_DRAW: Tag<DebugDraw> = Tag::named("okami_visual::debug_draw");
/// [`AwaitDebugDraw`]'s output: the drawing this frame shows.
pub const DEBUG_FRAME: Tag<DebugDraw> = Tag::named("okami_visual::render::debug_frame");

/// How wide a line is unless given (screen pixels).
pub const LINE_WIDTH: f32 = 2.0;
/// How big text is unless given (screen pixels per em: a line is a little more).
pub const TEXT_SIZE: f32 = 16.0;
/// Segments of a circle.
const CIRCLE_SEGMENTS: usize = 48;

/// What to draw this step, always for a scene: `draw.scene(root)` is what
/// the views showing the scene whose root is `root` draw (an editor tab's
/// gizmo in its tab only, a game's path in its own scene), and a view
/// showing the whole world (a game's top-level camera) draws every
/// scene's. There is no drawing for no scene: whoever draws says which.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DebugDraw {
    /// Each scene's (by its root).
    scenes: Vec<(Scope, SceneDraw)>,
}

/// One scene's drawing: a depth-tested layer (`draw.line(..)`: through
/// `Deref`, the usual one), one drawn over everything (`on_top`), and text
/// at a place on the screen, over that (`screen`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneDraw {
    pub depth_tested: DebugLayer,
    pub on_top: DebugLayer,
    pub screen: ScreenLayer,
}

/// Text at places on the screen (of each view that draws the scene), over
/// everything else.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScreenLayer {
    pub(crate) texts: Vec<DebugText>,
}

/// Something to say, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct DebugText {
    pub text: String,
    pub place: TextPlace,
    pub color: Vec4,
}

/// Where a [`DebugText`] is, and how big an em of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextPlace {
    /// Above a point of the scene, facing the camera; `size` in pixels.
    Label { at: Vec3, size: f32 },
    /// Lying in the scene, `transform` placing its first baseline's start.
    World { transform: Mat4, size: f32 },
    /// Right and down of `at`, pixels from the top left; `size` in pixels.
    Screen { at: Vec2, size: f32 },
}

/// Points, lines and triangles, as the GPU reads them, and text.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DebugLayer {
    pub(crate) points: Vec<PointRaw>,
    pub(crate) lines: Vec<LineRaw>,
    /// Three per triangle.
    pub(crate) vertices: Vec<VertexRaw>,
    pub(crate) texts: Vec<DebugText>,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct PointRaw {
    pub position: [f32; 3],
    pub size: f32,
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct LineRaw {
    pub a: [f32; 3],
    pub width: f32,
    pub b: [f32; 3],
    pub _pad: f32,
    pub color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct VertexRaw {
    pub position: [f32; 3],
    pub color: [f32; 4],
}


/// Which views draw some debug drawing: those showing the scene, through
/// the camera of the layer (empty: the first).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Scope {
    pub scene: okami_ecs::Entity,
    pub layer: String,
    /// Only the view into this target (`None`: all of them).
    pub target: Option<String>,
}

impl DebugDraw {
    pub fn is_empty(&self) -> bool {
        self.scenes.iter().all(|(_, d)| d.is_empty())
    }

    /// Empty every scene's drawing (their memory kept).
    pub fn clear(&mut self) {
        self.scenes.iter_mut().for_each(|(_, d)| d.clear());
    }

    /// Move everything in `other` into this (`other` left empty, its memory
    /// kept).
    pub fn append(&mut self, other: &mut DebugDraw) {
        for (scope, draw) in &mut other.scenes {
            let into = self.layer_in(scope.scene, &scope.layer, scope.target.as_deref());
            into.depth_tested.append(&mut draw.depth_tested);
            into.on_top.append(&mut draw.on_top);
            into.screen.texts.append(&mut draw.screen.texts);
        }
    }

    /// The drawing of the scene whose root is `scene`: the views showing it
    /// (or the whole world) draw it.
    pub fn scene(&mut self, scene: okami_ecs::Entity) -> &mut SceneDraw {
        self.layer(scene, "")
    }

    /// The same, drawn as what's in the scene's layer `layer` is
    /// ([`Layer`](crate::Layer); empty, the first): through its camera, and
    /// hidden by what's in it, not by what's in others.
    pub fn layer(&mut self, scene: okami_ecs::Entity, layer: &str) -> &mut SceneDraw {
        self.layer_in(scene, layer, None)
    }

    /// The same, drawn only by the view into `target` ([`View`](crate::View);
    /// `None`: every view of the scene): what's shaped for one camera, as a
    /// gizmo is where several look at the scene.
    pub fn layer_in(&mut self, scene: okami_ecs::Entity, layer: &str, target: Option<&str>) -> &mut SceneDraw {
        let is = |s: &Scope| s.scene == scene && s.layer == layer && s.target.as_deref() == target;
        let at = match self.scenes.iter().position(|(s, _)| is(s)) {
            Some(at) => at,
            None => {
                self.scenes.push((Scope { scene, layer: layer.to_owned(), target: target.map(str::to_owned) }, SceneDraw::default()));
                self.scenes.len() - 1
            }
        };
        &mut self.scenes[at].1
    }

    /// Each scene's drawing, by its root (one for each layer drawn in).
    pub fn scenes(&self) -> impl Iterator<Item = (okami_ecs::Entity, &SceneDraw)> {
        self.scenes.iter().map(|(s, d)| (s.scene, d))
    }

    /// What's `on_top`, or what's depth-tested, and which views draw it.
    pub(crate) fn scoped(&self, on_top: bool) -> impl Iterator<Item = (&Scope, &DebugLayer)> {
        self.scenes.iter().map(move |(s, d)| (s, if on_top { &d.on_top } else { &d.depth_tested }))
    }

    /// The text on the screen, and which views draw it.
    pub(crate) fn on_screen(&self) -> impl Iterator<Item = (&Scope, &ScreenLayer)> {
        self.scenes.iter().map(|(s, d)| (s, &d.screen))
    }
}

impl SceneDraw {
    pub fn is_empty(&self) -> bool {
        self.depth_tested.is_empty() && self.on_top.is_empty() && self.screen.is_empty()
    }

    pub fn clear(&mut self) {
        self.depth_tested.clear();
        self.on_top.clear();
        self.screen.clear();
    }
}

impl ScreenLayer {
    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    pub fn clear(&mut self) {
        self.texts.clear();
    }

    /// `text` with its top left corner at `at`, in pixels from the
    /// picture's top left. `\n` starts another line.
    pub fn text(&mut self, at: Vec2, text: impl Into<String>, color: Vec4) -> &mut Self {
        self.text_size(at, TEXT_SIZE, text, color)
    }

    /// [`text`](Self::text), `size` pixels per em.
    pub fn text_size(&mut self, at: Vec2, size: f32, text: impl Into<String>, color: Vec4) -> &mut Self {
        self.texts.push(DebugText { text: text.into(), place: TextPlace::Screen { at, size }, color });
        self
    }

    /// What it says (for tests and tools).
    pub fn texts(&self) -> &[DebugText] {
        &self.texts
    }
}

/// `draw.line(..)` is `draw.depth_tested.line(..)`.
impl Deref for SceneDraw {
    type Target = DebugLayer;
    fn deref(&self) -> &DebugLayer {
        &self.depth_tested
    }
}

impl DerefMut for SceneDraw {
    fn deref_mut(&mut self) -> &mut DebugLayer {
        &mut self.depth_tested
    }
}

impl DebugLayer {
    pub fn is_empty(&self) -> bool {
        self.points.is_empty() && self.lines.is_empty() && self.vertices.is_empty() && self.texts.is_empty()
    }

    pub fn clear(&mut self) {
        self.points.clear();
        self.lines.clear();
        self.vertices.clear();
        self.texts.clear();
    }

    pub fn append(&mut self, other: &mut DebugLayer) {
        self.points.append(&mut other.points);
        self.lines.append(&mut other.lines);
        self.vertices.append(&mut other.vertices);
        self.texts.append(&mut other.texts);
    }

    /// How many points, lines and triangles.
    pub fn counts(&self) -> (usize, usize, usize) {
        (self.points.len(), self.lines.len(), self.vertices.len() / 3)
    }

    /// Where the points are (for tests and tools: the GPU layout stays private).
    pub fn point_positions(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.points.iter().map(|p| Vec3::from(p.position))
    }

    /// The lines: their ends, width (pixels) and colour.
    pub fn line_segments(&self) -> impl Iterator<Item = (Vec3, Vec3, f32, Vec4)> + '_ {
        self.lines.iter().map(|l| (Vec3::from(l.a), Vec3::from(l.b), l.width, Vec4::from(l.color)))
    }

    /// The triangles' corners, three per triangle.
    pub fn triangle_corners(&self) -> impl Iterator<Item = Vec3> + '_ {
        self.vertices.iter().map(|v| Vec3::from(v.position))
    }

    /// What it says (for tests and tools).
    pub fn texts(&self) -> &[DebugText] {
        &self.texts
    }

    /// `text` just above `at`, centred on it: the same size on the screen
    /// however far, and always facing the camera. `\n` starts another line.
    pub fn text(&mut self, at: Vec3, text: impl Into<String>, color: Vec4) -> &mut Self {
        self.text_size(at, TEXT_SIZE, text, color)
    }

    /// [`text`](Self::text), `size` pixels per em.
    pub fn text_size(&mut self, at: Vec3, size: f32, text: impl Into<String>, color: Vec4) -> &mut Self {
        self.texts.push(DebugText { text: text.into(), place: TextPlace::Label { at, size }, color });
        self
    }

    /// `text` lying in the scene, as a sign does, `size` of `transform`'s
    /// units per em: it runs along its +X, +Y up, the first line's baseline
    /// starting at its origin. Seen from both sides (mirrored from behind).
    pub fn text_in_world(&mut self, transform: Mat4, size: f32, text: impl Into<String>, color: Vec4) -> &mut Self {
        self.texts.push(DebugText { text: text.into(), place: TextPlace::World { transform, size }, color });
        self
    }

    /// A round dot `size` pixels across.
    pub fn point(&mut self, at: Vec3, size: f32, color: Vec4) -> &mut Self {
        self.points.push(PointRaw { position: at.to_array(), size: size.max(0.0), color: color.to_array() });
        self
    }

    /// A square facing the camera, `size` pixels across: a point with
    /// corners (the shader takes a negative size for one).
    pub fn square(&mut self, at: Vec3, size: f32, color: Vec4) -> &mut Self {
        self.points.push(PointRaw { position: at.to_array(), size: -size.max(0.0), color: color.to_array() });
        self
    }

    /// A line [`LINE_WIDTH`] pixels wide.
    pub fn line(&mut self, a: Vec3, b: Vec3, color: Vec4) -> &mut Self {
        self.line_width(a, b, LINE_WIDTH, color)
    }

    /// A line `width` pixels wide.
    pub fn line_width(&mut self, a: Vec3, b: Vec3, width: f32, color: Vec4) -> &mut Self {
        self.lines.push(LineRaw { a: a.to_array(), width: width.max(0.0), b: b.to_array(), _pad: 0.0, color: color.to_array() });
        self
    }

    /// Lines through `points`, in order.
    pub fn polyline(&mut self, points: impl IntoIterator<Item = Vec3>, color: Vec4) -> &mut Self {
        let mut last = None;
        for p in points {
            if let Some(a) = last {
                self.line(a, p, color);
            }
            last = Some(p);
        }
        self
    }

    /// A filled triangle (seen from both sides).
    pub fn triangle(&mut self, a: Vec3, b: Vec3, c: Vec3, color: Vec4) -> &mut Self {
        let color = color.to_array();
        for p in [a, b, c] {
            self.vertices.push(VertexRaw { position: p.to_array(), color });
        }
        self
    }

    /// The edges of the box from `min` to `max`.
    pub fn aabb(&mut self, min: Vec3, max: Vec3, color: Vec4) -> &mut Self {
        self.box_lines(Mat4::from_translation((min + max) * 0.5) * Mat4::from_scale(max - min), color)
    }

    /// The edges of the unit cube (−0.5..0.5) placed by `transform`.
    pub fn box_lines(&mut self, transform: Mat4, color: Vec4) -> &mut Self {
        self.box_lines_width(transform, LINE_WIDTH, color)
    }

    /// [`box_lines`](Self::box_lines), `width` pixels wide.
    pub fn box_lines_width(&mut self, transform: Mat4, width: f32, color: Vec4) -> &mut Self {
        let corner = |i: usize| {
            let unit = Vec3::new((i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32) - Vec3::splat(0.5);
            transform.transform_point3(unit)
        };
        for i in 0..8 {
            for bit in [1, 2, 4] {
                if i & bit == 0 {
                    self.line_width(corner(i), corner(i | bit), width, color);
                }
            }
        }
        self
    }

    /// The edges of the frustum a camera with this `view_proj` sees
    /// (wgpu's clip space: depth 0..1): its near and far rectangles and the
    /// four edges joining them.
    pub fn frustum(&mut self, view_proj: Mat4, color: Vec4) -> &mut Self {
        let inverse = view_proj.inverse();
        let corner = |i: usize| {
            let clip = Vec3::new(if i & 1 == 0 { -1.0 } else { 1.0 }, if i & 2 == 0 { -1.0 } else { 1.0 }, (i >> 2) as f32);
            inverse.project_point3(clip)
        };
        for i in 0..8 {
            for bit in [1, 2, 4] {
                if i & bit == 0 {
                    self.line(corner(i), corner(i | bit), color);
                }
            }
        }
        self
    }

    /// `transform`'s axes, `length` long: X red, Y green, Z blue.
    pub fn axes(&mut self, transform: Mat4, length: f32) -> &mut Self {
        let origin = transform.transform_point3(Vec3::ZERO);
        for (axis, color) in [(Vec3::X, Vec4::new(1.0, 0.2, 0.2, 1.0)), (Vec3::Y, Vec4::new(0.2, 1.0, 0.2, 1.0)), (Vec3::Z, Vec4::new(0.3, 0.4, 1.0, 1.0))] {
            self.line(origin, transform.transform_point3(axis * length), color);
        }
        self
    }

    /// A circle around `center`, facing `normal`.
    pub fn circle(&mut self, center: Vec3, normal: Vec3, radius: f32, color: Vec4) -> &mut Self {
        let normal = normal.normalize_or(Vec3::Y);
        let (u, v) = normal.any_orthonormal_pair();
        let at = |i: usize| {
            let angle = i as f32 / CIRCLE_SEGMENTS as f32 * std::f32::consts::TAU;
            center + (u * angle.cos() + v * angle.sin()) * radius
        };
        self.polyline((0..=CIRCLE_SEGMENTS).map(at), color)
    }

    /// Three circles around `center`, one per axis.
    pub fn sphere(&mut self, center: Vec3, radius: f32, color: Vec4) -> &mut Self {
        for normal in [Vec3::X, Vec3::Y, Vec3::Z] {
            self.circle(center, normal, radius, color);
        }
        self
    }

    /// A grid on the XZ plane around `center`: `cells` squares of `cell`
    /// a side, each way.
    pub fn grid(&mut self, center: Vec3, cells: u32, cell: f32, color: Vec4) -> &mut Self {
        let half = cells as f32 * cell * 0.5;
        for i in 0..=cells {
            let d = i as f32 * cell - half;
            self.line(center + Vec3::new(d, 0.0, -half), center + Vec3::new(d, 0.0, half), color);
            self.line(center + Vec3::new(-half, 0.0, d), center + Vec3::new(half, 0.0, d), color);
        }
        self
    }
}

/// Many blocks write one: drained into the collector.
impl Merge for DebugDraw {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        DebugDraw::clear(self);
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.append(other);
    }
}

/// Marked, so [`DebugDrawLinks`] finds every block's.
impl Marked for DebugDraw {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<DebugDraw>(), info: Arc::new(PortType::merging::<DebugDraw>()) }
    }
}

/// Links every block's unlinked `Out<DebugDraw>` in a workstream's
/// Parallel phase to its unlinked `In<DebugDraw>` ([`CollectDebugDraw`]'s):
/// blocks draw without a tag, as many as like. A late block; it does
/// nothing when it runs.
#[derive(Default)]
pub struct DebugDrawLinks;

impl Ports for DebugDrawLinks {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Links every block's debug drawing to the block that collects it for the renderer."
    }
}

#[okami_block::block]
impl Block for DebugDrawLinks {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let of = |kind: InterfaceKind| {
            unlinked
                .iter()
                .filter(move |u| u.kind == kind && u.phase == Some(Phase::Parallel))
                .filter(|u| u.type_id == TypeId::of::<DebugDraw>())
        };
        for to in of(InterfaceKind::In) {
            for from in of(InterfaceKind::Out) {
                // Same type, so this can't fail but for a bug: never panic in a build.
                let _ = r.connect_late(from.port, to.port);
            }
        }
    }
}

/// The aggregator: every block's debug drawing this step (linked by
/// [`DebugDrawLinks`]), drained into one and mailed to the renderer
/// ([`DEBUG_DRAW`]) every step, empty too (nothing to draw this step).
#[derive(Ports, Default)]
pub struct CollectDebugDraw {
    #[input(merge = Drain)]
    pub draws: In<DebugDraw>,
    #[outbox(requests = DEBUG_DRAW)]
    pub mail: Outbox<DebugDraw>,
}

#[okami_block::block]
impl Block for CollectDebugDraw {
    fn process(&mut self, io: &Io) {
        io.send(self.mail, io.read(self.draws).clone());
    }
}

/// The renderer's side: the newest drawing mailed ([`DEBUG_DRAW`]), for
/// this frame ([`DEBUG_FRAME`]); kept until the next comes.
///
/// In Begin, after [`AwaitDeltas`](crate::runtime::AwaitDeltas): the sim
/// mails its drawing before its delta, so it's here when the delta wakes
/// the renderer; looking (without waiting) lets this step take it, so the
/// drawing is the same step's as the scene.
#[derive(Ports, Default)]
pub struct AwaitDebugDraw {
    #[inbox(provides = DEBUG_DRAW)]
    pub mail: Inbox<DebugDraw>,
    #[output(provides = DEBUG_FRAME)]
    pub draw: Out<DebugDraw>,
}

#[okami_block::block]
impl Block for AwaitDebugDraw {
    fn process(&mut self, io: &Io) {
        // Not waiting: a zero timeout only lets mail that came since the
        // step began be taken in it.
        let _ = io.wait(self.mail, Some(std::time::Duration::ZERO));
        if let Some(newest) = io.receive(self.mail).last() {
            *io.write(self.draw) = newest;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_are_points_lines_and_triangles() {
        let mut all = DebugDraw::default();
        let draw = all.scene(okami_ecs::Entity::from_bits(1));
        draw.point(Vec3::ZERO, 6.0, Vec4::ONE).line(Vec3::ZERO, Vec3::X, Vec4::ONE).triangle(Vec3::ZERO, Vec3::X, Vec3::Y, Vec4::ONE);
        draw.on_top.aabb(Vec3::ZERO, Vec3::ONE, Vec4::ONE);
        assert_eq!(draw.counts(), (1, 1, 1));
        assert_eq!(draw.on_top.counts(), (0, 12, 0), "a box's twelve edges");
        let mut circle = DebugLayer::default();
        circle.circle(Vec3::ZERO, Vec3::Y, 2.0, Vec4::ONE);
        assert_eq!(circle.counts().1, CIRCLE_SEGMENTS);
        assert!(circle.lines.iter().all(|l| (Vec3::from(l.a).length() - 2.0).abs() < 1e-4));
    }

    #[test]
    fn draining_moves_everything() {
        let (a, b) = (okami_ecs::Entity::from_bits(1), okami_ecs::Entity::from_bits(2));
        let (mut all, mut one) = (DebugDraw::default(), DebugDraw::default());
        all.scene(b).point(Vec3::Z, 4.0, Vec4::ONE);
        one.scene(a).line(Vec3::ZERO, Vec3::X, Vec4::ONE);
        one.scene(a).on_top.point(Vec3::Y, 4.0, Vec4::ONE);
        one.scene(a).text(Vec3::Y, "up", Vec4::ONE);
        one.scene(a).screen.text(Vec2::ZERO, "corner", Vec4::ONE);
        Merge::drain(&mut all, &mut one);
        assert!(one.is_empty());
        let a_draw = all.scene(a);
        assert_eq!((a_draw.counts(), a_draw.on_top.counts()), ((0, 1, 0), (1, 0, 0)));
        assert_eq!((&*a_draw.texts()[0].text, &*a_draw.screen.texts()[0].text), ("up", "corner"));
        assert_eq!(all.scene(b).counts(), (1, 0, 0), "each scene's kept apart");
    }
}
