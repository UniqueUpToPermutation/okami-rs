//! Which **level of detail** of a mesh each view draws (docs/design/lod.md
//! §4): the coarsest whose error, on the screen, is less than a pixel.

use glam::{Mat4, Vec3};
use okami_asset::mesh::{MAX_LEVELS, MeshLevel};
use okami_ecs::{Entity, World};
use okami_geometry::Aabb;

use crate::{Fade, MAX_FRUSTUMS, MeshBackend, VisibleRange, frame::FrameInfo};

/// What VS Code's *Mesh levels* visualizer draws each mesh in, by its level: an eighth of a turn of hue each, from green.
pub(crate) const LEVEL_TINTS: [glam::Vec4; okami_asset::mesh::MAX_LEVELS] = [
    glam::Vec4::new(0.2, 1.0, 0.3, 1.0),
    glam::Vec4::new(0.7, 1.0, 0.15, 1.0),
    glam::Vec4::new(1.0, 0.85, 0.1, 1.0),
    glam::Vec4::new(1.0, 0.5, 0.1, 1.0),
    glam::Vec4::new(1.0, 0.15, 0.1, 1.0),
    glam::Vec4::new(1.0, 0.1, 0.5, 1.0),
    glam::Vec4::new(0.75, 0.15, 1.0, 1.0),
    glam::Vec4::new(0.4, 0.3, 1.0, 1.0),
];

/// And a card standing in for something nearer (a sprite with a [`VisibleRange`](crate::VisibleRange)
/// of its own, starting somewhere): cyan.
pub(crate) const CARD_TINT: glam::Vec4 = glam::Vec4::new(0.1, 0.85, 1.0, 1.0);

/// How every mesh is drawn: `[meshes]` in the project's
/// `config/render.toml`, or a profile's.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct MeshSettings {
    /// How fine far meshes are: at 1, a simpler version is drawn once it's
    /// about a pixel off; at 2, half a pixel; at 0.5, two. 0 or less: always
    /// the mesh as it is. Things' [`VisibleRange`]s go by it too.
    pub detail: f32,
    /// What's smaller than this on the screen, in pixels, isn't drawn, nor
    /// its shadow. 0: everything is.
    pub smallest: f32,
}

impl MeshSettings {
    /// As if there were no levels: every mesh as it is, whatever its size.
    pub const EVERYTHING: Self = Self { detail: 0.0, smallest: 0.0 };
}

impl Default for MeshSettings {
    fn default() -> Self {
        Self { detail: 1.0, smallest: 1.0 }
    }
}

/// A camera, as far as how big things look through it goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Lens {
    eye: Vec3,
    /// How many pixels long something 1 long looks, 1 away (from an
    /// orthographic camera: however far).
    pixels: f32,
    /// How many times as big as through a lens of 60° things look.
    zoom: f32,
    flat: bool,
}

/// How many times as long as in its own space something placed by `world` is, at most.
pub(crate) fn scale_of(world: Mat4) -> f32 {
    [world.x_axis, world.y_axis, world.z_axis].map(|a| a.truncate().length()).into_iter().fold(0.0, f32::max)
}

impl Lens {
    pub(crate) fn new(to_view: Mat4, projection: Mat4, height: u32) -> Self {
        Self {
            eye: to_view.inverse().w_axis.truncate(),
            pixels: projection.y_axis.y.abs() * height as f32 / 2.0,
            // (A projection's is the cotangent of half its angle; 60°'s is √3.)
            zoom: projection.y_axis.y.abs() / 3f32.sqrt(),
            // (A perspective's last row is 0 0 -1 0.)
            flat: projection.w_axis.w != 0.0,
        }
    }

    /// How many pixels long something 1 long looks at the nearest point of
    /// `near`. Infinitely many if the eye is in it.
    pub(crate) fn pixels_at(&self, near: &Aabb) -> f32 {
        if self.flat { self.pixels } else { self.pixels / self.eye.distance(self.eye.clamp(near.min, near.max)) }
    }

