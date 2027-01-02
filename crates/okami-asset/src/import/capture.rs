//! Drawing meshes in their materials on the CPU, flat, from one side or
//! several: the pictures on a billboard (docs/design/lod.md §7).
//!
//! On the CPU, as textures are baked: the content build needs no GPU, and the same prefab
//! gives the same card on every machine. A material is run per sample by the
//! graph's evaluator ([`evaluate`]). What lights it is left out: a shading model (any
//! WGSL function with a `base_color` and a `normal`: `lambert`, `cook_torrance`) gives its
//! base colour here, and the normal it was given is drawn into a picture of its own, for the
//! scene's lights to shade the card when it's drawn.

use std::{cell::Cell, sync::Arc};

use glam::{Affine3A, Vec2, Vec3, Vec4};
use image::RgbaImage;
use rayon::prelude::*;

use super::{ktx::Rgba8, texture::mip_levels};
use crate::{
    BlendMode, MeshGeometry,
    graph::{self, CompiledMaterial, Domain, Field, FunctionGraph, InstrKind, Point, PointLight, Type, Value, evaluate},
};

/// Samples across a texel, and down it.
const SAMPLES: u32 = 2;

/// From how many sides, round it, a billboard shows a thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Views {
    /// The front, however it's looked at.
    Front,
    /// Front, right, back and left.
    Four,
    /// Those, and from each corner between two.
    Eight,
}

/// A view's right, up and towards the eye, in the object's space.
type Axes = [Vec3; 3];

/// From above, its back at the top of the picture.
const TOP: Axes = [Vec3::X, Vec3::NEG_Z, Vec3::Y];

/// The widest picture every GPU takes.
const WIDEST: u32 = 8192;

impl Views {
    /// As a file writes them (and [`SpriteDraw`](crate)'s `views`).
    pub const NAMES: [(&'static str, Views); 3] = [("front", Views::Front), ("four", Views::Four), ("eight", Views::Eight)];

    pub fn named(name: &str) -> Option<Self> {
        Self::NAMES.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
    }

    pub fn name(self) -> &'static str {
        Self::NAMES.iter().find(|(_, v)| *v == self).map_or("", |(n, _)| n)
    }

    /// Each view's axes, from the front round by its right, then `top`'s: the
    /// order the card's shader counts them in (okami-visual `sprite/prelude.wgsl`).
    fn axes(self, top: bool) -> Vec<Axes> {
        // (Written out, so what's seen edge on is exactly that.)
        const D: f32 = std::f32::consts::FRAC_1_SQRT_2;
        const ROUND: [(f32, f32); 8] = [(0.0, 1.0), (D, D), (1.0, 0.0), (D, -D), (0.0, -1.0), (-D, -D), (-1.0, 0.0), (-D, D)];
        let apart = match self {
            Self::Front => 8,
            Self::Four => 2,
            Self::Eight => 1,
        };
        let round = ROUND.iter().step_by(apart).map(|&(x, z)| [Vec3::new(z, 0.0, -x), Vec3::Y, Vec3::new(x, 0.0, z)]);
        round.chain(top.then_some(TOP)).collect()
    }
}

/// A texture to read, each level half the one before.
pub struct Mips(Vec<Field>);

impl Mips {
    pub fn new(field: Field) -> Self {
        let mut levels = vec![field];
        while let Some(last) = levels.last().filter(|f| f.width > 1 || f.height > 1) {
            let (w, h) = ((last.width / 2).max(1), (last.height / 2).max(1));
            let floats = |x: u32, y: u32| match last.at(x.min(last.width - 1), y.min(last.height - 1)) {
                Value::Float { v, .. } => v,
                _ => Vec4::ZERO,
            };
            let texels = (0..h).flat_map(|y| (0..w).map(move |x| (2 * x, 2 * y)));
            let data: Vec<f32> = texels
                .flat_map(|(x, y)| {
                    let sum = floats(x, y) + floats(x + 1, y) + floats(x, y + 1) + floats(x + 1, y + 1);
                    (sum * 0.25).to_array()
                })
                .collect();
            levels.push(Field { ty: Type::Vec4, width: w, height: h, data: data.into() });
        }
        Self(levels)
    }

