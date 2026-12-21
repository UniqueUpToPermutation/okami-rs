use glam::{Mat3, Mat4, Quat, Vec3, camera};
use okami_asset::Transform;

/// A perspective camera: a component of the scene. The renderer looks
/// through the first entity's that has one (none: [`PlacedCamera`]'s
/// default).
///
/// It's the lens only. Where it is and which way it looks is its entity's
/// [`WorldTransform`](okami_ecs::WorldTransform), as for anything else in
/// the scene: it looks along its -Z axis, +Y up
/// ([`Transform::looking_at`] aims one), and follows its parent.
///
/// In a scene file: `[entity.Camera]` with any of `fov_y` (radians),
/// `near`, `far`, `exposure`, `tonemap`, `gamma`; the rest as the default.
///
/// The scene is drawn in HDR (light may go past 1.0); `exposure` scales it
/// (in stops: +1 doubles it) and `tonemap` brings it into what the screen
/// shows (the `Tonemap` block, after the colour pass).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Camera {
    /// Vertical field of view, in radians.
    pub fov_y: f32,
    pub near: f32,
    pub far: f32,
    /// Brightness before tone mapping, in stops: the picture times
    /// 2^exposure. 0 leaves it as drawn.
    pub exposure: f32,
    /// How HDR light becomes the screen's 0..1.
    pub tonemap: Tonemap,
    /// After tone mapping, the picture to the power 1 / gamma: above 1
    /// brightens the midtones, below 1 darkens them; black and white stay.
    /// 1 leaves it as tone mapped (the screen's own sRGB encoding is
    /// always applied as well).
    pub gamma: f32,
}

/// How the [`Camera`] turns the scene's HDR light into what the screen can
/// show (0..1 per channel). In a scene file: `tonemap = "aces"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tonemap {
    /// Clipped at 1: what's brighter turns flat white (as before HDR).
    #[default]
    None,
    /// `x / (1 + x)`: never clips, but greys bright colours and flattens
    /// contrast.
    Reinhard,
    /// The ACES filmic curve (Narkowicz's fit): contrasty, saturated, bright
    /// colours bleach toward white.
    Aces,
    /// AgX (Blender's default): gentle, keeps bright colours' hue as they
    /// go to white.
    Agx,
    /// John Hable's filmic curve from Uncharted 2: a toe that deepens the
    /// darks and a long shoulder, white at 11.2 (after its built-in
    /// doubling: 5.6 as drawn). `tonemap = "uncharted2"`.
    Uncharted2,
}

impl Tonemap {
    /// The number the tone mapping shader switches on.
    pub(crate) fn index(self) -> u32 {
        self as u32
    }
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            fov_y: 60f32.to_radians(),
            near: 0.1,
            far: 100.0,
            exposure: 0.0,
            tonemap: Tonemap::None,
            gamma: 1.0,
        }
    }
}

impl Camera {
    /// View space -> clip space. wgpu's clip space matches the DirectX
    /// convention (depth 0..1, Y up), hence `proj::directx`.
    pub fn projection(&self, aspect: f32) -> Mat4 {
        camera::rh::proj::directx::perspective(self.fov_y, aspect, self.near, self.far)
    }
}

impl okami_ecs::Component for Camera {}

/// A [`Camera`] where it is: what's needed to look through it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedCamera {
    pub camera: Camera,
    pub eye: Vec3,
    /// It looks along this times -Z, with this times +Y up.
    pub rotation: Quat,
}

impl PlacedCamera {
    /// `camera` on an entity whose world transform is `world` (an entity
    /// without one: the identity). Only where it is and how it's turned
    /// count: a scaled parent doesn't stretch the picture.
    pub fn new(camera: Camera, world: Mat4) -> Self {
        let [_, y, z] = [world.x_axis, world.y_axis, world.z_axis].map(|axis| axis.truncate());
        // Square again, whatever the scales did to it.
        let back = z.try_normalize().unwrap_or(Vec3::Z);
        let right = y.cross(back).try_normalize().unwrap_or_else(|| back.any_orthonormal_vector());
        let rotation = Quat::from_mat3(&Mat3::from_cols(right, back.cross(right), back));
        Self { camera, eye: world.w_axis.truncate(), rotation }
    }

    /// `camera` at `eye`, looking at `target` ([`Transform::looking_at`]).
    pub fn looking_at(camera: Camera, eye: Vec3, target: Vec3) -> Self {
        Self { camera, eye, rotation: Transform::looking_at(eye, target).rotation }
    }

    /// What its entity's `Transform` would be (with no parent).
    pub fn transform(&self) -> Transform {
        Transform { translation: self.eye, rotation: self.rotation, scale: Vec3::ONE }
    }

    /// Which way it looks, of length 1.
    pub fn forward(&self) -> Vec3 {
        self.rotation * Vec3::NEG_Z
    }

