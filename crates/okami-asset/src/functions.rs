//! **Material functions written in Rust** (docs/design/materials.md §2.5):
//! the engine's that need nothing from a scene, `engine:functions/noise`
//! and the like. They run in two places from one source: compiled by Rust
//! where textures are baked, on the CPU, and in the WGSL
//! `#[material_functions]` writes from them in materials' shaders.
//!
//! In such a module: functions (`pub`: a material's to call; others help),
//! structs (a function returning one has an output per field), constants.
//! In a function: `let`, `let mut`, `if`, `for i in 0..5` (a shader gets
//! each step written out), numbers and vectors, swizzles (`v.xy()`), a
//! `u32`'s `^`, `^=`, `>>`, `wrapping_add` and `wrapping_mul`, and
//! the maths of [`math`], named and typed as WGSL's. Anything else is an error where it's
//! written. An `if` used as a value computes both its sides in a shader.
//!
//! What needs the scene's lights or a texture is written in WGSL
//! (`content/functions/lambert.wgsl`, `triplanar.wgsl`).
//!
//! A change to what one computes changes the textures and shaders made
//! with it: raise `GeneratorImporter::VERSION`, so projects build theirs
//! again.

use glam::{Vec2, Vec3, Vec4};
pub use okami_material_derive::material_functions;

use crate::graph::Value;

pub mod math;

/// One of a module's functions, as `#[material_functions]` lists it.
#[derive(Debug)]
pub struct RustFunction {
    pub name: &'static str,
    /// The function, and what it uses, as a `.wgsl` file would have them:
    /// its inputs, defaults and outputs are read from it as from one.
    pub wgsl: &'static str,
    /// The Rust, to show.
    pub source: &'static str,
    /// Run here: its inputs in order, its outputs in order.
    pub run: fn(&[Value]) -> Vec<Value>,
}

/// What goes in and comes out of a function.
pub trait Argument: Sized {
    fn from_value(value: Value) -> Self;
    fn into_value(self) -> Value;
}

/// What a function returns: a value, or a struct of them.
pub trait Returned {
    fn into_values(self) -> Vec<Value>;
}

macro_rules! argument {
    ($($ty:ty: $from:expr, $into:expr;)*) => {$(
        impl Argument for $ty {
            fn from_value(value: Value) -> Self {
                ($from)(value)
            }

            fn into_value(self) -> Value {
                ($into)(self)
            }
        }

        impl Returned for $ty {
            fn into_values(self) -> Vec<Value> {
                vec![self.into_value()]
            }
        }
    )*};
}

argument! {
    f32: |v: Value| v.as_f32(), Value::f32;
    Vec2: |v: Value| v.as_vec2(), Value::vec2;
    Vec3: |v: Value| v.as_vec3(), Value::vec3;
    Vec4: |v: Value| v.widen(4), Value::vec4;
    bool: |v: Value| v.as_bool(), Value::Bool;
}

#[material_functions]
pub mod engine {
    use super::math::*;

    /// No lighting: the colour as it is.
    #[output(color)]
    pub fn unlit(color: Vec3) -> Vec3 {
        color
    }

    /// How much light a surface reflects at an angle (Schlick's Fresnel): f0
    /// head-on (0.04 for most non-metals), rising to 1 at a grazing angle.
    /// `cos_theta`: of the angle to the surface's normal (or half vector).
    #[output(fresnel)]
    pub fn fresnel_schlick(f0: Vec3, cos_theta: f32) -> Vec3 {
        // 0 head-on, 1 edge-on.
        let edge = pow(1.0 - saturate(cos_theta), 5.0);
        f0 + (1.0 - f0) * edge
    }

    /// A glow at the silhouette: 0 where the surface faces the eye, 1 where it
    /// turns away. Higher `power`: a thinner rim.
    #[output(rim)]
    pub fn rim(
        #[default(3.0)] power: f32,
        #[default(world_normal)] normal: Vec3,
        #[default(view_dir)] view: Vec3,
    ) -> f32 {
        pow(1.0 - saturate(dot(normal, view)), power)
    }