    pub fn of_rgba8(texture: &Rgba8) -> Option<Self> {
        let image = RgbaImage::from_raw(texture.width, texture.height, texture.levels.first()?.clone())?;
        Some(Self::new(super::generator::texels_field(&image, texture.srgb)))
    }

    /// At `uv`, where a sample covers `area` of the texture (1: all of it).
    fn sample(&self, uv: Vec2, area: f32) -> Vec4 {
        let Some(whole) = self.0.first().filter(|_| uv.is_finite()) else { return Vec4::ONE };
        let texels = area * whole.width as f32 * whole.height as f32;
        let level = (0.5 * texels.max(1.0).log2()).round() as usize;
        match self.0[level.min(self.0.len() - 1)].sample(uv) {
            Value::Float { v, .. } => v,
            _ => Vec4::ONE,
        }
    }
}

/// A material to draw in.
pub struct Surface {
    pub compiled: CompiledMaterial,
    pub double_sided: bool,
    pub blend: BlendMode,
    /// By slot; `None`: white.
    pub textures: Vec<Option<Arc<Mips>>>,
}

/// Whether the WGSL function `f` shades: then here it's its base colour.
fn shades(f: &FunctionGraph) -> bool {
    let has = |name: &str| f.inputs.iter().any(|i| i.name == name && i.ty == Type::Vec3);
    has("base_color") && has("normal")
}

/// A function of the engine's written in WGSL, which [`call`] does here.
fn known(f: &FunctionGraph) -> Option<&str> {
    let name = f.wgsl.as_ref()?.name.as_str();
    let name = name.rfind('_').map_or(name, |at| &name[..at]);
    ["sample_inside", "triplanar"].into_iter().find(|n| *n == name)
}

impl Surface {
    /// Why it can't be drawn here.
    pub fn check(&self) -> Result<(), String> {
        if self.compiled.domain != Domain::Shader(crate::ShaderKind::Mesh) {
            return Err(format!("a `{}` material, not a mesh's", self.compiled.domain));
        }
        for f in &self.compiled.functions {
            let Some(wgsl) = f.wgsl.as_ref().filter(|w| w.cpu.is_none()) else { continue };
            if !shades(f) && known(f).is_none() {
                return Err(format!(
                    "its function `{}` is WGSL, which the content build can't run: write it in Rust or as a graph (a shading model, with a `base_color` and a `normal`, is fine)",
                    wgsl.name.rfind('_').map_or(wgsl.name.as_str(), |at| &wgsl.name[..at])
                ));
            }
        }
        Ok(())
    }

    /// Whether the scene's lights shade it.
    fn lit(&self) -> bool {
        fn lights(block: &[graph::Instr]) -> bool {
            block.iter().any(|i| match &i.kind {
                InstrKind::ForEach { .. } => true,
                InstrKind::Branch { then, otherwise, .. } => lights(then) || lights(otherwise),
                _ => false,
            })
        }
        self.compiled.functions.iter().any(|f| f.wgsl.as_ref().is_some_and(|w| w.cpu.is_none()) && shades(f))
            || self.compiled.stages().any(|(_, stage)| lights(&stage.block))
    }
}

/// A mesh to draw: what, in what, where.
pub struct Shape {
    pub mesh: Arc<MeshGeometry>,
    pub surface: Arc<Surface>,
    pub place: Affine3A,
    pub color: Vec4,
}

/// What a billboard shows: its views side by side.
pub struct Capture {
    /// sRGB, without the scene's light; alpha 0 where nothing is.
    pub color: RgbaImage,
    /// Which way what's seen faces, in the object's space (0..1 for -1..1);
    /// alpha 0 where the lights don't count (its material is unlit).
    pub normal: RgbaImage,
    /// One view's size, in metres, and where in it the object's origin is.
    pub size: Vec2,
    pub anchor: Vec2,
}

/// A vertex, placed.
struct Corner {
    world: Vec3,
    local: Vec3,
    world_normal: Vec3,
    normal: Vec3,
    tangent: Vec3,
    bitangent: Vec3,
    uv: Vec2,
}

struct Placed<'a> {
    surface: &'a Surface,
    color: Vec4,
    lit: bool,
    corners: Vec<Corner>,
    indices: &'a [u32],
}

