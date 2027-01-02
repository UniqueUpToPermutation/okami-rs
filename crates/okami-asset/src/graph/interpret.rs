//! **Running a project's Rust functions here** (docs/design/materials.md
//! §2.7), where textures are baked. Content is built by a program compiled
//! before the project's `.rs` files were written, so there's no machine code
//! of them to call, as there is of the engine's.
//!
//! What runs is the WGSL made from the Rust, as naga read, typed and checked
//! it: so a texture gets what a shader with the same function would. It's
//! turned once into [`Step`]s, each a small Rust function over registers,
//! and the steps are run for every texel.
//!
//! Every value of a function has registers of its own, as its type is known:
//! a number or a vector one (the rest of it always zero), a struct one per
//! field. Maths is `functions::math`'s, as the engine's functions' is, and
//! nothing panics: whole numbers wrap, and dividing one by 0 leaves it, as in
//! WGSL.

use std::collections::HashMap;

use glam::{Vec3, Vec4};
use naga::{
    BinaryOperator, Expression, Handle, Literal, MathFunction, Scalar, ScalarKind, Statement, TypeInner, UnaryOperator, valid::ModuleInfo,
};

use super::{Type, Value};
use crate::functions::math;

/// Four numbers' bits: `f32`s, `i32`s, `u32`s or bools (0 or 1).
type Register = [u32; 4];

/// A function of a checked module, to run here.
#[derive(Debug)]
pub struct Program {
    functions: Vec<Function>,
    /// The one called, and its inputs' and outputs' types.
    main: usize,
    inputs: Vec<Type>,
    outputs: Vec<Type>,
}

/// Its registers: what it returns, then its arguments, then the rest.
#[derive(Debug, Default)]
struct Function {
    /// What registers start with that isn't zero.
    constants: Vec<(usize, Register)>,
    steps: Vec<Step>,
    results: usize,
    registers: usize,
}

/// A number of `register`: part `at`, or if `each` the one for the part
/// being worked out (a number beside a vector is every part's).
#[derive(Debug, Clone, Copy)]
struct Operand {
    register: usize,
    each: bool,
}

/// A step: what it works out goes to register `to`.
#[derive(Debug, Clone)]
enum Step {
    Copy { to: usize, from: usize, count: usize },
    /// Parts, each of some register's.
    Parts { to: usize, from: Vec<(usize, usize)> },
    /// One part, the others left.
    Part { to: usize, part: usize, from: usize },
    /// Part by part.
    One { to: usize, width: usize, x: Operand, run: fn(u32) -> u32 },
    Two { to: usize, width: usize, x: Operand, y: Operand, run: fn(u32, u32) -> u32 },
    Three { to: usize, width: usize, x: Operand, y: Operand, z: Operand, run: fn(f32, f32, f32) -> f32 },
    /// Of whole vectors.
    Vectors { to: usize, width: usize, x: usize, y: usize, run: fn(Vec4, Vec4) -> Vec4 },
    /// `yes` where `condition`, else `no`.
    Select { to: usize, width: usize, condition: Operand, yes: usize, no: usize },
    /// On from step `to` unless `condition`.
    Unless { condition: usize, to: usize },
    Jump { to: usize },
    Call { function: usize, arguments: Vec<(usize, usize)>, to: usize },
    /// What it returns is in its registers.
    Return,
}

impl Program {
    /// Function `name` of `module`, which naga took (`info`). An `Err` says
    /// what in it doesn't run here.
    pub(super) fn new(module: &naga::Module, info: &ModuleInfo, name: &str, inputs: Vec<Type>, outputs: Vec<Type>) -> Result<Self, String> {
        let Some((handle, _)) = module.functions.iter().find(|(_, f)| f.name.as_deref() == Some(name)) else {
            return Err(format!("no `fn {name}`"));
        };
        let mut all = Programs { module, info, functions: Vec::new(), known: HashMap::new() };
        let main = all.function(handle)?;
        Ok(Self { functions: all.functions, main, inputs, outputs })
    }

