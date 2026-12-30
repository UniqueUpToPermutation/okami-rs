//! Type descriptions: what a message or port value is made of (fields,
//! enum variants), as plain data, for inspection tools.
//!
//! Rust has no runtime reflection: field names don't exist when the
//! program runs unless code records them. [`Describe`] is that code,
//! written by `#[derive(Describe)]` (in `okami-block`) or by hand (here,
//! for okami-core's own types, since this crate has no dependencies, not
//! even the derive).
//!
//! ```text
//! KeyEvent                    describe::<KeyEvent>() ─▶ TypeDesc {
//!   time: Timestamp                                       name: "okami_core::input::KeyEvent",
//!   key: Key (KeyA, KeyB, …)                              shape: Struct([time, key, …]) }
//!   pressed: bool …
//! ```

use std::{any::type_name, marker::PhantomData};

/// How deep a description goes before it stops ([`Shape::Unknown`]): keeps
/// recursive types finite and snapshots small.
pub const DEPTH: u8 = 8;

/// A type, described.
#[derive(Debug, Clone, PartialEq)]
pub struct TypeDesc {
    /// The full Rust type name (`std::any::type_name`).
    pub name: &'static str,
    pub shape: Shape,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Shape {
    /// A single value with no parts worth showing: numbers, `bool`,
    /// `Timestamp`.
    Value,
    /// Named fields (a tuple struct's are `0`, `1`, ...).
    Struct(Vec<Field>),
    /// One of these variants.
    Enum(Vec<Variant>),
    /// Any number of these (`Vec`, event lists).
    List(Box<TypeDesc>),
    /// Not described: the type doesn't implement [`Describe`], or the
    /// description stopped at [`DEPTH`].
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: &'static str,
    pub ty: TypeDesc,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    pub name: &'static str,
    /// Empty for a unit variant; `0`, `1`, ... for a tuple variant.
    pub fields: Vec<Field>,
}

/// A type that can say what it's made of. Derive it
/// (`#[derive(okami_block::Describe)]`); field types that don't implement
/// it are shown by name only.
pub trait Describe {
    /// This type's shape; describe parts with [`describe_at`]`(depth)`.
    fn shape(depth: u8) -> Shape;
}

/// `T`, described down to [`DEPTH`] levels.
pub fn describe<T: Describe + ?Sized>() -> TypeDesc {
    describe_at::<T>(DEPTH)
}

/// `T`, described `depth` more levels down (0: [`Shape::Unknown`]).
pub fn describe_at<T: Describe + ?Sized>(depth: u8) -> TypeDesc {
    let shape = if depth == 0 { Shape::Unknown } else { T::shape(depth - 1) };
    TypeDesc { name: type_name::<T>(), shape }
}

/// A field named `name` of type `T`.
pub fn field<T: Describe + ?Sized>(name: &'static str, depth: u8) -> Field {
    Field { name, ty: describe_at::<T>(depth) }
}

// ---- describing "if it can be" ------------------------------------------------------
//
// Stable Rust can't ask "does T implement Describe?" in generic code, but a
// macro that names a concrete type can, through *autoref specialization*:
// `(&&Probe::<T>::new()).type_desc(d)` finds `ViaDescribe` (implemented for
// `&Probe<T>` where `T: Describe`) first; if that doesn't apply, method
// lookup takes one `&` off and finds `ViaUnknown` (for every `Probe<T>`).
// The derives use this so field and port types don't all need `Describe`.

#[doc(hidden)]
pub struct Probe<T: ?Sized>(PhantomData<fn() -> *const T>);

impl<T: ?Sized> Probe<T> {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        Self(PhantomData)
    }
}

#[doc(hidden)]
pub trait ViaDescribe {
    fn type_desc(&self, depth: u8) -> TypeDesc;
    fn port_desc(&self) -> Option<TypeDesc>;
}

impl<T: Describe + ?Sized> ViaDescribe for &Probe<T> {
    fn type_desc(&self, depth: u8) -> TypeDesc {
        describe_at::<T>(depth)
    }
    fn port_desc(&self) -> Option<TypeDesc> {
        Some(describe::<T>())
    }
}

#[doc(hidden)]
pub trait ViaUnknown {
    fn type_desc(&self, depth: u8) -> TypeDesc;
    fn port_desc(&self) -> Option<TypeDesc>;
}

