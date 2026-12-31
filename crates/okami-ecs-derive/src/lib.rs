//! `#[derive(Component)]`: a component whose fields can be read and set by
//! name. Documented on the re-export, `okami_ecs::Component`.

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::quote;
use syn::{Attribute, Data, DeriveInput, Error, Fields, LitStr, Path, Token, ext::IdentExt, parse_macro_input};

#[proc_macro_derive(Component, attributes(component))]
pub fn derive_component(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    // Errors become `compile_error!`s pointing at the offending code.
    expand(&input).unwrap_or_else(|err| err.to_compile_error()).into()
}

fn expand(input: &DeriveInput) -> syn::Result<Tokens> {
    if !input.generics.params.is_empty() {
        return Err(Error::new_spanned(&input.generics, "derive(Component) has no way with parameters: write `impl Component` by hand"));
    }
    let Options { krate, map_entities } = options(&input.attrs)?;
    let (mut names, mut idents, mut types) = (Vec::new(), Vec::new(), Vec::new());
    // Only named fields have a name a file could give them.
    if let Data::Struct(data) = &input.data
        && let Fields::Named(fields) = &data.fields
    {
        for field in &fields.named {
            let ident = field.ident.as_ref().expect("named");
            names.push(serde_name(&field.attrs)?.unwrap_or_else(|| LitStr::new(&ident.unraw().to_string(), ident.span())));
            idents.push(ident);
            types.push(&field.ty);
        }
    }
    let ident = &input.ident;
    let map_entities = map_entities.map(|each| {
        quote! {
            fn map_entities(&mut self, map: &mut dyn ::core::ops::FnMut(#krate::Entity) -> #krate::Entity) {
                let _ = &map;
                #(#each(&mut self.#idents, map);)*
            }
        }
    });
    Ok(quote! {
        impl #krate::Component for #ident {
            #map_entities

            fn has_field(name: &str) -> bool {
                let names: &[&str] = &[#(#names),*];
                names.contains(&name)
            }

            fn field(&self, name: &str) -> ::core::option::Option<#krate::Value> {
                #[allow(unused_imports)]
                use #krate::fields::{ViaField as _, ViaOther as _};
                match name {
                    #(#names => (&&#krate::fields::Probe::<#types>::NEW).get(&self.#idents),)*
                    _ => ::core::option::Option::None,
                }
            }

            fn set_field(&mut self, name: &str, value: #krate::Value) -> ::core::result::Result<(), #krate::FieldError> {
                #[allow(unused_imports)]
                use #krate::fields::{ViaField as _, ViaOther as _};
                match name {
                    #(#names => (&&#krate::fields::Probe::<#types>::NEW).set(&mut self.#idents, value),)*
                    _ => ::core::result::Result::Err(#krate::FieldError::Unknown),
                }
            }

            fn set_text(&mut self, name: &str, text: &str) -> ::core::result::Result<(), #krate::FieldError> {
                #[allow(unused_imports)]
                use #krate::fields::{ViaNoText as _, ViaText as _};
                match name {
                    #(#names => (&&#krate::fields::Probe::<#types>::NEW).set_text(&mut self.#idents, text),)*
                    _ => ::core::result::Result::Err(#krate::FieldError::Unknown),
                }
            }
        }
    })
}

/// `#[component(...)]`.
struct Options {
    /// Where okami_ecs is: `::okami_ecs`, or what `crate = ...` says.
    krate: Path,
    /// `map_entities = function`: each field's entities replaced by it.
    map_entities: Option<Path>,
}

fn options(attrs: &[Attribute]) -> syn::Result<Options> {
    let mut options = Options { krate: syn::parse_quote!(::okami_ecs), map_entities: None };
    for attr in attrs.iter().filter(|a| a.path().is_ident("component")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("crate") {
                options.krate = meta.value()?.call(Path::parse_mod_style)?;
            } else if meta.path.is_ident("map_entities") {
                options.map_entities = Some(meta.value()?.call(Path::parse_mod_style)?);
            } else {
                return Err(meta.error("expected `crate = path::to::okami_ecs` or `map_entities = function`"));
            }
            Ok(())
        })?;
    }
    Ok(options)
}

/// The name `#[serde(rename = "...")]` gives a field in files, if it has one.
fn serde_name(attrs: &[Attribute]) -> syn::Result<Option<LitStr>> {
    let mut name = None;
    for attr in attrs.iter().filter(|a| a.path().is_ident("serde")) {
        attr.parse_nested_meta(|meta| {
            if meta.path.is_ident("rename") && meta.input.peek(Token![=]) {
                name = Some(meta.value()?.parse()?);
            } else if meta.input.peek(Token![=]) {
                meta.value()?.parse::<syn::Expr>()?; // serde's own business
            } else if meta.input.peek(syn::token::Paren) {
                let inside;
                syn::parenthesized!(inside in meta.input);
                inside.parse::<Tokens>()?;
            }
            Ok(())
        })?;
    }
    Ok(name)
}
