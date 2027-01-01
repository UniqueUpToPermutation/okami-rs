//! [`HeightField`]: ground given by a height at each corner of a grid, as a
//! [`Collider`] (docs/design/terrain.md §6). Two triangles a cell, as a
//! [`crate::TriangleMesh`] of them would be, but made when asked for: the
//! heights are all it holds, and which cells a query is over is arithmetic,
//! so it needs no tree.

use std::sync::Arc;

use glam::Vec3;

use crate::collider::{Collider, Flow, Hit, Part, Placement, QueryContext};
use crate::contact::{Contact, contact, intersects, shape_cast};
use crate::{Aabb, Convex, Placed, Ray};

/// How far past a query's box cells are still looked at, for rounding.
const NEAR: f32 = 1e-3;

/// How far outside its triangle (in cells) a ray's hit still counts, for
/// rounding: none slips through where two meet.
const SEAM: f32 = 1e-3;

/// Ground over the rectangle `size.x` by `size.z` about its origin, from
/// y 0 up to `size.y`: a surface, with nothing under it. But what has sunk
/// into it past its middle is still pushed out upwards, not down through it.
///
/// A hit's [`Part`] says which triangle, by number ([`triangle`](Self::triangle)):
/// cell by cell, row after row, two each.
#[derive(Clone, Debug)]
pub struct HeightField {
    /// Across (x) and down (z).
    cells: [u32; 2],
    /// `(cells[0] + 1) × (cells[1] + 1)`, row after row.
    heights: Arc<[u16]>,
    size: Vec3,
    bounds: Aabb,
}

/// Cells in a row, and the heights to look among.
struct Span {
    row: u32,
    columns: std::ops::RangeInclusive<u32>,
    low: f32,
    high: f32,
}

impl HeightField {
    /// `heights`: `columns × rows` of them, row after row (x, then z), shared;
    /// 0 is y 0 and 65535 is `size.y`. `None` if there aren't that many, or
    /// fewer than 2 either way, or `size` isn't one (x and z over 0, y not
    /// under it).
    pub fn new(columns: u32, rows: u32, heights: Arc<[u16]>, size: Vec3) -> Option<Self> {
        let count = columns as usize * rows as usize;
        let sized = size.is_finite() && size.x > 0.0 && size.z > 0.0 && size.y >= 0.0;
        if columns < 2 || rows < 2 || heights.len() != count || !sized {
            return None;
        }
        let (low, high) = heights.iter().fold((u16::MAX, 0), |(low, high), &h| (low.min(h), high.max(h)));
        let up = |h: u16| f32::from(h) / 65535.0 * size.y;
        let half = Vec3::new(size.x, 0.0, size.z) * 0.5;
        let bounds = Aabb::new(Vec3::Y * up(low) - half, Vec3::Y * up(high) + half);
        Some(Self { cells: [columns - 1, rows - 1], heights, size, bounds })
    }

    /// Triangle `i`'s corners, in its own space, counter-clockwise from above.
    pub fn triangle(&self, i: u64) -> Option<[Vec3; 3]> {
        let (cell, second) = (i / 2, i % 2 == 1);
        let across = u64::from(self.cells[0]);
        let (x, z) = (cell % across, cell / across);
        (z < u64::from(self.cells[1])).then(|| self.half(x as u32, z as u32, second))
    }

