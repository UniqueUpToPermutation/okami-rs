//! A component's fields by name ([`Component::field`](crate::Component::field),
//! [`Component::set_field`](crate::Component::set_field)): how an animation
//! track or a behaviour, which names a field in text, sets it on the component itself.
//! `#[derive(Component)]` writes both; [`Probe`] is how the code it writes
//! tells the fields a [`Value`] fits from the others.

use std::marker::PhantomData;

use okami_animation::Value;
use serde::de::{DeserializeOwned, Deserializer, IntoDeserializer, Visitor, value::Error, value::StrDeserializer};

/// Why a field wasn't set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum FieldError {
    #[error("it has no such field (or its type doesn't `#[derive(Component)]`)")]
    Unknown,
    #[error("it isn't a field of numbers, nor true or false")]
    NotAnimated,
    #[error("it doesn't take that text")]
    Text,
    #[error("it takes {takes}, not {given}")]
    Shape { takes: &'static str, given: &'static str },
}

/// A field's type that a [`Value`] fits: a number, 2–4 of them, or true or false.
pub trait AnimatedField: Sized {
    /// What it takes, for messages.
    const TAKES: &'static str;
    fn to_value(&self) -> Option<Value>;
    /// `None`: a value of another shape.
    fn from_value(value: Value) -> Option<Self>;
}

/// What a value is, for messages.
fn shape(value: &Value) -> &'static str {
    match (value.as_bool(), value.len()) {
        (Some(_), _) => "true or false",
        (_, 1) => "a number",
        (_, 2) => "2 numbers",
        (_, 3) => "3 numbers",
        _ => "4 numbers",
    }
}

impl AnimatedField for bool {
    const TAKES: &'static str = "true or false";
    fn to_value(&self) -> Option<Value> {
        Some(Value::bool(*self))
    }
    fn from_value(value: Value) -> Option<Self> {
        value.as_bool()
    }
}

impl AnimatedField for f32 {
    const TAKES: &'static str = "a number";
    fn to_value(&self) -> Option<Value> {
        Some(Value::number(*self))
    }
    fn from_value(value: Value) -> Option<Self> {
        value.is_number().then(|| value.as_slice()[0])
    }
}

impl AnimatedField for f64 {
    const TAKES: &'static str = "a number";
    fn to_value(&self) -> Option<Value> {
        Some(Value::number(*self as f32))
    }
    fn from_value(value: Value) -> Option<Self> {
        f32::from_value(value).map(f64::from)
    }
}

/// `[f32; N]`, and what's made of one.
macro_rules! vectors {
    ($($n:literal $takes:literal: $($ty:ty),*;)*) => { $(
        impl AnimatedField for [f32; $n] {
            const TAKES: &'static str = $takes;
            fn to_value(&self) -> Option<Value> {
                Value::vector(self)
            }
            fn from_value(value: Value) -> Option<Self> {
                value.as_slice().try_into().ok()
            }
        }
        $(impl AnimatedField for $ty {
            const TAKES: &'static str = $takes;
            fn to_value(&self) -> Option<Value> {
                self.to_array().to_value()
            }
            fn from_value(value: Value) -> Option<Self> {
                <[f32; $n]>::from_value(value).map(Self::from_array)
            }
        })*
    )* };
}

vectors! {
    2 "2 numbers": glam::Vec2;
    3 "3 numbers": glam::Vec3;
    4 "4 numbers": glam::Vec4, glam::Quat;
}

/// One a file may leave out: a track gives it a value.
impl<T: AnimatedField> AnimatedField for Option<T> {
    const TAKES: &'static str = T::TAKES;
    fn to_value(&self) -> Option<Value> {
        self.as_ref()?.to_value()
    }
    fn from_value(value: Value) -> Option<Self> {
        T::from_value(value).map(Some)
    }
}

/// For `#[derive(Component)]`, which sees a field's type only as text: whether
/// it's an [`AnimatedField`] is found out by method lookup. On a `&&Probe<T>`
/// the compiler tries [`ViaField`] (for `&Probe<T>`) first, and takes
/// [`ViaOther`] (for `Probe<T>`, one `&` further in) only if `T` isn't one.
#[doc(hidden)]
pub struct Probe<T>(PhantomData<T>);

impl<T> Probe<T> {
    pub const NEW: Self = Self(PhantomData);
}

#[doc(hidden)]
pub trait ViaField<T> {
    fn get(&self, field: &T) -> Option<Value>;
    fn set(&self, field: &mut T, value: Value) -> Result<(), FieldError>;
}

impl<T: AnimatedField> ViaField<T> for &Probe<T> {
    fn get(&self, field: &T) -> Option<Value> {
        field.to_value()
    }
    fn set(&self, field: &mut T, value: Value) -> Result<(), FieldError> {
        *field = T::from_value(value).ok_or_else(|| FieldError::Shape { takes: T::TAKES, given: shape(&value) })?;
        Ok(())
    }
}

#[doc(hidden)]
pub trait ViaOther<T> {
    fn get(&self, _: &T) -> Option<Value> {
        None
    }
    fn set(&self, _: &mut T, _: Value) -> Result<(), FieldError> {
        Err(FieldError::NotAnimated)
    }
}

impl<T> ViaOther<T> for Probe<T> {}

/// A text given to a field, by the same lookup: one of any type serde reads (a
/// `String`, an enum's word, an asset by its path), as from a file.
#[doc(hidden)]
pub trait ViaText<T> {
    fn set_text(&self, field: &mut T, text: &str) -> Result<(), FieldError>;
}

impl<T: DeserializeOwned> ViaText<T> for &Probe<T> {
    fn set_text(&self, field: &mut T, text: &str) -> Result<(), FieldError> {
        *field = T::deserialize(Text(text)).map_err(|_| FieldError::Text)?;
        Ok(())
    }
}

#[doc(hidden)]
pub trait ViaNoText<T> {
    fn set_text(&self, _: &mut T, _: &str) -> Result<(), FieldError> {
        Err(FieldError::Text)
    }
}

impl<T> ViaNoText<T> for Probe<T> {}

/// serde's view of a text, as a file format gives it: serde's own
/// [`StrDeserializer`] doesn't look inside an `Option` or a newtype.
struct Text<'a>(&'a str);

impl<'de> Deserializer<'de> for Text<'_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_str(self.0)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        let text: StrDeserializer<'_, Error> = self.0.into_deserializer();
        text.deserialize_enum(name, variants, visitor)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        unit unit_struct seq tuple tuple_struct map struct identifier ignored_any
    }
}
