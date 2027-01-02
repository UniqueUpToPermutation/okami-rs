//! Sprites: textured quads, optionally billboarded (turned to face the
//! camera).
//!
//! * [`Billboard::Fixed`]: a flat quad oriented by its transform (decals,
//!   cards, panels).
//! * [`Billboard::Camera`]: always parallel to the screen (particles, glows).
//! * [`Billboard::Upright`]: turns only around the world's vertical axis, so
//!   it stays standing when seen from above (trees, posts, characters).
//!
//! A sprite names its material, or only a texture, shown by the engine's.
//! The texture is the material's `texture0`; sprite shaders are written
//! against [`PRELUDE`], whose `sprite_corner()` does the billboard maths.

mod prep;
mod renderer;

use okami_asset::{
    Material, Resource,
    import::{ContentError, LoadContext, check_path, engine},
};
use glam::{Mat4, Vec2, Vec3, Vec4};
use okami_geometry::Aabb;

pub(crate) use prep::{INSTANCE_SIZE, VERTEX_BUFFERS};
pub use prep::SpritePrep;
pub use renderer::{SPRITE_COLOR, SPRITE_ID, SpriteColorPass, SpriteIdPass, SpriteRenderer, SPRITE_TRANSPARENT, SpriteTransparent};

/// The WGSL contract prepended to every sprite shader (after the globals
/// and material declarations).
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The default vertex stage (`vertex.wgsl`): `struct VsOut` and `vs_main`,
/// added to a shader that has no `vs_main` of its own (a material without
/// a vertex graph).
pub const DEFAULT_VERTEX: &str = include_str!("vertex.wgsl");

/// How a sprite is oriented.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Billboard {
    /// Oriented by the transform: the quad lies in its local XY plane,
    /// facing +Z.
    #[default]
    Fixed,
    /// Faces the camera: parallel to the screen, upright on screen.
    Camera,
    /// Faces the camera around the world's Y axis only; stays vertical.
    Upright,
}

impl Billboard {
    fn index(self) -> u32 {
        match self {
            Self::Fixed => 0,
            Self::Camera => 1,
            Self::Upright => 2,
        }
    }
}

/// The sides of a thing a sprite's picture shows, in cells side by side
/// across its `uv_rect`; the one the camera is nearest to is drawn, by which
/// way the object is turned. The content build makes such pictures of
/// prefabs (`with_billboard`, docs/design/lod.md §7). Only an
/// [upright](Billboard::Upright) sprite has more than the front.
///
/// With several, `world_normal` is the object's front whichever is seen:
/// what its pictures of normals are relative to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpriteViews {
    /// One picture, however it's looked at.
    #[default]
    Front,
    /// Front (seen from +Z), right (from +X), back and left.
    Four,
    /// Those, with the one between after each: front, front right, right...
    Eight,
}

impl SpriteViews {
    /// How many there are.
    fn count(self) -> u32 {
        match self {
            Self::Front => 1,
            Self::Four => 4,
            Self::Eight => 8,
        }
    }
}

/// An object's sprite (a component of the scene), drawn once its material
/// has a backend.
/// Placed by the object's transform: its position and scale (and, for
/// [`Billboard::Fixed`], rotation). Its fields reach the shader as
/// `SpriteIn` (see [`PRELUDE`]).
///
/// In a scene file: `[entity.SpriteDraw]` with a `texture` (a path: drawn in
/// the engine's sprite material, [`textured`](Self::textured)) or, for a look
/// of its own, a `material`, not both; neither is a plain square. The
/// rest as [`new`](Self::new) sets them unless given (`billboard =
/// "fixed" | "camera" | "upright"`).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize, okami_ecs::Component)]
#[serde(deny_unknown_fields, try_from = "SpriteFile", into = "SpriteFile")]
pub struct SpriteDraw {
    /// Its shader must be of kind `sprite`.
    pub material: Resource<Material>,
    /// Width and height, in world units (before the transform's scale).
    pub size: Vec2,
    /// The point of the quad placed at the transform's position: (0, 0) =
    /// bottom-left, (0.5, 0.5) = centre, (0.5, 0) = bottom-centre (for
    /// things standing on the ground).
    pub anchor: Vec2,
    /// Rotation within the sprite's own plane, in radians (counter-clockwise).
    pub spin: f32,
    /// The part of the texture to show: `[u0, v0, u1, v1]`, (u0, v0) =
    /// top-left.
    pub uv_rect: [f32; 4],
    pub color: Vec4,
    pub billboard: Billboard,
    pub views: SpriteViews,
    /// An upright one's picture has a last cell, seen from above (its back
    /// at the top): lying flat, half way up, drawn when it's looked down on
    /// by more than 45°.
    pub top: bool,
}

