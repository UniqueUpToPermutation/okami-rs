//! Shadows: a directional light's cascaded shadow maps, cleared by
//! [`Frame`](crate::Frame), drawn by each kind that casts shadows (its
//! renderer's shadow sub-block: [`MeshShadow`](crate::static_mesh::MeshShadow),
//! [`SkinnedShadow`](crate::skinned_mesh::SkinnedShadow)) before the colour
//! pass, and read by every lit shader through `okami_shadow` (group 0,
//! [`GLOBALS_WGSL`](crate::GLOBALS_WGSL)).
//!
//! The light that casts them is the first directional [`Light`] with
//! `shadows` on; how is the project's ([`ShadowSettings`],
//! `[shadows]` in `config/render.toml`). The camera's view, from its near plane to
//! the shadow `distance`, is cut into `cascades` slices ([`splits`]:
//! near ones short, far ones long), each with a map of its own: a layer of
//! one texture array. A slice's map is the light's orthographic camera over
//! the sphere around the slice ([`cascade`]): its size doesn't change as the
//! camera turns, and it's snapped to whole texels, so shadows don't shimmer
//! as the camera moves. A shader picks the map by how far the point is
//! from the camera: every map has the same texels, so near shadows are
//! sharp and far ones coarse. The last part of each slice ([`ShadowSettings::blend`])
//! turns gradually into the next one's map, so no line shows where the
//! coarser one takes over; each map reaches back over that part too.

use glam::{Mat4, Vec3, Vec4Swizzles, camera};
use crate::{Light, Variant, camera::PlacedCamera, draws::DrawList, frame::FrameInfo};

/// The most cascades (the texture array's layers).
pub const MAX_CASCADES: usize = 4;

/// The shadow map sizes an editor offers ([`ShadowSettings::map_size`]).
pub const SHADOW_MAP_SIZES: [u32; 4] = [512, 1024, 1024 + 512, 2048];

/// How shadows are drawn: `[shadows]` in the project's
/// `config/render.toml`. Which light casts them is the scene's
/// ([`Light::shadows`]).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields, default)]
pub struct ShadowSettings {
    /// How far from the camera shadows reach, in world units: beyond it,
    /// things are lit (fading out over the last tenth). Smaller is sharper.
    pub distance: f32,
    /// How many shadow maps share that distance (1 to [`MAX_CASCADES`]):
    /// each covers a slice of the view, near ones small and sharp, far ones
    /// large and coarse.
    pub cascades: u32,
    /// Each map's size, in texels each way: one of [`SHADOW_MAP_SIZES`] in
    /// an editor; any from 256 to 8192 works, if the
    /// GPU allows it. Bigger is sharper and costs memory: 4 bytes a
    /// texel, per cascade.
    pub map_size: u32,
    /// How much of each slice, at its far end, blends into the next one's
    /// map, 0 to 1. What's there reads two maps instead of one. 0: none, a
    /// line can show where a coarser map takes over.
    pub blend: f32,
    /// Which of the project's layers cast shadows (of its
    /// `layers`; every lit layer still gets them). `None`: the first only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layers: Option<Vec<String>>,
}

impl ShadowSettings {
    /// The defaults, usable in a `const` (`Default::default` isn't).
    pub const DEFAULT: Self = Self { distance: 30.0, cascades: 4, map_size: 1024, blend: 0.2, layers: None };

    /// The cascades, kept to 1 to [`MAX_CASCADES`].
    pub(crate) fn cascade_count(&self) -> usize {
        (self.cascades as usize).clamp(1, MAX_CASCADES)
    }
}

impl Default for ShadowSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The shadow map's format.
pub(crate) const SHADOW_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// The shadow variant's depth bias: mostly by slope (a surface the light
/// grazes needs most); the shader subtracts [`ShadowUniform::bias`] too.
pub(crate) const DEPTH_BIAS: wgpu::DepthBiasState = wgpu::DepthBiasState { constant: 0, slope_scale: 2.0, clamp: 0.0 };

