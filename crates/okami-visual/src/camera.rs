use glam::{Mat3, Mat4, Quat, Vec2, Vec3, camera};
use okami_asset::Transform;

/// A camera, perspective or orthographic: a component of the scene. The renderer looks
/// through the first entity's that has one (none: [`PlacedCamera`]'s
/// default).
///
/// It's the lens only. Where it is and which way it looks is its entity's
/// [`WorldTransform`](okami_ecs::WorldTransform), as for anything else in
/// the scene: it looks along its -Z axis, +Y up
/// ([`Transform::looking_at`] aims one), and follows its parent.
///
/// In a scene file: `[entity.Camera]` with any of `fov_y` (radians),
/// `near`, `far`, `exposure`, `tonemap`, `gamma`, `projection`
/// (`"perspective"` or `"orthographic"`), `height` (an orthographic
/// camera's view, in world units top to bottom) and `width` (at least this
/// much of it across); the rest as the default.
///
/// The scene is drawn in HDR (light may go past 1.0); `exposure` scales it
/// (in stops: +1 doubles it) and `tonemap` brings it into what the screen
/// shows (the `Tonemap` block, after the colour pass).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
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
    /// Perspective (things shrink with distance; `fov_y`) or orthographic
    /// (they don't: 2D scenes; `height`).
    pub projection: Projection,
    /// An orthographic camera's view, in world units from its bottom to
    /// its top (its width: by the target's aspect).
    pub height: f32,
    /// At least this many world units across an orthographic camera's view:
    /// on a target too narrow for it, `height` grows until they fit (a menu
    /// in a phone's upright window). 0: as `height` gives.
    pub width: f32,
}

/// How a [`Camera`] projects the scene. In a scene file:
/// `projection = "orthographic"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Projection {
    /// Things shrink with distance, over the field of view `fov_y`.
    #[default]
    Perspective,
    /// Things keep their size whatever their distance: the view is
    /// `height` world units tall. 2D scenes (docs/design/2d.md).
    Orthographic,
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
            projection: Projection::Perspective,
            height: 10.0,
            width: 0.0,
        }
    }
}

impl Camera {
    /// View space -> clip space. wgpu's clip space matches the DirectX
    /// convention (depth 0..1, Y up), hence `proj::directx`.
    pub fn projection(&self, aspect: f32) -> Mat4 {
        match self.projection {
            Projection::Perspective => camera::rh::proj::directx::perspective(self.fov_y, aspect, self.near, self.far),
            Projection::Orthographic => {
                let half = self.half_height_at(0.0, aspect).max(f32::EPSILON * 0.5);
                let wide = half * aspect;
                camera::rh::proj::directx::orthographic(-wide, wide, -half, half, self.near, self.far)
            }
        }
    }

    /// Half the view's height, in world units, at `depth` in front of the
    /// camera, on a target of this `aspect` (width over height): what everything sizing things on screen asks (shadow
    /// cascades, the editor's gizmo and pan). An orthographic camera's is
    /// the same at every depth.
    pub fn half_height_at(&self, depth: f32, aspect: f32) -> f32 {
        match self.projection {
            Projection::Perspective => depth * (self.fov_y * 0.5).tan(),
            Projection::Orthographic => self.height.max(self.width / aspect.max(f32::EPSILON)) * 0.5,
        }
    }

    /// World units per pixel at `depth`, on a target of `size` pixels.
    pub fn world_per_pixel(&self, depth: f32, size: Vec2) -> f32 {
        let size = size.max(Vec2::ONE);
        2.0 * self.half_height_at(depth, size.x / size.y) / size.y
    }
}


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

/// The name of the render workstream's own target (the window, or the
/// image it was given): a [`View`]'s default.
pub const MAIN_TARGET: &str = "main";