/// [`SpriteDraw`] as a scene file has it: unset fields as `new` sets them.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct SpriteFile {
    #[serde(skip_serializing_if = "Option::is_none")]
    texture: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    material: Option<Resource<Material>>,
    size: Option<Vec2>,
    anchor: Option<Vec2>,
    spin: Option<f32>,
    uv_rect: Option<[f32; 4]>,
    color: Option<Vec4>,
    billboard: Option<Billboard>,
    views: Option<SpriteViews>,
    top: Option<bool>,
}

impl TryFrom<SpriteFile> for SpriteDraw {
    type Error = String;

    /// A texture's material is loaded through the file's context, as any
    /// path it names is.
    fn try_from(file: SpriteFile) -> Result<Self, String> {
        let load = |texture: Option<&str>| {
            let cx = LoadContext::current().ok_or("a sprite's texture, read with no LoadContext entered")?;
            match texture {
                Some(texture) => Self::textured(texture, &cx),
                None => cx.load(engine::SPRITE_MATERIAL).map(Self::new),
            }
            .map_err(|err| err.to_string())
        };
        let new = match (file.texture, file.material) {
            (Some(_), Some(_)) => return Err("a sprite has a `texture` or a `material`, not both".into()),
            (None, Some(material)) => Self::new(material),
            (texture, None) => load(texture.as_deref())?,
        };
        Ok(Self {
            size: file.size.unwrap_or(new.size),
            anchor: file.anchor.unwrap_or(new.anchor),
            spin: file.spin.unwrap_or(new.spin),
            uv_rect: file.uv_rect.unwrap_or(new.uv_rect),
            color: file.color.unwrap_or(new.color),
            billboard: file.billboard.unwrap_or(new.billboard),
            views: file.views.unwrap_or(new.views),
            top: file.top.unwrap_or(new.top),
            material: new.material,
        })
    }
}

impl From<SpriteDraw> for SpriteFile {
    /// The texture again, not the engine's material showing it.
    fn from(sprite: SpriteDraw) -> Self {
        let path = sprite.material.path();
        let texture = engine::sprite_texture(path).map(str::to_owned);
        let own = texture.is_none() && path != engine::SPRITE_MATERIAL;
        Self {
            texture,
            material: own.then_some(sprite.material),
            size: Some(sprite.size),
            anchor: Some(sprite.anchor),
            spin: Some(sprite.spin),
            uv_rect: Some(sprite.uv_rect),
            color: Some(sprite.color),
            billboard: Some(sprite.billboard),
            views: Some(sprite.views),
            top: Some(sprite.top),
        }
    }
}

impl SpriteDraw {
    /// The box around everything this sprite can cover, placed by `world`
    /// (its world transform), whichever way the camera looks: the maths of
    /// `sprite_corner` in `prelude.wgsl`.
    ///
    /// A fixed sprite's quad is in the transform's XY plane: its box is
    /// exact. A billboard turns to face the camera around its position
    /// (scaled, not rotated): an upright one only around world Y (its
    /// height is exact, its width a circle), a camera-facing one every way
    /// (a sphere through its farthest corner).
    pub fn world_bounds(&self, world: Mat4) -> Aabb {
        let upright = quad_bounds(self.size, self.anchor, self.spin, self.billboard, world);
        if !self.top || self.billboard != Billboard::Upright {
            return upright;
        }
        // Flat, turned any way: a circle through its corners.
        let across = Vec2::new(world.x_axis.truncate().length(), world.z_axis.truncate().length()) * self.size.x * 0.5;
        let (center, reach) = (world.w_axis.truncate(), across.length());
        let flat = Vec3::new(reach, 0.0, reach);
        let middle = center.with_y((upright.min.y + upright.max.y) * 0.5);
        upright.union(Aabb::new(middle - flat, middle + flat))
    }

    /// A sprite showing the texture at `texture` (a path, as a file names
    /// one), loaded through `cx`: in the engine's
    /// [sprite material](engine::SPRITE_MATERIAL), which tints it by the
    /// sprite's colour and is see-through where the texture is.
    pub fn textured(texture: &str, cx: &LoadContext) -> Result<Self, ContentError> {
        // The whole path: the material is loaded elsewhere, where a `#part` says nothing.
        let texture = if texture.starts_with('#') { LoadContext::resolve(texture)? } else { texture.to_owned() };
        check_path(&texture)?;
        cx.load(&engine::sprite_material(&texture)).map(Self::new)
    }