/// How the cascades' lengths grow: 0 even slices, 1 each as much longer as
/// it's further (logarithmic: the same detail on screen at every distance,
/// but a first slice too short to be useful). Between, as most engines do.
const SPLIT_BLEND: f32 = 0.75;

/// CPU mirror of `OkamiShadow` in [`GLOBALS_WGSL`](crate::GLOBALS_WGSL).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ShadowUniform {
    pub view_proj: [[[f32; 4]; 4]; MAX_CASCADES],
    /// Each cascade's far end, as a distance in front of the camera.
    pub splits: [f32; MAX_CASCADES],
    /// Each cascade's depth bias, in its map's depth (0..1).
    pub bias: [f32; MAX_CASCADES],
    /// Where each cascade starts blending into the next, in front of the camera.
    pub blend_from: [f32; MAX_CASCADES],
    pub texel: f32,
    pub count: u32,
    pub _pad: [f32; 2],
}

/// One cascade: a slice of the camera's view and the light's camera over it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Cascade {
    /// Where the slice ends, in front of the camera.
    pub far: f32,
    /// Where it starts blending into the next one (`far`: it doesn't).
    pub blend_from: f32,
    pub view: Mat4,
    pub view_proj: Mat4,
    pub bias: f32,
}

impl ShadowUniform {
    pub(crate) fn new(cascades: &[Cascade], map_size: u32) -> Self {
        let mut uniform = Self::zeroed_with(cascades.len().min(MAX_CASCADES) as u32, map_size);
        for (i, c) in cascades.iter().take(MAX_CASCADES).enumerate() {
            uniform.view_proj[i] = c.view_proj.to_cols_array_2d();
            uniform.splits[i] = c.far;
            uniform.bias[i] = c.bias;
            uniform.blend_from[i] = c.blend_from;
        }
        uniform
    }

    fn zeroed_with(count: u32, map_size: u32) -> Self {
        Self { count, texel: 1.0 / map_size as f32, ..bytemuck::Zeroable::zeroed() }
    }
}

/// Where the camera's view from `near` to `far` is cut into `count`
/// slices: each slice's far end, the last `far`.
pub(crate) fn splits(near: f32, far: f32, count: usize) -> Vec<f32> {
    let near = near.max(0.001);
    let far = far.max(near * 1.01);
    (1..=count)
        .map(|i| {
            let t = i as f32 / count as f32;
            let even = near + (far - near) * t;
            let log = near * (far / near).powf(t);
            even + (log - even) * SPLIT_BLEND
        })
        .collect()
}

/// The cascades of the light at `world` (its entity's world transform),
/// for `camera` drawing at `aspect`, as `settings` say.
pub(crate) fn cascades(settings: &ShadowSettings, world: Mat4, camera: &PlacedCamera, aspect: f32) -> Vec<Cascade> {
    let far = settings.distance.min(camera.camera.far).max(camera.camera.near * 2.0);
    let ends = splits(camera.camera.near, far, settings.cascade_count());
    let blend = settings.blend.clamp(0.0, 1.0);
    let mut near = camera.camera.near;
    // Where the map has to reach back to: the slice before's blended part.
    let mut from = near;
    ends.into_iter()
        .map(|far| {
            let blend_from = far - (far - near) * blend;
            let c = Cascade { blend_from, ..cascade(settings, world, camera, aspect, from, far) };
            (near, from) = (far, blend_from);
            c
        })
        .collect()
}

