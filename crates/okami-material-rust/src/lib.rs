//! **Material functions written in Rust, as WGSL** (docs/design/materials.md
//! §2.5, §2.7). One small part of Rust, read in two places:
//!
//! - `#[material_functions]` (okami-material-derive), on a module of the
//!   engine's: [`Functions::read`], while okami is compiled.
//! - a project's own `functions/stripes.rs` ([`file`]), while its content is
//!   built.
//!
//! Only the text is made here. What a name's type is, nothing here knows:
//! rustc checks the engine's, and naga the WGSL made of either.

use quote::ToTokens;
use syn::{Expr, FnArg, Item, ItemFn, ItemStruct, Pat, ReturnType, Visibility, spanned::Spanned};

mod wgsl;

/// An item functions may use: its name, its WGSL, what it uses, and itself
/// as written.
pub struct Part {
    pub name: String,
    pub wgsl: String,
    uses: Vec<String>,
    pub source: String,
    /// Lines of `wgsl` (from 0), and the line (from 1) each is made from,
    /// in order; one between two is the first's.
    lines: Vec<(usize, usize)>,
}

/// A function graphs call.
pub struct Node {
    pub name: syn::Ident,
    /// It returns a struct of its module's.
    pub returns_struct: bool,
    /// How many inputs it has.
    pub inputs: usize,
}

/// A module's (or a file's) functions.
pub struct Functions {
    names: wgsl::Names,
    parts: Vec<Part>,
    pub nodes: Vec<Node>,
}

impl Functions {
    /// Read `items`, and take the attributes that are ours off them, which
    /// leaves ordinary Rust. `is_node`: whether graphs call a function.
    pub fn read(items: &mut [Item], is_node: impl Fn(&ItemFn) -> bool) -> syn::Result<Self> {
        let mut names = wgsl::Names::default();
        for item in items.iter() {
            match item {
                Item::Struct(s) => {
                    names.structs.insert(s.ident.to_string(), fields(s)?.into_iter().map(|(n, _)| n).collect());
                }
                Item::Fn(f) => drop(names.functions.insert(f.sig.ident.to_string())),
                Item::Const(c) => drop(names.constants.insert(c.ident.to_string())),
                _ => {}
            }
        }
        let mut parts = Vec::new();
        let mut nodes = Vec::new();
        for item in items {
            match item {
                Item::Use(_) => {}
                Item::Struct(s) => {
                    let mut wgsl = format!("struct {} {{\n", s.ident);
                    for (name, ty) in fields(s)? {
                        wgsl += &format!("    {name}: {},\n", wgsl::ty(&ty, &names)?);
                    }
                    let source = format!("{}{}struct {} {}", docs(&s.attrs), public(&s.vis), s.ident, written(match &s.fields {
                        syn::Fields::Named(f) => f.brace_token.span.join(),
                        other => other.span(),
                    }, &s.fields));
                    parts.push(Part { name: s.ident.to_string(), wgsl: wgsl + "}\n", uses: Vec::new(), source, lines: vec![(0, wgsl::line(&s.ident))] });
                }
                Item::Const(c) => {
                    let mut code = wgsl::Code::new(&names);
                    let (ty, value) = (wgsl::ty(&c.ty, &names)?, code.expr(&c.expr)?);
                    parts.push(Part {
                        name: c.ident.to_string(),
                        wgsl: format!("const {}: {ty} = {value};\n", c.ident),
                        uses: code.uses,
                        source: format!("{}const {}: {} = {};", docs(&c.attrs), c.ident, written(c.ty.span(), &c.ty), written(c.expr.span(), &c.expr)),
                        lines: vec![(0, wgsl::line(&c.ident))],
                    });
                }
                Item::Fn(f) => {
                    let node = is_node(f);
                    parts.push(function(f, node, &names)?);
                    if node {
                        nodes.push(Node {
                            name: f.sig.ident.clone(),
                            returns_struct: returned(f).and_then(ident).is_some_and(|t| names.structs.contains_key(&t)),
                            inputs: f.sig.inputs.len(),
                        });
                    }
                }
                other => return Err(syn::Error::new_spanned(other, "only functions, structs, constants and `use` go in here: that's what WGSL has")),
            }
        }
        Ok(Self { names, parts, nodes })
    }

