//! [`Light`]: a light in the scene (docs/design/materials.md §6), and how
//! the frame hands lights to shaders.
//!
//! A light takes where it is from its entity's
//! [`WorldTransform`](okami_ecs::WorldTransform): a point light shines from
//! its position, a directional one along its `-Z` axis (the way a camera
//! looks), from everywhere. Without a transform: from the origin, along
//! `-Z`.
//!
//! Shaders read them through the contract in
//! [`GLOBALS_WGSL`](crate::GLOBALS_WGSL): `okami_light_count()` and
//! `okami_light(i)`, an `OkamiLight`. The first [`MAX_LIGHTS`] are passed,
//! directional ones first; the rest are left out.

use bytemuck::Zeroable as _;
use glam::{Mat4, Vec3};

/// The most lights a frame passes to shaders.
pub const MAX_LIGHTS: usize = 16;

/// A light: a component of the scene.
///
/// In a scene file: `[entity.Light]` with `kind` (`"directional"` or
/// `"point"`) and any of `color` (linear RGB), `intensity`, `range` (a
/// point light's reach, in world units), `shadows`.
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(default, deny_unknown_fields)]
pub struct Light {
    pub kind: LightKind,
    pub color: Vec3,
    pub intensity: f32,
    /// How far a point light reaches: it fades to nothing there.
    pub range: f32,
    /// Casts shadows (the shadow pass, design/render-passes.md). Only the
    /// first directional light with it on does, for now; how far they
    /// reach and how sharp they are is the project's
    /// ([`ShadowSettings`](crate::ShadowSettings)).
    pub shadows: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LightKind {
    /// From everywhere, along the entity's `-Z` (the sun).
    #[default]
    Directional,
    /// From the entity's position, every way, fading out by `range`.
    Point,
}

impl Default for Light {
    fn default() -> Self {
        Self { kind: LightKind::Directional, color: Vec3::ONE, intensity: 1.0, range: 10.0, shadows: false }
    }
}

impl Light {
    pub fn directional(color: Vec3, intensity: f32) -> Self {
        Self { kind: LightKind::Directional, color, intensity, ..Self::default() }
    }

    pub fn point(color: Vec3, intensity: f32, range: f32) -> Self {
        Self { kind: LightKind::Point, color, intensity, range, ..Self::default() }
    }

    /// This light, casting shadows.
    pub fn with_shadows(mut self) -> Self {
        self.shadows = true;
        self
    }

    /// This light at `world` (its entity's world transform), as shaders get it.
    pub(crate) fn gpu(&self, world: Mat4) -> GpuLight {
        let direction = Self::direction(world);
        GpuLight {
            position: world.w_axis.truncate().to_array(),
            kind: match self.kind {
                LightKind::Directional => 0,
                LightKind::Point => 1,
            },
            color: self.color.to_array(),
            intensity: self.intensity,
            direction: direction.to_array(),
            range: self.range,
            shadow: 0,
            _pad: [0; 3],
        }
    }

    /// Where a directional light shines, at `world`.
    pub(crate) fn direction(world: Mat4) -> Vec3 {
        (-world.z_axis.truncate()).normalize_or(Vec3::NEG_Z)
    }
}


/// The scene's ambient light (docs/design/ambient.md): from every direction
/// alike, casting no shadows. The scene's first is used; without one, there
/// is none. The shading functions diffuse it, and `cook_torrance` reflects
/// its share through the environment BRDF table.
///
/// In a scene file: `[entity.Ambient]` with any of `color` (linear RGB) and
/// `intensity`. An intensity of 1 lights a white diffuse surface as
/// brightly as a directional light of intensity 1 meeting it head-on.
///
/// Corners, creases and what's under things are darker (docs/design/ssao.md):
/// what's within `occlusion_radius`, in world units, is in the light's way.
/// All of a lit surface's light, the lights' too. On unless a scene turns it
/// off (a radius of 0), or the project does (`[occlusion] quality = "off"`).
#[derive(Debug, Clone, Copy, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(default, deny_unknown_fields)]
pub struct Ambient {
    pub color: Vec3,
    pub intensity: f32,
    /// How near things keep the light from each other, in world units: about
    /// as far as a dark corner should reach (1.5 unless it's set). 0: they don't.
    pub occlusion_radius: f32,
    /// How dark that makes them: 1 as it would be, 2 darker still, 0 not at all
    /// (1.5 unless it's set).
    pub occlusion_strength: f32,
}

impl Default for Ambient {
    /// A faint white: enough that what no light reaches isn't black. Its
    /// occlusion fits a room or a street, in metres.
    fn default() -> Self {
        Self { color: Vec3::ONE, intensity: 0.2, occlusion_radius: 1.5, occlusion_strength: 1.5 }
    }
}

impl Ambient {
    pub fn new(color: Vec3, intensity: f32) -> Self {
        Self { color, intensity, ..Self::default() }
    }