/// A camera that's drawn: the renderer draws every active view each frame,
/// each into its own target (docs/design/scene-forest.md). Active unless
/// the scene it shows is [`Disabled`](okami_ecs::Disabled). One view per
/// target: of several, the first (by entity) is drawn.
///
/// A world with no `View` draws through its first camera into
/// [`MAIN_TARGET`] (a scene file's camera, a world built by hand).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct View {
    /// Where it's drawn: [`MAIN_TARGET`], or a target registered with the
    /// renderer by name ([`Target::with_named`](crate::Target::with_named));
    /// a view of a target the renderer doesn't have isn't drawn.
    pub target: String,
    /// The scene a camera outside it shows, by its root (the scene editor's
    /// camera: the edited scene). `None`: the camera's own scene if it has
    /// a parent, else the whole world (every entity at the top: a world
    /// built by hand).
    pub shows: Option<okami_ecs::Entity>,
    /// Meshes drawn as their triangles' edges, seen through, all in one
    /// colour on a dark background: no sky, tone mapping or effects. The rest
    /// (sprites, text, particles, debug drawing) as always. Where the GPU
    /// can't ([`Gpu::draws_wireframes`](crate::Gpu::draws_wireframes)): drawn
    /// as any other view.
    pub wireframe: bool,
}

impl Default for View {
    fn default() -> Self {
        Self { target: MAIN_TARGET.to_owned(), shows: None, wireframe: false }
    }
}

impl View {
    /// A view into [`MAIN_TARGET`] showing `scene`.
    pub fn showing(scene: okami_ecs::Entity) -> Self {
        Self { shows: Some(scene), ..Self::default() }
    }
}

impl okami_ecs::Component for View {
    fn map_entities(&mut self, map: &mut dyn FnMut(okami_ecs::Entity) -> okami_ecs::Entity) {
        if let Some(scene) = &mut self.shows {
            *scene = map(*scene);
        }
    }
}

/// On the camera a game's seen through instead of its scene's own, from now
/// until it's taken away: what a behaviour's `set_camera` chose (a
/// cutscene's). It wins over the [`View`] into [`MAIN_TARGET`] that shows its
/// scene (a player's own eyes), which is drawn through it, and changes no
/// other target. One per scene: of several, the first (by entity).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, okami_ecs::Component)]
pub struct Presented;

/// The camera to look through for [`MAIN_TARGET`], placed: the
/// [`Presented`] one of its scene, else the first with a [`View`] into it, else
/// the first with a `View`, else the first (`None`: no camera). What a block working on the main picture (the
/// editor's gizmo, clicks) looks through.
pub fn looked_through(cameras: &crate::CameraQuery) -> Option<PlacedCamera> {
    looked_through_entity(cameras).map(|(_, placed)| placed)
}

/// [`looked_through`], with the camera's entity.
pub fn looked_through_entity(cameras: &crate::CameraQuery) -> Option<(okami_ecs::Entity, PlacedCamera)> {
    let view = cameras.view();
    let scene_of = |entity| view.world().map_or(entity, |w| w.scene_of(entity));
    let mut main = None;
    let mut viewed = None;
    let mut first = None;
    let mut presented = Vec::new();
    let played = |entity| !view.world().is_some_and(|w| w.is_unplayed(entity));
    for (entity, (camera, world, chosen, chosen_now, _)) in view.iter().filter(|&(e, _)| played(e)) {
        let placed = PlacedCamera::new(*camera, world.map_or(glam::Mat4::IDENTITY, |w| w.matrix()));
        if chosen_now.is_some() {
            presented.push((entity, placed));
        }
        match chosen {
            Some(chosen) if chosen.target == MAIN_TARGET => {
                let scene = chosen.shows.unwrap_or_else(|| scene_of(entity));
                main = main.or(Some((scene, (entity, placed))));
            }
            Some(_) => viewed = viewed.or(Some((entity, placed))),
            None => first = first.or(Some((entity, placed))),
        }
    }
    let of = |scene| presented.iter().copied().find(|&(e, _)| scene_of(e) == scene);
    match main {
        Some((scene, camera)) => of(scene).or(Some(camera)),
        None => viewed.or_else(|| presented.first().copied()).or(first),
    }
}