/// The light's camera over the slice of `camera`'s view from `near` to
/// `far`: the sphere around the slice's corners, the light looking at its
/// middle from far enough back to see casters behind it (up to the
/// shadow distance), snapped to whole texels.
pub(crate) fn cascade(settings: &ShadowSettings, world: Mat4, camera: &PlacedCamera, aspect: f32, near: f32, far: f32) -> Cascade {
    let direction = Light::direction(world);
    let to_world = camera.view().inverse();
    let corners: Vec<Vec3> = [near, far]
        .into_iter()
        .flat_map(|d| {
            let h = camera.camera.half_height_at(d, aspect);
            let w = h * aspect;
            [(-w, -h), (w, -h), (-w, h), (w, h)].map(|(x, y)| (to_world * glam::Vec4::new(x, y, -d, 1.0)).xyz())
        })
        .collect();
    let center = corners.iter().copied().sum::<Vec3>() / corners.len() as f32;
    // Rounded up, so it doesn't change size as the camera turns.
    let radius = corners.iter().map(|c| c.distance(center)).fold(0.0, f32::max);
    let radius = (radius * 16.0).ceil() / 16.0;
    // Casters up to the shadow distance behind the slice, towards the light.
    let back = settings.distance.max(radius);
    let eye = center - direction * (radius + back);
    let up = if direction.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
    let view = camera::rh::view::look_at_mat4(eye, center, up);
    let depth = 2.0 * radius + back;
    // wgpu's clip space: DirectX's (depth 0..1), as `Camera::projection`.
    let projection = camera::rh::proj::directx::orthographic(-radius, radius, -radius, radius, 0.0, depth);
    // Snap to whole texels: the world's origin lands on a texel corner, so
    // moving the sphere slides the map by whole texels (no shimmering edges).
    let origin = (projection * view).project_point3(Vec3::ZERO);
    let half = settings.map_size as f32 / 2.0;
    let snap = |v: f32| ((v * half).round() - v * half) / half;
    let projection = Mat4::from_translation(Vec3::new(snap(origin.x), snap(origin.y), 0.0)) * projection;
    // Two texels' worth of world, in the map's depth: bigger maps need more.
    let texel = 2.0 * radius / settings.map_size as f32;
    Cascade { far, blend_from: far, view, view_proj: projection * view, bias: 2.0 * texel / depth }
}

/// A view's shadow maps this frame, made (and cleared) by
/// [`Frame`](crate::Frame) when a light of its scene casts shadows: per
/// cascade, its layer of the texture and its frustum
/// ([`FrameInfo::frustums`]; group 0 through it has a stand-in shadow map:
/// the real one is being drawn).
#[derive(Clone, Debug)]
pub struct ShadowTarget {
    pub(crate) cascades: Vec<(wgpu::TextureView, usize)>,
}

/// Draw `list` into this frame's shadow maps, each view's that has them: a
/// depth-only render pass per cascade through its camera, the list
/// replayed as [`Variant::Shadow`] with what that cascade's frustum sees,
/// submitted. The maps were cleared by `Frame`, so every kind's shadow
/// block adds to them, in any order. Whether it drew.
pub(crate) fn draw_shadow(frame: &FrameInfo, list: &DrawList, label: &str) -> bool {
    let mut shadows = frame.views.iter().filter_map(|v| v.shadow.as_ref()).peekable();
    if shadows.peek().is_none() {
        return false;
    }
    if list.is_empty() {
        return true;
    }
    let gpu = frame.context.gpu();
    let mut encoder = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
    for (view, frustum) in shadows.flat_map(|shadow| shadow.cascades.iter()) {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_bind_group(0, &frame.frustums[*frustum].globals, &[]);
        list.replay(&mut pass, Variant::Shadow, None, *frustum, 1);
    }
    gpu.queue.submit([encoder.finish()]);
    true
}

