//! [`field_choices`]: which of a component's fields take one of a fixed
//! list of words in a file (an enum, like a sprite's `billboard`), and
//! the words, for editors to offer as a drop-down.
//!
//! Rust has no runtime reflection, but serde's derived `Deserialize` names
//! what it expects as it reads: a struct hands its deserializer the field
//! names (`deserialize_struct(name, fields, ..)`), an enum its variants as
//! written in files, renames applied (`deserialize_enum(name, variants,
//! ..)`). So we read the type from a *probe*, a deserializer holding no
//! data that writes down what it's asked for and then stops with an error.
//! One read per field: the probe offers a map with only that field in it,
//! and the field's value is where it listens.
//!
//! What it can't see: fields of a type with a hand-written `Deserialize`
//! that doesn't ask for a struct, and fields not of an enum (or an
//! `Option` of one). Those get no entry; editors fall back to the value.

use std::{collections::BTreeMap, fmt};

use serde::de::{
    self, DeserializeOwned, DeserializeSeed, Deserializer, IntoDeserializer, MapAccess, Visitor,
};

/// For each of `T`'s fields that is an enum (or an `Option` of one): the
/// words a file may write for it, in the enum's order. Empty if `T` isn't
/// read as a struct.
///
/// ```
/// #[derive(serde::Deserialize)]
/// #[serde(rename_all = "lowercase")]
/// enum Facing { Fixed, Camera }
///
/// #[derive(serde::Deserialize)]
/// struct Sprite { size: f32, facing: Option<Facing> }
///
/// let choices = okami_ecs::field_choices::<Sprite>();
/// assert_eq!(choices["facing"], ["fixed", "camera"]);
/// assert!(!choices.contains_key("size"));
/// ```
pub fn field_choices<T: DeserializeOwned>() -> BTreeMap<String, Vec<String>> {
    let mut fields = None;
    let _ = T::deserialize(Probe { field: None, fields: &mut fields, found: &mut Found::default() });
    let mut choices = BTreeMap::new();
    for &field in fields.unwrap_or_default() {
        let mut found = Found::default();
        let _ = T::deserialize(Probe { field: Some(field), fields: &mut None, found: &mut found });
        if let Some(words) = found.variants {
            choices.insert(field.to_owned(), words);
        }
    }
    choices
}

/// `T`'s field names, in its order, as a file writes them (`rename`s
/// applied); empty if `T` isn't read as a struct.
pub(crate) fn field_names<T: DeserializeOwned>() -> Vec<&'static str> {
    let mut fields = None;
    let _ = T::deserialize(Probe { field: None, fields: &mut fields, found: &mut Found::default() });
    fields.unwrap_or_default().to_vec()
}

/// The probe's only error: it has nothing more to give.
#[derive(Debug)]
struct Stop;

impl fmt::Display for Stop {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("probing")
    }
}

impl std::error::Error for Stop {}

impl de::Error for Stop {
    fn custom<M: fmt::Display>(_: M) -> Self {
        Stop
    }
}

/// What a field's value asked for.
#[derive(Default)]
struct Found {
    /// An enum's words.
    variants: Option<Vec<String>>,
    /// The name of the newtype it is (or that an `Option` holds).
    newtype: Option<&'static str>,
}

/// For each of `T`'s fields that is a newtype struct (or an `Option` of
/// one) read as such: its name (`CollisionLayers`), so editors can give
/// some types an editor of their own. Empty if `T` isn't read as a struct.
///
/// ```
/// #[derive(serde::Deserialize)]
/// struct Meters(f32);
///
/// #[derive(serde::Deserialize)]
/// struct Wall { height: Option<Meters>, name: String }
///
/// let types = okami_ecs::field_types::<Wall>();
/// assert_eq!(types["height"], "Meters");
/// assert!(!types.contains_key("name"));
/// ```
pub fn field_types<T: DeserializeOwned>() -> BTreeMap<String, &'static str> {
    let mut fields = None;
    let _ = T::deserialize(Probe { field: None, fields: &mut fields, found: &mut Found::default() });
    let mut types = BTreeMap::new();
    for &field in fields.unwrap_or_default() {
        let mut found = Found::default();
        let _ = T::deserialize(Probe { field: Some(field), fields: &mut None, found: &mut found });
        if let Some(name) = found.newtype {
            types.insert(field.to_owned(), name);
        }
    }
    types
}

/// The whole value: notes the struct's field names; with `field`, offers
/// a map holding just that field, its value a [`Listen`].
struct Probe<'a> {
    field: Option<&'static str>,
    fields: &'a mut Option<&'static [&'static str]>,
    found: &'a mut Found,
}

impl<'de> Deserializer<'de> for Probe<'_> {
    type Error = Stop;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
        Err(Stop)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Stop> {
        *self.fields = Some(fields);
        match self.field {
            Some(field) => visitor.visit_map(OneField { key: Some(field), found: self.found }),
            None => Err(Stop),
        }
    }

    // `#[serde(from = ..)]` and newtypes read what they wrap: look inside.
    fn deserialize_newtype_struct<V: Visitor<'de>>(self, _: &'static str, visitor: V) -> Result<V::Value, Stop> {
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct seq tuple tuple_struct map enum
        identifier ignored_any
    }
}

/// A map with one field in it.
struct OneField<'a> {
    key: Option<&'static str>,
    found: &'a mut Found,
}

impl<'de> MapAccess<'de> for OneField<'_> {
    type Error = Stop;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>, Stop> {
        match self.key.take() {
            Some(key) => seed.deserialize(IntoDeserializer::<Stop>::into_deserializer(key)).map(Some),
            None => Ok(None),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Stop> {
        seed.deserialize(Listen { found: self.found })
    }
}

/// A field's value: if it asks for an enum, notes the variants.
struct Listen<'a> {
    found: &'a mut Found,
}

impl<'de> Deserializer<'de> for Listen<'_> {
    type Error = Stop;

    fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Stop> {
        Err(Stop)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _: &'static str,
        variants: &'static [&'static str],
        _: V,
    ) -> Result<V::Value, Stop> {
        self.found.variants = Some(variants.iter().map(|&v| v.to_owned()).collect());
        Err(Stop)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Stop> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(self, name: &'static str, visitor: V) -> Result<V::Value, Stop> {
        self.found.newtype.get_or_insert(name);
        visitor.visit_newtype_struct(self)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf unit unit_struct seq tuple tuple_struct map struct
        identifier ignored_any
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "snake_case")]
    enum Mode {
        Off,
        HalfWay,
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        #[allow(dead_code)]
        name: String,
        #[allow(dead_code)]
        mode: Option<Mode>,
    }

    #[derive(serde::Deserialize)]
    #[serde(from = "File")]
    struct Read;

    impl From<File> for Read {
        fn from(_: File) -> Self {
            Read
        }
    }

    #[test]
    fn enums_through_options_from_and_unknown_fields_denied() {
        let choices = field_choices::<Read>();
        assert_eq!(choices.len(), 1, "{choices:?}");
        assert_eq!(choices["mode"], ["off", "half_way"]);
        let _ = (Mode::Off, Mode::HalfWay);
    }

    #[test]
    fn nothing_for_what_isnt_a_struct() {
        assert!(field_choices::<f32>().is_empty());
        assert!(field_choices::<Vec<String>>().is_empty());
    }
}
