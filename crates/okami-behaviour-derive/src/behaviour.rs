//! `#[behaviour]`, on a behaviour's struct and on its `impl`. Documented on the
//! re-export, `okami_sim::behaviour`.

use proc_macro2::TokenStream as Tokens;
use quote::{ToTokens, format_ident, quote};
use syn::{
    Attribute, Error, Fields, FnArg, Ident, ImplItem, ImplItemFn, Item, ItemImpl, ItemStruct, Pat, Path, Result, ReturnType, Type,
    visit_mut::{self, VisitMut},
};

use crate::cut::{self, Names};

pub fn expand(args: Tokens, item: Item) -> Result<Tokens> {
    if !args.is_empty() {
        return Err(Error::new_spanned(args, "#[behaviour] takes nothing"));
    }
    match item {
        Item::Struct(item) => data(item),
        Item::Impl(item) => handlers(item),
        other => Err(Error::new_spanned(other, "#[behaviour] goes on a behaviour's struct, and on its `impl`")),
    }
}

/// The struct: a component whose fields are the behaviour's variables.
fn data(mut item: ItemStruct) -> Result<Tokens> {
    if !item.generics.params.is_empty() {
        return Err(Error::new_spanned(&item.generics, "a behaviour has no parameters: a scene names it by one name"));
    }
    let Fields::Named(fields) = &mut item.fields else {
        return Err(Error::new_spanned(&item.ident, "a behaviour's fields have names: `struct Name { ... }`, or `struct Name {}`"));
    };
    let (mut names, mut types, mut state) = (Vec::new(), Vec::new(), Vec::new());
    for field in &mut fields.named {
        let name = field.ident.clone().expect("named");
        let before = field.attrs.len();
        field.attrs.retain(|attr| !attr.path().is_ident("state"));
        if field.attrs.len() != before {
            state.push(name.to_string());
        }
        names.push(name);
        types.push(field.ty.clone());
    }
    let called: Vec<String> = names.iter().map(|name| syn::ext::IdentExt::unraw(name).to_string()).collect();
    let ident = &item.ident;
    let doc = crate::doc_comment(&item.attrs);
    Ok(quote! {
        #[derive(
            ::core::clone::Clone, ::core::cmp::PartialEq,
            ::okami_sim::serde::Serialize, ::okami_sim::serde::Deserialize,
        )]
        #[serde(crate = "::okami_sim::serde", default, deny_unknown_fields)]
        #item

        impl ::okami_sim::okami_ecs::Component for #ident {
            fn map_entities(&mut self, map: &mut dyn ::core::ops::FnMut(::okami_sim::okami_ecs::Entity) -> ::okami_sim::okami_ecs::Entity) {
                let _ = &map;
                #(::okami_sim::Keep::map_entities(&mut self.#names, map);)*
            }

            // As `#[derive(Component)]` has them: a track can animate a variable.
            fn field(&self, name: &str) -> ::core::option::Option<::okami_sim::okami_ecs::Value> {
                #[allow(unused_imports)]
                use ::okami_sim::okami_ecs::fields::{ViaField as _, ViaOther as _};
                match name {
                    #(#called => (&&::okami_sim::okami_ecs::fields::Probe::<#types>::NEW).get(&self.#names),)*
                    _ => ::core::option::Option::None,
                }
            }

            fn set_field(
                &mut self,
                name: &str,
                value: ::okami_sim::okami_ecs::Value,
            ) -> ::core::result::Result<(), ::okami_sim::okami_ecs::FieldError> {
                #[allow(unused_imports)]
                use ::okami_sim::okami_ecs::fields::{ViaField as _, ViaOther as _};
                match name {
                    #(#called => (&&::okami_sim::okami_ecs::fields::Probe::<#types>::NEW).set(&mut self.#names, value),)*
                    _ => ::core::result::Result::Err(::okami_sim::okami_ecs::FieldError::Unknown),
                }
            }
        }

        impl ::okami_sim::BehaviourData for #ident {
            const STATE: &'static [&'static str] = &[#(#state),*];
            const DOC: &'static str = #doc;
        }
    })
}

/// What a function hears (`#[on(...)]`).
enum On {
    Event(Ident),
    Signal(Path),
}

const EVENTS: &str = "start, tick, click, mouse_move, key, text";

impl On {
    fn read(attr: &Attribute) -> Result<Self> {
        let path: Path = attr.parse_args()?;
        match path.get_ident() {
            Some(event) if EVENTS.split(", ").any(|known| event == known) => Ok(On::Event(event.clone())),
            Some(other) => Err(Error::new_spanned(other, format!("#[on(...)] takes one of {EVENTS}, or a signal (`Signal::Open`)"))),
            None => Ok(On::Signal(path)),
        }
    }