impl<T: ?Sized> ViaUnknown for Probe<T> {
    fn type_desc(&self, _depth: u8) -> TypeDesc {
        TypeDesc { name: type_name::<T>(), shape: Shape::Unknown }
    }
    fn port_desc(&self) -> Option<TypeDesc> {
        None
    }
}

// ---- std types ----------------------------------------------------------------------

macro_rules! values {
    ($($t:ty),*) => {
        $(impl Describe for $t {
            fn shape(_depth: u8) -> Shape {
                Shape::Value
            }
        })*
    };
}

values!(bool, char, u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize, f32, f64, String, str, ());
values!(std::time::Duration, std::path::PathBuf);

impl<T: Describe> Describe for Option<T> {
    fn shape(depth: u8) -> Shape {
        Shape::Enum(vec![
            Variant { name: "None", fields: Vec::new() },
            Variant { name: "Some", fields: vec![field::<T>("0", depth)] },
        ])
    }
}

impl<T: Describe> Describe for Vec<T> {
    fn shape(depth: u8) -> Shape {
        Shape::List(Box::new(describe_at::<T>(depth)))
    }
}

impl<T: Describe, const N: usize> Describe for [T; N] {
    fn shape(depth: u8) -> Shape {
        Shape::List(Box::new(describe_at::<T>(depth)))
    }
}

impl<T: Describe + ?Sized> Describe for Box<T> {
    fn shape(depth: u8) -> Shape {
        T::shape(depth)
    }
}

// ---- okami-core's own types (by hand: no derive here) --------------------------------

/// `impl Describe` for a struct with named fields. The pattern in `_check`
/// lists every field, so adding one to the struct without adding it here
/// fails to compile.
macro_rules! describe_struct {
    ($ty:ident { $($field:ident: $fty:ty),* $(,)? }) => {
        impl Describe for crate::$ty {
            fn shape(depth: u8) -> Shape {
                #[allow(dead_code)]
                fn _check(value: crate::$ty) {
                    let crate::$ty { $($field: _),* } = value;
                }
                Shape::Struct(vec![$(field::<$fty>(stringify!($field), depth)),*])
            }
        }
    };
}

use crate::{
    InputEvent, Key, KeyEvent, Modifiers, MouseButton, PointerEvent, PointerEventKind, ScrollDelta, TextEvent,
    Timestamp, WindowEvent, WindowEventKind,
};

values!(Timestamp);

describe_struct!(PointerEvent { time: Timestamp, kind: PointerEventKind, modifiers: Modifiers });
describe_struct!(KeyEvent { time: Timestamp, key: Key, pressed: bool, repeat: bool, modifiers: Modifiers });
describe_struct!(TextEvent { time: Timestamp, text: String });
describe_struct!(WindowEvent { time: Timestamp, kind: WindowEventKind });
describe_struct!(Modifiers { shift: bool, ctrl: bool, alt: bool, meta: bool });

fn unit(name: &'static str) -> Variant {
    Variant { name, fields: Vec::new() }
}

fn variant(name: &'static str, fields: Vec<Field>) -> Variant {
    Variant { name, fields }
}

impl Describe for InputEvent {
    fn shape(d: u8) -> Shape {
        #[allow(dead_code)]
        fn _check(e: InputEvent) {
            match e {
                InputEvent::Pointer(_) | InputEvent::Key(_) | InputEvent::Text(_) | InputEvent::Window(_) => {}
            }
        }
        Shape::Enum(vec![
            variant("Pointer", vec![field::<PointerEvent>("0", d)]),
            variant("Key", vec![field::<KeyEvent>("0", d)]),
            variant("Text", vec![field::<TextEvent>("0", d)]),
            variant("Window", vec![field::<WindowEvent>("0", d)]),
        ])
    }
}

impl Describe for PointerEventKind {
    fn shape(d: u8) -> Shape {
        #[allow(dead_code)]
        fn _check(k: PointerEventKind) {
            use PointerEventKind::*;
            match k {
                Moved { .. } | Motion { .. } | Button { .. } | Scrolled(_) | Entered | Left => {}
            }
        }
        Shape::Enum(vec![
            variant("Moved", vec![field::<f32>("x", d), field::<f32>("y", d)]),
            variant("Motion", vec![field::<f32>("dx", d), field::<f32>("dy", d)]),
            variant("Button", vec![field::<MouseButton>("button", d), field::<bool>("pressed", d)]),
            variant("Scrolled", vec![field::<ScrollDelta>("0", d)]),
            unit("Entered"),
            unit("Left"),
        ])
    }
}

