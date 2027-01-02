//! Running a compiled material on the CPU, for one point: what its
//! shader would compute there, given the stage inputs, the lights and
//! what its textures hold. For tests (does `fresnel_schlick` give F0
//! head-on?) and, later, the inspector's previews of a node's value.
//!
//! It follows the generated WGSL ([`super::wgsl`]): an `f32` widens to
//! the vectors beside it, `select` and `branch` pick a side, the light
//! helpers are the same formulas. The vertex stage runs first and its
//! varyings are handed to the fragment stage as they are (one point: no
//! interpolation).

use std::collections::HashMap;

use glam::{Vec2, Vec3, Vec4};

use super::{Constant, Type, compile::*};

/// A value: up to four floats (`width` of them), a bool, or a light (by
/// its index in [`Point::lights`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Float { v: Vec4, width: usize },
    Bool(bool),
    Light(usize),
}

impl Value {
    pub fn f32(v: f32) -> Self {
        Self::Float { v: Vec4::new(v, 0.0, 0.0, 0.0), width: 1 }
    }

    pub fn vec2(v: Vec2) -> Self {
        Self::Float { v: v.extend(0.0).extend(0.0), width: 2 }
    }

    pub fn vec3(v: Vec3) -> Self {
        Self::Float { v: v.extend(0.0), width: 3 }
    }

    pub fn vec4(v: Vec4) -> Self {
        Self::Float { v, width: 4 }
    }

    pub fn constant(c: &Constant) -> Self {
        match *c {
            Constant::Bool(b) => Self::Bool(b),
            Constant::F32(v) => Self::f32(v),
            Constant::Vec2(v) => Self::vec2(v),
            Constant::Vec3(v) => Self::vec3(v),
            Constant::Vec4(v) => Self::vec4(v),
        }
    }

    /// Its floats (none for a bool or light).
    pub fn floats(&self) -> &[f32] {
        match self {
            Self::Float { v, width } => &v.as_ref()[..*width],
            _ => &[],
        }
    }

    pub fn as_f32(&self) -> f32 {
        self.floats().first().copied().unwrap_or(0.0)
    }

    pub fn as_vec2(&self) -> Vec2 {
        self.as_vec3().truncate()
    }

    pub fn as_vec3(&self) -> Vec3 {
        match *self {
            Self::Float { v, width: 1 } => Vec3::splat(v.x),
            Self::Float { v, .. } => v.truncate(),
            _ => Vec3::ZERO,
        }
    }

    pub fn as_bool(&self) -> bool {
        matches!(self, Self::Bool(true))
    }

    /// Widened to `width` floats (an f32 repeated), as WGSL's `vecN(x)`.
    pub(crate) fn widen(&self, width: usize) -> Vec4 {
        match *self {
            Self::Float { v, width: 1 } if width > 1 => Vec4::splat(v.x),
            Self::Float { v, .. } => v,
            _ => Vec4::ZERO,
        }
    }
}

/// A light, as shaders get it (`OkamiLight`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointLight {
    pub directional: bool,
    pub position: Vec3,
    pub color: Vec3,
    pub intensity: f32,
    /// Where a directional light shines, length 1.
    pub direction: Vec3,
    pub range: f32,
}

/// What a function written in WGSL gives for its inputs' values (a value per output): it
/// doesn't run here. `None`: nothing known.
pub type Calls<'a> = &'a dyn Fn(&super::FunctionGraph, &[Value]) -> Option<Vec<Value>>;

/// Where a material is run: its stage inputs by name (`uv`, `world_normal`;
/// a missing one is zero), the lights, and its textures (`texture` slot,
/// uv → colour; `None`: white).
#[derive(Default)]
pub struct Point<'a> {
    pub inputs: HashMap<String, Value>,
    pub lights: Vec<PointLight>,
    #[allow(clippy::type_complexity)]
    pub textures: Option<&'a dyn Fn(u32, Vec2) -> Vec4>,
    /// Values for the `Material` slots, by index, in place of their own
    /// (`None`, or past the end: its own). The texture baker gives a
    /// function's inputs this way, per texel.
    pub uniforms: Vec<Option<Value>>,
    /// Stands in for the functions in WGSL (`None`: they give zero).
    pub calls: Option<Calls<'a>>,
}

impl Point<'_> {
    pub fn with(mut self, name: &str, value: Value) -> Self {
        self.inputs.insert(name.to_owned(), value);
        self
    }
}