    /// World space -> view space (right-handed, looking down -Z): the
    /// inverse of where it is.
    pub fn view(&self) -> Mat4 {
        self.transform().to_matrix().inverse()
    }

    /// Projection * view.
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        self.camera.projection(aspect) * self.view()
    }
}

/// What's looked through when a scene has no camera: the default one, a
/// little above the origin, looking at it.
impl Default for PlacedCamera {
    fn default() -> Self {
        Self::looking_at(Camera::default(), Vec3::new(0.0, 2.0, 6.0), Vec3::ZERO)
    }
}

/// The [`Camera`] to look through, of several: on the same entity. The
/// renderer draws through the first camera with one, else the first camera
/// ([`CameraQuery`](crate::CameraQuery), [`looked_through`]). The scene
/// editor puts it on its own camera (or on the scene's, looking through
/// it), so the scene's cameras can stay in the world as they are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ViewCamera;

impl okami_ecs::Component for ViewCamera {}

/// The camera to look through, placed: the first with a [`ViewCamera`],
/// else the first (`None`: no camera).
pub fn looked_through(cameras: &crate::CameraQuery) -> Option<PlacedCamera> {
    let view = cameras.view();
    let mut first = None;
    for (_, (camera, world, chosen)) in view.iter() {
        let placed = PlacedCamera::new(*camera, world.map_or(glam::Mat4::IDENTITY, |w| w.matrix()));
        if chosen.is_some() {
            return Some(placed);
        }
        first = first.or(Some(placed));
    }
    first
}

/// Where the camera's passes are culled from, instead of the scene's
/// [`Camera`]: the picture is still drawn through the `Camera`, but only
/// what this one sees is drawn in it (docs/design/visibility.md). A way to
/// look at culling from outside: its frustum is drawn as debug drawing
/// ([`ShowBounds`](crate::ShowBounds)). Only where its entity is and its
/// lens count (`fov_y`, `near`, `far`; the target's aspect).
///
/// Shadow cascades are fitted and culled as before, by the `Camera`: the
/// shadows stay right where the picture is drawn.
///
/// In a scene file: `[entity.CullCamera]` with `Camera`'s fields.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(transparent)]
pub struct CullCamera(pub Camera);

impl okami_ecs::Component for CullCamera {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The view is the inverse of where the entity is, and the same as
    /// looking from there at a point ahead.
    #[test]
    fn the_view_is_the_inverse_of_the_world_transform() {
        let (eye, target) = (Vec3::new(3.4, 3.6, 4.6), Vec3::new(0.1, 0.5, -0.2));
        let world = Transform::looking_at(eye, target).to_matrix();
        let placed = PlacedCamera::new(Camera::default(), world);
        assert!(placed.view().abs_diff_eq(world.inverse(), 1e-5));
        assert!(placed.view().abs_diff_eq(camera::rh::view::look_at_mat4(eye, target, Vec3::Y), 1e-5));
        assert!(placed.forward().abs_diff_eq((target - eye).normalize(), 1e-6));
    }

    /// The camera with a `ViewCamera` is looked through, wherever it is
    /// among the cameras; without one, the first.
    #[test]
    fn the_chosen_camera_is_looked_through() {
        let ecs = okami_ecs::Ecs::new();
        let at = |x: f32| okami_ecs::WorldTransform(Mat4::from_translation(Vec3::X * x));
        let (a, b) = {
            let mut world = ecs.world_mut();
            let (a, b) = (world.spawn(), world.spawn());
            for (e, x) in [(a, 1.0), (b, 2.0)] {
                world.insert(e, Camera::default());
                world.insert(e, at(x));
            }
            (a, b)
        };
        let eye = || {
            let mut cameras = crate::CameraQuery::default();
            cameras.refresh_from(&ecs);
            looked_through(&cameras).map(|c| c.eye.x)
        };
        assert_eq!(eye(), Some(1.0), "the first");
        ecs.world_mut().insert(b, ViewCamera);
        assert_eq!(eye(), Some(2.0), "the chosen one");
        ecs.world_mut().despawn(a);
        ecs.world_mut().despawn(b);
        assert_eq!(eye(), None);
    }

    /// Scales (a parent's) move it, but don't stretch what it sees; a
    /// transform squashed flat still gives a view.
    #[test]
    fn a_scale_doesnt_stretch_the_view() {
        let turned = Transform::looking_at(Vec3::new(1.0, 2.0, 3.0), Vec3::ZERO);
        let placed = |scale: Vec3| PlacedCamera::new(Camera::default(), turned.with_scale(scale).to_matrix());
        assert!(placed(Vec3::new(2.0, 0.5, 3.0)).view().abs_diff_eq(placed(Vec3::ONE).view(), 1e-5));
        assert!(placed(Vec3::ZERO).view().is_finite());
    }
}