    /// Its outputs, in order, given its inputs, in order.
    pub fn run(&self, inputs: &[Value]) -> Vec<Value> {
        let main = &self.functions[self.main];
        let mut stack = vec![Register::default(); main.registers];
        for (k, (value, ty)) in inputs.iter().zip(&self.inputs).enumerate() {
            stack[main.results + k] = match ty.width() {
                Some(width) => part_of(value.widen(width), width),
                None => [value.as_bool().into(), 0, 0, 0],
            };
        }
        self.call(main, 0, &mut stack);
        let outputs = self.outputs.iter().zip(&stack);
        outputs.map(|(ty, register)| match ty.width() {
            Some(width) => Value::Float { v: vector(*register), width },
            None => Value::Bool(register[0] != 0),
        }).collect()
    }

    /// Run `function` on the registers of `stack` from `base` on.
    fn call(&self, function: &Function, base: usize, stack: &mut Vec<Register>) {
        let get = |stack: &[Register], from: Operand, part: usize| stack[base + from.register][if from.each { part } else { 0 }];
        for (to, value) in &function.constants {
            stack[base + to] = *value;
        }
        let mut next = 0;
        while let Some(step) = function.steps.get(next) {
            next += 1;
            match step {
                Step::Copy { to, from, count } => stack.copy_within(base + from..base + from + count, base + to),
                Step::Parts { to, from } => {
                    let mut value = Register::default();
                    for (value, (register, part)) in value.iter_mut().zip(from) {
                        *value = stack[base + register][*part];
                    }
                    stack[base + to] = value;
                }
                Step::Part { to, part, from } => stack[base + to][*part] = stack[base + from][0],
                Step::One { to, width, x, run } => {
                    for part in 0..*width {
                        stack[base + to][part] = run(get(stack, *x, part));
                    }
                }
                Step::Two { to, width, x, y, run } => {
                    for part in 0..*width {
                        stack[base + to][part] = run(get(stack, *x, part), get(stack, *y, part));
                    }
                }
                Step::Three { to, width, x, y, z, run } => {
                    for part in 0..*width {
                        let of = |from: &Operand| f32::from_bits(get(stack, *from, part));
                        stack[base + to][part] = run(of(x), of(y), of(z)).to_bits();
                    }
                }
                Step::Vectors { to, width, x, y, run } => {
                    stack[base + to] = part_of(run(vector(stack[base + x]), vector(stack[base + y])), *width);
                }
                Step::Select { to, width, condition, yes, no } => {
                    for part in 0..*width {
                        let from = if get(stack, *condition, part) != 0 { yes } else { no };
                        stack[base + to][part] = stack[base + from][part];
                    }
                }
                Step::Unless { condition, to } => {
                    if stack[base + condition][0] == 0 {
                        next = *to;
                    }
                }
                Step::Jump { to } => next = *to,
                Step::Call { function: called, arguments, to } => {
                    let called = &self.functions[*called];
                    let own = base + function.registers;
                    // All zero: what an earlier call left is gone.
                    stack.truncate(own);
                    stack.resize(own + called.registers, Register::default());
                    let mut at = own + called.results;
                    for (from, count) in arguments {
                        stack.copy_within(base + from..base + from + count, at);
                        at += count;
                    }
                    self.call(called, own, stack);
                    stack.copy_within(own..own + called.results, base + to);
                }
                Step::Return => return,
            }
        }
    }
}

fn vector(register: Register) -> Vec4 {
    Vec4::from_array(register.map(f32::from_bits))
}

/// The first `width` numbers of `v`, the rest zero.
fn part_of(v: Vec4, width: usize) -> Register {
    let mut register = Register::default();
    for (to, from) in register.iter_mut().zip(v.to_array()).take(width) {
        *to = from.to_bits();
    }
    register
}

// ---- making the steps --------------------------------------------------------------------

struct Programs<'m> {
    module: &'m naga::Module,
    info: &'m ModuleInfo,
    functions: Vec<Function>,
    known: HashMap<Handle<naga::Function>, usize>,
}

