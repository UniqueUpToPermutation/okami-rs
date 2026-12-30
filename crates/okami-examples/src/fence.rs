//! A fence and a gate (`projects/fence`, docs/design/data-and-brushes.md):
//! **point and edge brushes**. The scene file has the fence as points and
//! edges; the brush types here make a post at each point (some with a lamp;
//! how tall is the point's own, its channel `height`) and rails along each
//! edge. The gate is a CSG object, a wall with a way through, and its edge
//! brush lays a beam along each edge that leaves.

use okami_engine::ModuleError;
use okami_sim::{
    Game,
    brush::{Edge, MadeEntity, Output, Point},
};
use okami_visual::{
    Light, LightKind, Transform,
    glam::{Quat, Vec3},
    okami_asset::{Material, Mesh},
    static_mesh::MeshDraw,
};
use serde::Deserialize;

/// `post`: a post standing on a point.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Post {
    width: f32,
    /// The colour of the lamp on it (none: no lamp).
    lamp: Option<Vec3>,
}

impl Default for Post {
    fn default() -> Self {
        Self { width: 0.18, lamp: None }
    }
}

/// `rails`: `count` rails along an edge, between its posts.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Rails {
    count: u32,
    /// How far up the highest is.
    height: f32,
    width: f32,
}

impl Default for Rails {
    fn default() -> Self {
        Self { count: 2, height: 0.8, width: 0.08 }
    }
}

/// `beam`: a beam along an edge.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Beam {
    width: f32,
}

impl Default for Beam {
    fn default() -> Self {
        Self { width: 0.1 }
    }
}

/// `bare`: an edge left as it is.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Bare {}

/// A unit cube stretched along `edge`, `width` thick and that much longer
/// (so two that meet close the corner), moved by `offset`.
fn along(edge: &Edge<'_>, width: f32, offset: Vec3) -> Transform {
    Transform {
        translation: edge.middle() + offset,
        rotation: Quat::from_rotation_arc(Vec3::X, edge.direction()),
        scale: Vec3::new(edge.length() + width, width, width),
    }
}

/// The game: the brush types the scene's sets name.
pub fn game(game: &mut Game<'_>) -> Result<(), ModuleError> {
    let mesh = |game: &Game<'_>, name: &str| crate::load::<Mesh>(game, &format!("scenes/main.scene.toml#{name}.mesh"));
    let material = |game: &Game<'_>, name: &str| crate::load::<Material>(game, &format!("scenes/main.scene.toml#{name}.material"));
    let wood = MeshDraw::new(mesh(game, "cube")?, material(game, "wood")?);
    let bulb = MeshDraw::new(mesh(game, "bulb")?, material(game, "bulb")?);

    // Reach 0: a post doesn't look at the others.
    let draw = wood.clone();
    game.point_brush_type::<Post>("post", 0, move |p, point: &Point<'_>| {
        let height = point.value::<f32>("height").unwrap_or(1.0);
        let post = Transform {
            scale: Vec3::new(p.width, height, p.width),
            ..Transform::from_translation(point.position + Vec3::Y * height * 0.5)
        };
        let mut made = vec![MadeEntity::new("post").with(post).with(draw.clone())];
        if let Some(color) = p.lamp {
            let light = Light { kind: LightKind::Point, color, intensity: 3.0, range: 4.0, ..Light::default() };
            let at = Transform::from_translation(point.position + Vec3::Y * (height + 0.12));
            made.push(MadeEntity::new("lamp").with(at).with(MeshDraw { color: color.extend(1.0), ..bulb.clone() }).with(light));
        }
        Output::Replace(made)
    });
    let draw = wood.clone();
    game.edge_brush_type::<Rails>("rails", 0, move |p, edge: &Edge<'_>| {
        let up = |i: u32| Vec3::Y * p.height * (i + 1) as f32 / p.count as f32;
        let rail = |i: u32| MadeEntity::new(format!("rail {i}")).with(along(edge, p.width, up(i))).with(draw.clone());
        Output::Replace((0..p.count.min(16)).map(rail).collect())
    });
    game.edge_brush_type::<Beam>("beam", 0, move |p, edge: &Edge<'_>| {
        Output::Replace(vec![MadeEntity::new("beam").with(along(edge, p.width, Vec3::ZERO)).with(wood.clone())])
    });
    game.edge_brush_type::<Bare>("bare", 0, |_, _| Output::Replace(Vec::new()));
    Ok(())
}
