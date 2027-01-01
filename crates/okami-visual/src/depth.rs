//! Asking how far away what's drawn at a pixel is: a [`DepthRequest`],
//! answered by a [`DepthRead`] (docs/design/render-passes.md §4).
//!
//! A request of its own, not something more a pick says: what it's about
//! (today everything drawn) is its own to say, whoever draws it. Today
//! [`IdPass`](crate::IdPass) does, whose depth buffer holds what its picks
//! see. One about a part of the scene (only large things, say) would be drawn
//! by itself into a depth buffer of its own, and answered by what's here.

use okami_block::Tag;
use okami_ecs::Entity;

use crate::{
    frame::FrustumInfo,
    glam::{Mat4, Vec2, Vec3},
};

/// The tag of [`Picks`](crate::Picks)' inbox for these: an asker's outbox
/// requests it.
pub const DEPTH: Tag<DepthRequest> = Tag::named("okami_visual::render::depth");
/// The tag of the answers: an asker's inbox requests it.
pub const DEPTH_READ: Tag<DepthRead> = Tag::named("okami_visual::render::depth_read");

/// "Where's the surface drawn at (`x`, `y`)?": a pixel of the target (from
/// its top left), and how far around it to look, as a
/// [`PickRequest`](crate::PickRequest)'s. It costs a copy of the whole depth
/// buffer, waited for (the GPU copies no part of one): for a click or a
/// key, not every frame.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct DepthRequest {
    pub x: u32,
    pub y: u32,
    pub radius: u32,
    /// The view's target (`None`: the main one's, else the first).
    pub target: Option<String>,
    /// The asker's own, to know the answer by: answers go to everyone who
    /// listens for them.
    pub id: u64,
}

impl DepthRequest {
    /// At (`x`, `y`) of the main target's picture, `radius` pixels round.
    pub fn at(x: u32, y: u32, radius: u32) -> Self {
        Self { x, y, radius, ..Self::default() }
    }

    /// In the picture of the view whose target is `target`.
    pub fn in_target(self, target: impl Into<String>) -> Self {
        Self { target: Some(target.into()), ..self }
    }

    /// Known by `id`.
    pub fn with_id(self, id: u64) -> Self {
        Self { id, ..self }
    }
}

/// The answer to a [`DepthRequest`].
#[derive(Clone, Debug)]
pub struct DepthRead {
    pub request: DepthRequest,
    /// What's drawn nearest the pixel within the square (on the picture, as
    /// a pick's), if anything.
    pub surface: Option<Surface>,
}

/// A point of a surface, seen through a pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    /// What's drawn there.
    pub entity: Entity,
    /// Where, in the world.
    pub point: Vec3,
    /// How far ahead of the camera: along where it looks, not along the
    /// ray through the pixel.
    pub distance: f32,
}

/// Where in the world, and how far ahead, the middle of `pixel` of a picture
/// of `size` is at `depth` (wgpu's, 0 to 1), seen in `frustum`.
pub(crate) fn unproject(frustum: &FrustumInfo, pixel: (u32, u32), size: (u32, u32), depth: f32) -> Option<(Vec3, f32)> {
    unproject_by(frustum.to_view, frustum.projection, pixel, size, depth)
}

fn unproject_by(to_view: Mat4, projection: Mat4, (x, y): (u32, u32), (width, height): (u32, u32), depth: f32) -> Option<(Vec3, f32)> {
    let at = (Vec2::new(x as f32, y as f32) + 0.5) / Vec2::new(width as f32, height as f32);
    let ndc = Vec2::new(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0);
    // In the view's own space first: the lens alone is inverted, whose
    // numbers stay small wherever in the world the camera is.
    let seen = projection.inverse().project_point3(ndc.extend(depth));
    let point = to_view.inverse().transform_point3(seen);
    (seen.is_finite() && point.is_finite()).then_some((point, -seen.z))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Camera, PlacedCamera, Projection};

    #[test]
    fn a_depth_goes_back_to_where_it_came_from() {
        let size = (640, 360);
        let (eye, target) = (Vec3::new(40.0, 12.0, -7.0), Vec3::new(35.0, 2.0, 10.0));
        for projection in [Projection::Perspective, Projection::Orthographic] {
            let camera = PlacedCamera::looking_at(Camera { projection, ..Camera::default() }, eye, target);
            let (to_view, lens) = (camera.view(), camera.view_proj(640.0 / 360.0) * camera.view().inverse());
            for ahead in [1.0f32, 20.0] {
                // What's straight ahead is drawn in the middle.
                let point = eye + camera.forward() * ahead;
                let depth = (lens * to_view).project_point3(point).z;
                let (found, distance) = unproject_by(to_view, lens, (320, 180), size, depth).unwrap();
                assert!(found.distance(point) < 0.05 * ahead.max(1.0), "{projection:?} {ahead}: {found}, not {point}");
                assert!((distance - ahead).abs() < 0.01 * ahead, "{projection:?}: {distance}, not {ahead}");
            }
        }
    }
}
