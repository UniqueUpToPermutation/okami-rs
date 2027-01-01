//! The types values in a graph have, and constants.

use std::fmt;

use glam::{Vec2, Vec3, Vec4};

/// The type of a value in a graph: an input, an output, a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Type {
    F32,
    Vec2,
    Vec3,
    Vec4,
    Bool,
    /// A texture parameter: only [`sample`](super::ops) reads it.
    Texture,
    /// One light, inside a `for_each` over [`Lights`](Self::Lights).
    Light,
    /// The scene's lights: what a `for_each` runs over.
    Lights,
    /// A mesh: what a mesh output's primitives (`cube`, `sphere`, ...)
    /// make. Only a mesh output's graph has them; nothing is declared one
    /// (not in [`ALL`](Self::ALL): no parameter or function input is).
    Mesh,
    /// A texture cut into tiles: what a `tileset` node gives, read only by
    /// a `brush_set` node (docs/design/content-brushes.md). Not in
    /// [`ALL`](Self::ALL), as [`Mesh`](Self::Mesh) isn't.
    Tileset,
    /// A brush set: a tileset's tiles as brushes, and what draws them (a
    /// `brush_set` node's). Not in [`ALL`](Self::ALL).
    Brushes,
    /// Entities, as a scene has them: what the prefab ops (`entity`,
    /// `combine`, ...) make. Not in [`ALL`](Self::ALL).
    Prefab,
    /// Points and lines, drawn in a scene: what `lines` reads. Not in [`ALL`](Self::ALL).
    Lines,
}

impl Type {
    /// Every type a file may declare (a parameter's, a function's), in the
    /// order they're written. Not [`Mesh`](Self::Mesh).
    pub const ALL: [Type; 8] =
        [Self::F32, Self::Vec2, Self::Vec3, Self::Vec4, Self::Bool, Self::Texture, Self::Light, Self::Lights];

    /// As written in a file: `"vec3"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::Vec2 => "vec2",
            Self::Vec3 => "vec3",
            Self::Vec4 => "vec4",
            Self::Bool => "bool",
            Self::Texture => "texture",
            Self::Light => "light",
            Self::Lights => "lights",
            Self::Mesh => "mesh",
            Self::Tileset => "tileset",
            Self::Brushes => "brush set",
            Self::Prefab => "prefab",
            Self::Lines => "lines",
        }
    }

    /// From its name in a file.
    pub fn parse(name: &str) -> Option<Type> {
        Self::ALL.into_iter().find(|t| t.name() == name)
    }

    /// How many floats: 1 for `f32`, n for `vecn`, `None` for the rest.
    pub fn width(self) -> Option<usize> {
        match self {
            Self::F32 => Some(1),
            Self::Vec2 => Some(2),
            Self::Vec3 => Some(3),
            Self::Vec4 => Some(4),
            _ => None,
        }
    }

    /// The float type `width` wide (1 to 4).
    pub fn float(width: usize) -> Option<Type> {
        match width {
            1 => Some(Self::F32),
            2 => Some(Self::Vec2),
            3 => Some(Self::Vec3),
            4 => Some(Self::Vec4),
            _ => None,
        }
    }

    /// `f32` or a vector.
    pub fn is_numeric(self) -> bool {
        self.width().is_some()
    }

    /// A vector (`vec2` to `vec4`).
    pub fn is_vector(self) -> bool {
        self.width().is_some_and(|w| w > 1)
    }

    /// Whether a value of type `self` may go where `to` is expected: the
    /// same type, or an `f32` widened to a vector (as WGSL's `vec3(x)`).
    pub fn fits(self, to: Type) -> bool {
        self == to || (self == Self::F32 && to.is_vector())
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A constant written in a file: a number (`f32`), two to four numbers
/// (`vec2`..`vec4`), or `true`/`false`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Constant {
    F32(f32),
    Vec2(Vec2),
    Vec3(Vec3),
    Vec4(Vec4),
    Bool(bool),
}

impl Constant {
    pub fn ty(&self) -> Type {
        match self {
            Self::F32(_) => Type::F32,
            Self::Vec2(_) => Type::Vec2,
            Self::Vec3(_) => Type::Vec3,
            Self::Vec4(_) => Type::Vec4,
            Self::Bool(_) => Type::Bool,
        }
    }

    /// From a TOML value: a number, an array of two to four numbers, or a
    /// boolean. `None` for anything else.
    pub fn from_toml(value: &toml::Value) -> Option<Constant> {
        let number = |v: &toml::Value| match v {
            toml::Value::Float(f) => Some(*f as f32),
            toml::Value::Integer(i) => Some(*i as f32),
            _ => None,
        };
        match value {
            toml::Value::Boolean(b) => Some(Self::Bool(*b)),
            toml::Value::Array(items) => {
                let n: Option<Vec<f32>> = items.iter().map(number).collect();
                match *n?.as_slice() {
                    [x, y] => Some(Self::Vec2(Vec2::new(x, y))),
                    [x, y, z] => Some(Self::Vec3(Vec3::new(x, y, z))),
                    [x, y, z, w] => Some(Self::Vec4(Vec4::new(x, y, z, w))),
                    _ => None,
                }
            }
            v => number(v).map(Self::F32),
        }
    }

    /// Its floats, `width` of them (none for a boolean).
    pub fn floats(&self) -> Vec<f32> {
        match *self {
            Self::F32(v) => vec![v],
            Self::Vec2(v) => v.to_array().to_vec(),
            Self::Vec3(v) => v.to_array().to_vec(),
            Self::Vec4(v) => v.to_array().to_vec(),
            Self::Bool(_) => Vec::new(),
        }
    }
}

impl fmt::Display for Constant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bool(b) => write!(f, "{b}"),
            Self::F32(v) => write!(f, "{v:?}"),
            other => {
                let parts: Vec<String> = other.floats().iter().map(|v| format!("{v:?}")).collect();
                write!(f, "[{}]", parts.join(", "))
            }
        }
    }
}