    /// A normal map's texel (its rgb, 0..1, not sRGB), turned into a world-space
    /// normal along the mesh's tangents. `strength`: 0 flat, 1 as the map says.
    ///
    /// Maps are "green up" (OpenGL, glTF, Blender): green is toward the top of
    /// the image, which is where v gets smaller. For "green down" (DirectX)
    /// maps, flip the green channel first (`1 - g`).
    #[output(normal)]
    pub fn normal_from_map(
        texel: Vec3,
        #[default(1.0)] strength: f32,
        #[default(world_normal)] normal: Vec3,
        #[default(world_tangent)] tangent: Vec3, // where u grows
        #[default(world_bitangent)] bitangent: Vec3, // where v grows
    ) -> Vec3 {
        // 0..1 colour to a -1..1 direction.
        let ts = texel * 2.0 - 1.0;
        // Toward straight up as the strength goes to 0, so 0 is flat whatever the map.
        let z = mix(1.0, ts.z, strength);
        normalize(tangent * (ts.x * strength) + bitangent * (ts.y * -strength) + normal * z)
    }

    /// A number moved from one range to another: from_low to to_low, from_high
    /// to to_high, in proportion between (and beyond).
    #[output(x)]
    pub fn remap(
        x: f32,
        #[default(0.0)] from_low: f32,
        #[default(1.0)] from_high: f32,
        #[default(0.0)] to_low: f32,
        #[default(1.0)] to_high: f32,
    ) -> f32 {
        let t = (x - from_low) / (from_high - from_low);
        to_low + t * (to_high - to_low)
    }

    /// Texture coordinates turned around a centre, anticlockwise by `angle`
    /// (radians).
    #[output(uv)]
    pub fn rotate_uv(#[default(uv)] uv: Vec2, angle: f32, #[default([0.5, 0.5])] center: Vec2) -> Vec2 {
        let d = uv - center;
        let c = cos(angle);
        let s = sin(angle);
        center + vec2(d.x * c - d.y * s, d.x * s + d.y * c)
    }

    /// A colour as images store it (sRGB) to light's own scale (linear), where
    /// adding and multiplying are right. Textures marked sRGB are converted when
    /// sampled: this is for the rest.
    #[output(color)]
    pub fn srgb_to_linear(color: Vec3) -> Vec3 {
        let low = color / 12.92;
        let high = pow((color + 0.055) / 1.055, Vec3::splat(2.4));
        // The straight part below 0.04045, the curve above.
        mix(high, low, step(color, Vec3::splat(0.04045)))
    }

    /// A colour on light's own scale (linear) to how images store it (sRGB).
    /// The screen's target converts what a material outputs: this is for values
    /// that must look sRGB themselves.
    #[output(color)]
    pub fn linear_to_srgb(color: Vec3) -> Vec3 {
        let low = color * 12.92;
        let high = pow(max(color, Vec3::ZERO), Vec3::splat(0.41666667)) * 1.055 - 0.055;
        // The straight part below 0.0031308, the curve above.
        mix(high, low, step(color, Vec3::splat(0.0031308)))
    }

    /// What `hash2` starts from: a number's bits, 0 and -0 the same.
    fn seed(x: f32) -> u32 {
        let bits = if x == 0.0 { 0u32 } else { bits(x) };
        // A whole number's lower bits are all 0.
        bits ^ (bits >> 16u32)
    }

    /// A number 0..1 that looks random, the same for the same point: what noise
    /// is made of.
    #[output(hash)]
    pub fn hash(p: Vec2) -> f32 {
        hash2(p).x
    }