    /// From how far away a lens of 60° sees things at `point` as big as this one does.
    pub(crate) fn distance_to(&self, point: Vec3) -> f32 {
        (if self.flat { 1.0 } else { self.eye.distance(point) }) / self.zoom
    }
}

/// The coarsest of `levels` that's less than a pixel off where something 1 long
/// in the mesh looks `pixels` long, `detail` times finer.
fn level(levels: &[MeshLevel], pixels: f32, detail: f32) -> usize {
    if detail <= 0.0 {
        return 0;
    }
    // (Errors only grow. The finest's is 0, and 0 × infinity isn't a number: false.)
    levels.iter().skip(1).take_while(|l| l.error * pixels * detail < 1.0).count()
}

/// Each frustum's lens: a camera's own, for a shadow map its view's.
pub(crate) struct Lenses<'a> {
    frame: &'a FrameInfo,
    of: Vec<Lens>,
}

impl<'a> Lenses<'a> {
    pub(crate) fn new(frame: &'a FrameInfo) -> Self {
        let of = frame.frustums.iter().map(|f| Lens::new(f.to_view, f.projection, frame.views[f.view].height)).collect();
        Self { frame, of }
    }

    /// The camera something seen by the frustums `seen` is judged by in
    /// frustum `f`. A shadow is cast by what's in the picture, so as fine:
    /// a surface other than the one drawn would shade it in specks.
    fn camera(&self, f: usize, seen: u64) -> usize {
        let info = &self.frame.frustums[f];
        if info.cascade.is_none() { f } else { self.frame.seen_from(info.view, seen) }
    }

    /// Which level each of the frustums `seen` draws of `mesh`, placed by
    /// `world`: `each(level, frustums)` for every different one.
    pub(crate) fn choose(&self, mesh: &MeshBackend, world: Mat4, seen: u64, mut each: impl FnMut(u8, u64)) {
        if mesh.levels.len() < 2 {
            return each(0, seen);
        }
        let near = crate::mesh_bounds(mesh.bounds, world, mesh.skinned);
        let scale = scale_of(world);
        let mut by_level = [0u64; MAX_LEVELS];
        for f in bits(seen) {
            let camera = self.camera(f, seen);
            let detail = self.frame.views[self.frame.frustums[f].view].meshes.detail;
            let level = level(&mesh.levels, self.of[camera].pixels_at(&near) * scale, detail);
            by_level[level.min(MAX_LEVELS - 1)] |= 1 << f;
        }
        by_level.into_iter().enumerate().filter(|&(_, frustums)| frustums != 0).for_each(|(level, frustums)| each(level as u8, frustums));
    }

    /// How much each of the frustums `seen` sees of `entity`, by its
    /// [`VisibleRange`] and those above it: `each(frustum, how much)`, `None` nothing.
    /// Not called at all without any range.
    pub(crate) fn in_range(&self, world: &World, entity: Entity, seen: u64, mut each: impl FnMut(usize, Option<Fade>)) {
        // (Nearly nothing has one: then no frustum is looked at.)
        if world.all_marked_by::<VisibleRange>(entity).next().is_none() {
            return;
        }
        for f in bits(seen) {
            let detail = self.frame.views[self.frame.frustums[f].view].meshes.detail;
            let lens = &self.of[self.camera(f, seen)];
            let fade = world.all_marked_by::<VisibleRange>(entity).try_fold(Fade::WHOLE, |least, ranged| {
                let Some(range) = world.get::<VisibleRange>(ranged) else { return Some(least) };
                let (at, scale) = VisibleRange::measured_from(world, ranged);
                let away = if detail <= 0.0 { 0.0 } else { lens.distance_to(at) / (scale * detail) };
                Some(least.least(range.seen_from(away)?))
            });
            each(f, fade);
        }
    }

    /// Those of `seen` in which something in `bounds` is big enough to be drawn.
    pub(crate) fn big_enough(&self, bounds: &Aabb, seen: u64) -> u64 {
        bits(seen)
            .filter(|&f| {
                let smallest = self.frame.views[self.frame.frustums[f].view].meshes.smallest;
                smallest <= 0.0 || self.of[self.camera(f, seen)].pixels_at(bounds) * bounds.size().length() >= smallest
            })
            .fold(0, |mask, f| mask | 1 << f)
    }
}