/// `compiled`'s outputs at `point` (`color`, `opacity`, `offset`,
/// `normal`: those it has), with the slots' values its own (a parameter's
/// default, a constant).
pub fn evaluate(compiled: &CompiledMaterial, point: &Point<'_>) -> HashMap<String, Value> {
    let mut out = HashMap::new();
    let mut varyings = Vec::new();
    if let Some(vertex) = &compiled.vertex {
        let mut run = Run { compiled, point, values: HashMap::new(), structs: HashMap::new(), varyings: &[] };
        run.block(&vertex.block);
        for (name, operand) in &vertex.outputs {
            let value = run.operand(operand);
            match name.strip_prefix("varying") {
                Some(_) => varyings.push(value),
                None => {
                    out.insert(name.clone(), value);
                }
            }
        }
    }
    let mut run = Run { compiled, point, values: HashMap::new(), structs: HashMap::new(), varyings: &varyings };
    run.block(&compiled.fragment.block);
    for (name, operand) in &compiled.fragment.outputs {
        out.insert(name.clone(), run.operand(operand));
    }
    out
}

struct Run<'c, 'p> {
    compiled: &'c CompiledMaterial,
    point: &'p Point<'p>,
    /// Instructions' results, and each `for_each`'s light and value so
    /// far (`Item`/`Acc`, by its id: `u32::MAX - id` for the light).
    values: HashMap<u32, Value>,
    /// What calls returned as a struct: the function, and a value per output.
    structs: HashMap<u32, (u32, Vec<Value>)>,
    varyings: &'c [Value],
}

impl Run<'_, '_> {
    fn block(&mut self, block: &[Instr]) {
        for instr in block {
            let value = match &instr.kind {
                InstrKind::Op { op, args } => {
                    let args: Vec<Value> = args.iter().map(|a| self.operand(a)).collect();
                    masked(self.op(op, &args, instr.ty))
                }
                InstrKind::Call { function, args } => {
                    let called = &self.compiled.functions[*function as usize];
                    let given = args.iter().zip(&called.inputs);
                    let args: Vec<Value> = given.map(|(a, i)| widen_to(self.operand(a), i.ty)).collect();
                    let code = called.wgsl.as_ref().and_then(|w| w.cpu.as_ref());
                    match code.map(|code| code.run(&args)).or_else(|| self.point.calls?(called, &args)) {
                        Some(outputs) => {
                            let first = outputs.first().copied().unwrap_or(Value::f32(0.0));
                            if called.wgsl.as_ref().is_some_and(|w| w.returns_struct) {
                                self.structs.insert(instr.id, (*function, outputs));
                            }
                            first
                        }
                        // WGSL doesn't run here: nothing, of its type.
                        None => widen_to(Value::f32(0.0), instr.ty),
                    }
                }
                InstrKind::ForEach { init, body, next } => {
                    let mut acc = widen_to(self.operand(init), instr.ty);
                    for light in 0..self.point.lights.len().min(16) {
                        self.values.insert(instr.id, acc);
                        self.values.insert(u32::MAX - instr.id, Value::Light(light));
                        self.block(body);
                        acc = widen_to(self.operand(next), instr.ty);
                    }
                    acc
                }
                InstrKind::Branch { condition, then, then_value, otherwise, else_value } => {
                    if self.operand(condition).as_bool() {
                        self.block(then);
                        widen_to(self.operand(then_value), instr.ty)
                    } else {
                        self.block(otherwise);
                        widen_to(self.operand(else_value), instr.ty)
                    }
                }
            };
            self.values.insert(instr.id, value);
        }
    }