    /// The module's structs: each one's name, and its fields' in order.
    pub fn structs(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.names.structs.iter().map(|(name, fields)| (name.as_str(), fields.as_slice()))
    }

    /// Function `name` and what it uses, through others too, in the
    /// module's order.
    pub fn needed(&self, name: &str) -> Vec<&Part> {
        let mut needed = vec![name.to_owned()];
        let mut next = 0;
        while let Some(name) = needed.get(next) {
            // (Not a part: a type of WGSL's own, `Vec2`.)
            let uses = self.parts.iter().find(|p| p.name == *name).map_or(&[][..], |p| &p.uses);
            needed.extend(uses.iter().filter(|u| !needed.contains(u)).cloned().collect::<Vec<_>>());
            next += 1;
        }
        self.parts.iter().filter(|p| needed.contains(&p.name)).collect()
    }
}

/// What a file's function is in WGSL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// The function and what it uses, as a `.wgsl` file would have them,
    /// `//=` notes and all.
    pub wgsl: String,
    lines: Vec<(usize, usize)>,
}

impl File {
    /// The file's line that line `line` of [`Self::wgsl`] is made from (both
    /// from 1).
    pub fn line(&self, line: usize) -> usize {
        self.lines.iter().take_while(|(at, _)| *at < line).last().map_or(1, |(_, from)| *from)
    }
}

/// What's wrong with a file, and on which line (from 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    pub message: String,
}

/// Read `text`, a file whose function `name` graphs call; the file's others
/// help it.
pub fn file(name: &str, text: &str) -> Result<File, Vec<Problem>> {
    let read = || {
        let mut file = syn::parse_file(text)?;
        if let Some(attribute) = file.attrs.iter().find(|a| !a.path().is_ident("doc")) {
            return Err(syn::Error::new_spanned(attribute, "a function's file has no attributes of its own"));
        }
        let functions = Functions::read(&mut file.items, |f| f.sig.ident == name)?;
        if functions.nodes.is_empty() {
            let message = format!("no `fn {name}`: the function called is the one named as the file");
            return Err(syn::Error::new(proc_macro2::Span::call_site(), message));
        }
        let (mut wgsl, mut lines) = (String::new(), Vec::new());
        for part in functions.needed(name) {
            if !wgsl.is_empty() {
                wgsl.push('\n');
            }
            let before = newlines(&wgsl);
            lines.extend(part.lines.iter().map(|(at, line)| (before + at, *line)));
            wgsl += &part.wgsl;
        }
        Ok(File { wgsl, lines })
    };
    let read = read().map_err(|error: syn::Error| {
        error.into_iter().map(|e| Problem { line: e.span().start().line.max(1), message: e.to_string() }).collect()
    });
    // proc-macro2 keeps the text of everything parsed on a thread, for its
    // spans; none are left, and an editor reads a file at every key typed.
    proc_macro2::extra::invalidate_current_thread_spans();
    read
}

fn newlines(text: &str) -> usize {
    text.matches('\n').count()
}

