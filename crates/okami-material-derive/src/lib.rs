//! `#[material_functions]` (docs/design/materials.md §2.5): a module of
//! material functions written in Rust. Rust compiles them, for baking
//! textures on the CPU; the macro writes the same functions in WGSL
//! (okami-material-rust), for shaders. Use it through
//! `okami_asset::functions`, whose docs say what the module may hold.

use okami_material_rust::Functions;
use proc_macro::TokenStream;
use proc_macro2::TokenStream as Tokens;
use quote::{ToTokens, quote};
use syn::{Item, ItemMod, Visibility};

/// On a module written out in place (`mod name { ... }`): each of its `pub`
/// functions becomes a material function, listed in the module's
/// `FUNCTIONS`. A function's inputs may have `#[default(...)]`, and a
/// function returning one value an `#[output(name)]`.
#[proc_macro_attribute]
pub fn material_functions(_: TokenStream, item: TokenStream) -> TokenStream {
    let module = syn::parse_macro_input!(item as ItemMod);
    expand(module).unwrap_or_else(|e| e.to_compile_error()).into()
}

fn expand(mut module: ItemMod) -> syn::Result<Tokens> {
    let Some((_, items)) = &mut module.content else {
        return Err(syn::Error::new_spanned(&module, "write the module here, `mod name { ... }`: a macro doesn't see another file"));
    };
    let functions = Functions::read(items, |f| matches!(f.vis, Visibility::Public(_)))?;
    for item in items.iter_mut() {
        if let Item::Struct(s) = item {
            s.attrs.push(syn::parse_quote!(#[derive(Debug, Clone, Copy, PartialEq)]));
        }
    }

    let listed = functions.nodes.iter().map(|node| {
        let name = &node.name;
        let path = name.to_string();
        let needed = functions.needed(&path);
        let text: String = needed.iter().map(|p| p.wgsl.as_str()).collect::<Vec<_>>().join("\n");
        let source = needed.iter().map(|p| p.source.as_str()).collect::<Vec<_>>().join("\n\n") + "\n";
        let args = (0..node.inputs).map(|i| quote!(::okami_asset::functions::Argument::from_value(args[#i])));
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
    let returned = functions.structs().map(|(name, fields)| {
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