    fn operand(&self, operand: &Operand) -> Value {
        let slot =
            |slots: &[Slot], n: u32| slots.get(n as usize).map_or(Value::f32(0.0), |s| Value::constant(&s.value));
        let mut value = match &operand.base {
            Base::Value(n) | Base::Acc(n) => self.values.get(n).copied().unwrap_or(Value::f32(0.0)),
            Base::Item(n) => self.values.get(&(u32::MAX - n)).copied().unwrap_or(Value::Light(0)),
            Base::Uniform(n) => match self.point.uniforms.get(*n as usize) {
                Some(Some(value)) => *value,
                _ => slot(&self.compiled.uniforms, *n),
            },
            Base::Instance(n) => slot(&self.compiled.instance, *n),
            Base::Texture(n) => Value::f32(*n as f32), // its slot, for `sample`
            Base::Stage(name) => self.point.inputs.get(name).copied().unwrap_or_else(|| zero(name)),
            Base::Varying(k) => self.varyings.get(*k as usize).copied().unwrap_or(Value::f32(0.0)),
            Base::Literal(c) => Value::constant(c),
        };
        let mut path = operand.path.as_slice();
        if let (Base::Value(n), [field, rest @ ..]) = (&operand.base, path)
            && let Some((function, outputs)) = self.structs.get(n)
        {
            let names = &self.compiled.functions[*function as usize].outputs;
            let at = names.iter().position(|(name, _)| name == field);
            value = at.and_then(|at| outputs.get(at)).copied().unwrap_or(value);
            path = rest;
        }
        for part in path {
            value = match value {
                Value::Light(i) => {
                    let light = self.point.lights[i];
                    match part.as_str() {
                        "color" => Value::vec3(light.color),
                        "position" => Value::vec3(light.position),
                        "direction" => Value::vec3(light.direction),
                        "intensity" => Value::f32(light.intensity),
                        _ => Value::f32(light.range),
                    }
                }
                Value::Float { .. } | Value::Bool(_) => swizzle(value, part),
            };
        }
        value
    }

    fn op(&self, op: &str, args: &[Value], ty: Type) -> Value {
        op_value(op, args, ty, self.point)
    }
}

/// Built-in op `op` on `args` (in its inputs' order), giving a `ty`, as a
/// shader would compute it: the texture baker's per-texel ops. `sample`
/// and the light ops give white and nothing here (no textures, no lights).
pub fn apply_op(op: &str, args: &[Value], ty: Type) -> Value {
    masked(op_value(op, args, ty, &Point::default()))
}