/// Clear the cascades' maps (depth 1: nothing in the way) before the kinds
/// draw into them.
pub(crate) fn clear_shadow(gpu: &crate::Gpu, views: &[wgpu::TextureView]) {
    let mut encoder =
        gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("okami shadow clear") });
    for view in views {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("okami shadow clear"),
        color_attachments: &[],
        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
            stencil_ops: None,
        }),
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    }
    gpu.queue.submit([encoder.finish()]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Camera;

    /// The slices cover the camera's near plane to the shadow distance,
    /// each longer than the one before.
    #[test]
    fn the_splits_grow_to_the_distance() {
        let ends = splits(0.1, 40.0, 4);
        assert_eq!(ends.len(), 4);
        assert!((ends[3] - 40.0).abs() < 1e-3, "{ends:?}");
        let lengths: Vec<f32> = [0.1].iter().chain(&ends).collect::<Vec<_>>().windows(2).map(|w| w[1] - w[0]).collect();
        assert!(lengths.windows(2).all(|w| w[1] > w[0]), "{lengths:?}");
    }

    /// Each cascade's map sees the whole of its slice: every corner of the
    /// slice inside the map, in front of the light's near plane.
    #[test]
    fn each_cascade_covers_its_slice() {
        let orthographic = Camera { projection: crate::Projection::Orthographic, height: 12.0, ..Camera::default() };
        for lens in [Camera::default(), orthographic] {
            covers_its_slice(lens);
        }
    }

    fn covers_its_slice(lens: Camera) {
        let settings = ShadowSettings::default();
        let world = Mat4::from_rotation_y(0.6) * Mat4::from_rotation_x(-0.9);
        let camera = PlacedCamera::looking_at(lens, Vec3::new(3.0, 2.0, 8.0), Vec3::new(0.0, 0.5, 0.0));
        let aspect = 16.0 / 9.0;
        let all = cascades(&settings, world, &camera, aspect);
        assert_eq!(all.len(), 4);
        let to_world = camera.view().inverse();
        let mut near = camera.camera.near;
        for c in &all {
            for d in [near, c.far] {
                let h = camera.camera.half_height_at(d, aspect);
                let w = h * aspect;
                for (x, y) in [(-w, -h), (w, -h), (-w, h), (w, h)] {
                    let p = c.view_proj.project_point3((to_world * glam::Vec4::new(x, y, -d, 1.0)).xyz());
                    assert!(p.x.abs() <= 1.0 && p.y.abs() <= 1.0 && (0.0..=1.0).contains(&p.z), "{p} in {c:?}");
                }
            }
            near = c.far;
        }
        assert!(all.windows(2).all(|w| w[1].bias > w[0].bias), "bigger maps, more bias");
    }

    /// Where two cascades blend, both maps see it: the next one's reaches
    /// back to where the blending starts. Without blending there's no such part.
    #[test]
    fn blending_cascades_overlap() {
        let world = Mat4::from_rotation_y(0.6) * Mat4::from_rotation_x(-0.9);
        let camera = PlacedCamera::looking_at(Camera::default(), Vec3::new(3.0, 2.0, 8.0), Vec3::new(0.0, 0.5, 0.0));
        let aspect = 16.0 / 9.0;
        let to_world = camera.view().inverse();
        for blend in [0.2, 1.0] {
            let all = cascades(&ShadowSettings { blend, ..ShadowSettings::DEFAULT }, world, &camera, aspect);
            for (i, w) in all.windows(2).enumerate() {
                let near = if i == 0 { camera.camera.near } else { all[i - 1].far };
                let part = (w[0].far - w[0].blend_from) / (w[0].far - near);
                assert!((part - blend).abs() < 1e-3, "{part} of slice {i}, not {blend}");
                let d = w[0].blend_from;
                let h = camera.camera.half_height_at(d, aspect);
                for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                    let at = to_world * glam::Vec4::new(x * h * aspect, y * h, -d, 1.0);
                    let p = w[1].view_proj.project_point3(at.xyz());
                    assert!(p.x.abs() <= 1.0 && p.y.abs() <= 1.0 && (0.0..=1.0).contains(&p.z), "{p} in {:?}", w[1]);
                }
            }
        }
        let none = cascades(&ShadowSettings { blend: 0.0, ..ShadowSettings::DEFAULT }, world, &camera, aspect);
        assert!(none.iter().all(|c| c.blend_from == c.far));
    }
}
