//! `#[derive(BehaviourEnum)]`: a Rust enum as the words scene files write
//! for it. Documented on the re-export, `okami_behaviour::BehaviourEnum`.
//!
//! `#[behaviour]`: a behaviour written in Rust (docs/design/rust-behaviours.md).
//! Documented on the re-export, `okami_sim::behaviour`.

mod behaviour;
mod cut;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::quote;
use syn::{Attribute, Data, DeriveInput, Expr, ExprLit, Fields, Lit, Meta, parse_macro_input};

#[proc_macro_derive(BehaviourEnum)]
pub fn derive_behaviour_enum(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    // Errors become `compile_error!`s pointing at the offending code.
    expand(&input).unwrap_or_else(|err| err.to_compile_error()).into()
}

#[proc_macro_attribute]
pub fn behaviour(args: TokenStream, item: TokenStream) -> TokenStream {
    let item = parse_macro_input!(item as syn::Item);
    behaviour::expand(args.into(), item).unwrap_or_else(|err| err.to_compile_error()).into()
}

fn expand(input: &DeriveInput) -> syn::Result<Tokens> {
    let Data::Enum(data) = &input.data else {
        return Err(syn::Error::new_spanned(&input.ident, "BehaviourEnum is for enums"));
    };
    if !input.generics.params.is_empty() {
        return Err(syn::Error::new_spanned(&input.generics, "a BehaviourEnum has no parameters"));
    }
    let (mut idents, mut names, mut docs) = (Vec::new(), Vec::new(), Vec::new());
    for variant in &data.variants {
        if !matches!(variant.fields, Fields::Unit) {
            return Err(syn::Error::new_spanned(variant, "a BehaviourEnum's variants hold nothing: a signal's value is its `value`"));
        }
        idents.push(&variant.ident);
        names.push(snake_case(&variant.ident.to_string()));
        docs.push(doc_comment(&variant.attrs));
    }
    let ident = &input.ident;
    Ok(quote! {
        impl ::okami_behaviour::BehaviourEnum for #ident {
            const CHOICES: &'static [::okami_behaviour::Choice] =
                &[#(::okami_behaviour::Choice { name: #names, doc: #docs }),*];

            fn name(self) -> &'static str {
                match self { #(Self::#idents => #names),* }
            }

            fn by_name(name: &str) -> ::core::option::Option<Self> {
                match name {
                    #(#names => ::core::option::Option::Some(Self::#idents),)*
                    _ => ::core::option::Option::None,
                }
            }
        }
    })
}

/// `RollDone` → `roll_done`, `PosY` → `pos_y`, `HTTPDone` → `http_done`.
fn snake_case(name: &str) -> String {
    let chars: Vec<char> = name.trim_start_matches("r#").chars().collect();
    let mut out = String::new();
    for (i, &c) in chars.iter().enumerate() {
        let after_word = i > 0 && !chars[i - 1].is_uppercase() && chars[i - 1] != '_';
        let before_word = i > 0 && chars[i - 1].is_uppercase() && chars.get(i + 1).is_some_and(|n| n.is_lowercase());
        if c.is_uppercase() && (after_word || before_word) {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// The `///` lines, joined.
pub(crate) fn doc_comment(attrs: &[Attribute]) -> String {
    let lines = attrs.iter().filter_map(|attr| match &attr.meta {
        Meta::NameValue(meta) if meta.path.is_ident("doc") => match &meta.value {
            Expr::Lit(ExprLit { lit: Lit::Str(text), .. }) => Some(text.value().trim().to_owned()),
            _ => None,
        },
        _ => None,
    });
    lines.collect::<Vec<_>>().join(" ").trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::snake_case;

    #[test]
    fn variants_are_written_in_snake_case() {
        for (name, want) in [("Move", "move"), ("RollDone", "roll_done"), ("PosY", "pos_y"), ("HTTPDone", "http_done"), ("Step2Go", "step2_go")] {
            assert_eq!(snake_case(name), want);
        }
    }
}
