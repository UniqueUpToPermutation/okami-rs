//! `#[material_functions]` (docs/design/materials.md §2.5): a module of
//! material functions written in Rust. Rust compiles them, for baking
//! textures on the CPU; the macro writes the same functions in WGSL, for
//! shaders. Use it through `okami_asset::functions`, whose docs say what
//! the module may hold.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{ToTokens, quote};
use syn::{Expr, FnArg, Item, ItemFn, ItemMod, ItemStruct, Pat, ReturnType, Visibility, spanned::Spanned};

mod wgsl;

/// On a module written out in place (`mod name { ... }`): each of its `pub`
/// functions becomes a material function, listed in the module's
/// `FUNCTIONS`. A function's inputs may have `#[default(...)]`, and a
/// function returning one value an `#[output(name)]`.
#[proc_macro_attribute]
pub fn material_functions(_: TokenStream, item: TokenStream) -> TokenStream {
    let module = syn::parse_macro_input!(item as ItemMod);
    expand(module).unwrap_or_else(|e| e.to_compile_error()).into()
}

/// An item other functions may use: its name, its WGSL, what it uses, and
/// itself as written.
struct Part {
    name: String,
    wgsl: String,
    uses: Vec<String>,
    source: String,
}

fn expand(mut module: ItemMod) -> syn::Result<Tokens> {
    let Some((_, items)) = &mut module.content else {
        return Err(syn::Error::new_spanned(&module, "write the module here, `mod name { ... }`: a macro doesn't see another file"));
    };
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
    for item in items.iter_mut() {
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
                parts.push(Part { name: s.ident.to_string(), wgsl: wgsl + "}\n", uses: Vec::new(), source });
                s.attrs.push(syn::parse_quote!(#[derive(Debug, Clone, Copy, PartialEq)]));
            }
            Item::Const(c) => {
                let mut code = wgsl::Code::new(&names);
                let (ty, value) = (wgsl::ty(&c.ty, &names)?, code.expr(&c.expr)?);
                parts.push(Part {
                    name: c.ident.to_string(),
                    wgsl: format!("const {}: {ty} = {value};\n", c.ident),
                    uses: code.uses,
                    source: format!("{}const {}: {} = {};", docs(&c.attrs), c.ident, written(c.ty.span(), &c.ty), written(c.expr.span(), &c.expr)),
                });
            }
            Item::Fn(f) => {
                let node = matches!(f.vis, Visibility::Public(_));
                parts.push(function(f, node, &names)?);
                if node {
                    nodes.push((f.sig.ident.clone(), returned(f).and_then(ident).is_some_and(|t| names.structs.contains_key(&t)), f.sig.inputs.len()));
                }
            }
            other => return Err(syn::Error::new_spanned(other, "only functions, structs, constants and `use` go in here: that's what WGSL has")),
        }
    }

    let listed = nodes.iter().map(|(name, _, count)| {
        // What it uses, through others too, in the module's order.
        let mut needed = vec![name.to_string()];
        let mut next = 0;
        while let Some(name) = needed.get(next) {
            // (Not a part: a type of WGSL's own, `Vec2`.)
            let uses = parts.iter().find(|p| p.name == *name).map_or(&[][..], |p| &p.uses);
            needed.extend(uses.iter().filter(|u| !needed.contains(u)).cloned().collect::<Vec<_>>());
            next += 1;
        }
        let needed = || parts.iter().filter(|p| needed.contains(&p.name));
        let text: String = needed().map(|p| p.wgsl.as_str()).collect::<Vec<_>>().join("\n");
        let source = needed().map(|p| p.source.as_str()).collect::<Vec<_>>().join("\n\n") + "\n";
        let path = name.to_string();
        let args = (0..*count).map(|i| quote!(::okami_asset::functions::Argument::from_value(args[#i])));
        quote! {
            ::okami_asset::functions::RustFunction {
                name: #path,
                wgsl: #text,
                source: #source,
                run: |args| ::okami_asset::functions::Returned::into_values(#name(#(#args),*)),
            }
        }
    });
    let listed: Vec<Tokens> = listed.collect();
    let returned = names.structs.iter().map(|(name, fields)| {
        let name = syn::Ident::new(name, proc_macro2::Span::call_site());
        let fields = fields.iter().map(|f| syn::Ident::new(f, proc_macro2::Span::call_site()));
        quote! {
            impl ::okami_asset::functions::Returned for #name {
                fn into_values(self) -> Vec<::okami_asset::graph::Value> {
                    vec![#(::okami_asset::functions::Argument::into_value(self.#fields)),*]
                }
            }
        }
    });
    items.push(syn::parse_quote! {
        /// The module's `pub` functions, as materials and textures call them.
        pub static FUNCTIONS: &[::okami_asset::functions::RustFunction] = &[#(#listed),*];
    });
    for item in returned {
        items.push(Item::Verbatim(item));
    }
    Ok(module.into_token_stream())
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
        text += &format!("    {}: {},", pat.ident, wgsl::ty(&input.ty, names)?);
        if let Some(at) = input.attrs.iter().position(|a| a.path().is_ident("default")) {
            let attr = input.attrs.remove(at);
            if !node {
                return Err(syn::Error::new_spanned(attr, "only a `pub` function, a node, has defaults"));
            }
            text += &format!("  //= {}", default(&attr.parse_args::<Expr>()?)?);
        }
        text.push('\n');
    }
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
    text += &code.body(&f.block)?;
    text += "}\n";
    if let Some(used) = returned(f).and_then(ident) {
        code.uses.push(used);
    }
    code.uses.extend(f.sig.inputs.iter().filter_map(|i| match i {
        FnArg::Typed(i) => ident(&i.ty),
        FnArg::Receiver(_) => None,
    }));
    Ok(Part { name, wgsl: text, uses: code.uses, source })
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

fn returned(f: &ItemFn) -> Option<&syn::Type> {
    match &f.sig.output {
        ReturnType::Type(_, ty) => Some(ty),
        ReturnType::Default => None,
    }
}

fn ident(ty: &syn::Type) -> Option<String> {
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
