//! Rust, a small part of it, as WGSL. A macro sees no types, so nothing
//! here depends on one: what would (`x.powf(y)`) is refused, and the maths in scope (`okami_asset::functions::math`) has
//! WGSL's own names and types, so what Rust accepts, WGSL does too.

use std::collections::{BTreeMap, HashSet};

use syn::{BinOp, Block, Error, Expr, Lit, Member, Pat, RangeLimits, Result, Stmt, UnOp, spanned::Spanned};

/// What the module declares.
#[derive(Default)]
pub struct Names {
    /// Structs, with their fields in order (WGSL makes one by position).
    pub structs: BTreeMap<String, Vec<String>>,
    pub functions: HashSet<String>,
    pub constants: HashSet<String>,
}

/// WGSL's functions, those `functions::math` has too.
const BUILTIN: &[&str] = &[
    "abs", "sign", "floor", "ceil", "round", "fract", "sqrt", "exp", "exp2", "log", "log2", "sin", "cos", "tan", "atan2",
    "saturate", "min", "max", "pow", "clamp", "step", "smoothstep", "mix", "dot", "cross", "length", "distance", "normalize",
    "reflect",
];

/// `functions::math`'s constants, which WGSL doesn't have.
fn known(name: &str) -> Option<f32> {
    Some(match name {
        "PI" => std::f32::consts::PI,
        "TAU" => std::f32::consts::TAU,
        "SQRT_2" => std::f32::consts::SQRT_2,
        _ => return None,
    })
}

/// The line `tokens` start on.
pub fn line(tokens: &impl Spanned) -> usize {
    tokens.span().start().line
}

pub fn ty(ty: &syn::Type, names: &Names) -> Result<String> {
    let name = super::ident(ty).unwrap_or_default();
    Ok(match name.as_str() {
        "f32" | "i32" | "u32" | "bool" => name,
        "Vec2" => "vec2<f32>".into(),
        "Vec3" => "vec3<f32>".into(),
        "Vec4" => "vec4<f32>".into(),
        own if names.structs.contains_key(own) => name,
        _ => return Err(Error::new_spanned(ty, "a type here is f32, i32, u32, bool, Vec2, Vec3, Vec4 or a struct of the module's")),
    })
}

/// A function being written.
pub struct Code<'n> {
    names: &'n Names,
    /// The variables of each block being written, outermost first.
    scopes: Vec<HashSet<String>>,
    /// The module's own items it uses.
    pub uses: Vec<String>,
    /// Lines of the body written (from 0), and the line each statement
    /// there is on in the Rust (from 1).
    pub lines: Vec<(usize, usize)>,
}

impl<'n> Code<'n> {
    pub fn new(names: &'n Names) -> Self {
        Self { names, scopes: vec![HashSet::new()], uses: Vec::new(), lines: Vec::new() }
    }

    /// A variable: WGSL has no second `let x` in one block.
    pub fn declare(&mut self, name: &syn::Ident) -> Result<()> {
        let written = name.to_string();
        if written.starts_with("r#") {
            return Err(Error::new_spanned(name, "a raw name isn't one in WGSL"));
        }
        if self.scopes.last_mut().is_some_and(|scope| !scope.insert(written)) {
            return Err(Error::new_spanned(name, format!("WGSL can't declare `{name}` again in the same block: give it another name")));
        }
        Ok(())
    }

    /// What's written next is `stmt`'s.
    fn at(&mut self, stmt: &Stmt, out: &str) {
        self.lines.push((super::newlines(out), line(stmt)));
    }

