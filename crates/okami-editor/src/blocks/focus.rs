//! How far ahead of a camera what it looks at is ([`focus`]): what orbiting
//! turns around once the view has flown somewhere, and how fast it flies.

use std::collections::HashSet;

use okami_ecs::{EditorOnly, Entity, Query, WorldTransform};
use okami_geometry::{Aabb, Collider, Containment, Frustum, HeightField, Placement, QueryContext, Ray};
use okami_sim::{CsgComposite, brush::BrushMade};
use okami_visual::{
    PlacedCamera,
    TextString,
    TextureCollection,
    glam::{Mat4, Vec3},
    skinned_mesh::SkinnedDraw,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    terrain::Terrain,
    text::TextDraw,
};

use super::outline::own_boxes;

/// Every object that can be seen: what it draws and where, and whose its
/// mesh is.
pub type Seen = Query<(
    WorldTransform,
    Option<MeshDraw>,
    Option<SkinnedDraw>,
    Option<SpriteDraw>,
    Option<TextDraw>,
    Option<TextString>,
    Option<BrushMade>,
    Option<EditorOnly>,
)>;

/// Ground, and CSG objects' solids, and where they are.
pub type Surfaces = Query<(WorldTransform, Option<Terrain>, Option<TextureCollection>, Option<CsgComposite>)>;

/// What a scene shows, for [`focus`].
#[derive(Default)]
pub struct Things {
    /// Each object's box: what places a unit cube (−0.5..0.5) round it.
    boxes: Vec<Mat4>,
    /// Ground, and where it is: no object to turn around, but a surface.
    grounds: Vec<(HeightField, Placement)>,
    /// CSG objects' solids, and the world in their space: what's round a
    /// camera in a room, whose box would say nothing.
    solids: Vec<(CsgComposite, Mat4)>,
    /// Some of it is still being loaded: its size isn't known yet.
    pub loading: bool,
}

impl Things {
    /// Those of `seen` and `surfaces` for which `shown`, but the sprites of `icons`.
    pub fn gather(seen: &Seen, surfaces: &Surfaces, icons: &HashSet<Entity>, shown: impl Fn(Entity) -> bool) -> Self {
        let mut things = Self::default();
        for (entity, (world, mesh, skinned, sprite, text, string, made, own)) in seen.view().iter() {
            if own.is_some() || !shown(entity) {
                continue;
            }
            let world = world.matrix();
            let mesh_of = mesh.map(|draw| &draw.mesh).or(skinned.map(|draw| &draw.mesh));
            things.loading |= mesh_of.is_some_and(|mesh| !mesh.is_loaded() && !mesh.is_failed());
            // (A CSG object's faces' mesh: its solid is the one to ask.)
            let of_solid = made.is_some_and(|made| made.key.is_of_mesh());
            let (mesh, skinned) = if of_solid { (None, None) } else { (mesh, skinned) };
            let sprite = sprite.filter(|_| !icons.contains(&entity));
            things.boxes.extend(own_boxes(world, mesh, skinned, sprite, text, string, None));
        }
        for (_, (world, terrain, textures, solid)) in surfaces.view().iter().filter(|&(entity, _)| shown(entity)) {
            let world = world.matrix();
            if let Some(solid) = solid {
                things.solids.push((solid.clone(), world.inverse()));
            }
            if let (Some(terrain), Some(textures)) = (terrain, textures) {
                things.loading |= textures.height().is_some_and(|map| !map.file.is_loaded() && !map.file.is_failed());
                let size = Vec3::new(terrain.size.x, terrain.height, terrain.size.y);
                let ground = textures.heights().and_then(|heights| HeightField::new(heights.clone(), size));
                things.grounds.extend(ground.zip(Placement::new(world)));
            }
        }
        things
    }

    /// Where `ray` first meets a surface: ground, or a solid's face.
    fn surface(&self, ray: Ray) -> Option<f32> {
        let mut cx = QueryContext::default();
        let grounds = self.grounds.iter().filter_map(|(ground, at)| ground.raycast(at, ray, f32::INFINITY, &mut cx).map(|hit| hit.t));
        let solids = self.solids.iter().filter_map(|(object, to_local)| {
            let own = ray.transformed(*to_local);
            object.solid.raycast(own.origin, own.dir).map(|(_, t)| t)
        });
        grounds.chain(solids).filter(|t| t.is_finite() && *t > NEAREST).min_by(f32::total_cmp)
    }
}

/// Nearer than this isn't ahead of the camera, but at it (world units).
const NEAREST: f32 = 0.01;

