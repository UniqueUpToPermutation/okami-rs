//! A mesh's **levels of detail** (docs/design/lod.md): the same shape with
//! fewer and fewer triangles, made when content is built. The renderer draws
//! the coarsest one whose error can't be seen.

use std::collections::HashMap;

use glam::{IVec3, Vec2, Vec3};
use meshoptimizer as meshopt;
use rayon::prelude::*;

use super::{MeshGeometry, Vertex, geometry::MeshData, skinned::{SkinnedMeshData, SkinnedVertex}};

/// The most levels a mesh has, the finest (the mesh itself) among them.
pub const MAX_LEVELS: usize = 8;

/// No level has fewer triangles: there's nothing left to save.
const FEWEST_TRIANGLES: usize = 64;

/// A level keeps at most this much of the one before, or it isn't worth having.
const WORTH: f32 = 0.8;

/// How much a turned normal counts as error. The simplifier weighs what
/// isn't a position by how much surface it's over: 1 is a normal wrong by 1
/// over a stretch of surface being as bad as moving it by that stretch. Less (0.5)
/// draws a third fewer triangles, and shading on tight bends gets blotchy.
const NORMAL_WEIGHT: f32 = 1.0;

/// A coarser version of a mesh: other triangles between the same vertices.
#[derive(Debug, Clone, PartialEq)]
pub struct Coarser {
    pub indices: Vec<u32>,
    /// How far it is from the mesh itself, in the mesh's own units: its
    /// surface, and its texture and normals as if they were. An average
    /// around the worst place (the quadrics'), not a bound: a small spike can
    /// be further off.
    pub error: f32,
}

/// How many mixes of its joints' weights a vertex is given (`skin`).
const SKIN: usize = 8;

/// How much a change of joints counts as error: 1 is a joint carrying what it
/// moves as far as the mesh is big, and it does so however little surface
/// it has (see where it's used).
const SKIN_WEIGHT: f32 = 1.0;

/// Vertices this close, as a part of the mesh's size, are in one place.
const SAME_PLACE: f32 = 1e-5;

/// What making levels needs to know of a vertex.
pub(super) trait LevelVertex: bytemuck::Pod {
    fn position(&self) -> [f32; 3];
    fn normal(&self) -> [f32; 3];
    fn uv(&self) -> [f32; 2];

    /// What moves it, for the simplifier: a tube's rings are needless while it's
    /// straight, and it can't bend without them. Poses blend by the joints' weights, so those have to stay right between the
    /// vertices left. A skeleton has more joints than the simplifier takes
    /// numbers, so these are `SKIN` sums of the weights, each joint's with a
    /// sign of its own per sum: weights that differ give sums that differ.
    fn skin(&self) -> [f32; SKIN] {
        [0.0; SKIN]
    }
}

impl LevelVertex for Vertex {
    fn position(&self) -> [f32; 3] {
        self.position
    }
    fn normal(&self) -> [f32; 3] {
        self.normal
    }
    fn uv(&self) -> [f32; 2] {
        self.uv
    }
}

impl LevelVertex for SkinnedVertex {
    fn position(&self) -> [f32; 3] {
        self.position
    }
    fn normal(&self) -> [f32; 3] {
        self.normal
    }
    fn uv(&self) -> [f32; 2] {
        self.uv
    }
    fn skin(&self) -> [f32; SKIN] {
        let mut sums = [0.0; SKIN];
        for (&joint, &weight) in self.joints.iter().zip(&self.weights) {
            // (A mixed-up number per joint; its bits are the signs.)
            let mut bits = (joint as u32 + 1).wrapping_mul(0x9e37_79b9);
            bits = (bits ^ (bits >> 15)).wrapping_mul(0x85eb_ca6b);
            bits ^= bits >> 13;
            for (i, sum) in sums.iter_mut().enumerate() {
                *sum += if bits >> i & 1 == 0 { weight } else { -weight };
            }
        }
        sums
    }
}

