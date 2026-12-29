//! Entities' [`EditorIcon`]s as sprites: the scene editor and the thumbnails
//! give each entity with one a camera-facing [`SpriteDraw`], and the sprite
//! renderer draws it (and picks it, when it's clicked) like any other.
//!
//! The scene editor gives lights one too, without the component
//! ([`EditorIcons::show_lights`]): a sun, or a bulb.
//!
//! An icon is a character of the Codicons font (VS Code's icons): its
//! distance field, made as a font's atlas is, is a texture of its own the
//! first time a scene shows it, with `icon.wgsl` as its material's shader.

use std::collections::HashMap;

use okami_ecs::{Component, Entity, World};
use okami_visual::{
    BlendMode, EditorIcon, Icon, Light, LightKind,
    glam::{Vec2, Vec3, Vec4},
    okami_asset::{
        ContentPort, Material, Registry, Resource, Shader, ShaderData, ShaderKind, Texture, TextureData, TextureFormat,
        import::{
            LoadContext,
            font::{FontParams, build_atlas},
        },
    },
    sprite::{Billboard, SpriteDraw},
};

const CODICONS: &[u8] = include_bytes!("../../../third_party/codicons/codicon.ttf");

/// What an icon looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Picture {
    Icon(Icon),
    /// Codicons has none.
    Sun,
}

/// The icons shown so far, kept loaded.
pub struct EditorIcons {
    registry: Registry,
    textures: ContentPort<Texture>,
    materials: ContentPort<Material>,
    shader: Resource<Shader>,
    /// `None`: it couldn't be made (said once).
    made: HashMap<Picture, Option<Resource<Material>>>,
}

impl EditorIcons {
    /// Their assets through `load`'s ports, as what its scenes name is.
    /// `None` if it has no port for one (no content module).
    pub fn new(load: &LoadContext) -> Option<Self> {
        let source = include_str!("icon.wgsl").to_owned();
        let front = Shader { kind: ShaderKind::Sprite };
        Some(Self {
            registry: load.registry().clone(),
            textures: load.port()?,
            materials: load.port()?,
            shader: load.registry().insert(&load.port()?, "gen:editor-icon", front, ShaderData { source }),
            made: HashMap::new(),
        })
    }

    /// Every entity of `world` with an [`EditorIcon`] and no sprite of its
    /// own gets the icon's.
    pub fn show(&mut self, world: &mut World) {
        self.give::<EditorIcon>(world, |icon| (Picture::Icon(icon.icon), icon.color, icon.size));
    }

    /// Every [`Light`] of `world` still without a sprite (after
    /// [`show`](Self::show): its own `EditorIcon` comes first) gets one in
    /// its colour: a sun if it's directional, a bulb if it's a point.
    pub fn show_lights(&mut self, world: &mut World) {
        self.give::<Light>(world, |light| {
            let picture = match light.kind {
                LightKind::Directional => Picture::Sun,
                LightKind::Point => Picture::Icon(Icon::Lightbulb),
            };
            (picture, light_color(light.color), EditorIcon::default().size)
        });
    }

    /// `entity` gets `icon`'s sprite, whatever it has.
    pub fn show_one(&mut self, world: &mut World, entity: Entity, icon: &EditorIcon) {
        self.put(world, entity, Picture::Icon(icon.icon), icon.color, icon.size);
    }

    /// The sprite an [`EditorIcon`] is drawn as (`None`: it couldn't be
    /// made), for a world written through stores (the scene editor's).
    pub fn sprite(&mut self, icon: &EditorIcon) -> Option<SpriteDraw> {
        self.make(Picture::Icon(icon.icon), icon.color, icon.size)
    }

    /// The sprite a [`Light`] without an `EditorIcon` is drawn as: a sun if
    /// it's directional, a bulb if it's a point, in its colour.
    pub fn light_sprite(&mut self, light: &Light) -> Option<SpriteDraw> {
        let picture = match light.kind {
            LightKind::Directional => Picture::Sun,
            LightKind::Point => Picture::Icon(Icon::Lightbulb),
        };
        self.make(picture, light_color(light.color), EditorIcon::default().size)
    }

    fn make(&mut self, picture: Picture, color: Vec4, size: f32) -> Option<SpriteDraw> {
        let material = self.material(picture)?;
        let sprite = SpriteDraw::new(material).with_billboard(Billboard::Camera);
        Some(sprite.with_size(Vec2::splat(size)).with_color(color))
    }

    /// Every entity of `world` with a `T` and no sprite gets what `look`
    /// says: a picture, its colour, its size.
    fn give<T: Component>(&mut self, world: &mut World, look: impl Fn(&T) -> (Picture, Vec4, f32)) {
        let has_sprite = |e: Entity| world.get::<SpriteDraw>(e).is_some();
        let new: Vec<(Entity, (Picture, Vec4, f32))> = world
            .storage::<T>()
            .map(|s| s.iter().filter(|&(e, _)| !has_sprite(e)).map(|(e, value)| (e, look(value))).collect())
            .unwrap_or_default();
        for (entity, (picture, color, size)) in new {
            self.put(world, entity, picture, color, size);
        }
    }

    fn put(&mut self, world: &mut World, entity: Entity, picture: Picture, color: Vec4, size: f32) {
        if let Some(sprite) = self.make(picture, color, size) {
            world.insert(entity, sprite);
        }
    }