fn place(shape: &Shape) -> Placed<'_> {
    let vertex = |position: [f32; 3], normal: [f32; 3], tangent: [f32; 4], uv: [f32; 2]| {
        let (position, normal, uv) = (Vec3::from(position), Vec3::from(normal), Vec2::from(uv));
        let along = Vec4::from(tangent);
        let turned = |v: Vec3| shape.place.transform_vector3(v).normalize_or_zero();
        let corner = |local: Vec3, normal: Vec3| {
            let (world_normal, tangent) = (turned(normal), turned(along.truncate()));
            let bitangent = world_normal.cross(tangent) * if along.w < 0.0 { -1.0 } else { 1.0 };
            Corner { world: shape.place.transform_point3(local), local, world_normal, normal, tangent, bitangent, uv }
        };
        let still = corner(position, normal);
        // A material may move its vertices (as they stand at the start of time).
        let moves = |name: &str| shape.surface.compiled.vertex.as_ref().is_some_and(|v| v.outputs.iter().any(|(n, _)| n == name));
        if !moves("offset") && !moves("normal") {
            return still;
        }
        let read = |slot: u32, uv: Vec2| texture(&shape.surface, slot, uv, 0.0);
        let point = inputs(Point { textures: Some(&read), ..Point::default() }, &still, shape.color, Vec3::Z, true);
        let out = evaluate(&shape.surface.compiled, &point);
        let normal = out.get("normal").map_or(normal, Value::as_vec3);
        corner(position + out.get("offset").map_or(Vec3::ZERO, Value::as_vec3), normal)
    };
    let (corners, indices) = match &*shape.mesh {
        MeshGeometry::Static(m) => (m.vertices.iter().map(|v| vertex(v.position, v.normal, v.tangent, v.uv)).collect(), &m.indices),
        MeshGeometry::Skinned(m) => (m.vertices.iter().map(|v| vertex(v.position, v.normal, v.tangent, v.uv)).collect(), &m.indices),
    };
    Placed { surface: &shape.surface, color: shape.color, lit: shape.surface.lit(), corners, indices }
}

fn texture(surface: &Surface, slot: u32, uv: Vec2, area: f32) -> Vec4 {
    surface.textures.get(slot as usize).and_then(Option::as_ref).map_or(Vec4::ONE, |t| t.sample(uv, area))
}

/// `point` with the stage inputs of `at`, seen from `eye`'s way.
fn inputs<'a>(mut point: Point<'a>, at: &Corner, color: Vec4, eye: Vec3, front: bool) -> Point<'a> {
    let mut set = |name: &str, value: Value| match point.inputs.get_mut(name) {
        Some(old) => *old = value,
        None => drop(point.inputs.insert(name.to_owned(), value)),
    };
    set("uv", Value::vec2(at.uv));
    set("position", Value::vec3(at.local));
    set("normal", Value::vec3(at.normal));
    set("world_position", Value::vec3(at.world));
    set("world_normal", Value::vec3(at.world_normal));
    set("world_tangent", Value::vec3(at.tangent));
    set("world_bitangent", Value::vec3(at.bitangent));
    set("view_dir", Value::vec3(eye));
    set("camera_position", Value::vec3(at.world + eye * 100.0));
    set("vertex_color", Value::vec4(color));
    set("front_facing", Value::Bool(front));
    point
}