    fn is_variable(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.contains(name))
    }

    /// The function's body: its last expression is what it returns.
    pub fn body(&mut self, block: &Block) -> Result<String> {
        let mut out = String::new();
        let Some((last, before)) = block.stmts.split_last() else {
            return Err(Error::new_spanned(block, "it returns nothing"));
        };
        for stmt in before {
            self.stmt(stmt, 1, &mut out)?;
        }
        self.at(last, &out);
        match last {
            Stmt::Expr(e, None) if !matches!(e, Expr::Return(_)) => out += &format!("    return {};\n", self.expr(e)?),
            _ => self.stmt(last, 1, &mut out)?,
        }
        Ok(out)
    }

    fn block(&mut self, block: &Block, depth: usize, out: &mut String) -> Result<()> {
        self.scopes.push(HashSet::new());
        for stmt in &block.stmts {
            self.stmt(stmt, depth, out)?;
        }
        self.scopes.pop();
        Ok(())
    }

    fn stmt(&mut self, stmt: &Stmt, depth: usize, out: &mut String) -> Result<()> {
        let pad = "    ".repeat(depth);
        self.at(stmt, out);
        match stmt {
            Stmt::Local(local) => {
                let Some(init) = local.init.as_ref().filter(|i| i.diverge.is_none()) else {
                    return Err(Error::new_spanned(local, "give it a value here"));
                };
                let value = self.expr(&init.expr)?;
                let (pat, typed) = match &local.pat {
                    Pat::Type(t) => (&*t.pat, format!(": {}", ty(&t.ty, self.names)?)),
                    pat => (pat, String::new()),
                };
                let Pat::Ident(name) = pat else {
                    return Err(Error::new_spanned(pat, "WGSL's `let` takes one name"));
                };
                self.declare(&name.ident)?;
                let keyword = if name.mutability.is_some() { "var" } else { "let" };
                *out += &format!("{pad}{keyword} {}{typed} = {value};\n", name.ident);
            }
            Stmt::Expr(e, _) => self.act(e, depth, out)?,
            other => return Err(Error::new_spanned(other, "WGSL has nothing like this")),
        }
        Ok(())
    }

    /// An expression as a statement.
    fn act(&mut self, e: &Expr, depth: usize, out: &mut String) -> Result<()> {
        let pad = "    ".repeat(depth);
        match e {
            Expr::Assign(a) => *out += &format!("{pad}{} = {};\n", self.expr(&a.left)?, self.expr(&a.right)?),
            Expr::Binary(b) if assigns(&b.op).is_some() => {
                let op = assigns(&b.op).unwrap_or_default();
                *out += &format!("{pad}{} {op} {};\n", self.expr(&b.left)?, self.expr(&b.right)?);
            }
            Expr::If(i) => {
                *out += &pad;
                self.if_(i, depth, out)?;
            }
            // Written out, a block per step. Not a WGSL loop: wgpu guards each
            // against running for ever, and Metal's compiler (macOS 27.3)
            // makes wrong numbers of that.
            Expr::ForLoop(f) => {
                let (Pat::Ident(name), Expr::Range(range)) = (&*f.pat, bare(&f.expr)) else {
                    return Err(Error::new_spanned(&f.expr, "a `for` goes over a range, `for i in 0..5`"));
                };
                let ends = range.start.as_deref().and_then(whole).zip(range.end.as_deref().and_then(whole));
                let Some((from, to)) = ends else {
                    return Err(Error::new_spanned(range, "both ends are numbers written here, `0..5`: a shader gets each step written out"));
                };
                let to = if matches!(range.limits, RangeLimits::Closed(_)) { to + 1 } else { to };
                if to - from > MOST_STEPS {
                    return Err(Error::new_spanned(range, format!("at most {MOST_STEPS} steps: a shader gets each written out")));
                }
                for i in from..to {
                    self.scopes.push(HashSet::new());
                    self.declare(&name.ident)?;
                    *out += &format!("{pad}{{\n{pad}    let {} = {i};\n", name.ident);
                    for stmt in &f.body.stmts {
                        self.stmt(stmt, depth + 1, out)?;
                    }
                    self.scopes.pop();
                    *out += &format!("{pad}}}\n");
                }
            }
            Expr::While(_) | Expr::Loop(_) | Expr::Break(_) | Expr::Continue(_) => {
                return Err(Error::new_spanned(e, "a loop here is a `for` over a fixed range, all of it: a shader gets each step written out"));
            }
            Expr::Return(r) => match &r.expr {
                Some(value) => *out += &format!("{pad}return {};\n", self.expr(value)?),
                None => return Err(Error::new_spanned(r, "it returns nothing")),
            },
            other => return Err(Error::new_spanned(other, "a statement here is a `let`, an assignment, `if`, `for` or `return`")),
        }
        Ok(())
    }

    fn if_(&mut self, i: &syn::ExprIf, depth: usize, out: &mut String) -> Result<()> {
        let pad = "    ".repeat(depth);
        *out += &format!("if {} {{\n", self.expr(&i.cond)?);
        self.block(&i.then_branch, depth + 1, out)?;
        *out += &format!("{pad}}}");
        match i.else_branch.as_ref().map(|(_, e)| &**e) {
            None => out.push('\n'),
            Some(Expr::If(next)) => {
                *out += " else ";
                self.if_(next, depth, out)?;
            }
            Some(Expr::Block(b)) => {
                *out += " else {\n";
                self.block(&b.block, depth + 1, out)?;
                *out += &format!("{pad}}}\n");
            }
            Some(other) => return Err(Error::new_spanned(other, "an `else` is a block")),
        }
        Ok(())
    }

    pub fn expr(&mut self, e: &Expr) -> Result<String> {
        Ok(match e {
            Expr::Lit(l) => match &l.lit {
                Lit::Float(f) if matches!(f.suffix(), "" | "f32") => f.base10_digits().to_owned(),
                Lit::Int(n) => match n.suffix() {
                    "" => n.base10_digits().to_owned(),
                    "i32" => format!("{}i", n.base10_digits()),
                    "u32" => format!("{}u", n.base10_digits()),
                    _ => return Err(Error::new_spanned(n, "WGSL's whole numbers are i32 and u32")),
                },
                Lit::Bool(b) => b.value.to_string(),
                other => return Err(Error::new_spanned(other, "a value is a number or a bool")),
            },
            Expr::Paren(p) => format!("({})", self.expr(&p.expr)?),
            Expr::Group(g) => self.expr(&g.expr)?,
            Expr::Path(p) => self.path(&p.path)?,
            Expr::Unary(u) => match u.op {
                UnOp::Neg(_) => format!("-{}", self.expr(&u.expr)?),
                UnOp::Not(_) => format!("!{}", self.expr(&u.expr)?),
                _ => return Err(Error::new_spanned(u, "WGSL has no references here")),
            },
            Expr::Binary(b) => {
                let Some(op) = operator(&b.op) else {
                    return Err(Error::new_spanned(b.op, "not an operator WGSL has here"));
                };
                // `a && b || c` needs its parentheses in WGSL, and so does
                // `a ^ b >> c`.
                let mut side = |e: &Expr| -> Result<String> {
                    let text = self.expr(e)?;
                    let logic = |op: &BinOp| matches!(op, BinOp::And(_) | BinOp::Or(_));
                    let bits = |op: &BinOp| matches!(op, BinOp::BitXor(_) | BinOp::Shr(_));
                    let mixed = matches!(e, Expr::Binary(inner) if operator(&inner.op) != Some(op)
                        && (logic(&inner.op) && logic(&b.op) || bits(&inner.op) || bits(&b.op)));
                    Ok(if mixed { format!("({text})") } else { text })
                };
                format!("{} {op} {}", side(&b.left)?, side(&b.right)?)
            }
            Expr::Cast(c) => format!("{}({})", ty(&c.ty, self.names)?, self.expr(&c.expr)?),
            Expr::Field(f) => match &f.member {
                Member::Named(name) => format!("{}.{name}", self.expr(&f.base)?),
                Member::Unnamed(_) => return Err(Error::new_spanned(f, "WGSL has no tuples: make a struct")),
            },
            Expr::MethodCall(m) => {
                let name = m.method.to_string();
                // Whole numbers wrap round in WGSL as it is; Rust has to be told.
                if let ("wrapping_add" | "wrapping_mul", [by]) = (name.as_str(), &*m.args.iter().collect::<Vec<_>>()) {
                    let op = if name == "wrapping_add" { "+" } else { "*" };
                    return Ok(format!("(({}) {op} ({}))", self.expr(&m.receiver)?, self.expr(by)?));
                }
                let swizzle = (2..=4).contains(&name.len()) && name.chars().all(|c| "xyzw".contains(c));
                if !swizzle || !m.args.is_empty() {
                    return Err(Error::new_spanned(
                        &m.method,
                        format!("only a swizzle (`v.xy()`) is called on a value here; maths is WGSL's: `pow(x, y)`, not `x.{name}(..)`"),
                    ));
                }
                format!("{}.{name}", self.expr(&m.receiver)?)
            }
            Expr::Call(c) => {
                let Expr::Path(function) = &*c.func else {
                    return Err(Error::new_spanned(&c.func, "a call is of a function by its name"));
                };
                let function = self.callee(&function.path)?;
                format!("{function}({})", c.args.iter().map(|a| self.expr(a)).collect::<Result<Vec<_>>>()?.join(", "))
            }
            Expr::Struct(s) => {
                let name = s.path.get_ident().map(ToString::to_string).unwrap_or_default();
                let Some(order) = self.names.structs.get(&name) else {
                    return Err(Error::new_spanned(&s.path, "not a struct of this module's"));
                };
                if let Some(rest) = &s.rest {
                    return Err(Error::new_spanned(rest, "WGSL needs every field given"));
                }
                let mut given = Vec::new();
                for field in order {
                    // (One missing is Rust's to say.)
                    if let Some(f) = s.fields.iter().find(|f| matches!(&f.member, Member::Named(n) if n == field)) {
                        given.push(self.expr(&f.expr)?);
                    }
                }
                self.uses.push(name.clone());
                format!("{name}({})", given.join(", "))
            }
            Expr::If(i) => {
                let otherwise = i.else_branch.as_ref().map(|(_, e)| &**e);
                let Some(otherwise) = otherwise else {
                    return Err(Error::new_spanned(i, "as a value, an `if` needs its `else`"));
                };
                let then = self.value_of(&i.then_branch)?;
                let otherwise = match otherwise {
                    Expr::Block(b) => self.value_of(&b.block)?,
                    other => self.expr(other)?,
                };
                format!("select({otherwise}, {then}, {})", self.expr(&i.cond)?)
            }
            other => return Err(Error::new_spanned(other, "this isn't in the part of Rust that's also written as WGSL")),
        })
    }

    /// An `if`'s side, as a value: one expression (both sides are computed
    /// in WGSL, by its `select`).
    fn value_of(&mut self, block: &Block) -> Result<String> {
        match block.stmts.as_slice() {
            [Stmt::Expr(e, None)] => self.expr(e),
            _ => Err(Error::new_spanned(block, "as a value, each side of an `if` is one expression; else assign to a `let mut`")),
        }
    }

    fn path(&mut self, path: &syn::Path) -> Result<String> {
        if let Some(name) = path.get_ident() {
            let name = name.to_string();
            if self.is_variable(&name) {
                return Ok(name);
            }
            if self.names.constants.contains(&name) {
                self.uses.push(name.clone());
                return Ok(name);
            }
            if let Some(value) = known(&name) {
                return Ok(format!("{value:?}"));
            }
            return Err(Error::new_spanned(path, format!("no `{name}` in this module, nor one WGSL has")));
        }
        Ok(match (vector(path), last(path).as_str()) {
            (Some(n), "ZERO") => format!("vec{n}<f32>(0.0)"),
            (Some(n), "ONE") => format!("vec{n}<f32>(1.0)"),
            _ => return Err(Error::new_spanned(path, "WGSL has nothing by this name")),
        })
    }

    fn callee(&mut self, path: &syn::Path) -> Result<String> {
        if let Some(name) = path.get_ident() {
            let name = name.to_string();
            if self.names.functions.contains(&name) {
                self.uses.push(name.clone());
                return Ok(name);
            }
            return match name.as_str() {
                "vec2" | "vec3" | "vec4" => Ok(format!("{name}<f32>")),
                "bits" => Ok("bitcast<u32>".into()),
                _ if BUILTIN.contains(&name.as_str()) => Ok(name),
                _ => Err(Error::new_spanned(path, format!("no function `{name}` in this module, nor in `functions::math`"))),
            };
        }
        match (vector(path), last(path).as_str()) {
            (Some(n), "new" | "splat") => Ok(format!("vec{n}<f32>")),
            _ => Err(Error::new_spanned(path, "WGSL has no such function")),
        }
    }
}