impl Programs<'_> {
    fn function(&mut self, handle: Handle<naga::Function>) -> Result<usize, String> {
        if let Some(&known) = self.known.get(&handle) {
            return Ok(known);
        }
        let function = &self.module.functions[handle];
        let results = match &function.result {
            Some(result) => self.size(&self.module.types[result.ty].inner)?,
            None => 0,
        };
        let mut making = Making {
            function,
            types: &self.info[handle],
            out: Function { results, registers: results, ..Function::default() },
            arguments: Vec::new(),
            variables: HashMap::new(),
            values: HashMap::new(),
            all: self,
        };
        for argument in &function.arguments {
            let size = making.all.size(&making.all.module.types[argument.ty].inner)?;
            let at = making.take(size);
            making.arguments.push(at);
        }
        for (variable, local) in function.local_variables.iter() {
            let size = making.all.size(&making.all.module.types[local.ty].inner)?;
            let at = making.take(size);
            making.variables.insert(variable, at);
        }
        for (variable, local) in function.local_variables.iter() {
            if let Some(init) = local.init {
                let (from, count) = (making.value(init)?, making.size_of(init)?);
                let to = making.variables[&variable];
                making.out.steps.push(Step::Copy { to, from, count });
            }
        }
        making.block(&function.body)?;
        let out = making.out;
        // (Once it's made: naga takes no function that calls itself.)
        self.functions.push(out);
        self.known.insert(handle, self.functions.len() - 1);
        Ok(self.functions.len() - 1)
    }

    /// How many registers a value takes.
    fn size(&self, ty: &TypeInner) -> Result<usize, String> {
        match ty {
            TypeInner::Scalar(s) | TypeInner::Vector { scalar: s, .. } if s.width == 4 || s.kind == ScalarKind::Bool => Ok(1),
            TypeInner::Struct { members, .. } => members.iter().map(|m| self.size(&self.module.types[m.ty].inner)).sum(),
            _ => Err("only numbers, vectors, bools and structs of them run on the CPU".into()),
        }
    }

    /// Where field `index` of `ty`, a struct, is in its registers.
    fn field(&self, ty: &TypeInner, index: u32) -> Result<usize, String> {
        let TypeInner::Struct { members, .. } = ty else { return Err("only a struct has fields".into()) };
        members.iter().take(index as usize).map(|m| self.size(&self.module.types[m.ty].inner)).sum()
    }
}

impl Programs<'_> {
    /// The value of `e`, one of the module's constants' expressions.
    fn global(&self, e: Handle<Expression>) -> Result<Vec<Register>, String> {
        let width = |e: Handle<Expression>| width(self.info[e].inner_with(&self.module.types));
        Ok(match &self.module.global_expressions[e] {
            Expression::Literal(literal) => vec![number(literal)?],
            Expression::Constant(constant) => self.global(self.module.constants[*constant].init)?,
            Expression::ZeroValue(ty) => vec![Register::default(); self.size(&self.module.types[*ty].inner)?],
            Expression::Splat { value, .. } => {
                let mut register = Register::default();
                register[..width(e)].fill(self.global(*value)?[0][0]);
                vec![register]
            }
            Expression::Compose { ty, components } => {
                let parts = components.iter().map(|c| self.global(*c)).collect::<Result<Vec<_>, _>>()?;
                if matches!(self.module.types[*ty].inner, TypeInner::Struct { .. }) {
                    return Ok(parts.concat());
                }
                let numbers = components.iter().zip(&parts).flat_map(|(c, part)| part[0][..width(*c)].iter().copied());
                let mut register = Register::default();
                for (to, from) in register.iter_mut().zip(numbers) {
                    *to = from;
                }
                vec![register]
            }
            _ => return Err("a constant that doesn't run on the CPU".into()),
        })
    }
}

/// Where a variable, or a field or part of one, is.
#[derive(Clone, Copy)]
struct Place {
    register: usize,
    part: Option<usize>,
}

/// A function's steps being made.
struct Making<'a, 'm> {
    all: &'a mut Programs<'m>,
    function: &'m naga::Function,
    types: &'m naga::valid::FunctionInfo,
    out: Function,
    /// Each argument's first register, and each variable's.
    arguments: Vec<usize>,
    variables: HashMap<Handle<naga::LocalVariable>, usize>,
    /// Each expression's that's worked out.
    values: HashMap<Handle<Expression>, usize>,
}