/// `f` in WGSL, its macro attributes taken off it. A node's text has the
/// `//=` notes `.wgsl` files have (defaults, the output's name).
fn function(f: &mut ItemFn, node: bool, names: &wgsl::Names) -> syn::Result<Part> {
    let name = f.sig.ident.to_string();
    if let Some(extra) = f.sig.generics.params.first() {
        return Err(syn::Error::new_spanned(extra, "WGSL has no generic functions"));
    }
    let source = format!(
        "{}{}fn {name}{}{} {}",
        docs(&f.attrs),
        public(&f.vis),
        written(f.sig.paren_token.span.join(), &f.sig.inputs),
        returned(f).map(|t| format!(" -> {}", written(t.span(), t))).unwrap_or_default(),
        written(f.block.brace_token.span.join(), &f.block),
    );

    let mut output = None;
    let mut wrong = None;
    f.attrs.retain(|a| {
        let ours = a.path().is_ident("output");
        if ours {
            match a.parse_args::<syn::Ident>() {
                Ok(name) => output = Some(name.to_string()),
                Err(e) => wrong = Some(e),
            }
        }
        !ours
    });
    if let Some(wrong) = wrong {
        return Err(wrong);
    }

    let mut code = wgsl::Code::new(names);
    let mut text = format!("fn {name}(\n");
    let mut lines = vec![(0, wgsl::line(&f.sig))];
    for input in &mut f.sig.inputs {
        let FnArg::Typed(input) = input else {
            return Err(syn::Error::new_spanned(input, "a material function has no `self`"));
        };
        let Pat::Ident(pat) = &*input.pat else {
            return Err(syn::Error::new_spanned(&input.pat, "an input is one name"));
        };
        if let Some(mutable) = &pat.mutability {
            return Err(syn::Error::new_spanned(mutable, "WGSL's parameters can't change: `let mut` another variable"));
        }
        code.declare(&pat.ident)?;
        lines.push((newlines(&text), wgsl::line(&pat.ident)));
        text += &format!("    {}: {},", pat.ident, wgsl::ty(&input.ty, names)?);
        if let Some(at) = input.attrs.iter().position(|a| a.path().is_ident("default")) {
            let attr = input.attrs.remove(at);
            if !node {
                return Err(syn::Error::new_spanned(attr, "only a function a graph calls has defaults"));
            }
            text += &format!("  //= {}", default(&attr.parse_args::<Expr>()?)?);
        }
        text.push('\n');
    }
    lines.push((newlines(&text), wgsl::line(&f.sig.output)));
    text += ")";
    match returned(f) {
        Some(ty) => text += &format!(" -> {}", wgsl::ty(ty, names)?),
        None => return Err(syn::Error::new_spanned(&f.sig, "it returns nothing: what it returns is its output")),
    }
    text += " {";
    if let Some(output) = output {
        text += &format!("  //= {output}");
    }
    text.push('\n');
    let before = newlines(&text);
    text += &code.body(&f.block)?;
    lines.extend(code.lines.iter().map(|(at, line)| (before + at, *line)));
    text += "}\n";
    if let Some(used) = returned(f).and_then(ident) {
        code.uses.push(used);
    }
    code.uses.extend(f.sig.inputs.iter().filter_map(|i| match i {
        FnArg::Typed(i) => ident(&i.ty),
        FnArg::Receiver(_) => None,
    }));
    Ok(Part { name, wgsl: text, uses: code.uses, source, lines })
}

/// A default: a number, `[0.5, 0.5]`, `true`, or a stage input (`uv`).
fn default(value: &Expr) -> syn::Result<String> {
    Ok(match value {
        Expr::Lit(_) | Expr::Unary(_) => {
            let names = wgsl::Names::default();
            wgsl::Code::new(&names).expr(value)?
        }
        Expr::Array(list) => format!("[{}]", list.elems.iter().map(default).collect::<syn::Result<Vec<_>>>()?.join(", ")),
        Expr::Path(name) if name.path.get_ident().is_some() => name.path.get_ident().map(ToString::to_string).unwrap_or_default(),
        other => return Err(syn::Error::new_spanned(other, "a default is a number, `[0.5, 0.5]`, `true`, or a stage input (`uv`)")),
    })
}

fn fields(s: &ItemStruct) -> syn::Result<Vec<(String, syn::Type)>> {
    match &s.fields {
        syn::Fields::Named(fields) => {
            Ok(fields.named.iter().filter_map(|f| Some((f.ident.as_ref()?.to_string(), f.ty.clone()))).collect())
        }
        other => Err(syn::Error::new_spanned(other, "its fields need names: each is an output")),
    }
}