/// `Vec3` of `Vec3::splat`: 3.
fn vector(path: &syn::Path) -> Option<u32> {
    let mut parts = path.segments.iter();
    match (parts.next()?.ident.to_string().as_str(), path.segments.len()) {
        ("Vec2", 2) => Some(2),
        ("Vec3", 2) => Some(3),
        ("Vec4", 2) => Some(4),
        _ => None,
    }
}

fn last(path: &syn::Path) -> String {
    path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default()
}

/// The most steps a `for` may have.
const MOST_STEPS: i64 = 32;

/// A whole number, as written.
fn whole(e: &Expr) -> Option<i64> {
    match bare(e) {
        Expr::Lit(syn::ExprLit { lit: Lit::Int(n), .. }) => n.base10_parse().ok(),
        Expr::Unary(syn::ExprUnary { op: UnOp::Neg(_), expr, .. }) => whole(expr).map(|n| -n),
        _ => None,
    }
}

fn bare(e: &Expr) -> &Expr {
    match e {
        Expr::Paren(p) => bare(&p.expr),
        Expr::Group(g) => bare(&g.expr),
        e => e,
    }
}

fn operator(op: &BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::Add(_) => "+",
        BinOp::Sub(_) => "-",
        BinOp::Mul(_) => "*",
        BinOp::Div(_) => "/",
        BinOp::Rem(_) => "%",
        BinOp::And(_) => "&&",
        BinOp::Or(_) => "||",
        BinOp::Eq(_) => "==",
        BinOp::Ne(_) => "!=",
        BinOp::Lt(_) => "<",
        BinOp::Le(_) => "<=",
        BinOp::Gt(_) => ">",
        BinOp::Ge(_) => ">=",
        BinOp::BitXor(_) => "^",
        BinOp::Shr(_) => ">>",
        _ => return None,
    })
}