impl<'m> Making<'_, 'm> {
    fn take(&mut self, count: usize) -> usize {
        let at = self.out.registers;
        self.out.registers += count;
        at
    }

    /// Registers that start as `value`.
    fn constant(&mut self, value: &[Register]) -> usize {
        let at = self.take(value.len());
        self.out.constants.extend(value.iter().enumerate().map(|(k, value)| (at + k, *value)));
        at
    }

    fn ty(&self, e: Handle<Expression>) -> &'m TypeInner {
        self.types[e].ty.inner_with(&self.all.module.types)
    }

    fn size_of(&self, e: Handle<Expression>) -> Result<usize, String> {
        self.all.size(self.ty(e))
    }

    fn block(&mut self, block: &'m naga::Block) -> Result<(), String> {
        for statement in block.iter() {
            match statement {
                Statement::Emit(range) => {
                    for e in range.clone() {
                        // (Where a variable is isn't a value.)
                        if !matches!(self.ty(e), TypeInner::Pointer { .. } | TypeInner::ValuePointer { .. }) {
                            self.value(e)?;
                        }
                    }
                }
                Statement::Block(block) => self.block(block)?,
                Statement::If { condition, accept, reject } => {
                    let condition = self.value(*condition)?;
                    let unless = self.out.steps.len();
                    self.out.steps.push(Step::Unless { condition, to: 0 });
                    self.block(accept)?;
                    let jump = self.out.steps.len();
                    self.out.steps.push(Step::Jump { to: 0 });
                    self.out.steps[unless] = Step::Unless { condition, to: jump + 1 };
                    self.block(reject)?;
                    self.out.steps[jump] = Step::Jump { to: self.out.steps.len() };
                }
                Statement::Return { value } => {
                    if let Some(value) = value {
                        let from = self.value(*value)?;
                        self.out.steps.push(Step::Copy { to: 0, from, count: self.out.results });
                    }
                    self.out.steps.push(Step::Return);
                }
                Statement::Store { pointer, value } => {
                    let place = self.place(*pointer)?;
                    let (from, count) = (self.value(*value)?, self.size_of(*value)?);
                    self.out.steps.push(match place.part {
                        Some(part) => Step::Part { to: place.register, part, from },
                        None => Step::Copy { to: place.register, from, count },
                    });
                }
                Statement::Call { function, arguments, result } => {
                    let arguments = arguments.iter().map(|a| Ok((self.value(*a)?, self.size_of(*a)?))).collect::<Result<_, String>>()?;
                    let function = self.all.function(*function)?;
                    let to = self.take(self.all.functions[function].results);
                    if let Some(result) = result {
                        self.values.insert(*result, to);
                    }
                    self.out.steps.push(Step::Call { function, arguments, to });
                }
                _ => return Err("only `let`, assignments, `if`, calls and `return` run on the CPU".into()),
            }
        }
        Ok(())
    }

    fn place(&self, pointer: Handle<Expression>) -> Result<Place, String> {
        match &self.function.expressions[pointer] {
            Expression::LocalVariable(variable) => Ok(Place { register: self.variables[variable], part: None }),
            Expression::AccessIndex { base, index } => {
                let place = self.place(*base)?;
                match self.ty(*base) {
                    TypeInner::Pointer { base, .. } => match &self.all.module.types[*base].inner {
                        TypeInner::Vector { .. } => Ok(Place { part: Some(*index as usize), ..place }),
                        of => Ok(Place { register: place.register + self.all.field(of, *index)?, part: None }),
                    },
                    _ => Ok(Place { part: Some(*index as usize), ..place }),
                }
            }
            _ => Err("only a function's own variables change".into()),
        }
    }

    /// The registers of `e`, worked out here unless it was.
    fn value(&mut self, e: Handle<Expression>) -> Result<usize, String> {
        if let Some(&known) = self.values.get(&e) {
            return Ok(known);
        }
        let at = self.work_out(e)?;
        self.values.insert(e, at);
        Ok(at)
    }

    /// `e`'s register, and whether it has a number for each part.
    fn operand(&mut self, e: Handle<Expression>) -> Result<Operand, String> {
        Ok(Operand { register: self.value(e)?, each: matches!(self.ty(e), TypeInner::Vector { .. }) })
    }

    fn work_out(&mut self, e: Handle<Expression>) -> Result<usize, String> {
        match &self.function.expressions[e] {
            Expression::FunctionArgument(n) => return Ok(self.arguments[*n as usize]),
            Expression::AccessIndex { base, index } if matches!(self.ty(*base), TypeInner::Struct { .. }) => {
                return Ok(self.value(*base)? + self.all.field(self.ty(*base), *index)?);
            }
            Expression::Literal(literal) => return Ok(self.constant(&[number(literal)?])),
            // (A register starts as zero.)
            Expression::ZeroValue(_) => return Ok(self.take(self.size_of(e)?)),
            Expression::Constant(constant) => {
                let value = self.all.global(self.all.module.constants[*constant].init)?;
                return Ok(self.constant(&value));
            }
            _ => {}
        }
        let (width, to) = (width(self.ty(e)), self.take(self.size_of(e)?));
        let step = match &self.function.expressions[e] {
            Expression::Compose { components, .. } if matches!(self.ty(e), TypeInner::Struct { .. }) => {
                let mut at = to;
                for component in components {
                    let (from, count) = (self.value(*component)?, self.size_of(*component)?);
                    self.out.steps.push(Step::Copy { to: at, from, count });
                    at += count;
                }
                return Ok(to);
            }
            Expression::Compose { components, .. } => {
                let mut parts = Vec::new();
                for component in components {
                    let (from, width) = (self.value(*component)?, self::width(self.ty(*component)));
                    parts.extend((0..width).map(|part| (from, part)));
                }
                Step::Parts { to, from: parts }
            }
            Expression::AccessIndex { base, index } => Step::Parts { to, from: vec![(self.value(*base)?, *index as usize)] },
            Expression::Splat { value, .. } => Step::Parts { to, from: vec![(self.value(*value)?, 0); width] },
            Expression::Swizzle { vector, pattern, .. } => {
                let from = self.value(*vector)?;
                Step::Parts { to, from: pattern[..width].iter().map(|part| (from, *part as usize)).collect() }
            }
            Expression::Load { pointer } => {
                let place = self.place(*pointer)?;
                match place.part {
                    Some(part) => Step::Parts { to, from: vec![(place.register, part)] },
                    None => Step::Copy { to, from: place.register, count: self.size_of(e)? },
                }
            }
            Expression::Unary { op, expr } => {
                let run = unary(*op, kind(self.ty(*expr))).ok_or_else(|| format!("{op:?} of these doesn't run on the CPU"))?;
                Step::One { to, width, x: self.operand(*expr)?, run }
            }
            Expression::Binary { op, left, right } => {
                let run = binary(*op, kind(self.ty(*left))).ok_or_else(|| format!("{op:?} of these doesn't run on the CPU"))?;
                Step::Two { to, width, x: self.operand(*left)?, y: self.operand(*right)?, run }
            }
            Expression::Select { condition, accept, reject } => {
                Step::Select { to, width, condition: self.operand(*condition)?, yes: self.value(*accept)?, no: self.value(*reject)? }
            }
            Expression::As { expr, kind: into, convert } => {
                let x = self.operand(*expr)?;
                let run = match convert {
                    None => |x| x,
                    Some(_) => cast(kind(self.ty(*expr)), *into).ok_or("this `as` doesn't run on the CPU")?,
                };
                Step::One { to, width, x, run }
            }
            Expression::Math { fun, arg, arg1, arg2, .. } => {
                if kind(self.ty(*arg)) != ScalarKind::Float {
                    return Err(format!("`{}` is of f32s and vectors, not of whole numbers", format!("{fun:?}").to_lowercase()));
                }
                let x = self.operand(*arg)?;
                let y = arg1.map(|y| self.operand(y)).transpose()?;
                let z = arg2.map(|z| self.operand(z)).transpose()?;
                match (maths(*fun), y, z) {
                    (Some(Maths::One(run)), ..) => Step::One { to, width, x, run },
                    (Some(Maths::Two(run)), Some(y), _) => Step::Two { to, width, x, y, run },
                    (Some(Maths::Three(run)), Some(y), Some(z)) => Step::Three { to, width, x, y, z, run },
                    (Some(Maths::Vectors(run)), y, _) => {
                        Step::Vectors { to, width, x: x.register, y: y.unwrap_or(x).register, run }
                    }
                    _ => return Err(format!("{fun:?} doesn't run on the CPU")),
                }
            }
            _ => return Err("something in it doesn't run on the CPU".into()),
        };
        self.out.steps.push(step);
        Ok(to)
    }
}