fn op_value(op: &str, args: &[Value], ty: Type, point: &Point<'_>) -> Value {
    {
        let width = ty.width().unwrap_or(1);
        let wide = |i: usize| args[i].widen(width);
        let common = args.iter().map(|a| a.floats().len()).max().unwrap_or(1);
        let at = |i: usize| args[i].widen(common);
        let each = |f: &dyn Fn(f32) -> f32| Value::Float { v: wide(0).to_array().map(f).into(), width };
        let each2 = |f: &dyn Fn(f32, f32) -> f32| {
            let (a, b) = (wide(0), wide(1));
            Value::Float { v: Vec4::new(f(a.x, b.x), f(a.y, b.y), f(a.z, b.z), f(a.w, b.w)), width }
        };
        let each3 = |f: &dyn Fn(f32, f32, f32) -> f32| {
            let (a, b, c) = (wide(0), wide(1), wide(2));
            Value::Float { v: Vec4::new(f(a.x, b.x, c.x), f(a.y, b.y, c.y), f(a.z, b.z, c.z), f(a.w, b.w, c.w)), width }
        };
        let compare = |f: &dyn Fn(f32, f32) -> bool| Value::Bool(f(args[0].as_f32(), args[1].as_f32()));
        let light = |v: &Value| match v {
            Value::Light(i) => point.lights[*i],
            _ => point.lights[0],
        };
        match op {
            "add" => each2(&|a, b| a + b),
            "sub" => each2(&|a, b| a - b),
            "mul" => each2(&|a, b| a * b),
            "div" => each2(&|a, b| a / b),
            "min" => each2(&f32::min),
            "max" => each2(&f32::max),
            "pow" => each2(&f32::powf),
            "atan2" => each2(&f32::atan2),
            "step" => each2(&|edge, x| if x >= edge { 1.0 } else { 0.0 }),
            "smoothstep" => each3(&|lo, hi, x| {
                let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
                t * t * (3.0 - 2.0 * t)
            }),
            "clamp" => each3(&|x, lo, hi| x.max(lo).min(hi)),
            "mix" => each3(&|a, b, t| a + (b - a) * t),
            "neg" => each(&|x| -x),
            "abs" => each(&f32::abs),
            "sign" => each(&|x| {
                if x > 0.0 {
                    1.0
                } else if x < 0.0 {
                    -1.0
                } else {
                    0.0
                }
            }),
            "floor" => each(&f32::floor),
            "ceil" => each(&f32::ceil),
            "round" => each(&f32::round_ties_even),
            "fract" => each(&|x| x - x.floor()),
            "sqrt" => each(&f32::sqrt),
            "exp" => each(&f32::exp),
            "exp2" => each(&f32::exp2),
            "log" => each(&f32::ln),
            "log2" => each(&f32::log2),
            "sin" => each(&f32::sin),
            "cos" => each(&f32::cos),
            "tan" => each(&f32::tan),
            "saturate" => each(&|x| x.clamp(0.0, 1.0)),
            "normalize" => {
                let v = wide(0);
                Value::Float { v: v / v.length(), width }
            }
            "reflect" => {
                let (i, n) = (wide(0), wide(1));
                Value::Float { v: i - 2.0 * n.dot(i) * n, width }
            }
            "dot" => Value::f32(at(0).dot(at(1))),
            "distance" => Value::f32((at(0) - at(1)).length()),
            "length" => Value::f32(at(0).length()),
            "cross" => Value::vec3(args[0].as_vec3().cross(args[1].as_vec3())),
            "vec2" | "vec3" | "vec4" | "append" => {
                let floats: Vec<f32> = args.iter().flat_map(|a| a.floats().to_vec()).collect();
                let mut v = Vec4::ZERO;
                for (k, f) in floats.iter().take(4).enumerate() {
                    v[k] = *f;
                }
                Value::Float { v, width }
            }
            "lt" => compare(&|a, b| a < b),
            "le" => compare(&|a, b| a <= b),
            "gt" => compare(&|a, b| a > b),
            "ge" => compare(&|a, b| a >= b),
            "eq" => compare(&|a, b| a == b),
            "ne" => compare(&|a, b| a != b),
            "and" => Value::Bool(args[0].as_bool() && args[1].as_bool()),
            "or" => Value::Bool(args[0].as_bool() || args[1].as_bool()),
            "not" => Value::Bool(!args[0].as_bool()),
            "select" => widen_to(if args[0].as_bool() { args[1] } else { args[2] }, ty),
            "sample" => {
                let uv = args[1].widen(2);
                let color =
                    point.textures.map_or(Vec4::ONE, |f| f(args[0].as_f32() as u32, Vec2::new(uv.x, uv.y)));
                Value::vec4(color)
            }
            "light_direction" => {
                let (l, p) = (light(&args[0]), args[1].as_vec3());
                Value::vec3(if l.directional { (-l.direction).normalize() } else { (l.position - p).normalize() })
            }
            "light_attenuation" => {
                let (l, p) = (light(&args[0]), args[1].as_vec3());
                if l.directional {
                    Value::f32(1.0)
                } else {
                    let d = (l.position - p).length();
                    let fade = (1.0 - (d / l.range.max(1e-4)).powi(4)).clamp(0.0, 1.0);
                    Value::f32(fade * fade / (d * d + 1.0))
                }
            }
            "env_brdf" => Value::vec2(crate::env_brdf::lookup(args[0].as_f32(), args[1].as_f32())),
            "value" | "interpolate" => widen_to(args[0], ty),
            other => panic!("eval: no op `{other}`"),
        }
    }
}

/// A swizzle (`xy`, `rgb`) of `value` (of an f32: it repeated; a bool
/// stays as it is).
pub(crate) fn swizzle(value: Value, part: &str) -> Value {
    let Value::Float { v, width } = value else { return value };
    let mut out = Vec4::ZERO;
    for (k, c) in part.chars().enumerate().take(4) {
        let i = match c {
            'x' | 'r' => 0,
            'y' | 'g' => 1,
            'z' | 'b' => 2,
            _ => 3,
        };
        out[k] = if width == 1 { v.x } else { v[i] };
    }
    Value::Float { v: out, width: part.len().min(4) }
}

/// `value` as type `ty` (an f32 widened to a vector).
fn widen_to(value: Value, ty: Type) -> Value {
    match (value, ty.width()) {
        (Value::Float { width: 1, v }, Some(w)) if w > 1 => masked(Value::Float { v: Vec4::splat(v.x), width: w }),
        _ => value,
    }
}

/// `value` with the lanes past its width zero, so `length`, `dot` and
/// `normalize` see only its own.
fn masked(value: Value) -> Value {
    match value {
        Value::Float { mut v, width } => {
            for lane in width..4 {
                v[lane] = 0.0;
            }
            Value::Float { v, width }
        }
        other => other,
    }
}

/// A stage input nobody gave: zero of its type.
fn zero(name: &str) -> Value {
    match super::ops::stage_input(name).and_then(Type::width) {
        Some(width) => Value::Float { v: Vec4::ZERO, width },
        None => Value::f32(0.0),
    }
}