impl MeshGeometry {
    /// With levels of detail, made from its triangles. A mesh of few
    /// triangles, or one that can't be made simpler, stays as it is.
    ///
    /// Its vertices are put in another order, the coarsest level's first: a
    /// far mesh then reads a short stretch of them.
    pub fn with_levels(self) -> Self {
        match self {
            Self::Static(MeshData { vertices, indices, .. }) => {
                let (vertices, indices, coarser) = levels(vertices, indices);
                Self::Static(MeshData { vertices, indices, coarser })
            }
            Self::Skinned(SkinnedMeshData { vertices, indices, .. }) => {
                let (vertices, indices, coarser) = levels(vertices, indices);
                Self::Skinned(SkinnedMeshData { vertices, indices, coarser })
            }
        }
    }
}

fn levels<V: LevelVertex>(vertices: Vec<V>, indices: Vec<u32>) -> (Vec<V>, Vec<u32>, Vec<Coarser>) {
    let coarser = simplified(&vertices, &indices);
    if coarser.is_empty() {
        return (vertices, indices, coarser);
    }
    coarsest_first(vertices, indices, coarser)
}

/// The coarser levels, each about half the one before.
fn simplified<V: LevelVertex>(vertices: &[V], indices: &[u32]) -> Vec<Coarser> {
    let triangles = indices.len() / 3;
    if triangles < 2 * FEWEST_TRIANGLES || indices.iter().any(|&i| i as usize >= vertices.len()) {
        return Vec::new();
    }
    if !vertices.iter().all(|v| v.position().iter().all(|p| p.is_finite())) {
        return Vec::new();
    }
    let places = places(vertices);
    let positions: Vec<f32> = places.iter().flat_map(|&p| vertices[p as usize].position()).collect();
    // A texture wrong by its whole width counts as a normal wrong by 1 would.
    let (low, high) = vertices.iter().map(|v| Vec2::from(v.uv())).fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(l, h), uv| (l.min(uv), h.max(uv)));
    let across = (high - low).max_element();
    let uv_weight = if across > 1e-6 && across.is_finite() { 1.0 / across } else { 0.0 };
    let attributes: Vec<f32> = vertices
        .iter()
        .flat_map(|v| {
            let ([x, y, z], [u, w]) = (v.normal(), v.uv());
            [x, y, z, u, w].into_iter().chain(v.skin())
        })
        .map(|a| if a.is_finite() { a } else { 0.0 })
        .collect();
    let locks = texture_seams(vertices, &places);
    let (count, stride) = (vertices.len(), size_of::<[f32; 3]>());
    let Ok(size) = meshopt::simplify_scale(&positions, count, stride) else { return Vec::new() };
    let corner = |i: u32| Vec3::from(vertices[i as usize].position());
    let area: f32 = indices.as_chunks::<3>().0.iter().map(|t| (corner(t[1]) - corner(t[0])).cross(corner(t[2]) - corner(t[0])).length() / 2.0).sum();

    // Each from the mesh itself, not from the level before, so its error is
    // how far it is from the mesh, not from another level.
    let made: Vec<Option<Coarser>> = (1..MAX_LEVELS)
        .into_par_iter()
        .map(|level| {
            let target = triangles >> level;
            if target < FEWEST_TRIANGLES {
                return None;
            }
            // The simplifier weighs these by the surface around a vertex (each
            // triangle counted at its three corners, two triangles a vertex),
            // but a joint carries a small piece as far as a large one, so that's taken out again.
            let around = 6.0 * area / (size * size) / target as f32;
            let skin = if around > 1e-12 { SKIN_WEIGHT / (SKIN as f32 * around).sqrt() } else { 0.0 };
            let mut weights = [skin; 5 + SKIN];
            weights[..5].copy_from_slice(&[NORMAL_WEIGHT, NORMAL_WEIGHT, NORMAL_WEIGHT, uv_weight, uv_weight]);
            let mut simpler = vec![0; indices.len()];
            let mut error = 0.0;
            let left = meshopt::simplify_with_attributes(
                &mut simpler,
                indices,
                indices.len(),
                &positions,
                count,
                stride,
                &attributes,
                size_of::<[f32; 5 + SKIN]>(),
                &weights,
                weights.len(),
                Some(&locks),
                target * 3,
                // (A part of the mesh's size. However bad: the renderer knows how bad.)
                1.0,
                meshopt::SIMPLIFY_PERMISSIVE | meshopt::SIMPLIFY_PRUNE,
                Some(&mut error),
            )
            .ok()?;
            simpler.truncate(left);
            Some(Coarser { indices: in_cache_order(simpler, count), error: error * size })
        })
        .collect();

    let mut levels: Vec<Coarser> = Vec::new();
    for mut level in made.into_iter().flatten() {
        let (before, error) = levels.last().map_or((indices.len(), 0.0), |l| (l.indices.len(), l.error));
        if level.indices.is_empty() || level.indices.len() as f32 > before as f32 * WORTH || !level.error.is_finite() {
            continue;
        }
        level.error = level.error.max(error);
        levels.push(level);
    }
    levels
}