/// How many numbers a number or a vector is.
fn width(ty: &TypeInner) -> usize {
    match ty {
        TypeInner::Vector { size, .. } => *size as usize,
        _ => 1,
    }
}

fn kind(ty: &TypeInner) -> ScalarKind {
    match ty {
        TypeInner::Scalar(Scalar { kind, .. }) | TypeInner::Vector { scalar: Scalar { kind, .. }, .. } => *kind,
        _ => ScalarKind::Bool,
    }
}

fn number(literal: &Literal) -> Result<Register, String> {
    let bits = match *literal {
        Literal::F32(v) => v.to_bits(),
        Literal::U32(v) => v,
        Literal::I32(v) => v as u32,
        Literal::Bool(v) => v.into(),
        _ => return Err("a number here is an f32, an i32 or a u32".into()),
    };
    Ok([bits, 0, 0, 0])
}

// ---- what the steps do -------------------------------------------------------------------

/// A function of numbers as one of their bits.
macro_rules! bits {
    (f32: |$x:ident| $f:expr) => { |x| { let $x = f32::from_bits(x); f32::to_bits($f) } };
    (f32: |$x:ident, $y:ident| $f:expr) => { |x, y| { let ($x, $y) = (f32::from_bits(x), f32::from_bits(y)); f32::to_bits($f) } };
    (f32 is: |$x:ident, $y:ident| $f:expr) => { |x, y| { let ($x, $y) = (f32::from_bits(x), f32::from_bits(y)); u32::from($f) } };
    (i32: |$x:ident, $y:ident| $f:expr) => { |x, y| { let ($x, $y) = (x as i32, y as i32); ($f) as u32 } };
}