/// What a WGSL function gives here (see the [module docs](self)).
fn call(f: &FunctionGraph, args: &[Value], read: &dyn Fn(u32, Vec2) -> Vec4, normal: &Cell<Option<Vec3>>) -> Option<Vec<Value>> {
    let arg = |name: &str| f.inputs.iter().position(|i| i.name == name).and_then(|at| args.get(at)).copied();
    if shades(f) {
        normal.set(Some(arg("normal")?.as_vec3()));
        let color = Value::vec3(arg("base_color")?.as_vec3());
        return Some(f.outputs.iter().map(|_| color).collect());
    }
    let slot = arg("texture")?.as_f32() as u32;
    match known(f)? {
        "sample_inside" => Some(vec![Value::vec4(read(slot, arg("uv")?.as_vec2()))]),
        _ => {
            let weights = arg("normal")?.as_vec3().abs().powf(arg("sharpness")?.as_f32());
            let weights = weights / weights.element_sum().max(1e-6);
            let p = arg("position")?.as_vec3() * arg("scale")?.as_f32();
            let along = |a: f32, b: f32, weight: f32| read(slot, Vec2::new(a, b)) * weight;
            Some(vec![Value::vec4(along(p.z, p.y, weights.x) + along(p.x, p.z, weights.y) + along(p.x, p.y, weights.z))])
        }
    }
}

/// A view's picture as it's drawn: where things are on it, in samples.
struct Side {
    right: Vec3,
    up: Vec3,
    eye: Vec3,
    /// Samples across and down.
    size: (u32, u32),
    /// Samples a metre.
    scale: Vec2,
    /// Where (0, 0) of `right` and `up` is.
    origin: Vec2,
}

impl Side {
    fn at(&self, p: Vec3) -> Vec2 {
        Vec2::new(self.origin.x + p.dot(self.right) * self.scale.x, self.origin.y - p.dot(self.up) * self.scale.y)
    }
}

/// A triangle over a sample.
struct Hit {
    x: u32,
    depth: f32,
    shape: u32,
    triangle: u32,
    weights: Vec3,
    /// What part of a uv square a sample covers.
    area: f32,
}

/// What a texel sums up: its colour and normal by how much of it they fill.
#[derive(Clone, Copy, Default)]
struct Sum {
    color: Vec3,
    normal: Vec3,
    lit: f32,
    alpha: f32,
}