/// The places of `mask`'s bits, lowest first.
pub(crate) fn bits(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let next = mask.trailing_zeros() as usize;
        mask &= mask.wrapping_sub(1);
        (next < MAX_FRUSTUMS).then_some(next)
    })
}

#[cfg(test)]
mod tests {
    use glam::camera;

    use super::*;

    fn levels() -> Vec<MeshLevel> {
        [0.0, 0.01, 0.04, 0.2].map(|error| MeshLevel { indices: 0..3, error }).into()
    }

    fn cube(z: f32) -> Aabb {
        Aabb::new(Vec3::new(-0.5, -0.5, z - 0.5), Vec3::new(0.5, 0.5, z + 0.5))
    }

    /// At the origin, looking down -Z; 90 degrees, so 1 long 1 away is half the height.
    fn lens() -> Lens {
        Lens::new(Mat4::IDENTITY, camera::rh::proj::directx::perspective(std::f32::consts::FRAC_PI_2, 1.0, 0.1, 1000.0), 1000)
    }

    #[test]
    fn further_away_is_coarser() {
        let chosen = |away: f32, detail: f32| level(&levels(), lens().pixels_at(&cube(-away - 0.5)), detail);
        // 500 pixels 1 away: an error of 0.01 is 5 there, under 1 past 5 away.
        assert_eq!([0.0, 1.0, 4.9, 5.1, 19.0, 21.0, 99.0, 101.0].map(|d| chosen(d, 1.0)), [0, 0, 0, 1, 1, 2, 2, 3]);
        assert_eq!(chosen(6.0, 2.0), 0);
        assert_eq!(chosen(11.0, 2.0), 1);
        assert_eq!(chosen(11.0, 0.5), 2);
        assert_eq!(chosen(1e6, 0.0), 0, "detail 0: as it is");
    }

    #[test]
    fn inside_its_box_it_is_as_it_is() {
        assert_eq!(level(&levels(), lens().pixels_at(&cube(0.0)), 1.0), 0);
    }

    #[test]
    fn a_flat_camera_goes_by_its_height_alone() {
        let flat = |height: f32| Lens::new(Mat4::IDENTITY, camera::rh::proj::directx::orthographic(-1.0, 1.0, -height / 2.0, height / 2.0, 0.1, 1000.0), 1000);
        assert_eq!(flat(50.0).pixels_at(&cube(-3.0)), flat(50.0).pixels_at(&cube(-300.0)));
        // 20 pixels to 1: an error of 0.04 is 0.8 of one.
        assert_eq!(level(&levels(), flat(50.0).pixels_at(&cube(-3.0)), 1.0), 2);
    }

    /// A range is in metres through a lens of 60°: twice the zoom is half as far.
    #[test]
    fn distances_go_by_the_lens() {
        let lens = |fov: f32| Lens::new(Mat4::IDENTITY, camera::rh::proj::directx::perspective(fov, 1.0, 0.1, 1000.0), 1000);
        let away = |lens: Lens| lens.distance_to(Vec3::new(0.0, 3.0, -4.0));
        assert!((away(lens(60f32.to_radians())) - 5.0).abs() < 1e-4);
        let narrow = 2.0 * (30f32.to_radians().tan() / 2.0).atan();
        assert!((away(lens(narrow)) - 2.5).abs() < 1e-4);
        // 10 high: as a lens of 60° sees from 5 / tan(30°).
        let flat = Lens::new(Mat4::IDENTITY, camera::rh::proj::directx::orthographic(-5.0, 5.0, -5.0, 5.0, 0.1, 1000.0), 1000);
        assert!((away(flat) - 5.0 * 3f32.sqrt()).abs() < 1e-4);
    }

    #[test]
    fn a_masks_bits() {
        assert_eq!(bits(0).count(), 0);
        assert_eq!(bits(1 | 1 << 5 | 1 << 63).collect::<Vec<_>>(), [0, 5, 63]);
    }
}