    /// Two pseudo-random numbers in 0..1 from a 2D point: the same point always
    /// the same pair, neighbouring points unrelated (a random point in a cell,
    /// a random colour per tile).
    #[output(hash)]
    pub fn hash2(p: Vec2) -> Vec2 {
        // Whole numbers only (PCG2D: Jarzynski and Olano, "Hash Functions for
        // GPU Rendering", 2020): every GPU makes the same of them.
        let mut x = seed(p.x).wrapping_mul(1664525u32).wrapping_add(1013904223u32);
        let mut y = seed(p.y).wrapping_mul(1664525u32).wrapping_add(1013904223u32);
        x = x.wrapping_add(y.wrapping_mul(1664525u32));
        y = y.wrapping_add(x.wrapping_mul(1664525u32));
        x ^= x >> 16u32;
        y ^= y >> 16u32;
        x = x.wrapping_add(y.wrapping_mul(1664525u32));
        y = y.wrapping_add(x.wrapping_mul(1664525u32));
        x ^= x >> 16u32;
        y ^= y >> 16u32;
        // The upper 24 bits, as many as a number holds, over 2^24.
        vec2((x >> 8u32) as f32, (y >> 8u32) as f32) * 5.9604645e-8
    }

    pub struct Noise {
        /// A random height at each grid corner, blended: 0..1, blocky.
        pub value: f32,
        /// A random slope at each corner (Perlin's): about -1..1, rounder.
        pub gradient: f32,
    }

    /// A corner's slope, a direction from its hash, dotted with the way to p.
    fn slope(hash: f32, to_p: Vec2) -> f32 {
        let angle = hash * TAU;
        dot(vec2(cos(angle), sin(angle)), to_p)
    }

    /// Smooth noise over a plane, on a grid of one cell per unit of p (scale p
    /// for bigger or smaller blobs), of two kinds.
    pub fn noise(p: Vec2) -> Noise {
        let cell = floor(p);
        let f = fract(p);
        // Smoothed position in the cell, so cells meet without creases.
        let s = f * f * (3.0 - f * 2.0);
        let h00 = hash(cell);
        let h10 = hash(cell + vec2(1.0, 0.0));
        let h01 = hash(cell + vec2(0.0, 1.0));
        let h11 = hash(cell + vec2(1.0, 1.0));
        let g00 = slope(h00, f);
        let g10 = slope(h10, f - vec2(1.0, 0.0));
        let g01 = slope(h01, f - vec2(0.0, 1.0));
        let g11 = slope(h11, f - vec2(1.0, 1.0));
        Noise {
            value: mix(mix(h00, h10, s.x), mix(h01, h11, s.x), s.y),
            gradient: SQRT_2 * mix(mix(g00, g10, s.x), mix(g01, g11, s.x), s.y),
        }
    }

    pub struct Fbm {
        /// From value noise, 0..1.
        pub value: f32,
        /// From gradient noise, about -1..1, rounder.
        pub gradient: f32,
    }

    /// Fractal noise: five octaves of `noise`, each `lacunarity` times finer
    /// and `gain` times fainter than the one before, added (clouds, terrain,
    /// grime). One cell per unit of p at the coarsest.
    pub fn fbm(p: Vec2, #[default(0.5)] gain: f32, #[default(2.0)] lacunarity: f32) -> Fbm {
        let mut value = 0.0;
        let mut gradient = 0.0;
        let mut weight = 0.0;
        let mut frequency = 1.0;
        let mut amplitude = 1.0;
        for octave in 0..5 {
            // Each octave is offset, so their grids don't line up.
            let n = noise(p * frequency + vec2(17.3, 9.1) * octave as f32);
            value += n.value * amplitude;
            gradient += n.gradient * amplitude;
            weight += amplitude;
            frequency *= lacunarity;
            amplitude *= gain;
        }
        // By the octaves' weights, to keep the sum in range.
        Fbm { value: value / weight, gradient: gradient / weight }
    }

    pub struct Voronoi {
        /// To the nearest point (0 at a point, about 0..1).
        pub distance: f32,
        /// The second-nearest's distance less the nearest's: 0 on the line
        /// between two cells (cracks, mortar).
        pub edge: f32,
        /// Two random numbers in 0..1 for the nearest point's cell (a colour
        /// per cell).
        pub id: Vec2,
    }