    pub fn new(material: Resource<Material>) -> Self {
        Self {
            material,
            size: Vec2::ONE,
            anchor: Vec2::splat(0.5),
            spin: 0.0,
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            color: Vec4::ONE,
            billboard: Billboard::Fixed,
            views: SpriteViews::Front,
            top: false,
        }
    }
    pub fn with_size(mut self, size: Vec2) -> Self {
        self.size = size;
        self
    }
    pub fn with_anchor(mut self, anchor: Vec2) -> Self {
        self.anchor = anchor;
        self
    }
    pub fn with_spin(mut self, spin: f32) -> Self {
        self.spin = spin;
        self
    }
    pub fn with_uv_rect(mut self, uv_rect: [f32; 4]) -> Self {
        self.uv_rect = uv_rect;
        self
    }
    pub fn with_color(mut self, color: Vec4) -> Self {
        self.color = color;
        self
    }
    pub fn with_views(mut self, views: SpriteViews) -> Self {
        self.views = views;
        self
    }
    pub fn with_top(mut self, top: bool) -> Self {
        self.top = top;
        self
    }
    pub fn with_billboard(mut self, billboard: Billboard) -> Self {
        self.billboard = billboard;
        self
    }
}

/// [`SpriteDraw::world_bounds`] from the fields it reads.
fn quad_bounds(size: Vec2, anchor: Vec2, spin: f32, billboard: Billboard, world: Mat4) -> Aabb {
    let (sin, cos) = spin.sin_cos();
    let corners = [Vec2::ZERO, Vec2::X, Vec2::ONE, Vec2::Y].map(|c| {
        let local = (c - anchor) * size;
        Vec2::new(local.x * cos - local.y * sin, local.x * sin + local.y * cos)
    });
    let fixed = Aabb::from_points(corners.map(|c| c.extend(0.0)));
    // Billboards: the transform's position and scale, not its rotation.
    let center = world.w_axis.truncate();
    let scale = Vec2::new(world.x_axis.truncate().length(), world.y_axis.truncate().length());
    let corners = corners.map(|c| c * scale);
    let bounds = match billboard {
        Billboard::Fixed => fixed.transformed(world),
        Billboard::Upright => {
            let wide = corners.iter().fold(0.0f32, |m, c| m.max(c.x.abs()));
            let (low, high) = corners.iter().fold((0.0f32, 0.0f32), |(l, h), c| (l.min(c.y), h.max(c.y)));
            Aabb::new(center + Vec3::new(-wide, low, -wide), center + Vec3::new(wide, high, wide))
        }
        Billboard::Camera => {
            let reach = corners.iter().fold(0.0f32, |m, c| m.max(c.length()));
            Aabb::from_center_half(center, Vec3::splat(reach))
        }
    };
    bounds.repaired()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sprite 2 wide and 1 high, anchored at its bottom middle.
    fn bounds(spin: f32, billboard: Billboard, world: Mat4) -> Aabb {
        quad_bounds(Vec2::new(2.0, 1.0), Vec2::new(0.5, 0.0), spin, billboard, world)
    }

    fn near(a: Aabb, b: Aabb) -> bool {
        a.min.abs_diff_eq(b.min, 1e-5) && a.max.abs_diff_eq(b.max, 1e-5)
    }

    #[test]
    fn a_fixed_sprite_box_is_its_quad() {
        let world = Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0)) * Mat4::from_rotation_y(std::f32::consts::FRAC_PI_2);
        // Turned to face +X: its width runs along -Z..Z.
        let expected = Aabb::new(Vec3::new(5.0, 0.0, -1.0), Vec3::new(5.0, 1.0, 1.0));
        assert!(near(bounds(0.0, Billboard::Fixed, world), expected));

        // Spun a quarter turn in its plane: 1 wide, 2 high, hanging left.
        let spun = bounds(std::f32::consts::FRAC_PI_2, Billboard::Fixed, Mat4::IDENTITY);
        assert!(near(spun, Aabb::new(Vec3::new(-1.0, -1.0, 0.0), Vec3::new(0.0, 1.0, 0.0))));
    }

    #[test]
    fn billboards_hold_every_way_they_can_turn() {
        // Scaled 2x, rotated: billboards ignore the rotation, keep the scale.
        let world = Mat4::from_scale_rotation_translation(
            Vec3::splat(2.0),
            glam::Quat::from_rotation_z(1.0),
            Vec3::new(0.0, 3.0, 0.0),
        );
        let upright = bounds(0.0, Billboard::Upright, world);
        assert!(near(upright, Aabb::new(Vec3::new(-2.0, 3.0, -2.0), Vec3::new(2.0, 5.0, 2.0))), "{upright:?}");

        // Facing the camera: a sphere through its farthest corners, (±1, 1) scaled 2x.
        let reach = Vec2::new(2.0, 2.0).length();
        let facing = bounds(0.0, Billboard::Camera, world);
        assert!(near(facing, Aabb::from_center_half(Vec3::new(0.0, 3.0, 0.0), Vec3::splat(reach))), "{facing:?}");
    }
}