    /// Matches the `Event`s it hears.
    fn event(&self) -> Tokens {
        let event = quote!(::okami_sim::okami_behaviour::Event);
        match self {
            On::Event(name) if name == "start" => quote!(#event::Start),
            On::Event(name) if name == "tick" => quote!(#event::Tick),
            On::Event(name) if name == "click" => quote!(#event::Click(_)),
            On::Event(name) if name == "mouse_move" => quote!(#event::MouseMove),
            On::Event(name) if name == "key" => quote!(#event::Key(_)),
            On::Event(_) => quote!(#event::Text),
            On::Signal(path) => quote!(#event::Signal(name) if **name == *::okami_sim::BehaviourEnum::name(#path)),
        }
    }
}

/// The `impl`: its functions that hear something, and those that wait.
fn handlers(mut item: ItemImpl) -> Result<Tokens> {
    if let Some((_, path, _)) = &item.trait_ {
        return Err(Error::new_spanned(path, "#[behaviour] goes on the behaviour's own `impl`"));
    }
    if !item.generics.params.is_empty() {
        return Err(Error::new_spanned(&item.generics, "a behaviour has no parameters"));
    }
    let me = (*item.self_ty).clone();
    let Type::Path(path) = &me else { return Err(Error::new_spanned(&me, "#[behaviour] goes on a struct's `impl`")) };
    let name = path.path.segments.last().expect("a path has a segment").ident.clone();
    let all = format_ident!("{name}Parts");

    let (mut heard, mut hears) = (Vec::new(), Vec::new());
    let (mut enums, mut waiting, mut variants) = (Vec::new(), Vec::new(), Vec::new());
    for member in &mut item.items {
        let ImplItem::Fn(function) = member else { continue };
        let mut on = Vec::new();
        for attr in function.attrs.iter().filter(|a| a.path().is_ident("on")) {
            on.push(On::read(attr)?);
        }
        function.attrs.retain(|a| !a.path().is_ident("on"));
        if on.is_empty() && function.sig.asyncness.is_none() {
            continue; // a function of its own
        }
        let (cx, args) = signature(function)?;
        if !on.is_empty() {
            let (called, types) = (&function.sig.ident, args.iter().map(|(_, ty, _)| ty));
            let given: Vec<Ident> = (0..args.len()).map(|i| format_ident!("__given{i}")).collect();
            let events: Vec<Tokens> = on.iter().map(On::event).collect();
            // (One that doesn't get what it asks for isn't called.)
            hears.push(quote! {
                if match &__event { #(#events => true,)* _ => false }
                    && let (#(::core::option::Option::Some(#given),)*) = (#(<#types as ::okami_sim::FromSignal>::from_signal(__signal),)*)
                {
                    self.#called(&mut *__cx, #(#given),*);
                }
            });
            heard.extend(events);
        }
        if function.sig.asyncness.take().is_some() {
            let (parts, run) = waits(function, cx, &args, &me, &all)?;
            enums.push(parts);
            variants.push(function.sig.ident.clone());
            waiting.push(run);
        }
    }
    let inner: Vec<Ident> = variants.iter().map(|v| format_ident!("{all}_{v}")).collect();
    let resumed: Vec<Ident> = variants.iter().map(|v| format_ident!("__{v}")).collect();
    let signal = quote!(::okami_sim::okami_behaviour::Signal<::okami_sim::okami_ecs::Entity>);
    Ok(quote! {
        #[allow(non_camel_case_types, unused_variables, unreachable_patterns, private_interfaces)]
        const _: () = {
            #item

            impl #me { #(#waiting)* }

            #(#enums)*

            /// Every part of its functions that wait.
            #[derive(::core::clone::Clone, ::okami_sim::serde::Serialize, ::okami_sim::serde::Deserialize)]
            #[serde(crate = "::okami_sim::serde")]
            pub enum #all { #(#variants(#inner)),* }

            impl ::okami_sim::Keep for #all {
                fn map_entities(&mut self, map: &mut dyn ::core::ops::FnMut(::okami_sim::okami_ecs::Entity) -> ::okami_sim::okami_ecs::Entity) {
                    match *self { #(#all::#variants(ref mut at) => ::okami_sim::Keep::map_entities(at, map),)* }
                }
            }

            impl ::okami_sim::RustBehaviour for #me {
                type Parts = #all;

                fn handles(__event: &::okami_sim::okami_behaviour::Event) -> bool {
                    match __event { #(#heard => true,)* _ => false }
                }

                fn hear(&mut self, __cx: &mut ::okami_sim::Cx<'_>, __signal: &#signal) {
                    let __event = __signal.event();
                    #(#hears)*
                }

                fn resume(&mut self, __cx: &mut ::okami_sim::Cx<'_>, __part: #all, __heard: &#signal) -> bool {
                    match __part { #(#all::#variants(at) => self.#resumed(__cx, at, __heard),)* }
                }
            }
        };
    })
}

type Args = Vec<(Ident, Type, bool)>;

/// `(&mut self, cx: &mut Cx, ...)`: what `cx` is called, and the rest.
fn signature(function: &ImplItemFn) -> Result<(Ident, Args)> {
    let wrong = |at: &dyn ToTokens| {
        Error::new_spanned(at.to_token_stream(), "a behaviour's function is `fn name(&mut self, cx: &mut Cx, ...)`, each of the rest `name: Type`")
    };
    let sig = &function.sig;
    if !sig.generics.params.is_empty() {
        return Err(Error::new_spanned(&sig.generics, "a behaviour's function has no parameters of its own"));
    }
    if let ReturnType::Type(_, ty) = &sig.output {
        return Err(Error::new_spanned(ty, "nobody is there to take what it gives: a behaviour's function gives nothing"));
    }
    let mut inputs = sig.inputs.iter();
    if !matches!(inputs.next(), Some(FnArg::Receiver(me)) if me.reference.is_some()) {
        return Err(wrong(&sig.ident));
    }
    let mut args = Vec::new();
    for input in inputs {
        let FnArg::Typed(arg) = input else { return Err(wrong(input)) };
        let Pat::Ident(name) = &*arg.pat else { return Err(wrong(input)) };
        args.push((name.ident.clone(), (*arg.ty).clone(), name.mutability.is_some()));
    }
    if args.is_empty() || !matches!(args[0].1, Type::Reference(_)) {
        return Err(wrong(&sig.ident));
    }
    let (cx, ..) = args.remove(0);
    Ok((cx, args))
}

/// An `async fn`: the enum of its parts, and the function that runs them. The
/// function itself becomes what starts it.
fn waits(function: &mut ImplItemFn, cx: Ident, args: &Args, me: &Type, all: &Ident) -> Result<(Tokens, Tokens)> {
    let name = &function.sig.ident;
    let parts = format_ident!("{all}_{name}");
    let names = Names { parts: parts.clone(), wrap: quote!(#all::#name), cx: cx.clone() };
    let cut = cut::cut(&function.block, args, &names)?;

    let (mut variants, mut maps, mut arms) = (Vec::new(), Vec::new(), Vec::new());
    for (n, part) in cut.iter().enumerate() {
        let (variant, code) = (&part.name, &part.code);
        let vars: Vec<&Ident> = part.vars.iter().map(|v| &v.name).collect();
        let types = part.vars.iter().map(|v| {
            let mut ty = v.ty.clone().expect("checked");
            Named(me).visit_type_mut(&mut ty);
            ty
        });
        // Where it begins never waits: what it's given needn't be kept.
        let skip = (n == 0).then(|| quote!(#[serde(skip)]));
        variants.push(quote!(#skip #variant { #(#vars: #types),* }));
        if n > 0 {
            maps.push(quote!(#parts::#variant { #(#vars),* } => { #(::okami_sim::Keep::map_entities(#vars, map);)* }));
        }
        let bound = part.vars.iter().map(|v| {
            let (name, mutable) = (&v.name, v.mutable.then(|| quote!(mut)));
            quote!(#mutable #name)
        });
        arms.push(quote!(#parts::#variant { #(#bound),* } => { #code }));
    }
    let parts_enum = quote! {
        #[derive(::core::clone::Clone, ::okami_sim::serde::Serialize, ::okami_sim::serde::Deserialize)]
        #[serde(crate = "::okami_sim::serde")]
        pub enum #parts { #(#variants),* }

        impl ::okami_sim::Keep for #parts {
            fn map_entities(&mut self, map: &mut dyn ::core::ops::FnMut(::okami_sim::okami_ecs::Entity) -> ::okami_sim::okami_ecs::Entity) {
                match self { #(#maps)* _ => {} }
            }
        }
    };
    let run = format_ident!("__{name}");
    let runs = quote! {
        #[allow(unused_mut, unused_assignments, unreachable_code, unreachable_patterns, clippy::all)]
        fn #run(
            &mut self,
            #cx: &mut ::okami_sim::Cx<'_>,
            mut __at: #parts,
            __heard: &::okami_sim::okami_behaviour::Signal<::okami_sim::okami_ecs::Entity>,
        ) -> bool {
            '__run: loop {
                match __at { #(#arms)* }
            }
        }
    };
    let (first, given) = (&cut[0].name, cut[0].vars.iter().map(|v| &v.name));
    function.block = syn::parse_quote!({
        self.#run(#cx, #parts::#first { #(#given),* }, &::okami_sim::okami_behaviour::Signal::Start);
    });
    // (`mut` arguments are so in the parts.)
    for input in &mut function.sig.inputs {
        if let FnArg::Typed(arg) = input
            && let Pat::Ident(name) = &mut *arg.pat
        {
            name.mutability = None;
        }
    }
    Ok((parts_enum, runs))
}

/// Writes the behaviour's name for `Self`: its types are written in an enum of
/// the macro's own.
struct Named<'a>(&'a Type);

impl VisitMut for Named<'_> {
    fn visit_type_mut(&mut self, ty: &mut Type) {
        if let Type::Path(path) = &*ty
            && path.path.is_ident("Self")
        {
            *ty = self.0.clone();
            return;
        }
        visit_mut::visit_type_mut(self, ty);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    /// The error for a behaviour whose one function, `async fn f(&mut self, cx: &mut Cx, by: Entity)`, does `body`.
    fn refused(body: Tokens) -> String {
        let item = parse_quote!(impl Door { #[on(Signal::Open)] async fn f(&mut self, cx: &mut Cx, by: Entity) { #body } });
        expand(Tokens::new(), item).expect_err("refused").to_string()
    }

    fn accepted(body: Tokens) -> String {
        let item = parse_quote!(impl Door { #[on(Signal::Open)] async fn f(&mut self, cx: &mut Cx, by: Entity) { #body } });
        expand(Tokens::new(), item).unwrap().to_string()
    }

    #[test]
    fn what_cant_be_kept_is_said() {
        let untyped = refused(quote!(let n = 3; cx.wait(1.0).await; self.count(n);));
        assert!(untyped.contains("`n` is needed after a wait") && untyped.contains("let n: T"), "{untyped}");
        assert!(refused(quote!(let n: &str = "a"; cx.wait(1.0).await; self.say(n);)).contains("read it again"));
        // In a text's braces too; and a pattern's.
        assert!(refused(quote!(let n = 3; cx.wait(1.0).await; log::info!("{n}");)).contains("`n` is needed"));
        assert!(refused(quote!(if let Some(at) = self.at { cx.wait(1.0).await; self.go(at); })).contains("`at` is needed"));
        // Not needed after it: no type asked for; nor for a field or a method of that name.
        accepted(quote!(let n = 3; self.count(n); cx.wait(1.0).await; self.n += self.n();));
    }

    #[test]
    fn a_wait_stands_by_itself() {
        for body in [
            quote!(self.count(cx.wait(1.0).await);),
            quote!(let by = cx.signal(Signal::Close).await;),
            quote!(if cx.signal(Signal::Close).await {}),
            quote!(let n: u32 = if self.open { cx.wait(1.0).await; 1 } else { 2 };),
            quote!(let f = || cx.wait(1.0).await;),
        ] {
            assert!(refused(body.clone()).contains("stands by itself"), "{body}");
        }
        assert!(refused(quote!(for i in 0..3 { cx.wait(1.0).await; })).contains("Count in a `while`"));
    }

    #[test]
    fn a_name_that_hides_a_kept_one_is_refused() {
        let hides = refused(quote! {
            let mut n: u32 = 0;
            while n < 3 { let n: u32 = 7; cx.wait(1.0).await; self.count(n); }
        });
        assert!(hides.contains("hides another `n`"), "{hides}");
        let inside = refused(quote! {
            let n: u32 = 0;
            loop { cx.wait(1.0).await; if self.open { let n = 7; break; } }
            self.count(n);
        });
        assert!(inside.contains("hides another `n`"), "{inside}");
    }

    #[test]
    fn a_function_that_isnt_a_behaviours_is_refused() {
        let error = |item: Item| expand(Tokens::new(), item).unwrap_err().to_string();
        assert!(error(parse_quote!(impl Door { #[on(open)] fn f(&mut self, cx: &mut Cx) {} })).contains("start, tick"));
        assert!(error(parse_quote!(impl Door { #[on(tick)] fn f(&mut self) {} })).contains("cx: &mut Cx"));
        assert!(error(parse_quote!(impl Door { async fn f(&mut self, cx: &mut Cx) -> u32 { 3 } })).contains("gives nothing"));
        assert!(error(parse_quote!(struct Door(f32);)).contains("have names"));
        assert!(error(parse_quote!(enum Door {})).contains("struct"));
    }
}