    /// How high the ground is at (`x`, `z`), in its own space; `None` past
    /// its edge.
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        let (_, _, plane) = self.under(x, z)?;
        Some(plane)
    }

    /// The triangle over or under (`x`, `z`): its number, its normal up, and
    /// its height there.
    fn under(&self, x: f32, z: f32) -> Option<(u64, Vec3, f32)> {
        let at = [self.column(x), self.row(z)];
        let inside = |i: usize| at[i] >= 0.0 && at[i] <= self.cells[i] as f32;
        if !inside(0) || !inside(1) {
            return None;
        }
        let cell = [0, 1].map(|i| (at[i] as u32).min(self.cells[i] - 1));
        let (fx, fz) = (at[0] - cell[0] as f32, at[1] - cell[1] as f32);
        let second = fx + fz > 1.0;
        let (slope, zero) = self.plane(cell[0], cell[1], second);
        Some((self.number(cell[0], cell[1], second), self.normal(slope), zero + slope[0] * fx + slope[1] * fz))
    }

    /// `x` in cells from the first.
    fn column(&self, x: f32) -> f32 {
        (x / self.size.x + 0.5) * self.cells[0] as f32
    }

    /// `z` in cells from the first.
    fn row(&self, z: f32) -> f32 {
        (z / self.size.z + 0.5) * self.cells[1] as f32
    }

    fn number(&self, x: u32, z: u32, second: bool) -> u64 {
        (u64::from(z) * u64::from(self.cells[0]) + u64::from(x)) * 2 + u64::from(second)
    }

    fn height(&self, x: u32, z: u32) -> f32 {
        let i = z as usize * (self.cells[0] as usize + 1) + x as usize;
        f32::from(self.heights[i]) / 65535.0 * self.size.y
    }

    /// A cell's corners' heights: at its first corner, one across, one down,
    /// and the last.
    fn corners(&self, x: u32, z: u32) -> [f32; 4] {
        [self.height(x, z), self.height(x + 1, z), self.height(x, z + 1), self.height(x + 1, z + 1)]
    }

    /// Half a cell's triangle, cut as the renderer cuts it (okami-visual's
    /// terrain `grid`): from one across to one down.
    fn half(&self, x: u32, z: u32, second: bool) -> [Vec3; 3] {
        let at = |x: u32, z: u32| {
            let place = |i: u32, cells: u32, size: f32| (i as f32 / cells as f32 - 0.5) * size;
            Vec3::new(place(x, self.cells[0], self.size.x), self.height(x, z), place(z, self.cells[1], self.size.z))
        };
        if second { [at(x + 1, z), at(x, z + 1), at(x + 1, z + 1)] } else { [at(x, z), at(x, z + 1), at(x + 1, z)] }
    }

    /// The plane of half a cell: how much it rises a cell across and a cell
    /// down, and its height at the cell's first corner.
    fn plane(&self, x: u32, z: u32, second: bool) -> ([f32; 2], f32) {
        let [first, across, down, last] = self.corners(x, z);
        if second { ([last - down, last - across], across + down - last) } else { ([across - first, down - first], first) }
    }

    /// The normal, up, of a plane rising so much a cell across and down.
    fn normal(&self, slope: [f32; 2]) -> Vec3 {
        let per_unit = |i: usize, size: f32| slope[i] * self.cells[i] as f32 / size;
        Vec3::new(-per_unit(0, self.size.x), 1.0, -per_unit(1, self.size.z)).normalize()
    }

    /// The cells `near` is over while it moves by `motion` (both in its own
    /// space), a row at a time: so a long diagonal cast looks along its path,
    /// not at the whole square round it.
    fn spans(&self, near: Aabb, motion: Vec3) -> impl Iterator<Item = Span> + '_ {
        let near = near.expanded(Vec3::splat(NEAR));
        let all = near.union(Aabb::new(near.min + motion, near.max + motion));
        let usable = all.is_valid() && all.overlaps(self.bounds);
        // (Casts stop at the ends: past the edge, the last cell.)
        let cells = |from: f32, to: f32, count: u32| {
            let last = count as f32 - 1.0;
            (to >= 0.0 && from <= count as f32).then(|| from.clamp(0.0, last) as u32..=to.clamp(0.0, last) as u32)
        };
        let rows = if usable { cells(self.row(all.min.z), self.row(all.max.z), self.cells[1]) } else { None };
        let deep = self.size.z / self.cells[1] as f32;
        rows.into_iter().flatten().filter_map(move |row| {
            let z = row as f32 * deep - self.size.z * 0.5;
            // While it's over this row: from, to (parts of the motion).
            let (from, to) = if motion.z == 0.0 {
                (0.0, 1.0)
            } else {
                let (a, b) = ((z - NEAR - near.max.z) / motion.z, (z + deep + NEAR - near.min.z) / motion.z);
                (a.min(b).max(0.0), a.max(b).min(1.0))
            };
            if from > to {
                return None;
            }
            let moved = |axis: usize| {
                let (a, b) = (motion[axis] * from, motion[axis] * to);
                (near.min[axis] + a.min(b), near.max[axis] + a.max(b))
            };
            let ((left, right), (low, high)) = (moved(0), moved(1));
            let columns = cells(self.column(left), self.column(right), self.cells[0])?;
            Some(Span { row, columns, low, high })
        })
    }

    /// Every triangle `query` may meet (with `sweep`, on its way), until `f`
    /// says stop. Returns `Stop` if it was stopped.
    fn candidates(
        &self,
        placement: &Placement,
        query: &Placed,
        sweep: Vec3,
        mut f: impl FnMut(u64, Placed) -> Flow,
    ) -> Flow {
        let near = query.bounds().transformed(placement.from_query());
        for span in self.spans(near, placement.from_query().transform_vector3(sweep)) {
            for x in span.columns {
                let corners = self.corners(x, span.row);
                let (low, high) = corners.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(l, h), &c| (l.min(c), h.max(c)));
                if low > span.high || high < span.low {
                    continue;
                }
                for second in [false, true] {
                    let triangle = Convex::Triangle { points: self.half(x, span.row, second) };
                    let Some(triangle) = triangle.placed(placement.to_query()) else { continue };
                    if f(self.number(x, span.row, second), triangle) == Flow::Stop {
                        return Flow::Stop;
                    }
                }
            }
        }
        Flow::Continue
    }

    /// The contact of a `query` whose middle is under the ground, while it
    /// still reaches through it: out by the face over its middle. (The
    /// shortest way out of a triangle would be down.)
    fn sunk(&self, placement: &Placement, query: &Placed) -> Option<(u64, Contact)> {
        let middle = query.core.any_point();
        let own = placement.from_query().transform_point3(middle);
        let (i, normal, height) = self.under(own.x, own.z)?;
        if own.y >= height {
            return None;
        }
        let normal = placement.normal_to_query(normal);
        let on = placement.to_query().transform_point3(Vec3::new(own.x, height, own.z));
        let (top, bottom) = (query.support(normal), query.support(-normal));
        let depth = (on - bottom).dot(normal);
        ((top - on).dot(normal) >= 0.0)
            .then_some((i, Contact { normal, depth, point_a: bottom, point_b: bottom + normal * depth }))
    }

    /// Where `ray` (in its own space) meets a cell's two halves within
    /// `max_t`: the nearest, its triangle's number and its normal up.
    fn cell_hit(&self, x: u32, z: u32, ray: &CellRay, max_t: f32) -> Option<(f32, u64, Vec3)> {
        let mut best: Option<(f32, u64, Vec3)> = None;
        for second in [false, true] {
            let (slope, zero) = self.plane(x, z, second);
            let (fx, fz) = (ray.from[0] - x as f32, ray.from[1] - z as f32);
            // How far over the plane it starts, and how fast it nears it.
            let over = ray.y - (zero + slope[0] * fx + slope[1] * fz);
            let closing = slope[0] * ray.along[0] + slope[1] * ray.along[1] - ray.rise;
            let t = over / closing;
            if !t.is_finite() || !(0.0..=max_t).contains(&t) || best.is_some_and(|(b, ..)| b <= t) {
                continue;
            }
            let (fx, fz) = (fx + ray.along[0] * t, fz + ray.along[1] * t);
            let (near, far) = (fx.min(fz), fx.max(fz));
            let side = if second { fx + fz >= 1.0 - SEAM } else { fx + fz <= 1.0 + SEAM };
            if near >= -SEAM && far <= 1.0 + SEAM && side {
                best = Some((t, self.number(x, z, second), self.normal(slope)));
            }
        }
        best
    }
}