/// `shapes` from each of `views`, and from above if `top`, the longer side of one `size` texels.
pub fn capture(shapes: &[Shape], views: Views, top: bool, size: u32) -> Result<Capture, String> {
    for shape in shapes {
        shape.surface.check()?;
    }
    let placed: Vec<Placed> = shapes.par_iter().map(place).collect();
    let used = || placed.iter().flat_map(|p| p.indices.iter().map(|&i| p.corners[i as usize].world));
    if used().next().is_none() {
        return Err("no meshes to draw".into());
    }
    if used().any(|p| !p.is_finite()) {
        return Err("a mesh with a vertex nowhere".into());
    }
    // One size for every view, about the axis they turn round.
    let axes = views.axes(top);
    let (reach, low, high) = used().fold((0.0f32, f32::MAX, f32::MIN), |(reach, low, high), p| {
        let across = axes.iter().map(|[right, ..]| p.dot(*right).abs()).fold(reach, f32::max);
        (across.max(if top { p.z.abs() } else { 0.0 }), low.min(p.y), high.max(p.y))
    });
    let (wide, tall) = ((2.0 * reach).max(1e-3), (high - low).max(1e-3));
    // A margin: a smaller mip blends a texel with those round it, the next view's too.
    let margin = (size / 32).max(2);
    let inside = size - 2 * margin;
    let texel = wide.max(tall) / inside as f32;
    let texels = |metres: f32| (((metres / texel).ceil() as u32).max(1) + 2 * margin).next_multiple_of(4);
    let (w, h) = (texels(wide), texels(tall));
    let metres = Vec2::new(w as f32, h as f32) * texel;
    let bottom = (low + high - metres.y) * 0.5;

    if w * axes.len() as u32 > WIDEST {
        return Err(format!("{} views of {size} texels are too wide a picture: a `size` of up to {}", axes.len(), WIDEST / axes.len() as u32 / 4 * 4 - 4));
    }
    let mut sums = vec![Sum::default(); (w * h) as usize * axes.len()];
    let across = w as usize * axes.len();
    for (at, &[right, up, eye]) in axes.iter().enumerate() {
        let size = (w * SAMPLES, h * SAMPLES);
        let samples = Vec2::new(size.0 as f32, size.1 as f32);
        // From above it's as deep as it's wide, on a picture as tall as the others.
        let (scale, origin) = if up == Vec3::Y {
            (samples / metres, Vec2::new(samples.x * 0.5, samples.y + bottom * samples.y / metres.y))
        } else {
            (samples / metres.x, samples * 0.5)
        };
        let side = Side { right, up, eye, size, scale, origin };
        for (y, row) in draw(&placed, &side).into_iter().enumerate() {
            let start = y * across + at * w as usize;
            sums[start..start + w as usize].copy_from_slice(&row);
        }
    }

    let (width, height) = (w * axes.len() as u32, h);
    let whole = (SAMPLES * SAMPLES) as f32;
    let sums = filled(sums, width as usize);
    let texels = |of: &dyn Fn(&Sum) -> Vec4| {
        let bytes = sums.iter().flat_map(|s| of(s).to_array().map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)).collect();
        RgbaImage::from_raw(width, height, bytes).ok_or("a picture of the wrong size")
    };
    let color = texels(&|s| (s.color / s.alpha.max(1e-6)).map(graph::linear_to_srgb).extend((s.alpha / whole).min(1.0)))?;
    let normal = texels(&|s| (s.normal.normalize_or(Vec3::Z) * 0.5 + 0.5).extend(s.lit / s.alpha.max(1e-6)))?;
    let anchor = Vec2::new(0.5, -bottom / metres.y);
    Ok(Capture { color, normal, size: metres, anchor })
}

/// One view's texels, a row at a time.
fn draw(placed: &[Placed], side: &Side) -> Vec<Vec<Sum>> {
    // What's over each row of samples.
    let mut rows: Vec<Vec<Hit>> = (0..side.size.1).map(|_| Vec::new()).collect();
    for (shape, p) in placed.iter().enumerate() {
        // (Additive: light, with nothing behind it known.)
        if p.surface.blend == BlendMode::Additive {
            continue;
        }
        for (triangle, t) in p.indices.as_chunks::<3>().0.iter().enumerate() {
            let corners = t.map(|i| &p.corners[i as usize]);
            let [a, b, c] = corners.map(|c| side.at(c.world));
            // (y goes down: what faces the eye turns the other way.)
            let double = (b - a).perp_dot(c - a);
            if double == 0.0 || (double > 0.0 && !p.surface.double_sided) {
                continue;
            }
            let uvs = (corners[1].uv - corners[0].uv).perp_dot(corners[2].uv - corners[0].uv);
            let area = (uvs / double).abs();
            let depths = Vec3::from(corners.map(|c| c.world.dot(side.eye)));
            let (min, max) = (a.min(b).min(c), a.max(b).max(c));
            // The samples whose middles are between two edges.
            let range = |lo: f32, hi: f32, n: u32| (lo - 0.5).ceil().max(0.0) as u32..((hi - 0.5).floor() + 1.0).clamp(0.0, n as f32) as u32;
            for y in range(min.y, max.y, side.size.1) {
                for x in range(min.x, max.x, side.size.0) {
                    let at = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                    let weights = Vec3::new((b - at).perp_dot(c - at), (c - at).perp_dot(a - at), (a - at).perp_dot(b - at)) / double;
                    if weights.min_element() >= 0.0 {
                        let depth = weights.dot(depths);
                        rows[y as usize].push(Hit { x, depth, shape: shape as u32, triangle: triangle as u32, weights, area });
                    }
                }
            }
        }
    }
    let rows: Vec<Vec<Sum>> = rows.into_par_iter().map(|hits| shade_row(placed, side, hits)).collect();
    rows.chunks(SAMPLES as usize)
        .map(|rows| {
            let mut texels = vec![Sum::default(); (side.size.0 / SAMPLES) as usize];
            for (x, s) in rows.iter().flat_map(|row| row.iter().enumerate()) {
                add(&mut texels[x / SAMPLES as usize], s, 1.0);
            }
            texels
        })
        .collect()
}