/// What `f` returns, if it says.
pub fn returned(f: &ItemFn) -> Option<&syn::Type> {
    match &f.sig.output {
        ReturnType::Type(_, ty) => Some(ty),
        ReturnType::Default => None,
    }
}

/// `ty`, if it is one name.
pub fn ident(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(path) => path.path.get_ident().map(ToString::to_string),
        _ => None,
    }
}

// ---- as written, to show in the inspector ------------------------------------------------

fn public(vis: &Visibility) -> &'static str {
    if matches!(vis, Visibility::Public(_)) { "pub " } else { "" }
}

fn docs(attrs: &[syn::Attribute]) -> String {
    let line = |a: &syn::Attribute| match &a.meta {
        syn::Meta::NameValue(m) if m.path.is_ident("doc") => match &m.value {
            Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(text), .. }) => Some(format!("///{}\n", text.value())),
            _ => None,
        },
        _ => None,
    };
    attrs.iter().filter_map(line).collect()
}

/// The source text at `span`, comments and all, less the module's indent.
/// (Not known in some tools: then `tokens`, on one line.)
fn written(span: proc_macro2::Span, tokens: &impl ToTokens) -> String {
    let Some(text) = span.source_text() else { return tokens.to_token_stream().to_string() };
    let indent = |line: &str| line.len() - line.trim_start().len();
    let least = text.lines().skip(1).filter(|l| !l.trim().is_empty()).map(indent).min().unwrap_or(0);
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default().to_owned();
    lines.fold(first, |all, line| format!("{all}\n{}", line.get(least..).unwrap_or("")))
}

#[cfg(test)]
mod tests {
    use super::*;

    const STRIPES: &str = "\
//! Notes on the file.
use okami_asset::functions::math::*;

const HALF: f32 = 0.5;

fn unused(x: f32) -> f32 {
    x
}

/// How far from a line's middle.
fn off(x: f32) -> f32 {
    abs(fract(x) - HALF)
}

#[output(value)]
pub fn stripes(
    #[default(uv)] uv: Vec2,
    #[default(8.0)] count: f32,
) -> f32 {
    let at = uv.x
        * count;
    step(0.25, off(at))
}
";

    #[test]
    fn a_file_is_its_function_and_what_that_uses() {
        let file = file("stripes", STRIPES).unwrap();
        assert_eq!(
            file.wgsl,
            "const HALF: f32 = 0.5;

fn off(
    x: f32,
) -> f32 {
    return abs(fract(x) - HALF);
}

fn stripes(
    uv: vec2<f32>,  //= uv
    count: f32,  //= 8.0
) -> f32 {  //= value
    let at = uv.x * count;
    return step(0.25, off(at));
}
"
        );
        let from = |wgsl: &str| file.line(1 + file.wgsl.lines().position(|l| l.contains(wgsl)).unwrap());
        for (wgsl, line) in [("const HALF", 4), ("fn off", 11), ("return abs", 12), ("fn stripes", 16), ("count: f32", 18), ("//= value", 19), ("let at", 20), ("return step", 22)] {
            assert_eq!(from(wgsl), line, "{wgsl}");
        }
    }

    #[test]
    fn whats_wrong_has_its_line() {
        let wrong = |name: &str, text: &str| file(name, text).unwrap_err().remove(0);
        let problem = wrong("a", "fn a(x: f32) -> f32 {\n    x.sin()\n}");
        assert_eq!(problem.line, 2);
        assert!(problem.message.contains("`pow(x, y)`"), "{problem:?}");
        assert_eq!(wrong("a", "fn a(x: f32) -> f32 {\n    x +\n}").line, 3, "not Rust");
        assert!(wrong("b", "fn a(x: f32) -> f32 { x }").message.contains("no `fn b`"));
        assert_eq!(wrong("a", "fn a(x: f32) -> f32 { x }\n\nstatic B: f32 = 1.0;").line, 3);
        assert!(wrong("a", "fn a(t: Texture) -> f32 { 1.0 }").message.contains("a type here is"));
    }
}