    /// Cells (Worley/Voronoi noise): a random point in each cell of a grid of
    /// one cell per unit of p, and how far p is from the nearest ones (stones,
    /// scales, cracks, foam). `jitter` 0: the point is its cell's centre (a
    /// grid); 1: anywhere in it.
    pub fn voronoi(p: Vec2, #[default(1.0)] jitter: f32) -> Voronoi {
        let cell = floor(p);
        let mut nearest = 1e9;
        let mut second = 1e9;
        let mut id = Vec2::ZERO;
        for y in -1..=1 {
            for x in -1..=1 {
                let c = cell + vec2(x as f32, y as f32);
                let h = hash2(c);
                let d = distance(p, c + (0.5 + (h - 0.5) * jitter));
                if d < nearest {
                    second = nearest;
                    nearest = d;
                    id = h;
                } else {
                    second = min(second, d);
                }
            }
        }
        Voronoi { distance: nearest, edge: second - nearest, id }
    }

    /// A checkerboard: 0 and 1 in alternating squares, `cells` across and down
    /// the 0..1 square of `uv`. Use it as mix's t between two colours.
    #[output(value)]
    pub fn checker(#[default(uv)] uv: Vec2, #[default([8.0, 8.0])] cells: Vec2) -> f32 {
        let cell = floor(uv * cells);
        fract((cell.x + cell.y) * 0.5) * 2.0
    }

    pub struct Tile {
        /// The tile's own 0..1 coordinates.
        pub uv: Vec2,
        /// Which tile: whole numbers from 0 (for a hash: a random value per tile).
        pub cell: Vec2,
    }

    /// `uv` repeated `count` times across and down.
    pub fn tile(#[default(uv)] uv: Vec2, #[default([4.0, 4.0])] count: Vec2) -> Tile {
        let scaled = uv * count;
        Tile { uv: fract(scaled), cell: floor(scaled) }
    }

    pub struct Bricks {
        /// 1 on a brick, 0 in the mortar (soft over `softness`).
        pub brick: f32,
        /// Which brick (whole numbers; for a hash, a colour per brick).
        pub cell: Vec2,
        /// The brick's own 0..1 coordinates.
        pub uv: Vec2,
    }

    /// A brick wall over the 0..1 square of `uv`: `count` bricks across and
    /// rows down, every other row shifted by `offset` of a brick, `mortar` (in
    /// uv) between them.
    pub fn bricks(
        #[default(uv)] uv: Vec2,
        #[default([4.0, 8.0])] count: Vec2,
        #[default(0.01)] mortar: f32,
        #[default(0.5)] offset: f32,
        #[default(0.002)] softness: f32,
    ) -> Bricks {
        let row = floor(uv.y * count.y);
        // 0 on even rows, 1 on odd ones.
        let odd = fract(row * 0.5) * 2.0;
        let shifted = uv * count + vec2(odd * offset, 0.0);
        let within = fract(shifted);
        // How far (in uv) to the brick's nearest side.
        let edge = min(within, 1.0 - within) / count;
        Bricks {
            brick: smoothstep(mortar - softness, mortar + softness, min(edge.x, edge.y)),
            cell: floor(shifted),
            uv: within,
        }
    }

    pub struct Disc {
        pub value: f32,
        /// From the centre (for rings, glows).
        pub distance: f32,
    }

    /// A filled circle: 1 inside `radius` of `center`, 0 outside, the edge
    /// blurred over `softness` (in uv).
    pub fn disc(
        #[default(uv)] uv: Vec2,
        #[default([0.5, 0.5])] center: Vec2,
        #[default(0.25)] radius: f32,
        #[default(0.005)] softness: f32,
    ) -> Disc {
        let d = distance(uv, center);
        Disc { value: 1.0 - smoothstep(radius - softness, radius + softness, d), distance: d }
    }
}
