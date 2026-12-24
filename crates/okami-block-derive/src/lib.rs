//! `#[derive(Ports)]`: generates `okami_block::Ports::register_ports` from a
//! block struct's annotated fields. Documented on the re-export,
//! `okami_block::Ports`.
//!
//! `#[derive(Describe)]`: generates `okami_block::Describe` (what a type is
//! made of, for inspection). Documented on the re-export.

use proc_macro::TokenStream;
use proc_macro2::{Span, TokenStream as Tokens};
use quote::{quote, quote_spanned};
use syn::{
    Data, DeriveInput, Expr, Field, Fields, Ident, LitInt, LitStr, Type, parse_macro_input, spanned::Spanned,
};

#[proc_macro_derive(Ports, attributes(input, output, inbox, outbox, child, private, state))]
pub fn derive_ports(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand(&input) {
        Ok(tokens) => tokens.into(),
        // Errors become `compile_error!`s pointing at the offending code.
        Err(err) => err.to_compile_error().into(),
    }
}

/// `#[derive(BlockDoc)]`: the type's doc comment as `Self::BLOCK_DOC`, for
/// blocks that implement `Ports` by hand, to return from `Ports::doc`
/// (what `#[derive(Ports)]` generates by itself).
/// `#[okami_block::block]` on an `impl Block for X`: says, at compile time,
/// whether the impl gives `process` a body that does something
/// (`Block::defines_process`). The workstream never runs a block with
/// children (it is structure only, docs/design/scene-forest.md), and warns
/// when such a block's impl defines `process`: that work would be lost.
#[proc_macro_attribute]
pub fn block(attr: TokenStream, item: TokenStream) -> TokenStream {
    if !attr.is_empty() {
        return syn::Error::new(proc_macro2::Span::call_site(), "#[block] takes no arguments")
            .to_compile_error()
            .into();
    }
    let mut item = syn::parse_macro_input!(item as syn::ItemImpl);
    let defines = item.items.iter().any(|it| match it {
        syn::ImplItem::Fn(f) if f.sig.ident == "process" => !is_empty_body(&f.block),
        _ => false,
    });
    if defines {
        item.items.push(syn::parse_quote! {
            fn defines_process(&self) -> bool {
                true
            }
        });
    }
    quote!(#item).into()
}

/// A body that does nothing: no statements, or only `let _ = ..;` ones
/// (silencing an unused `io`).
fn is_empty_body(block: &syn::Block) -> bool {
    block.stmts.iter().all(|stmt| match stmt {
        syn::Stmt::Local(local) => matches!(local.pat, syn::Pat::Wild(_)),
        _ => false,
    })
}

#[proc_macro_derive(BlockDoc)]
pub fn derive_block_doc(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    let doc = doc_comment(&input.attrs);
    let ident = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    quote! {
        impl #impl_generics #ident #type_generics #where_clause {
            /// This type's doc comment, for [`Ports::doc`](::okami_block::Ports::doc).
            #[doc(hidden)]
            pub const BLOCK_DOC: &'static str = #doc;
        }
    }
    .into()
}

/// What a field's attribute asks for.
enum Kind {
    Input { default: Option<Expr>, merge: Option<Ident>, take: bool },
    Output { initial: Option<Expr> },
    Inbox { capacity: Option<Expr>, latest: bool },
    Outbox,
    Child { init: Option<Expr> },
}

struct PortField {
    ident: Ident,
    name: String,
    /// `id = N`: an explicit key.
    id: Option<LitInt>,
    kind: Kind,
    private: bool,
    /// `provides = TAG` / `requests = TAG` (ports and mailboxes).
    provides: Option<Expr>,
    requests: Option<Expr>,
    span: Span,
}