fn unary(op: UnaryOperator, of: ScalarKind) -> Option<fn(u32) -> u32> {
    Some(match (op, of) {
        (UnaryOperator::Negate, ScalarKind::Float) => bits!(f32: |x| -x),
        (UnaryOperator::Negate, ScalarKind::Sint) => |x| x.wrapping_neg(),
        (UnaryOperator::LogicalNot, ScalarKind::Bool) => |x| x ^ 1,
        _ => return None,
    })
}

fn binary(op: BinaryOperator, of: ScalarKind) -> Option<fn(u32, u32) -> u32> {
    use BinaryOperator as Op;
    use ScalarKind::{Bool, Float, Sint, Uint};
    Some(match (op, of) {
        (Op::Add, Float) => bits!(f32: |x, y| x + y),
        (Op::Subtract, Float) => bits!(f32: |x, y| x - y),
        (Op::Multiply, Float) => bits!(f32: |x, y| x * y),
        (Op::Divide, Float) => bits!(f32: |x, y| x / y),
        (Op::Modulo, Float) => bits!(f32: |x, y| x % y),
        (Op::Equal, Float) => bits!(f32 is: |x, y| x == y),
        (Op::NotEqual, Float) => bits!(f32 is: |x, y| x != y),
        (Op::Less, Float) => bits!(f32 is: |x, y| x < y),
        (Op::LessEqual, Float) => bits!(f32 is: |x, y| x <= y),
        (Op::Greater, Float) => bits!(f32 is: |x, y| x > y),
        (Op::GreaterEqual, Float) => bits!(f32 is: |x, y| x >= y),
        // (The same bits, signed or not.)
        (Op::Add, Sint | Uint) => u32::wrapping_add,
        (Op::Subtract, Sint | Uint) => u32::wrapping_sub,
        (Op::Multiply, Sint | Uint) => u32::wrapping_mul,
        (Op::Equal, Sint | Uint | Bool) => |x, y| (x == y).into(),
        (Op::NotEqual, Sint | Uint | Bool) => |x, y| (x != y).into(),
        (Op::ExclusiveOr, Sint | Uint) => |x, y| x ^ y,
        (Op::Divide, Uint) => |x, y| x.checked_div(y).unwrap_or(x),
        (Op::Modulo, Uint) => |x, y| x.checked_rem(y).unwrap_or(0),
        (Op::Less, Uint) => |x, y| (x < y).into(),
        (Op::LessEqual, Uint) => |x, y| (x <= y).into(),
        (Op::Greater, Uint) => |x, y| (x > y).into(),
        (Op::GreaterEqual, Uint) => |x, y| (x >= y).into(),
        (Op::ShiftRight, Uint) => u32::wrapping_shr,
        (Op::Divide, Sint) => bits!(i32: |x, y| x.checked_div(y).unwrap_or(x)),
        (Op::Modulo, Sint) => bits!(i32: |x, y| x.checked_rem(y).unwrap_or(0)),
        (Op::Less, Sint) => bits!(i32: |x, y| x < y),
        (Op::LessEqual, Sint) => bits!(i32: |x, y| x <= y),
        (Op::Greater, Sint) => bits!(i32: |x, y| x > y),
        (Op::GreaterEqual, Sint) => bits!(i32: |x, y| x >= y),
        (Op::ShiftRight, Sint) => bits!(i32: |x, y| x.wrapping_shr(y as u32)),
        (Op::LogicalAnd | Op::And, Bool) => |x, y| x & y,
        (Op::LogicalOr | Op::InclusiveOr, Bool) => |x, y| x | y,
        _ => return None,
    })
}