impl Describe for MouseButton {
    fn shape(d: u8) -> Shape {
        #[allow(dead_code)]
        fn _check(b: MouseButton) {
            use MouseButton::*;
            match b {
                Left | Right | Middle | Back | Forward | Other(_) => {}
            }
        }
        Shape::Enum(vec![
            unit("Left"),
            unit("Right"),
            unit("Middle"),
            unit("Back"),
            unit("Forward"),
            variant("Other", vec![field::<u16>("0", d)]),
        ])
    }
}

impl Describe for ScrollDelta {
    fn shape(d: u8) -> Shape {
        #[allow(dead_code)]
        fn _check(s: ScrollDelta) {
            match s {
                ScrollDelta::Lines { .. } | ScrollDelta::Pixels { .. } => {}
            }
        }
        let xy = || vec![field::<f32>("x", d), field::<f32>("y", d)];
        Shape::Enum(vec![variant("Lines", xy()), variant("Pixels", xy())])
    }
}

impl Describe for WindowEventKind {
    fn shape(d: u8) -> Shape {
        #[allow(dead_code)]
        fn _check(k: WindowEventKind) {
            use WindowEventKind::*;
            match k {
                Resized { .. } | ScaleFactor(_) | Focused(_) | Occluded(_) | CloseRequested => {}
            }
        }
        Shape::Enum(vec![
            variant("Resized", vec![field::<u32>("width", d), field::<u32>("height", d)]),
            variant("ScaleFactor", vec![field::<f64>("0", d)]),
            variant("Focused", vec![field::<bool>("0", d)]),
            variant("Occluded", vec![field::<bool>("0", d)]),
            unit("CloseRequested"),
        ])
    }
}

impl Describe for Key {
    fn shape(_depth: u8) -> Shape {
        // `Key::ALL` is generated with the enum, so this can't drift.
        let named = Key::ALL.iter().map(|key| unit(key.name()));
        Shape::Enum(named.chain([unit(Key::Unknown.name())]).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(fields: &[Field]) -> Vec<&str> {
        fields.iter().map(|f| f.name).collect()
    }

    #[test]
    fn structs_list_their_fields_with_types() {
        let desc = describe::<KeyEvent>();
        assert_eq!(desc.name, "okami_core::input::KeyEvent");
        let Shape::Struct(fields) = &desc.shape else { panic!("{desc:?}") };
        assert_eq!(names(fields), ["time", "key", "pressed", "repeat", "modifiers"]);
        assert_eq!(fields[2].ty.shape, Shape::Value);
        let Shape::Enum(keys) = &fields[1].ty.shape else { panic!() };
        assert_eq!(keys.len(), Key::ALL.len() + 1);
        assert_eq!(keys[0].name, Key::ALL[0].name());
    }

    #[test]
    fn enums_list_variants_and_their_fields() {
        let Shape::Enum(variants) = describe::<PointerEventKind>().shape else { panic!() };
        assert_eq!(variants[2].name, "Button");
        assert_eq!(names(&variants[2].fields), ["button", "pressed"]);
        let Shape::Enum(variants) = describe::<Option<u8>>().shape else { panic!() };
        assert_eq!(variants[1].fields[0].ty.name, "u8");
    }

    #[test]
    fn descriptions_stop_at_their_depth() {
        let shallow = describe_at::<InputEvent>(1);
        let Shape::Enum(variants) = &shallow.shape else { panic!() };
        assert_eq!(variants[1].fields[0].ty.shape, Shape::Unknown, "KeyEvent is a level too deep");
    }

    #[test]
    // The `&&` is the point: it's what lets lookup try `ViaDescribe` first.
    #[allow(clippy::needless_borrow)]
    fn probing_falls_back_for_types_without_a_description() {
        struct Opaque;
        assert_eq!((&&Probe::<Opaque>::new()).type_desc(DEPTH).shape, Shape::Unknown);
        assert!((&&Probe::<Opaque>::new()).port_desc().is_none());
        assert_eq!((&&Probe::<u8>::new()).type_desc(DEPTH).shape, Shape::Value);
        assert!((&&Probe::<crate::KeyEvent>::new()).port_desc().is_some());
    }
}
