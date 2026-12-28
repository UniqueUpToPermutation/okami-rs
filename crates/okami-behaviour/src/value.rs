//! What flows along data wires.

use std::sync::Arc;

use glam::{Vec3, Vec4};

/// A value on a data wire, or in a variable or a signal. `E` is the
/// entity type (the ECS's `Entity` at run time; `()` for constants).
///
/// Anything a pin doesn't get, or gets the wrong type of, reads as
/// [`Value::None`] downstream: an action given `None` does nothing. A
/// behaviour never panics on what it's given.
// `Default` derived on an enum puts no bound on `E` (entities have no default).
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub enum Value<E> {
    #[default]
    None,
    Bool(bool),
    Number(f32),
    Vec3(Vec3),
    Vec4(Vec4),
    Entity(E),
    /// Places in order: a path. Only blocks make and read one; a scene file
    /// doesn't write it. (Shared: cloning it copies no points. It's why a
    /// value is `Clone` and not `Copy`.)
    Points(Arc<[Vec3]>),
    /// Words: a content path (`load_scene`'s), a text field's value.
    Text(Arc<str>),
}

impl<E: Copy> Value<E> {
    /// The same, an entity through `map`.
    pub fn map_entity(self, map: &mut dyn FnMut(E) -> E) -> Self {
        match self {
            Value::Entity(e) => Value::Entity(map(e)),
            other => other,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f32> {
        match *self {
            Value::Number(x) => Some(x),
            _ => None,
        }
    }

    /// A `Vec3`, or a number as all three.
    pub fn as_vec3(&self) -> Option<Vec3> {
        match *self {
            Value::Vec3(v) => Some(v),
            Value::Number(x) => Some(Vec3::splat(x)),
            _ => None,
        }
    }

    pub fn as_entity(&self) -> Option<E> {
        match *self {
            Value::Entity(e) => Some(e),
            _ => None,
        }
    }

    pub fn as_points(&self) -> Option<&Arc<[Vec3]>> {
        match self {
            Value::Points(points) => Some(points),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&Arc<str>> {
        match self {
            Value::Text(text) => Some(text),
            _ => None,
        }
    }

    /// As a scene file writes it (`None`, entities and points: nothing).
    pub fn to_toml(&self) -> Option<toml::Value> {
        let floats = |xs: &[f32]| toml::Value::Array(xs.iter().map(|&x| toml::Value::Float(x as f64)).collect());
        match *self {
            Value::Text(ref text) => Some(toml::Value::String(text.to_string())),
            Value::Bool(b) => Some(toml::Value::Boolean(b)),
            Value::Number(x) => Some(toml::Value::Float(x as f64)),
            Value::Vec3(v) => Some(floats(&v.to_array())),
            Value::Vec4(v) => Some(floats(&v.to_array())),
            Value::None | Value::Entity(_) | Value::Points(_) => None,
        }
    }

    /// The same value for another entity type, its entity mapped.
    pub fn map<F: Copy>(self, entity: impl FnOnce(E) -> F) -> Value<F> {
        match self {
            Value::None => Value::None,
            Value::Bool(b) => Value::Bool(b),
            Value::Number(x) => Value::Number(x),
            Value::Vec3(v) => Value::Vec3(v),
            Value::Vec4(v) => Value::Vec4(v),
            Value::Entity(e) => Value::Entity(entity(e)),
            Value::Points(points) => Value::Points(points),
            Value::Text(text) => Value::Text(text),
        }
    }
}

impl Value<()> {
    /// A constant as a scene file writes one: a number, `true`/`false`, an
    /// array of 3 or 4 numbers, or text. Anything else isn't one. (In a pin
    /// text names a node or a variable first: the graph's reader sees to it.)
    pub fn from_toml(value: &toml::Value) -> Option<Self> {
        let number = |v: &toml::Value| match v {
            toml::Value::Integer(i) => Some(*i as f32),
            toml::Value::Float(f) => Some(*f as f32),
            _ => None,
        };
        match value {
            toml::Value::Boolean(b) => Some(Value::Bool(*b)),
            toml::Value::String(s) => Some(Value::Text(s.as_str().into())),
            toml::Value::Array(xs) => {
                let xs: Option<Vec<f32>> = xs.iter().map(number).collect();
                match *xs?.as_slice() {
                    [x, y, z] => Some(Value::Vec3(Vec3::new(x, y, z))),
                    [x, y, z, w] => Some(Value::Vec4(Vec4::new(x, y, z, w))),
                    _ => None,
                }
            }
            other => number(other).map(Value::Number),
        }
    }

    /// The constant for any entity type (a constant holds no entity).
    pub fn constant<E: Copy>(&self) -> Value<E> {
        self.clone().map(|()| unreachable!("a constant holds no entity"))
    }
}

/// An operator of two inputs, `a` and `b`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Min,
    Max,
    Mod,
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    And,
    Or,
}

/// An operator of one input, `x`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Abs,
    Sin,
    Cos,
    Floor,
    Fract,
    Not,
}

impl BinOp {
    pub(crate) fn by_name(op: &str) -> Option<Self> {
        use BinOp::*;
        Some(match op {
            "add" => Add,
            "sub" => Sub,
            "mul" => Mul,
            "div" => Div,
            "min" => Min,
            "max" => Max,
            "mod" => Mod,
            "lt" => Lt,
            "le" => Le,
            "gt" => Gt,
            "ge" => Ge,
            // `eq`: its old name, still read.
            "equals" | "eq" => Eq,
            "ne" => Ne,
            "and" => And,
            "or" => Or,
            _ => return None,
        })
    }

    fn number(self, a: f32, b: f32) -> f32 {
        use BinOp::*;
        match self {
            Add => a + b,
            Sub => a - b,
            Mul => a * b,
            Div => a / b,
            Min => a.min(b),
            Max => a.max(b),
            Mod => a.rem_euclid(b),
            _ => f32::NAN,
        }
    }

    /// `a op b`: numbers, vectors (componentwise; a number with a vector
    /// broadcasts), comparisons of numbers, equality of like values, logic
    /// of bools. Anything else: `None`.
    pub fn apply<E: Copy + PartialEq>(self, a: Value<E>, b: Value<E>) -> Value<E> {
        use BinOp::*;
        use Value as V;
        match self {
            Eq | Ne => {
                let same = match (a, b) {
                    (V::None, _) | (_, V::None) => return V::None,
                    (a, b) => a == b,
                };
                V::Bool(same == (self == Eq))
            }
            And | Or => match (a, b) {
                (V::Bool(a), V::Bool(b)) => V::Bool(if self == And { a && b } else { a || b }),
                _ => V::None,
            },
            Lt | Le | Gt | Ge => match (a, b) {
                (V::Number(a), V::Number(b)) => V::Bool(match self {
                    Lt => a < b,
                    Le => a <= b,
                    Gt => a > b,
                    _ => a >= b,
                }),
                _ => V::None,
            },
            _ => {
                let f = |x: f32, y: f32| self.number(x, y);
                match (a, b) {
                    (V::Number(a), V::Number(b)) => V::Number(f(a, b)),
                    (V::Vec3(a), V::Vec3(b)) => V::Vec3(Vec3::new(f(a.x, b.x), f(a.y, b.y), f(a.z, b.z))),
                    (V::Vec3(a), V::Number(b)) => V::Vec3(Vec3::new(f(a.x, b), f(a.y, b), f(a.z, b))),
                    (V::Number(a), V::Vec3(b)) => V::Vec3(Vec3::new(f(a, b.x), f(a, b.y), f(a, b.z))),
                    (V::Vec4(a), V::Vec4(b)) => V::Vec4(Vec4::new(f(a.x, b.x), f(a.y, b.y), f(a.z, b.z), f(a.w, b.w))),
                    (V::Vec4(a), V::Number(b)) => V::Vec4(Vec4::new(f(a.x, b), f(a.y, b), f(a.z, b), f(a.w, b))),
                    (V::Number(a), V::Vec4(b)) => V::Vec4(Vec4::new(f(a, b.x), f(a, b.y), f(a, b.z), f(a, b.w))),
                    _ => V::None,
                }
            }
        }
    }
}

impl UnOp {
    pub(crate) fn by_name(op: &str) -> Option<Self> {
        use UnOp::*;
        Some(match op {
            "neg" => Neg,
            "abs" => Abs,
            "sin" => Sin,
            "cos" => Cos,
            "floor" => Floor,
            "fract" => Fract,
            "not" => Not,
            _ => return None,
        })
    }

    /// `op x`, componentwise on vectors; `not` of a bool.
    pub fn apply<E: Copy>(self, x: Value<E>) -> Value<E> {
        use UnOp::*;
        let f = |x: f32| match self {
            Neg => -x,
            Abs => x.abs(),
            Sin => x.sin(),
            Cos => x.cos(),
            Floor => x.floor(),
            Fract => x - x.floor(),
            Not => f32::NAN,
        };
        match (self, x) {
            (Not, Value::Bool(b)) => Value::Bool(!b),
            (Not, _) => Value::None,
            (_, Value::Number(x)) => Value::Number(f(x)),
            (_, Value::Vec3(v)) => Value::Vec3(Vec3::new(f(v.x), f(v.y), f(v.z))),
            (_, Value::Vec4(v)) => Value::Vec4(Vec4::new(f(v.x), f(v.y), f(v.z), f(v.w))),
            _ => Value::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type V = Value<u32>;

    #[test]
    fn maths_broadcasts_and_mismatches_are_none() {
        assert_eq!(BinOp::Add.apply(V::Number(1.0), V::Number(2.0)), V::Number(3.0));
        assert_eq!(BinOp::Mul.apply(V::Vec3(Vec3::new(1.0, 2.0, 3.0)), V::Number(2.0)), V::Vec3(Vec3::new(2.0, 4.0, 6.0)));
        assert_eq!(BinOp::Mod.apply(V::Number(-1.0), V::Number(3.0)), V::Number(2.0));
        assert_eq!(BinOp::Add.apply(V::Bool(true), V::Number(2.0)), V::None);
        assert_eq!(BinOp::Lt.apply(V::Number(1.0), V::Number(2.0)), V::Bool(true));
        assert_eq!(BinOp::Eq.apply(V::Entity(3), V::Entity(3)), V::Bool(true));
        assert_eq!(BinOp::Ne.apply(V::Entity(3), V::Entity(4)), V::Bool(true));
        assert_eq!(BinOp::Eq.apply(V::None, V::Entity(4)), V::None);
        assert_eq!(UnOp::Not.apply(V::Bool(true)), V::Bool(false));
        assert_eq!(UnOp::Fract.apply(V::Number(2.25)), V::Number(0.25));
        assert_eq!(UnOp::Neg.apply(V::Entity(1)), V::None);
    }

    #[test]
    fn equals_is_still_read_as_eq() {
        assert!(BinOp::by_name("equals").is_some());
        assert_eq!(BinOp::by_name("eq"), BinOp::by_name("equals"));
        assert_eq!(crate::catalogue::op("eq").map(|o| o.op), Some("equals"));
    }

    #[test]
    fn constants_from_and_to_toml() {
        let read = |s: &str| Value::from_toml(&s.parse::<toml::Table>().unwrap()["v"]);
        assert_eq!(read("v = 2"), Some(Value::Number(2.0)));
        assert_eq!(read("v = [1, 2.5, 3]"), Some(Value::Vec3(Vec3::new(1.0, 2.5, 3.0))));
        assert_eq!(read("v = [1, 2]"), None);
        assert_eq!(read("v = \"x\""), Some(Value::Text("x".into())));
        assert_eq!(V::Text("x".into()).to_toml(), Some("x".into()));
        assert_eq!(V::Vec4(Vec4::ONE).to_toml().unwrap().as_array().unwrap().len(), 4);
        assert_eq!(V::Entity(1).to_toml(), None);
    }

    #[test]
    fn points_are_passed_on_whole() {
        let way = || V::Points([Vec3::X, Vec3::Y].into());
        assert_eq!(way().as_points().map(|p| p.len()), Some(2));
        assert_eq!(way().as_vec3(), None, "not one place");
        assert_eq!(BinOp::Eq.apply(way(), way()), V::Bool(true));
        assert_eq!(BinOp::Add.apply(way(), V::Number(1.0)), V::None);
        assert_eq!(way().to_toml(), None, "no scene file writes one");
    }
}