fn cast(from: ScalarKind, into: ScalarKind) -> Option<fn(u32) -> u32> {
    use ScalarKind::{Bool, Float, Sint, Uint};
    Some(match (from, into) {
        (Float, Float) | (Sint | Uint | Bool, Sint | Uint) | (Bool, Bool) => |x| x,
        (Float, Sint) => |x| f32::from_bits(x) as i32 as u32,
        (Float, Uint) => |x| f32::from_bits(x) as u32,
        (Sint, Float) => |x| (x as i32 as f32).to_bits(),
        (Uint | Bool, Float) => |x| (x as f32).to_bits(),
        _ => return None,
    })
}

enum Maths {
    One(fn(u32) -> u32),
    Two(fn(u32, u32) -> u32),
    Three(fn(f32, f32, f32) -> f32),
    Vectors(fn(Vec4, Vec4) -> Vec4),
}

/// The maths a function in Rust may use (okami-material-rust's `BUILTIN`).
fn maths(fun: MathFunction) -> Option<Maths> {
    use MathFunction as F;
    Some(match fun {
        F::Abs => Maths::One(bits!(f32: |x| math::abs(x))),
        F::Sign => Maths::One(bits!(f32: |x| math::sign(x))),
        F::Floor => Maths::One(bits!(f32: |x| math::floor(x))),
        F::Ceil => Maths::One(bits!(f32: |x| math::ceil(x))),
        F::Round => Maths::One(bits!(f32: |x| math::round(x))),
        F::Fract => Maths::One(bits!(f32: |x| math::fract(x))),
        F::Sqrt => Maths::One(bits!(f32: |x| math::sqrt(x))),
        F::Exp => Maths::One(bits!(f32: |x| math::exp(x))),
        F::Exp2 => Maths::One(bits!(f32: |x| math::exp2(x))),
        F::Log => Maths::One(bits!(f32: |x| math::log(x))),
        F::Log2 => Maths::One(bits!(f32: |x| math::log2(x))),
        F::Sin => Maths::One(bits!(f32: |x| math::sin(x))),
        F::Cos => Maths::One(bits!(f32: |x| math::cos(x))),
        F::Tan => Maths::One(bits!(f32: |x| math::tan(x))),
        F::Saturate => Maths::One(bits!(f32: |x| math::saturate(x))),
        F::Atan2 => Maths::Two(bits!(f32: |y, x| math::atan2(y, x))),
        F::Min => Maths::Two(bits!(f32: |x, y| math::min(x, y))),
        F::Max => Maths::Two(bits!(f32: |x, y| math::max(x, y))),
        F::Pow => Maths::Two(bits!(f32: |x, y| math::pow(x, y))),
        F::Step => Maths::Two(bits!(f32: |edge, x| math::step(edge, x))),
        F::Clamp => Maths::Three(math::clamp),
        F::SmoothStep => Maths::Three(math::smoothstep),
        F::Mix => Maths::Three(math::mix),
        F::Dot => Maths::Vectors(|a, b| one(math::dot(a, b))),
        F::Length => Maths::Vectors(|v, _| one(math::length(v))),
        F::Distance => Maths::Vectors(|a, b| one(math::distance(a, b))),
        F::Normalize => Maths::Vectors(|v, _| math::normalize(v)),
        F::Reflect => Maths::Vectors(math::reflect),
        F::Cross => Maths::Vectors(|a, b| {
            let part = |v: Vec4| Vec3::new(v.x, v.y, v.z);
            math::cross(part(a), part(b)).extend(0.0)
        }),
        _ => return None,
    })
}

fn one(v: f32) -> Vec4 {
    Vec4::new(v, 0.0, 0.0, 0.0)
}