fn expand(input: &DeriveInput) -> syn::Result<Tokens> {
    let fields = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(fields) => fields.named.iter().collect::<Vec<_>>(),
            Fields::Unit => Vec::new(),
            Fields::Unnamed(_) => {
                return Err(syn::Error::new(input.span(), "#[derive(Ports)] needs named fields (or none)"));
            }
        },
        _ => return Err(syn::Error::new(input.span(), "#[derive(Ports)] works on structs only")),
    };

    // Report every bad field at once, not just the first.
    let mut ports = Vec::new();
    let mut state = Vec::new();
    let mut errors: Option<syn::Error> = None;
    for field in fields {
        let is_state = field.attrs.iter().any(|a| a.path().is_ident("state"));
        let result = match parse_field(field) {
            Ok(Some(_)) if is_state => {
                Err(syn::Error::new(field.span(), "#[state] goes on plain fields, not ports, mailboxes or children"))
            }
            Ok(Some(port)) => {
                ports.push(port);
                Ok(())
            }
            Ok(None) if is_state => {
                state.push(field.ident.clone().expect("named fields"));
                Ok(())
            }
            Ok(None) => Ok(()),
            Err(err) => Err(err),
        };
        if let Err(err) = result {
            match &mut errors {
                Some(errors) => errors.combine(err),
                None => errors = Some(err),
            }
        }
    }
    if let Some(errors) = errors {
        return Err(errors);
    }

    let statements = ports.iter().map(|port| {
        let PortField { ident, name, span, id, .. } = port;
        // Identity: the explicit id, or a hash of the *field* name (not the
        // label), so relabelling never breaks saved data.
        let field = ident.to_string();
        let key = match id {
            Some(id) => quote! { ::okami_block::Key::new(#id) },
            None => quote! { ::okami_block::Key::named(#field) },
        };
        let spec = quote! { ::okami_block::Spec::new(#key, #name) };
        let register = match &port.kind {
            Kind::Input { default, merge: None, .. } => {
                let default = or_default(default);
                quote_spanned! {*span=> self.#ident = r.input(#spec, #default); }
            }
            Kind::Input { default, merge: Some(mode), .. } => {
                let default = or_default(default);
                quote_spanned! {*span=>
                    self.#ident = r.input_merged(#spec, #default, ::okami_block::MergeMode::#mode);
                }
            }
            Kind::Output { initial } => {
                let initial = or_default(initial);
                quote_spanned! {*span=> self.#ident = r.output(#spec, #initial); }
            }
            Kind::Inbox { capacity, latest } => {
                let delivery = match (capacity, latest) {
                    (_, true) => quote! { ::okami_block::Delivery::Latest },
                    (Some(capacity), false) => quote! { ::okami_block::Delivery::Queue(#capacity) },
                    (None, false) => quote! { ::core::default::Default::default() },
                };
                quote_spanned! {*span=> self.#ident = r.inbox(#spec, #delivery); }
            }
            Kind::Outbox => quote_spanned! {*span=> self.#ident = r.outbox(#spec); },
            Kind::Child { init } => {
                let init = or_default(init);
                quote_spanned! {*span=> self.#ident = r.child(#spec, #init); }
            }
        };
        let private = port.private.then(|| quote_spanned! {*span=> r.private(self.#ident); });
        let take = matches!(port.kind, Kind::Input { take: true, .. })
            .then(|| quote_spanned! {*span=> r.takes(self.#ident); });
        let provides = port.provides.as_ref().map(|tag| quote_spanned! {*span=> r.provide(self.#ident, #tag); });
        let requests = port.requests.as_ref().map(|tag| quote_spanned! {*span=> r.request(self.#ident, #tag); });
        // What the port carries, if its type can say (see
        // `okami_core::describe`: autoref specialization picks `Describe` when
        // implemented, else nothing). Not for children.
        let describe = (!matches!(port.kind, Kind::Child { .. })).then(|| {
            quote_spanned! {*span=>
                {
                    #[allow(unused_imports)]
                    use ::okami_block::describe::{ViaDescribe as _, ViaUnknown as _};
                    let desc = (&&::okami_block::describe_port(&self.#ident)).port_desc();
                    r.describe(self.#ident, desc);
                }
            }
        });
        // What the value type tells late blocks (`okami_block::late`), the
        // same way: `Marked` if implemented, else nothing.
        let mark = (!matches!(port.kind, Kind::Child { .. })).then(|| {
            quote_spanned! {*span=>
                {
                    #[allow(unused_imports)]
                    use ::okami_block::late::{ViaMarked as _, ViaUnmarked as _};
                    let mark = (&&::okami_block::late::mark_port(&self.#ident)).port_mark();
                    r.set_mark(self.#ident, mark);
                }
            }
        });
        quote! { #register #private #take #provides #requests #describe #mark }
    });

    // On a rebuild, `#[state]` fields move over from the running instance.
    // Swapping (not cloning) so it never allocates on the stepping thread.
    let carry = (!state.is_empty()).then(|| {
        quote! {
            fn carry_state(&mut self, previous: &mut dyn ::core::any::Any) {
                if let ::core::option::Option::Some(previous) = previous.downcast_mut::<Self>() {
                    #( ::core::mem::swap(&mut self.#state, &mut previous.#state); )*
                }
            }
        }
    });

    // The type's doc comment, for inspection (`Ports::doc`).
    let doc = doc_comment(&input.attrs);
    let doc = (!doc.is_empty()).then(|| {
        quote! {
            fn doc(&self) -> &'static str {
                #doc
            }
        }
    });

    let ident = &input.ident;
    let (impl_generics, type_generics, where_clause) = input.generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::okami_block::Ports for #ident #type_generics #where_clause {
            fn register_ports(&mut self, r: &mut ::okami_block::Registrar<'_>) {
                let _ = &r; // silence "unused" for blocks without annotated fields
                #(#statements)*
            }
            #carry
            #doc
        }
    })
}

/// The `///` lines (`#[doc = "..."]` attributes) as one Markdown text: each
/// line with the one space after `///` taken off, joined with newlines.
fn doc_comment(attrs: &[syn::Attribute]) -> String {
    let lines: Vec<String> = attrs
        .iter()
        .filter(|a| a.path().is_ident("doc"))
        .filter_map(|a| match &a.meta {
            syn::Meta::NameValue(syn::MetaNameValue {
                value: Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }), ..
            }) => Some(s.value()),
            _ => None,
        })
        .map(|line| line.strip_prefix(' ').unwrap_or(&line).trim_end().to_owned())
        .collect();
    lines.join("\n").trim().to_owned()
}

/// `default = expr` if given, else the type's `Default`.
fn or_default(expr: &Option<Expr>) -> Tokens {
    match expr {
        Some(expr) => quote! { #expr },
        None => quote! { ::core::default::Default::default() },
    }
}

/// Read a field's `#[input(..)]` / `#[output(..)]` / `#[child(..)]` /
/// `#[private]`. `None` for fields without any (plain block state).
fn parse_field(field: &Field) -> syn::Result<Option<PortField>> {
    let ident = field.ident.clone().expect("named fields");
    let mut name = ident.to_string();
    let mut id = None;
    let mut kind = None;
    let mut private = false;
    let (mut provides, mut requests) = (None, None);

    for attr in &field.attrs {
        if attr.path().is_ident("private") {
            private = true;
            continue;
        }
        let Some(which) = ["input", "output", "inbox", "outbox", "child"].into_iter().find(|w| attr.path().is_ident(w))
        else {
            continue;
        };
        if kind.is_some() {
            return Err(syn::Error::new(attr.span(), "a field can be only one of input, output, inbox, outbox or child"));
        }

        let (mut value, mut merge, mut latest, mut take) = (None, None, false, false);
        // `#[input]` alone has no arguments; `#[input(..)]` has some.
        if matches!(attr.meta, syn::Meta::List(_)) {
            attr.parse_nested_meta(|meta| {
                let key = meta.path.get_ident().map(Ident::to_string).unwrap_or_default();
                match (which, key.as_str()) {
                    (_, "name") => name = meta.value()?.parse::<LitStr>()?.value(),
                    (_, "id") => id = Some(meta.value()?.parse::<LitInt>()?),
                    ("input", "default") | ("output", "initial") | ("child", "init") | ("inbox", "capacity") => {
                        value = Some(meta.value()?.parse::<Expr>()?);
                    }
                    ("inbox", "latest") => latest = true,
                    ("input", "take") => take = true,
                    (w, "provides") if w != "child" => provides = Some(meta.value()?.parse::<Expr>()?),
                    (w, "requests") if w != "child" => requests = Some(meta.value()?.parse::<Expr>()?),
                    ("input", "merge") => {
                        let mode: Ident = meta.value()?.parse()?;
                        if !["Single", "Append", "Sum", "Drain"].contains(&mode.to_string().as_str()) {
                            return Err(meta.error("merge must be Single, Append, Sum or Drain"));
                        }
                        merge = Some(mode);
                    }
                    _ => {
                        let allowed = match which {
                            "input" => "name, id, default, merge, take, provides, requests",
                            "output" => "name, id, initial, provides, requests",
                            "inbox" => "name, id, capacity, latest, provides, requests",
                            "outbox" => "name, id, provides, requests",
                            _ => "name, id, init",
                        };
                        return Err(meta.error(format!("unknown argument for #[{which}]; expected {allowed}")));
                    }
                }
                Ok(())
            })?;
        }

        // Catch "wrong handle type" here, with a clear message, rather than
        // as a type error inside generated code.
        let expected = match which {
            "input" => "In",
            "output" => "Out",
            "inbox" => "Inbox",
            "outbox" => "Outbox",
            _ => "Child",
        };
        if outer_type_name(&field.ty).as_deref() != Some(expected) {
            return Err(syn::Error::new(field.ty.span(), format!("#[{which}] fields must have type {expected}<..>")));
        }
        if latest && value.is_some() {
            return Err(syn::Error::new(attr.span(), "#[inbox] takes either `capacity` or `latest`, not both"));
        }

        kind = Some(match which {
            "input" => Kind::Input { default: value, merge, take },
            "output" => Kind::Output { initial: value },
            "inbox" => Kind::Inbox { capacity: value, latest },
            "outbox" => Kind::Outbox,
            _ => Kind::Child { init: value },
        });
    }

    match kind {
        Some(Kind::Child { .. }) if private => {
            Err(syn::Error::new(field.span(), "#[private] goes with ports and mailboxes, not children"))
        }
        Some(kind) => Ok(Some(PortField { ident, name, id, kind, private, provides, requests, span: field.span() })),
        None if private => Err(syn::Error::new(field.span(), "#[private] goes with a port or mailbox attribute")),
        None => Ok(None),
    }
}

/// `In` for `In<f32>` or `okami_block::In<f32>`.
fn outer_type_name(ty: &Type) -> Option<String> {
    match ty {
        Type::Path(path) => path.path.segments.last().map(|s| s.ident.to_string()),
        _ => None,
    }
}

#[proc_macro_derive(Describe)]
pub fn derive_describe(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    match expand_describe(&input) {
        Ok(tokens) => tokens.into(),
        Err(err) => err.to_compile_error().into(),
    }
}

/// `Field { name, ty }` for each of `fields`; tuple fields are named `0`,
/// `1`, ... Field types that don't implement `Describe` are named only.
fn describe_fields(fields: &Fields) -> Tokens {
    let fields = fields.iter().enumerate().map(|(n, field)| {
        let name = match &field.ident {
            Some(ident) => LitStr::new(&ident.to_string(), ident.span()),
            None => LitStr::new(&n.to_string(), field.span()),
        };
        let ty = &field.ty;
        quote! {
            ::okami_block::describe::Field {
                name: #name,
                ty: (&&::okami_block::describe::Probe::<#ty>::new()).type_desc(depth),
            }
        }
    });
    quote! { ::std::vec![#(#fields),*] }
}

fn expand_describe(input: &DeriveInput) -> syn::Result<Tokens> {
    let shape = match &input.data {
        Data::Struct(data) => {
            let fields = describe_fields(&data.fields);
            quote! { ::okami_block::describe::Shape::Struct(#fields) }
        }
        Data::Enum(data) => {
            let variants = data.variants.iter().map(|variant| {
                let name = LitStr::new(&variant.ident.to_string(), variant.ident.span());
                let fields = describe_fields(&variant.fields);
                quote! { ::okami_block::describe::Variant { name: #name, fields: #fields } }
            });
            quote! { ::okami_block::describe::Shape::Enum(::std::vec![#(#variants),*]) }
        }
        Data::Union(_) => return Err(syn::Error::new(input.span(), "#[derive(Describe)] works on structs and enums")),
    };
    // Generic parameters must be describable too, so `Wrapper<KeyEvent>`
    // shows the key event's fields.
    let mut generics = input.generics.clone();
    for param in generics.type_params_mut() {
        param.bounds.push(syn::parse_quote!(::okami_block::Describe));
    }
    let ident = &input.ident;
    let (impl_generics, type_generics, where_clause) = generics.split_for_impl();
    Ok(quote! {
        impl #impl_generics ::okami_block::Describe for #ident #type_generics #where_clause {
            fn shape(depth: u8) -> ::okami_block::describe::Shape {
                #[allow(unused_imports)]
                use ::okami_block::describe::{ViaDescribe as _, ViaUnknown as _};
                #shape
            }
        }
    })
}
