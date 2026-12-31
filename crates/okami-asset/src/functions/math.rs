//! WGSL's maths in Rust, for `#[material_functions]`: the same names, on
//! the same types (`pow` of two vectors, not of a vector and a number), so
//! that what compiles here is valid there. `use super::math::*`.
//!
//! By the formulas `graph::evaluate` uses, so that a graph and a function
//! doing the same sums make the same texture.

pub use std::f32::consts::{PI, SQRT_2, TAU};

pub use glam::{Vec2, Vec2Swizzles, Vec3, Vec3Swizzles, Vec4, Vec4Swizzles, vec2, vec3, vec4};

/// A number or a vector.
pub trait Numbers: Copy {
    fn each(self, f: impl Fn(f32) -> f32) -> Self;
    fn with(self, b: Self, f: impl Fn(f32, f32) -> f32) -> Self;
    fn splat(v: f32) -> Self;
}

/// A vector.
pub trait Vector: Numbers + std::ops::Sub<Output = Self> + std::ops::Mul<f32, Output = Self> + std::ops::Div<f32, Output = Self> {
    /// Its parts, and zeros.
    fn wide(self) -> Vec4;
}

/// What `mix` of `T`s goes by: a number, or one per part.
pub trait Amount<T> {
    fn amount(self) -> T;
}

impl Numbers for f32 {
    fn each(self, f: impl Fn(f32) -> f32) -> Self {
        f(self)
    }

    fn with(self, b: Self, f: impl Fn(f32, f32) -> f32) -> Self {
        f(self, b)
    }

    fn splat(v: f32) -> Self {
        v
    }
}

impl Amount<f32> for f32 {
    fn amount(self) -> f32 {
        self
    }
}

macro_rules! vectors {
    ($($ty:ident { $($part:ident),* } $wide:expr;)*) => {$(
        impl Numbers for $ty {
            fn each(self, f: impl Fn(f32) -> f32) -> Self {
                $ty::new($(f(self.$part)),*)
            }

            fn with(self, b: Self, f: impl Fn(f32, f32) -> f32) -> Self {
                $ty::new($(f(self.$part, b.$part)),*)
            }

            fn splat(v: f32) -> Self {
                $ty::splat(v)
            }
        }

        impl Vector for $ty {
            fn wide(self) -> Vec4 {
                ($wide)(self)
            }
        }

        impl Amount<$ty> for $ty {
            fn amount(self) -> $ty {
                self
            }
        }

        impl Amount<$ty> for f32 {
            fn amount(self) -> $ty {
                $ty::splat(self)
            }
        }
    )*};
}

vectors! {
    Vec2 { x, y } |v: Vec2| v.extend(0.0).extend(0.0);
    Vec3 { x, y, z } |v: Vec3| v.extend(0.0);
    Vec4 { x, y, z, w } |v: Vec4| v;
}

macro_rules! each {
    ($($name:ident: $f:expr;)*) => {$(
        pub fn $name<T: Numbers>(x: T) -> T {
            x.each($f)
        }
    )*};
}

each! {
    abs: f32::abs;
    sign: |x| if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 };
    floor: f32::floor;
    ceil: f32::ceil;
    round: f32::round_ties_even;
    fract: |x| x - x.floor();
    sqrt: f32::sqrt;
    exp: f32::exp;
    exp2: f32::exp2;
    log: f32::ln;
    log2: f32::log2;
    sin: f32::sin;
    cos: f32::cos;
    tan: f32::tan;
    saturate: |x| x.clamp(0.0, 1.0);
}

pub fn atan2<T: Numbers>(y: T, x: T) -> T {
    y.with(x, f32::atan2)
}

pub fn min<T: Numbers>(a: T, b: T) -> T {
    a.with(b, f32::min)
}

pub fn max<T: Numbers>(a: T, b: T) -> T {
    a.with(b, f32::max)
}

pub fn pow<T: Numbers>(x: T, power: T) -> T {
    x.with(power, f32::powf)
}

pub fn clamp<T: Numbers>(x: T, low: T, high: T) -> T {
    min(max(x, low), high)
}

/// 1 where `x` is at least `edge`, else 0.
pub fn step<T: Numbers>(edge: T, x: T) -> T {
    edge.with(x, |edge, x| if x >= edge { 1.0 } else { 0.0 })
}

pub fn smoothstep<T: Numbers>(low: T, high: T, x: T) -> T {
    let range = high.with(low, |high, low| high - low);
    let t = x.with(low, |x, low| x - low).with(range, |x, range| (x / range).clamp(0.0, 1.0));
    t.each(|t| t * t * (3.0 - 2.0 * t))
}

/// `a` where `t` is 0, `b` where it's 1.
pub fn mix<T: Numbers>(a: T, b: T, t: impl Amount<T>) -> T {
    let change = b.with(a, |b, a| b - a).with(t.amount(), |d, t| d * t);
    a.with(change, |a, change| a + change)
}

/// A number's bits: WGSL's `bitcast<u32>`.
pub fn bits(x: f32) -> u32 {
    x.to_bits()
}

pub fn dot<T: Vector>(a: T, b: T) -> f32 {
    a.wide().dot(b.wide())
}

pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    a.cross(b)
}

pub fn length<T: Vector>(v: T) -> f32 {
    v.wide().length()
}

pub fn distance<T: Vector>(a: T, b: T) -> f32 {
    length(a - b)
}

pub fn normalize<T: Vector>(v: T) -> T {
    v / length(v)
}

/// `i` bounced off a surface facing `n` (length 1).
pub fn reflect<T: Vector>(i: T, n: T) -> T {
    i - n * (2.0 * dot(n, i))
}