    /// Kept from corners by what's within `radius`; 0: not at all.
    pub fn with_occlusion(self, radius: f32) -> Self {
        Self { occlusion_radius: radius, ..self }
    }

    /// The occlusion it asks for, if any, worked out at `quality`.
    pub(crate) fn occlusion(&self, quality: crate::OcclusionQuality) -> Option<crate::occlusion::Wanted> {
        let Self { occlusion_radius: radius, occlusion_strength: strength, .. } = *self;
        // (Not a number: none.)
        let any = quality != crate::OcclusionQuality::Off && radius > 0.0 && strength > 0.0;
        (any && radius.is_finite() && strength.is_finite()).then_some(crate::occlusion::Wanted { radius, strength, quality })
    }

    /// What shaders get (`okami_ambient()`): colour times intensity.
    pub fn radiance(&self) -> Vec3 {
        self.color * self.intensity
    }
}


/// CPU mirror of `OkamiLight` in [`GLOBALS_WGSL`](crate::GLOBALS_WGSL):
/// 64 bytes, each `vec3` followed by a scalar that fills its 16 bytes, then
/// the shadow flag (padded to 16, as WGSL rounds the struct).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct GpuLight {
    pub position: [f32; 3],
    pub kind: u32,
    pub color: [f32; 3],
    pub intensity: f32,
    pub direction: [f32; 3],
    pub range: f32,
    /// 1: this light's shadows are in the shadow map.
    pub shadow: u32,
    pub _pad: [u32; 3],
}

/// CPU mirror of `OkamiLights`: the ambient light and the count (16
/// bytes), then a fixed array (a uniform buffer's size is fixed).
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct LightsUniform {
    /// [`Ambient::radiance`] (zero: none).
    pub ambient: [f32; 3],
    pub count: u32,
    pub lights: [GpuLight; MAX_LIGHTS],
}

impl LightsUniform {
    /// The first [`MAX_LIGHTS`] of `lights` (each with its world transform),
    /// directional ones first, otherwise in the order given; and the light
    /// casting shadows, if any (the first directional one with `shadows`
    /// on, marked in the uniform), with where it is.
    pub(crate) fn pack<'a>(lights: impl Iterator<Item = (&'a Light, Mat4)>) -> (Self, Option<(Light, Mat4)>) {
        let mut all: Vec<(&Light, Mat4)> = lights.collect();
        // Stable: within a kind, the order given stays.
        all.sort_by_key(|(light, _)| light.kind != LightKind::Directional);
        let mut out = Self::zeroed();
        let mut caster = None;
        for (slot, (light, world)) in out.lights.iter_mut().zip(&all) {
            *slot = light.gpu(*world);
            if caster.is_none() && light.shadows && light.kind == LightKind::Directional {
                slot.shadow = 1;
                caster = Some((**light, *world));
            }
        }
        out.count = all.len().min(MAX_LIGHTS) as u32;
        (out, caster)
    }
}

/// What a scene without lights is seen by, where its
/// [`RenderSceneGlobals::preview_lights`](crate::RenderSceneGlobals::preview_lights) says so: a warm key from above and to the left, a cool
/// fill from the right, and the default [`Ambient`].
pub(crate) fn preview_lights() -> [(Light, Mat4); 2] {
    let turned = |yaw, pitch| Mat4::from_quat(glam::Quat::from_euler(glam::EulerRot::YXZ, yaw, pitch, 0.0));
    [
        (Light::directional(Vec3::new(1.0, 0.95, 0.88), 2.5), turned(-0.6, -0.9)),
        (Light::directional(Vec3::new(0.55, 0.65, 0.9), 0.8), turned(2.2, -0.35)),
    ]
}