/// A ray in a field's own space, x and z in cells.
struct CellRay {
    from: [f32; 2],
    along: [f32; 2],
    y: f32,
    rise: f32,
}

impl Collider for HeightField {
    fn bounds(&self) -> Aabb {
        self.bounds
    }

    fn raycast(&self, placement: &Placement, ray: Ray, max_t: f32, cx: &mut QueryContext) -> Option<Hit> {
        // In its own space a ray keeps its `t`s.
        let own = ray.transformed(placement.from_query());
        if !own.origin.is_finite() || !own.dir.is_finite() || max_t.is_nan() {
            return None;
        }
        let (mut t, end) = self.bounds.expanded(Vec3::splat(NEAR)).ray_interval(own, max_t)?;
        let per_unit = [self.cells[0] as f32 / self.size.x, self.cells[1] as f32 / self.size.z];
        let cells = CellRay {
            from: [self.column(own.origin.x), self.row(own.origin.z)],
            along: [own.dir.x * per_unit[0], own.dir.z * per_unit[1]],
            y: own.origin.y,
            rise: own.dir.y,
        };
        // From cell to cell along it, as the ray crosses their lines.
        let mut at = [0, 1].map(|i| ((cells.from[i] + cells.along[i] * t).floor() as i64).clamp(0, i64::from(self.cells[i]) - 1));
        loop {
            let crossing = [0, 1].map(|i| {
                let along = cells.along[i];
                if along == 0.0 {
                    return f32::INFINITY;
                }
                let line = at[i] + i64::from(along > 0.0);
                (line as f32 - cells.from[i]) / along
            });
            let axis = usize::from(crossing[1] < crossing[0]);
            let next = crossing[axis].max(t);
            let (x, z) = (at[0] as u32, at[1] as u32);
            // Only cells whose heights it passes.
            let heights = [t, next.min(end)].map(|t| cells.y + cells.rise * t);
            let corners = self.corners(x, z);
            let low = corners.iter().copied().fold(f32::INFINITY, f32::min);
            let high = corners.iter().copied().fold(f32::NEG_INFINITY, f32::max);
            let passes = heights[0].min(heights[1]) - NEAR <= high && heights[0].max(heights[1]) + NEAR >= low;
            if passes && let Some((t, i, up)) = self.cell_hit(x, z, &cells, max_t) {
                // Towards the ray, as a triangle's: from below, down.
                let normal = if own.dir.dot(up) > 0.0 { -up } else { up };
                let normal = placement.normal_to_query(normal);
                return Some(Hit { t, point: ray.at(t), normal, part: cx.part().on_triangle(i) });
            }
            if next >= end || next == f32::INFINITY {
                return None;
            }
            at[axis] += if cells.along[axis] > 0.0 { 1 } else { -1 };
            if at[axis] < 0 || at[axis] >= i64::from(self.cells[axis]) {
                return None;
            }
            t = next;
        }
    }