/// The simplifier may join vertices across hard edges, where only the
/// normals differ, but not across a texture's seams: those vertices are
/// marked to stay as they are.
fn texture_seams<V: LevelVertex>(vertices: &[V], places: &[u32]) -> Vec<u8> {
    let mut seam = vec![false; vertices.len()];
    for (v, &place) in vertices.iter().zip(places) {
        seam[place as usize] |= v.uv() != vertices[place as usize].uv();
    }
    places.iter().map(|&place| if seam[place as usize] { meshopt::SIMPLIFY_VERTEX_PROTECT } else { 0 }).collect()
}

/// For each vertex, the first one in the same place. The simplifier keeps a
/// seam's two sides together only if they're in the very same place, and a
/// tube closed with `sin(TAU)` misses by a rounding error: each side would
/// be simplified by itself, and a crack open between them.
fn places<V: LevelVertex>(vertices: &[V]) -> Vec<u32> {
    let at = |v: &V| Vec3::from(v.position());
    let (low, high) = vertices.iter().map(at).fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(l, h), p| (l.min(p), h.max(p)));
    let near = ((high - low).max_element() * SAME_PLACE).max(f32::MIN_POSITIVE);
    // Cells far larger than `near`, so a vertex seldom has to look in a second one.
    let cell = |p: Vec3| ((p - low) / (near * 16.0)).floor().as_ivec3();
    let mut firsts: HashMap<IVec3, Vec<u32>> = HashMap::with_capacity(vertices.len());
    let mut places = Vec::with_capacity(vertices.len());
    for (i, v) in vertices.iter().enumerate() {
        let p = at(v);
        let (from, to) = (cell(p - near), cell(p + near));
        let found = (from.x..=to.x)
            .flat_map(|x| (from.y..=to.y).flat_map(move |y| (from.z..=to.z).map(move |z| IVec3::new(x, y, z))))
            .filter_map(|c| firsts.get(&c))
            .flatten()
            .copied()
            .find(|&first| at(&vertices[first as usize]).distance(p) <= near);
        places.push(found.unwrap_or_else(|| {
            firsts.entry(cell(p)).or_default().push(i as u32);
            i as u32
        }));
    }
    places
}

/// The same triangles in an order that makes the GPU work out fewer
/// vertices twice.
fn in_cache_order(indices: Vec<u32>, vertices: usize) -> Vec<u32> {
    let mut ordered = vec![0; indices.len()];
    match meshopt::optimize_vertex_cache(&mut ordered, &indices, indices.len(), vertices) {
        Ok(()) => ordered,
        Err(_) => indices,
    }
}