#[cfg(test)]
mod tests {
    use glam::Quat;

    use super::*;

    #[test]
    fn lights_pack_directional_first_and_at_most_sixteen() {
        let sun = Light::directional(Vec3::ONE, 2.0);
        let lamp = Light::point(Vec3::X, 1.0, 5.0);
        let mut lights = vec![(&lamp, Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0)))];
        lights.extend(std::iter::repeat_n((&lamp, Mat4::IDENTITY), 20));
        // Pointing straight down: -Z turned to -Y.
        lights.push((&sun, Mat4::from_quat(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2))));
        let (packed, caster) = LightsUniform::pack(lights.into_iter());
        assert!(caster.is_none(), "no light casts shadows");
        assert_eq!(packed.count, 16);
        assert_eq!(packed.lights[0].kind, 0, "the sun first");
        assert!((Vec3::from(packed.lights[0].direction) - Vec3::NEG_Y).length() < 1e-5);
        assert_eq!(packed.lights[1].position, [1.0, 2.0, 3.0], "then the points, in order");
        assert_eq!((packed.lights[1].kind, packed.lights[1].range), (1, 5.0));
        assert_eq!(size_of::<GpuLight>(), 64);
        assert_eq!(size_of::<LightsUniform>(), 16 + 64 * MAX_LIGHTS);
    }

    /// The first directional light with shadows on casts them; point
    /// lights don't (yet).
    #[test]
    fn the_first_directional_light_with_shadows_casts_them() {
        let lamp = Light::point(Vec3::X, 1.0, 5.0).with_shadows();
        let plain = Light::directional(Vec3::ONE, 1.0);
        let sun = Light::directional(Vec3::ONE, 2.0).with_shadows();
        let moon = Light::directional(Vec3::ONE, 0.5).with_shadows();
        let lights = [(&lamp, Mat4::IDENTITY), (&plain, Mat4::IDENTITY), (&sun, Mat4::IDENTITY), (&moon, Mat4::IDENTITY)];
        let (packed, caster) = LightsUniform::pack(lights.into_iter());
        assert_eq!(caster.map(|(light, _)| light.intensity), Some(2.0), "the sun");
        let flags: Vec<u32> = packed.lights[..4].iter().map(|l| l.shadow).collect();
        assert_eq!(flags, [0, 1, 0, 0], "directional first: plain, sun, moon, then the lamp");
    }

    /// The CPU mirrors match `GLOBALS_WGSL` byte for byte, as naga lays it out.
    #[test]
    fn the_uniform_matches_the_wgsl() {
        use wgpu::naga;
        let module = naga::front::wgsl::parse_str(crate::GLOBALS_WGSL).unwrap();
        let mut layouter = naga::proc::Layouter::default();
        layouter.update(module.to_ctx()).unwrap();
        let size = |name: &str| {
            let (handle, _) = module.types.iter().find(|(_, t)| t.name.as_deref() == Some(name)).unwrap();
            layouter[handle].size as usize
        };
        assert_eq!(size("OkamiLight"), size_of::<GpuLight>());
        assert_eq!(size("OkamiLights"), size_of::<LightsUniform>());
        assert_eq!(size("Globals"), size_of::<crate::context::GlobalsUniform>());
        assert_eq!(size("OkamiShadow"), size_of::<crate::shadow::ShadowUniform>());
    }

    #[test]
    fn ambient_reads_from_a_scene_file() {
        let ambient: Ambient = toml::from_str("color = [1.0, 0.5, 0.0]").unwrap();
        assert_eq!(ambient, Ambient { color: Vec3::new(1.0, 0.5, 0.0), ..Ambient::default() });
        assert_eq!(ambient.radiance(), Vec3::new(0.2, 0.1, 0.0));
    }

    #[test]
    fn a_light_reads_from_a_scene_file() {
        let light: Light = toml::from_str("kind = \"point\"\ncolor = [1.0, 0.5, 0.0]\nrange = 4.0").unwrap();
        assert_eq!(
            light,
            Light { kind: LightKind::Point, color: Vec3::new(1.0, 0.5, 0.0), intensity: 1.0, range: 4.0, ..Light::default() }
        );
    }
}