/// How far ahead of `camera` (`aspect`: its picture's) what it looks at is:
///
/// 1. what's in the middle of its picture, the nearest: an object (the
///    middle of it there), a CSG object's face, or ground;
/// 2. else the nearest object in the picture;
/// 3. else the ground under it, as far ahead as it's below.
///
/// What the camera is inside the box of doesn't count: a room as one mesh
/// says nothing of where its walls are. `None`: nothing there.
pub fn focus(things: &Things, camera: &PlacedCamera, aspect: f32) -> Option<f32> {
    let (eye, forward) = (camera.eye, camera.forward());
    let unit = Aabb::new(Vec3::splat(-0.5), Vec3::splat(0.5));
    let ray = Ray::new(eye, forward);
    let outside = || {
        things.boxes.iter().filter_map(|&cube| {
            let to_cube = cube.inverse();
            let own = to_cube.is_finite().then(|| ray.transformed(to_cube))?;
            (!unit.contains_point(own.origin)).then_some((cube, own))
        })
    };

    // (Where it enters, and the middle of the way through.)
    let through = outside().filter_map(|(_, own)| unit.ray_interval(own, f32::INFINITY)).map(|(enter, exit)| (enter, (enter + exit) / 2.0));
    let surface = things.surface(ray).map(|t| (t, t));
    let middle = through.filter(|(_, middle)| *middle > NEAREST).chain(surface).min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((_, middle)) = middle {
        return Some(middle);
    }

    let frustum = Frustum::from_view_proj(camera.view_proj(aspect));
    let nearest = outside()
        .map(|(cube, _)| unit.transformed(cube))
        .filter(|bounds| frustum.test(*bounds) != Containment::Outside)
        .map(|bounds| (eye.distance(eye.clamp(bounds.min, bounds.max)), bounds.center()))
        .filter(|(near, _)| *near > NEAREST)
        .min_by(|a, b| a.0.total_cmp(&b.0));
    if let Some((near, centre)) = nearest {
        // Level with its middle, but about as far as its near side is: a
        // floor's middle may be anywhere.
        return Some((centre - eye).dot(forward).clamp(near, 2.0 * near));
    }
    things.surface(Ray::new(eye, Vec3::NEG_Y))
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_geometry::Heights;
    use okami_visual::Camera;

    /// At the origin, level, looking along −Z.
    fn camera() -> PlacedCamera {
        PlacedCamera::looking_at(Camera::default(), Vec3::ZERO, Vec3::NEG_Z)
    }

    /// A box round `at`, `size` big.
    fn cube(at: Vec3, size: Vec3) -> Mat4 {
        Mat4::from_translation(at) * Mat4::from_scale(size)
    }

    fn ahead(boxes: &[Mat4]) -> Option<f32> {
        focus(&Things { boxes: boxes.to_vec(), ..Things::default() }, &camera(), 1.5)
    }

    #[test]
    fn what_is_looked_at_then_what_is_nearest() {
        let (near, far) = (cube(Vec3::new(1.5, 0.0, -5.0), Vec3::ONE), cube(Vec3::NEG_Z * 20.0, Vec3::splat(2.0)));
        let behind = cube(Vec3::Z * 3.0, Vec3::ONE);
        let is = |found: Option<f32>, at: f32| assert!(found.is_some_and(|d| (d - at).abs() < 1e-3), "{found:?}, not {at}");
        // In the middle, though another is nearer: its own middle.
        is(ahead(&[near, far, behind]), 20.0);
        // Nothing in the middle: the nearest in the picture, level with its middle.
        is(ahead(&[near, behind]), 5.0);
        // Two in a row: the first.
        is(ahead(&[far, cube(Vec3::NEG_Z * 8.0, Vec3::ONE)]), 8.0);
        // What's only behind, or all round it: nothing.
        assert_eq!(ahead(&[behind, cube(Vec3::ZERO, Vec3::splat(100.0))]), None);
        // A floor going on for far: about as far ahead as it's below.
        let found = ahead(&[cube(Vec3::new(0.0, -2.0, -50.0), Vec3::new(200.0, 0.01, 200.0))]).unwrap();
        assert!((1.9..=4.1).contains(&found), "{found}");
        // A scale of 0: left out.
        assert_eq!(ahead(&[cube(Vec3::NEG_Z, Vec3::new(1.0, 0.0, 1.0))]), None);
    }

    #[test]
    fn ground_is_where_it_is_looked_at_or_below() {
        // 100 across, flat at 0, the camera 3 over it.
        let ground = || HeightField::new(Heights::new(2, 2, &[0; 4]).unwrap(), Vec3::new(100.0, 10.0, 100.0)).unwrap();
        let below = Placement::new(Mat4::from_translation(Vec3::NEG_Y * 3.0)).unwrap();
        let things = Things { grounds: vec![(ground(), below)], ..Things::default() };
        let down = PlacedCamera::looking_at(Camera::default(), Vec3::ZERO, Vec3::new(0.0, -3.0, -4.0));
        assert!((focus(&things, &down, 1.5).unwrap() - 5.0).abs() < 1e-3);
        assert!((focus(&things, &camera(), 1.5).unwrap() - 3.0).abs() < 1e-3, "level: the ground below");
        // Something to see over it: that.
        let things = Things { boxes: vec![cube(Vec3::new(1.5, 0.0, -5.0), Vec3::ONE)], ..things };
        assert!((focus(&things, &camera(), 1.5).unwrap() - 5.0).abs() < 1e-3);
    }
}