    fn material(&mut self, picture: Picture) -> Option<Resource<Material>> {
        if let Some(made) = self.made.get(&picture) {
            return made.clone();
        }
        let (name, field) = match picture {
            Picture::Icon(icon) => (icon.name(), field(icon.glyph())),
            Picture::Sun => ("okami-sun", Ok(sun())), // (not a name Codicons could take)
        };
        let made = match field {
            Ok((texture, data)) => {
                let path = format!("gen:editor-icon/{name}");
                let texture = self.registry.insert(&self.textures, &path, texture, data);
                let material = Material::new(self.shader.clone()).with_texture(texture).with_blend(BlendMode::AlphaDepth);
                Some(material.insert(&self.registry, &self.materials, &path))
            }
            Err(err) => {
                log::warn!("the editor icon `{name}` isn't drawn: {err}");
                None
            }
        };
        self.made.insert(picture, made.clone());
        made
    }
}

/// A character's distance field, in the middle of a square texture.
/// (`range_px`: `RANGE` in `icon.wgsl`.)
fn field(glyph: char) -> Result<(Texture, TextureData), String> {
    let params = FontParams { chars: glyph.into(), glyph_px: 64.0, range_px: 8.0 };
    let atlas = build_atlas(CODICONS, &params).map_err(|err| err.to_string())?;
    let [u0, v0, u1, v1] = atlas.glyphs.get(&glyph).filter(|g| g.plane.is_some()).ok_or("the font hasn't it")?.uv;
    let texel = |u: f32, size: u32| (u * size as f32).round() as usize;
    let (x0, x1) = (texel(u0, atlas.width), texel(u1, atlas.width));
    let (y0, y1) = (texel(v0, atlas.height), texel(v1, atlas.height));
    let (width, height) = (x1 - x0, y1 - y0);
    let side = width.max(height);
    // Nothing around it: as far outside as the field says.
    let mut pixels = vec![0; side * side * 4];
    let (left, top) = ((side - width) / 2, (side - height) / 2);
    for row in 0..height {
        let from = ((y0 + row) * atlas.width as usize + x0) * 4;
        let to = ((top + row) * side + left) * 4;
        pixels[to..to + width * 4].copy_from_slice(&atlas.pixels[from..from + width * 4]);
    }
    let texture = Texture::d2(TextureFormat::Rgba8Unorm, side as u32, side as u32, 1);
    Ok((texture, TextureData { levels: vec![pixels] }))
}

/// A light's colour at full brightness: its hue, to tell lights apart (one
/// that gives none: grey).
fn light_color(color: Vec3) -> Vec4 {
    let brightest = color.max_element();
    if brightest > 0.0 && color.is_finite() { (color.max(Vec3::ZERO) / brightest).extend(1.0) } else { Vec3::splat(0.4).extend(1.0) }
}

/// A sun's distance field, as big as a glyph's: a disc and eight rays.
fn sun() -> (Texture, TextureData) {
    const SIDE: usize = 80;
    const RANGE: f32 = 8.0;
    let distance = |at: Vec2| {
        let disc = 14.0 - at.length();
        // The nearest ray turned onto +x, where it's from 22 to 30.
        let turn = std::f32::consts::FRAC_PI_4;
        let at = Vec2::from_angle(-(at.to_angle() / turn).round() * turn).rotate(at);
        let ray = 2.5 - at.distance(Vec2::new(at.x.clamp(22.0, 30.0), 0.0));
        disc.max(ray)
    };
    let mut pixels = Vec::with_capacity(SIDE * SIDE * 4);
    for y in 0..SIDE {
        for x in 0..SIDE {
            let at = Vec2::new(x as f32, y as f32) + 0.5 - SIDE as f32 / 2.0;
            let value = ((distance(at) / RANGE + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
            pixels.extend([value, value, value, 255]);
        }
    }
    (Texture::d2(TextureFormat::Rgba8Unorm, SIDE as u32, SIDE as u32, 1), TextureData { levels: vec![pixels] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_field() {
        for icon in Icon::ALL {
            let (texture, data) = field(icon.glyph()).unwrap_or_else(|err| panic!("{icon:?}: {err}"));
            data.check(&texture).unwrap();
            let inside = data.levels[0].chunks(4).filter(|t| t[0] > 128 && t[1] > 128 && t[2] > 128).count();
            assert!(inside > 50, "{icon:?}: {inside}");
        }
    }

    #[test]
    fn the_sun_is_a_disc_and_rays() {
        let (texture, data) = sun();
        data.check(&texture).unwrap();
        let inside = |x: usize, y: usize| data.levels[0][(y * 80 + x) * 4] > 128;
        assert!(inside(40, 40) && inside(66, 40) && inside(40, 14), "the disc, the rays right and up");
        assert!(!inside(58, 40) && !inside(0, 40) && !inside(64, 50), "between them, and around");
    }

    #[test]
    fn lights_keep_their_hue() {
        assert_eq!(light_color(Vec3::new(2.0, 1.0, 0.0)), Vec4::new(1.0, 0.5, 0.0, 1.0));
        assert_eq!(light_color(Vec3::ZERO).w, 1.0);
    }
}