/// A view drawn this frame ([`active_views`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveView {
    /// Its camera (`None`: the world has none; the default camera).
    pub camera: Option<okami_ecs::Entity>,
    pub placed: PlacedCamera,
    pub target: String,
    /// The scene it shows, by its root (`None`: the whole world).
    pub scene: Option<okami_ecs::Entity>,
    /// [`View::wireframe`].
    pub wireframe: bool,
}

/// The views to draw this frame: every camera with a [`View`] whose scene
/// isn't [`Disabled`](okami_ecs::Disabled), the first per target; with no
/// `View` at all, the first camera (or the default one) into
/// [`MAIN_TARGET`]. A scene with a [`Presented`] camera is seen through that
/// one there.
pub fn active_views(
    cameras: &crate::CameraQuery,
    parents: &okami_ecs::QueryView<'_, (okami_ecs::Parent,)>,
    disabled: &okami_ecs::QueryView<'_, (okami_ecs::Disabled,)>,
) -> Vec<ActiveView> {
    let cameras = cameras.view();
    let own_scene = |camera: okami_ecs::Entity| parents.get(camera).map(|_| parents.scene_of(camera));
    let off = |camera: okami_ecs::Entity, scene: Option<okami_ecs::Entity>| {
        disabled.get(scene.unwrap_or_else(|| parents.scene_of(camera))).is_some()
    };
    let placed = |camera: &Camera, world: Option<&okami_ecs::WorldTransform>| {
        PlacedCamera::new(*camera, world.map_or(glam::Mat4::IDENTITY, |w| w.matrix()))
    };
    let mut views: Vec<ActiveView> = Vec::new();
    let mut any = false;
    let played = |entity: okami_ecs::Entity| !cameras.world().is_some_and(|w| w.is_unplayed(entity));
    for (entity, (camera, world, view, ..)) in cameras.iter().filter(|&(e, _)| played(e)) {
        let Some(view) = view else { continue };
        any = true;
        let scene = view.shows.or_else(|| own_scene(entity));
        if off(entity, scene) || views.iter().any(|v| v.target == view.target) {
            continue;
        }
        views.push(ActiveView { camera: Some(entity), placed: placed(&camera, world.as_deref()), target: view.target.clone(), scene, wireframe: view.wireframe });
    }
    if !any {
        let chosen = cameras.iter().find(|&(e, (.., presented, _))| played(e) && presented.is_some());
        let first = chosen.or_else(|| cameras.iter().find(|&(e, _)| played(e)));
        let view = match first {
            Some((entity, (camera, world, ..))) => {
                let scene = own_scene(entity);
                (!off(entity, scene)).then(|| ActiveView {
                    camera: Some(entity),
                    placed: placed(&camera, world.as_deref()),
                    target: MAIN_TARGET.to_owned(),
                    scene,
                    wireframe: false,
                })
            }
            None => Some(ActiveView {
                camera: None,
                placed: PlacedCamera::default(),
                target: MAIN_TARGET.to_owned(),
                scene: None,
                wireframe: false,
            }),
        };
        views.extend(view);
    }
    if let Some(main) = views.iter_mut().find(|v| v.target == MAIN_TARGET) {
        let here = |e: okami_ecs::Entity| main.scene.is_none_or(|scene| parents.scene_of(e) == scene);
        let presented = cameras.iter().find(|&(e, (.., presented, _))| presented.is_some() && played(e) && here(e));
        if let Some((entity, (camera, world, ..))) = presented {
            (main.camera, main.placed) = (Some(entity), placed(&camera, world.as_deref()));
        }
    }
    views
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

/// Its lens's fields are its own, as a file has them.
impl okami_ecs::Component for CullCamera {
    fn has_field(name: &str) -> bool {
        Camera::has_field(name)
    }
    fn set_text(&mut self, name: &str, text: &str) -> Result<(), okami_ecs::FieldError> {
        self.0.set_text(name, text)
    }
    fn field(&self, name: &str) -> Option<okami_ecs::Value> {
        self.0.field(name)
    }
    fn set_field(&mut self, name: &str, value: okami_ecs::Value) -> Result<(), okami_ecs::FieldError> {
        self.0.set_field(name, value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Orthographic: a point's place on screen doesn't change with its
    /// depth, and the view is `height` tall; read from a scene file by name.
    #[test]
    fn an_orthographic_camera_keeps_sizes_whatever_the_depth() {
        let camera: Camera = toml::from_str("projection = \"orthographic\"\nheight = 8.0").unwrap();
        assert_eq!((camera.projection, camera.height), (Projection::Orthographic, 8.0));
        let placed = PlacedCamera::looking_at(camera, Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO);
        let view_proj = placed.view_proj(2.0);
        let near = view_proj.project_point3(Vec3::new(2.0, 4.0, 5.0));
        let far = view_proj.project_point3(Vec3::new(2.0, 4.0, -50.0));
        assert!((near.truncate() - far.truncate()).length() < 1e-5, "{near} vs {far}");
        assert!((near.y - 1.0).abs() < 1e-5, "4 up is the top of a view 8 tall: {near}");
        assert!((near.x - 0.25).abs() < 1e-5, "2 across of a view 16 wide: {near}");
        assert!(near.z < far.z && (0.0..=1.0).contains(&near.z) && (0.0..=1.0).contains(&far.z));
        assert_eq!(camera.half_height_at(1.0, 2.0), camera.half_height_at(50.0, 2.0));
        assert!((camera.world_per_pixel(3.0, Vec2::new(1600.0, 800.0)) - 0.01).abs() < 1e-6);
        let perspective = Camera::default();
        assert!(perspective.half_height_at(2.0, 2.0) > perspective.half_height_at(1.0, 2.0));
    }

    /// `width`: a narrow target sees more height, a wide one none less.
    #[test]
    fn an_orthographic_camera_keeps_its_width_in_view() {
        let camera: Camera = toml::from_str("projection = \"orthographic\"\nheight = 8.0\nwidth = 12.0").unwrap();
        assert_eq!(camera.half_height_at(0.0, 2.0), 4.0, "16 across already");
        assert_eq!(camera.half_height_at(0.0, 0.5), 12.0, "12 across, 24 tall");
        let edge = camera.projection(0.5).project_point3(Vec3::new(6.0, 12.0, -1.0));
        assert!((edge.x - 1.0).abs() < 1e-5 && (edge.y - 1.0).abs() < 1e-5, "{edge}");
    }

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

    /// The camera with a `View` is looked through, wherever it is among
    /// the cameras; without one, the first.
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
        ecs.world_mut().insert(b, View::default());
        assert_eq!(eye(), Some(2.0), "the chosen one");
        ecs.world_mut().insert(a, Presented);
        assert_eq!(eye(), Some(2.0), "another scene's (each is a root here)");
        let scene = ecs.world_mut().spawn();
        ecs.world_mut().insert(a, okami_ecs::Parent::new(scene));
        ecs.world_mut().insert(b, okami_ecs::Parent::new(scene));
        assert_eq!(eye(), Some(1.0), "the one presented in its scene");
        let (mut cameras, mut parents, mut disabled) =
            (crate::CameraQuery::default(), okami_ecs::ParentQuery::default(), okami_ecs::Query::<(okami_ecs::Disabled,)>::default());
        cameras.refresh_from(&ecs);
        parents.refresh_from(&ecs);
        disabled.refresh_from(&ecs);
        let drawn: Vec<_> = active_views(&cameras, &parents.view(), &disabled.view()).iter().map(|v| (v.camera, v.placed.eye.x)).collect();
        assert_eq!(drawn, [(Some(a), 1.0)], "and drawn through, the same view");
        ecs.world_mut().remove::<Presented>(a);
        assert_eq!(eye(), Some(2.0), "the chosen one again");
        ecs.world_mut().despawn(a);
        ecs.world_mut().despawn(b);
        assert_eq!(eye(), None);
    }

    /// Every view is drawn but those of a disabled scene, the first per
    /// target; each shows its own scene, or the one it names.
    #[test]
    fn active_views_skip_disabled_scenes() {
        use okami_ecs::{Disabled, Parent};
        let ecs = okami_ecs::Ecs::new();
        let (one, two, inside, editor, other) = {
            let mut world = ecs.world_mut();
            let [one, two, inside, editor, other] = [(); 5].map(|_| world.spawn());
            world.insert(inside, Parent::new(one));
            world.insert(inside, Camera::default());
            world.insert(inside, View::default());
            world.insert(editor, Camera::default());
            world.insert(editor, View { target: "tab".into(), shows: Some(two), ..View::default() });
            world.insert(other, Camera::default());
            world.insert(other, View::default());
            (one, two, inside, editor, other)
        };
        let active = || {
            let (mut cameras, mut parents, mut disabled) = (
                crate::CameraQuery::default(),
                okami_ecs::ParentQuery::default(),
                okami_ecs::Query::<(Disabled,)>::default(),
            );
            cameras.refresh_from(&ecs);
            parents.refresh_from(&ecs);
            disabled.refresh_from(&ecs);
            active_views(&cameras, &parents.view(), &disabled.view())
                .into_iter()
                .map(|v| (v.camera.unwrap(), v.target, v.scene))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            active(),
            [(inside, MAIN_TARGET.to_owned(), Some(one)), (editor, "tab".to_owned(), Some(two))],
            "`other` draws into main too: the first wins"
        );
        ecs.world_mut().insert(one, Disabled {});
        ecs.world_mut().insert(two, Disabled {});
        assert_eq!(active(), [(other, MAIN_TARGET.to_owned(), None)], "a camera at the top: the whole world");
        // A camera at the top showing no scene of its own is its own
        // scene's root: disabled, it draws nothing (the editor's tab
        // before its scene is placed would draw the whole world).
        ecs.world_mut().insert(other, Disabled {});
        assert_eq!(active(), [], "a disabled camera at the top");
        // One showing a scene goes by that scene's root, not its own.
        ecs.world_mut().insert(editor, Disabled {});
        ecs.world_mut().remove::<Disabled>(two);
        assert_eq!(active(), [(editor, "tab".to_owned(), Some(two))], "its shown scene's root decides");
    }

    /// Disabled in a scene, a camera is looked through all the same, unless
    /// it's a player's nobody plays.
    #[test]
    fn a_disabled_camera_is_looked_through_unless_nobody_plays_it() {
        use okami_ecs::{Disabled, Parent, PlayedBy};
        let ecs = okami_ecs::Ecs::new();
        let (player, eyes, other) = {
            let mut world = ecs.world_mut();
            let [scene, player, eyes, other] = [(); 4].map(|_| world.spawn());
            world.insert(player, Parent::new(scene));
            world.insert(player, Disabled {});
            world.insert(eyes, Parent::new(player));
            world.insert(eyes, Camera::default());
            world.insert(other, Parent::new(scene));
            world.insert(other, Camera::default());
            (player, eyes, other)
        };
        let seen = || {
            let (mut cameras, mut parents) = (crate::CameraQuery::default(), okami_ecs::ParentQuery::default());
            cameras.refresh_from(&ecs);
            parents.refresh_from(&ecs);
            let disabled = okami_ecs::Query::<(Disabled,)>::default();
            active_views(&cameras, &parents.view(), &disabled.view()).first().and_then(|v| v.camera)
        };
        assert_eq!(seen(), Some(eyes));
        ecs.world_mut().insert(player, PlayedBy { player: 2 });
        assert_eq!(seen(), Some(other));
        ecs.world_mut().remove::<Disabled>(player);
        assert_eq!(seen(), Some(eyes), "somebody joined");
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