fn add(to: &mut Sum, s: &Sum, by: f32) {
    to.color += s.color * by;
    to.normal += s.normal * by;
    to.lit += s.lit * by;
    to.alpha += s.alpha * by;
}

/// A row of samples, each from the nearest thing over it back to the first
/// that hides the rest.
fn shade_row(placed: &[Placed], side: &Side, mut hits: Vec<Hit>) -> Vec<Sum> {
    hits.sort_by(|a, b| a.x.cmp(&b.x).then(b.depth.total_cmp(&a.depth)).then((a.shape, a.triangle).cmp(&(b.shape, b.triangle))));
    let mut row = vec![Sum::default(); side.size.0 as usize];
    let mut given = std::collections::HashMap::new();
    for hit in &hits {
        let sum = &mut row[hit.x as usize];
        let left = 1.0 - sum.alpha;
        if left < 0.01 {
            continue;
        }
        let p = &placed[hit.shape as usize];
        let at = hit.triangle as usize * 3;
        let corners = [0, 1, 2].map(|k| &p.corners[p.indices[at + k] as usize]);
        let mix = |of: fn(&Corner) -> Vec3| of(corners[0]) * hit.weights.x + of(corners[1]) * hit.weights.y + of(corners[2]) * hit.weights.z;
        let corner = Corner {
            world: mix(|c| c.world),
            local: mix(|c| c.local),
            world_normal: mix(|c| c.world_normal).normalize_or(side.eye),
            normal: mix(|c| c.normal),
            tangent: mix(|c| c.tangent).normalize_or_zero(),
            bitangent: mix(|c| c.bitangent).normalize_or_zero(),
            uv: mix(|c| c.uv.extend(0.0)).truncate(),
        };
        let [a, b, c] = corners.map(|c| side.at(c.world));
        let front = (b - a).perp_dot(c - a) < 0.0;
        let read = |slot: u32, uv: Vec2| texture(p.surface, slot, uv, hit.area);
        let normal = Cell::new(None);
        let calls = |f: &FunctionGraph, args: &[Value]| call(f, args, &read, &normal);
        // A graph going over the lights itself finds one, right above the surface.
        let light = PointLight {
            directional: true,
            position: Vec3::ZERO,
            color: Vec3::ONE,
            intensity: 1.0,
            direction: -corner.world_normal,
            range: 1.0,
        };
        let point = Point { inputs: std::mem::take(&mut given), lights: vec![light], textures: Some(&read), calls: Some(&calls), ..Point::default() };
        let point = inputs(point, &corner, p.color, side.eye, front);
        let out = evaluate(&p.surface.compiled, &point);
        given = point.inputs;
        if out.get("discard").is_some_and(Value::as_bool) {
            continue;
        }
        let color = out.get("color").copied().unwrap_or(Value::vec3(Vec3::ONE));
        let alpha = match p.surface.blend {
            BlendMode::Opaque => 1.0,
            _ => match (out.get("opacity"), color.floats()) {
                (Some(opacity), _) => opacity.as_f32(),
                (None, &[_, _, _, a]) => a,
                _ => 1.0,
            },
        };
        let color = color.as_vec3();
        let alpha = if alpha.is_finite() { alpha.clamp(0.0, 1.0) * left } else { 0.0 };
        let shown = Sum {
            color: if color.is_finite() { color.max(Vec3::ZERO) } else { Vec3::ZERO },
            normal: normal.get().filter(|n| n.is_finite()).unwrap_or(corner.world_normal),
            lit: if p.lit { 1.0 } else { 0.0 },
            alpha: 1.0,
        };
        add(sum, &shown, alpha);
    }
    row
}