/// The vertices in the order the levels first use them, from the coarsest
/// on, then those no triangle uses.
fn coarsest_first<V: LevelVertex>(vertices: Vec<V>, mut indices: Vec<u32>, mut coarser: Vec<Coarser>) -> (Vec<V>, Vec<u32>, Vec<Coarser>) {
    const NOWHERE: u32 = u32::MAX;
    let mut places = vec![NOWHERE; vertices.len()];
    let mut ordered = Vec::with_capacity(vertices.len());
    let all = coarser.iter().rev().flat_map(|l| &l.indices).chain(&indices).copied().chain(0..vertices.len() as u32);
    for old in all {
        let place = &mut places[old as usize];
        if *place == NOWHERE {
            *place = ordered.len() as u32;
            ordered.push(vertices[old as usize]);
        }
    }
    for index in coarser.iter_mut().flat_map(|l| &mut l.indices).chain(&mut indices) {
        *index = places[*index as usize];
    }
    (ordered, indices, coarser)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangles(mesh: &MeshData, indices: &[u32]) -> Vec<[Vec3; 3]> {
        indices.chunks(3).map(|t| [t[0], t[1], t[2]].map(|i| Vec3::from(mesh.vertices[i as usize].position))).collect()
    }

    fn with_levels(mesh: MeshData) -> MeshData {
        let geometry = MeshGeometry::from(mesh).with_levels();
        assert_eq!(geometry.check(), Ok(()));
        let MeshGeometry::Static(mesh) = geometry else { panic!("static") };
        mesh
    }

    #[test]
    fn a_sphere_gets_levels_each_half_the_last_and_further_off() {
        let plain = MeshData::uv_sphere(2.0, 64, 32);
        let mesh = with_levels(plain.clone());
        assert!(mesh.coarser.len() >= 4, "{}", mesh.coarser.len());
        assert_eq!(triangles(&mesh, &mesh.indices), triangles(&plain, &plain.indices), "the finest is the mesh as it was");
        let (mut count, mut error) = (mesh.indices.len(), 0.0);
        for level in &mesh.coarser {
            assert!(level.indices.len() as f32 <= count as f32 * WORTH && level.indices.len() >= FEWEST_TRIANGLES);
            assert!(level.error >= error && level.error > 0.0);
            (count, error) = (level.indices.len(), level.error);
            // (An average, so the middles of its triangles may be a few times
            // that far from the sphere, and as its own facets are.)
            let facets = 2.0 * (1.0 - (std::f32::consts::PI / 32.0).cos());
            for t in triangles(&mesh, &level.indices) {
                let off = 2.0 - ((t[0] + t[1] + t[2]) / 3.0).length();
                assert!(off <= 4.0 * level.error + facets, "{off} off, {} said", level.error);
            }
        }
    }

    /// The texture's seam down a sphere stays whole: no triangle has one corner on
    /// each side of it.
    #[test]
    fn no_triangle_runs_across_the_whole_texture() {
        let mesh = with_levels(MeshData::uv_sphere(1.0, 64, 32));
        for level in &mesh.coarser[..3] {
            for t in level.indices.chunks(3) {
                let u = [t[0], t[1], t[2]].map(|i| mesh.vertices[i as usize].uv[0]);
                let across = u.iter().copied().fold(f32::MIN, f32::max) - u.iter().copied().fold(f32::MAX, f32::min);
                assert!(across < 0.5, "{u:?}");
            }
        }
    }

    /// A sphere's seam closes only to a rounding error, and it has to stay
    /// closed: every edge has a triangle on each side.
    #[test]
    fn a_closed_mesh_stays_closed() {
        let mesh = with_levels(MeshData::uv_sphere(1.0, 64, 32));
        let places = places(&mesh.vertices);
        for level in &mesh.coarser {
            let mut sides: HashMap<(u32, u32), i32> = HashMap::new();
            for t in level.indices.chunks(3) {
                let t = [t[0], t[1], t[2]].map(|i| places[i as usize]);
                for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])].into_iter().filter(|(a, b)| a != b) {
                    *sides.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
                }
            }
            let open = sides.values().filter(|&&s| s != 0).count();
            assert_eq!(open, 0, "open edges in a level of {} triangles", level.indices.len() / 3);
        }
    }

    #[test]
    fn the_coarsest_levels_vertices_come_first() {
        let mesh = with_levels(MeshData::uv_sphere(1.0, 64, 32));
        let reach = |indices: &[u32]| indices.iter().copied().max().unwrap();
        let reaches: Vec<u32> = mesh.coarser.iter().rev().map(|l| reach(&l.indices)).chain([reach(&mesh.indices)]).collect();
        assert!(reaches.is_sorted(), "{reaches:?}");
        assert!(reaches[0] < mesh.vertices.len() as u32 / 8, "{reaches:?}");
    }

    #[test]
    fn what_cant_be_simpler_stays_as_it_is() {
        for mesh in [MeshData::cube(1.0), MeshData::quad(1.0), MeshData::default()] {
            let made = with_levels(mesh.clone());
            assert!(made.coarser.is_empty());
            assert_eq!((made.vertices, made.indices), (mesh.vertices, mesh.indices));
        }
        // All in one place; not a number; an index too far.
        let mut point = MeshData::uv_sphere(1.0, 32, 16);
        point.vertices.iter_mut().for_each(|v| v.position = [1.0; 3]);
        with_levels(point);
        let mut broken = MeshData::uv_sphere(1.0, 32, 16);
        broken.vertices[7].position[1] = f32::NAN;
        assert!(with_levels(broken).coarser.is_empty());
        let mut past = MeshData::uv_sphere(1.0, 32, 16);
        past.indices[0] = 1_000_000;
        assert!(MeshGeometry::from(past).with_levels().check().is_err());
    }

    /// Straight, a tube needs no rings along it; bent, it does. Each level is
    /// bent here as far as its joints go and has to be as near as it says.
    #[test]
    fn a_skinned_mesh_still_bends() {
        let plain = SkinnedMeshData::tube(0.18, 3.0, 32, 160, 10);
        let MeshGeometry::Skinned(mesh) = MeshGeometry::from(plain).with_levels() else { panic!("skinned") };
        assert!(mesh.coarser.len() >= 2, "{}", mesh.coarser.len());
        // Joints swung to and fro along the tube, as far as a third of its length.
        let moved = |v: &SkinnedVertex| -> f32 { v.joints.iter().zip(v.weights).map(|(&j, w)| w * (j as f32 * 1.3).sin()).sum() };
        // Where the tube's side is by height: the truth, by its finest vertices.
        let mut truth: Vec<(f32, f32)> = mesh.vertices.iter().map(|v| (v.position[1], moved(v))).collect();
        truth.sort_by(|a, b| a.0.total_cmp(&b.0));
        for level in &mesh.coarser {
            let mut off = 0.0f32;
            for t in level.indices.chunks(3) {
                let t = [t[0], t[1], t[2]].map(|i| &mesh.vertices[i as usize]);
                let height = t.iter().map(|v| v.position[1]).sum::<f32>() / 3.0;
                let bent = t.iter().map(|v| moved(v)).sum::<f32>() / 3.0;
                let at = truth.partition_point(|p| p.0 < height).clamp(1, truth.len() - 1);
                let ((h0, m0), (h1, m1)) = (truth[at - 1], truth[at]);
                let right = m0 + (m1 - m0) * ((height - h0) / (h1 - h0).max(1e-6)).clamp(0.0, 1.0);
                off = off.max((right - bent).abs());
            }
            println!("{} triangles: {off} off, {} said", level.indices.len() / 3, level.error);
            // (An average, as above.)
            assert!(off <= 4.0 * level.error + 0.005, "{off} off in {} triangles, {} said", level.indices.len() / 3, level.error);
        }
    }
}