fn assigns(op: &BinOp) -> Option<&'static str> {
    Some(match op {
        BinOp::AddAssign(_) => "+=",
        BinOp::SubAssign(_) => "-=",
        BinOp::MulAssign(_) => "*=",
        BinOp::DivAssign(_) => "/=",
        BinOp::BitXorAssign(_) => "^=",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use proc_macro2::Span;

    use super::*;

    fn body(text: &str) -> Result<String> {
        let mut names = Names::default();
        names.structs.insert("Pair".into(), vec!["a".into(), "b".into()]);
        names.functions.insert("half".into());
        names.constants.insert("K".into());
        let mut code = Code::new(&names);
        for input in ["x", "v"] {
            code.declare(&syn::Ident::new(input, Span::call_site()))?;
        }
        code.body(&syn::parse_str::<Block>(&format!("{{ {text} }}")).expect("Rust"))
    }

    #[test]
    fn values_and_calls() {
        assert_eq!(body("v.xy() * 2.0 + Vec2::splat(x)").unwrap(), "    return v.xy * 2.0 + vec2<f32>(x);\n");
        assert_eq!(body("pow(half(x), K)").unwrap(), "    return pow(half(x), K);\n");
        assert_eq!(body("if x < 1.0 { x } else { -x }").unwrap(), "    return select(-x, x, x < 1.0);\n");
        assert_eq!(body("Pair { b: x, a: 1.0 }").unwrap(), "    return Pair(1.0, x);\n", "in the struct's order");
        assert_eq!(body("x < 1.0 && x > 0.0 || x == 2.0").unwrap(), "    return (x < 1.0 && x > 0.0) || x == 2.0;\n");
        assert_eq!(body("(bits(x) ^ bits(x) >> 16u32) as f32").unwrap(), "    return f32((bitcast<u32>(x) ^ (bitcast<u32>(x) >> 16u)));\n");
        assert_eq!(body("half(x).wrapping_mul(3).wrapping_add(K)").unwrap(), "    return ((((half(x)) * (3))) + (K));\n");
        assert_eq!(body("x * TAU").unwrap(), "    return x * 6.2831855;\n");
    }

    #[test]
    fn statements() {
        let text = body("let mut sum = 0.0; for i in -1..1 { if i == 0 { sum = 1.0; } sum += x * i as f32; } sum").unwrap();
        let step = |i: i32| {
            format!("    {{\n        let i = {i};\n        if i == 0 {{\n            sum = 1.0;\n        }}\n        sum += x * f32(i);\n    }}\n")
        };
        assert_eq!(text, format!("    var sum = 0.0;\n{}{}    return sum;\n", step(-1), step(0)), "each step written out");
    }

    #[test]
    fn what_wgsl_cant_say_is_refused() {
        let error = |text: &str| body(text).expect_err(text).to_string();
        assert!(error("x.powf(2.0)").contains("`pow(x, y)`"));
        assert!(error("let a = x; let a = a * 2.0; a").contains("another name"));
        assert!(error("(x, x)").contains("part of Rust"));
        assert!(error("let y = if x > 0.0 { let z = x; z } else { x }; y").contains("one expression"));
        assert!(error("lerp(x, x, x)").contains("no function `lerp`"));
        assert!(error("y").contains("no `y`"));
        assert!(error("for i in v { } x").contains("range"));
        assert!(error("let n = 3; for i in 0..n { } x").contains("written out"));
        assert!(error("for i in 0..1000 { } x").contains("at most"));
        assert!(error("while x > 0.0 { } x").contains("fixed range"));
        // In an inner block, a name again is fine in both.
        assert!(body("let mut s = x; for i in 0..2 { let y = s; s += y; } s").is_ok());
    }
}