/// `sums` with the texels nothing is in given the colour and normal of what's
/// nearest (not its alpha): what's read between two texels, or from a smaller mip, mixes them in.
fn filled(sums: Vec<Sum>, width: usize) -> Vec<Sum> {
    let height = sums.len() / width.max(1);
    if width <= 1 && height <= 1 {
        return sums;
    }
    let (w, h) = (width.div_ceil(2), height.div_ceil(2));
    let mut half = vec![Sum::default(); w * h];
    for (i, s) in sums.iter().enumerate() {
        add(&mut half[i / width / 2 * w + i % width / 2], s, 1.0);
    }
    let half = filled(half, w);
    let from = |i: usize| half[i / width / 2 * w + i % width / 2];
    let fill = |(i, s): (usize, Sum)| {
        if s.alpha > 0.0 {
            return s;
        }
        // (So little alpha that it's stored as none.)
        let (near, tiny) = (from(i), 1e-5);
        let by = tiny / near.alpha.max(1e-12);
        Sum { color: near.color * by, normal: near.normal * by, lit: near.lit * by, alpha: near.alpha * by }
    };
    sums.into_iter().enumerate().map(fill).collect()
}

/// `image` and its smaller levels, each with as much of it over half opaque as
/// the whole has: else a tree thins out as it gets smaller.
pub fn levels_as_full(image: RgbaImage) -> Vec<Vec<u8>> {
    let solid = |texels: &[u8], by: f32| {
        let over = texels.as_chunks::<4>().0.iter().filter(|t| f32::from(t[3]) * by >= 127.5).count();
        over as f32 / (texels.len() / 4) as f32
    };
    let mut levels = mip_levels(image, true);
    let want = solid(&levels[0], 1.0);
    for level in levels.iter_mut().skip(1) {
        let (mut low, mut high) = (0.25, 4.0);
        for _ in 0..12 {
            let by = (low + high) * 0.5;
            if solid(level, by) < want { low = by } else { high = by }
        }
        for texel in level.as_chunks_mut::<4>().0 {
            texel[3] = (f32::from(texel[3]) * high).round().min(255.0) as u8;
        }
    }
    levels
}

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    #[test]
    fn empty_texels_take_the_nearest_colour() {
        let mut sums = vec![Sum::default(); 64];
        sums[9] = Sum { color: Vec3::X * 4.0, normal: Vec3::Y * 4.0, lit: 4.0, alpha: 4.0 };
        for (i, s) in filled(sums, 8).iter().enumerate() {
            assert!((s.color / s.alpha).distance(Vec3::X) < 1e-3, "{i}: {}", s.color / s.alpha);
            assert_eq!(s.alpha > 1e-4, i == 9);
        }
    }

    #[test]
    fn smaller_levels_stay_as_solid() {
        // Thin stems: on their own, averaged away.
        let image = RgbaImage::from_fn(64, 64, |x, _| Rgba([0, 90, 0, if x % 4 == 0 { 255 } else { 0 }]));
        for level in levels_as_full(image).iter().take(5) {
            let solid = level.as_chunks::<4>().0.iter().filter(|t| t[3] >= 128).count() * 4;
            assert!(solid * 4 >= level.len() / 2, "{solid} of {}", level.len());
        }
    }
}