    fn overlap(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part) -> Flow,
    ) -> Flow {
        self.candidates(placement, query, Vec3::ZERO, |i, triangle| {
            if intersects(query, &triangle) { f(cx.part().on_triangle(i)) } else { Flow::Continue }
        })
    }

    fn contacts(
        &self,
        placement: &Placement,
        query: &Placed,
        cx: &mut QueryContext,
        f: &mut dyn FnMut(Part, Contact) -> Flow,
    ) -> Flow {
        if let Some((i, c)) = self.sunk(placement, query) {
            return f(cx.part().on_triangle(i), c);
        }
        self.candidates(placement, query, Vec3::ZERO, |i, triangle| match contact(query, &triangle) {
            Some(c) => f(cx.part().on_triangle(i), c),
            None => Flow::Continue,
        })
    }

    fn shape_cast(
        &self,
        placement: &Placement,
        query: &Placed,
        motion: Vec3,
        max_t: f32,
        cx: &mut QueryContext,
    ) -> Option<Hit> {
        if !motion.is_finite() || !max_t.is_finite() || max_t < 0.0 {
            return None;
        }
        let mut best: Option<Hit> = None;
        self.candidates(placement, query, motion * max_t, |i, triangle| {
            let reach = best.map_or(max_t, |b| b.t);
            if let Some(hit) = shape_cast(query, motion, &triangle, reach)
                && best.is_none_or(|b| hit.t < b.t)
            {
                best = Some(Hit { t: hit.t, point: hit.point, normal: hit.normal, part: cx.part().on_triangle(i) });
            }
            Flow::Continue
        });
        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TriangleMesh;
    use glam::{EulerRot, Mat4, Quat};

    /// Numbers from 0 to 1, the same each run.
    struct Random(u32);

    impl Random {
        fn next(&mut self) -> f32 {
            self.0 = self.0.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
            let word = ((self.0 >> ((self.0 >> 28) + 4)) ^ self.0).wrapping_mul(277_803_737);
            ((word >> 22) ^ word) as f32 / u32::MAX as f32
        }

        fn within(&mut self, size: Vec3) -> Vec3 {
            Vec3::new(self.next() - 0.5, self.next() - 0.5, self.next() - 0.5) * size
        }
    }

    const SIZE: Vec3 = Vec3::new(26.0, 6.0, 18.0);

    /// Bumps 13 × 9 cells over, and the same as a mesh of triangles.
    fn bumps() -> (HeightField, TriangleMesh) {
        let mut random = Random(7);
        let heights: Arc<[u16]> = (0..14 * 10).map(|_| (random.next() * 65535.0) as u16).collect();
        let field = HeightField::new(14, 10, heights, SIZE).unwrap();
        let count = 13 * 9 * 2;
        let vertices = (0..count).flat_map(|i| field.triangle(i).unwrap()).collect();
        let mesh = TriangleMesh::new(vertices, (0..count as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect()).unwrap();
        assert_eq!(field.triangle(count), None);
        (field, mesh)
    }

    fn placements() -> [Placement; 3] {
        let turned = Quat::from_euler(EulerRot::YXZ, 0.7, 0.4, -0.3);
        [
            Mat4::IDENTITY,
            Mat4::from_rotation_translation(turned, Vec3::new(3.0, -2.0, 5.0)),
            Mat4::from_scale_rotation_translation(Vec3::new(1.5, 0.6, 2.0), turned, Vec3::new(-4.0, 1.0, 0.0)),
        ]
        .map(|m| Placement::new(m).unwrap())
    }

    /// It answers as the mesh of its triangles does, wherever it's placed.
    #[test]
    fn it_answers_as_its_triangles_would() {
        let (field, mesh) = bumps();
        let mut random = Random(1);
        let mut cx = QueryContext::default();
        let (mut hits, mut grazes, mut casts, mut touches) = (0, 0, 0, 0);
        for placement in placements() {
            for _ in 0..3000 {
                let to = |p: Vec3| placement.to_query().transform_point3(p + Vec3::Y * 3.0);
                let (from, towards) = (to(random.within(SIZE * 1.6)), to(random.within(SIZE * 1.2)));
                let ray = Ray::new(from, towards - from);
                let (a, b) = (field.raycast(&placement, ray, 3.0, &mut cx), mesh.raycast(&placement, ray, 3.0, &mut cx));
                match (a, b) {
                    (Some(a), Some(b)) if (a.t - b.t).abs() < 1e-3 => {
                        hits += 1;
                        assert!(a.part != b.part || a.normal.abs_diff_eq(b.normal, 1e-3), "{a:?}, {b:?}");
                    }
                    (None, None) => {}
                    // Just past a ridge: a hit here (`SEAM`), a miss there. Never the other way.
                    _ => {
                        grazes += 1;
                        assert!(a.is_some_and(|a| b.is_none_or(|b| a.t < b.t)), "{ray:?}: {a:?}, {b:?}");
                    }
                }

                let capsule = Convex::Capsule { half_height: 0.6, radius: 0.4 }.placed(Mat4::from_translation(from)).unwrap();
                let (a, b) = (
                    field.shape_cast(&placement, &capsule, ray.dir, 1.0, &mut cx),
                    mesh.shape_cast(&placement, &capsule, ray.dir, 1.0, &mut cx),
                );
                assert_eq!(a.map(|h| h.t), b.map(|h| h.t), "{ray:?}");
                casts += usize::from(a.is_some());

                let parts = |collider: &dyn Collider, cx: &mut QueryContext| {
                    let mut parts = Vec::new();
                    let _ = collider.overlap(&placement, &capsule, cx, &mut |part| {
                        parts.push(part.triangle().unwrap());
                        Flow::Continue
                    });
                    parts.sort_unstable();
                    parts
                };
                let (a, b) = (parts(&field, &mut cx), parts(&mesh, &mut cx));
                assert_eq!(a, b);
                touches += usize::from(!a.is_empty());
            }
        }
        assert!(hits > 1000 && grazes < hits / 200 && casts > 1000 && touches > 300, "{hits} {grazes} {casts} {touches}");
    }

    /// Straight down on the grid's own lines and corners, and far from the
    /// middle of a big one.
    #[test]
    fn no_ray_slips_through_a_seam() {
        let mut random = Random(3);
        let heights: Arc<[u16]> = (0..1025 * 1025).map(|_| (random.next() * 65535.0) as u16).collect();
        let field = HeightField::new(1025, 1025, heights, Vec3::new(1000.0, 8.0, 1000.0)).unwrap();
        let mut cx = QueryContext::default();
        let cell = 1000.0 / 1024.0;
        for i in 0..4000 {
            let on = |r: f32| ((r * 1024.0).round() / if i % 2 == 0 { 1.0 } else { 2.0 }) * cell - 500.0;
            let (x, z) = (on(random.next()), on(random.next()));
            let down = field.raycast(&Placement::IDENTITY, Ray::new(Vec3::new(x, 50.0, z), Vec3::NEG_Y), 100.0, &mut cx).expect("ground");
            assert!((down.point.y - field.height_at(x, z).unwrap()).abs() < 0.02, "{x} {z}");
            assert!(down.normal.y > 0.0);
            let slant = Ray::new(Vec3::new(x, 50.0, z), Vec3::new(-x * 0.1, -50.0, -z * 0.1));
            assert!(field.raycast(&Placement::IDENTITY, slant, 2.0, &mut cx).is_some(), "{slant:?}");
        }
        // Along it, from end to end over its top: nothing, and it ends.
        assert_eq!(field.raycast(&Placement::IDENTITY, Ray::new(Vec3::new(-600.0, 8.5, -500.0), Vec3::new(1.0, 0.0, 0.9)), 1e9, &mut cx), None);
    }

    #[test]
    fn what_has_sunk_in_is_pushed_up() {
        let flat = HeightField::new(3, 3, vec![65535; 9].into(), Vec3::new(10.0, 2.0, 10.0)).unwrap();
        let mut cx = QueryContext::default();
        let mut at = |y: f32| {
            let capsule = Convex::Capsule { half_height: 0.6, radius: 0.3 }.placed(Mat4::from_translation(Vec3::new(1.0, y, 1.3))).unwrap();
            let mut deepest: Option<Contact> = None;
            let _ = flat.contacts(&Placement::IDENTITY, &capsule, &mut cx, &mut |_, c| {
                deepest = Some(deepest.filter(|d| d.depth > c.depth).unwrap_or(c));
                Flow::Continue
            });
            deepest
        };
        // The capsule is 1.8 tall, the ground at 2.
        for (middle, depth) in [(2.8, 0.1), (2.3, 0.6), (1.9, 1.0), (1.2, 1.7)] {
            let c = at(middle).expect("it touches");
            assert!(c.normal.abs_diff_eq(Vec3::Y, 1e-4) && (c.depth - depth).abs() < 1e-3, "{middle}: {c:?}");
        }
        assert_eq!(at(3.0), None, "over it");
        assert_eq!(at(1.0), None, "under it, all of it");
    }

    #[test]
    fn heights_and_bad_fields() {
        let (field, _) = bumps();
        for i in 0..13 * 9 * 2 {
            let middle = field.triangle(i).unwrap().iter().sum::<Vec3>() / 3.0;
            assert!((field.height_at(middle.x, middle.z).unwrap() - middle.y).abs() < 1e-4);
        }
        assert_eq!((field.height_at(13.1, 0.0), field.height_at(0.0, f32::NAN)), (None, None));
        let heights: Arc<[u16]> = vec![0; 6].into();
        assert!(HeightField::new(3, 2, heights.clone(), Vec3::new(1.0, 0.0, 1.0)).is_some(), "flat");
        assert!(HeightField::new(3, 3, heights.clone(), Vec3::ONE).is_none());
        assert!(HeightField::new(6, 1, heights.clone(), Vec3::ONE).is_none());
        assert!(HeightField::new(3, 2, heights.clone(), Vec3::new(0.0, 1.0, 1.0)).is_none());
        assert!(HeightField::new(3, 2, heights, Vec3::new(1.0, f32::NAN, 1.0)).is_none());
        let ray = Ray::new(Vec3::splat(f32::NAN), Vec3::NEG_Y);
        assert_eq!(field.raycast(&Placement::IDENTITY, ray, 1.0, &mut QueryContext::default()), None);
    }
}
