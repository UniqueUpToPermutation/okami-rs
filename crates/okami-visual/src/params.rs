//! Named, typed shader parameters.
//!
//! A shader declares its knobs as a WGSL struct (`struct Material { .. }`
//! for per-material values, `struct Instance { .. }` for per-instance
//! values). When the shader is compiled, the renderer asks naga for that
//! struct's layout: each field's name, type and byte offset. Values set by
//! name from Rust are packed into those bytes before they are uploaded.
//!
//! Supported field types: `f32`, `vec2<f32>`, `vec3<f32>`, `vec4<f32>`.
//! Fields whose name starts with `_` are padding: allowed, never exposed.

use std::{
    collections::HashMap,
    marker::PhantomData,
    sync::{Mutex, OnceLock},
};

use glam::{Vec2, Vec3, Vec4};

// ---- names ----------------------------------------------------------------

/// An interned parameter name: cheap to copy, compare and hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct ParamName(u32);

fn interner() -> &'static Mutex<HashMap<String, u32>> {
    static NAMES: OnceLock<Mutex<HashMap<String, u32>>> = OnceLock::new();
    NAMES.get_or_init(Default::default)
}

impl ParamName {
    pub(crate) fn intern(name: &str) -> Self {
        let mut names = interner().lock().unwrap();
        let next = names.len() as u32;
        Self(*names.entry(name.to_owned()).or_insert(next))
    }

    /// The name. (Looked for among them all: there are few.)
    pub(crate) fn text(self) -> String {
        let names = interner().lock().unwrap_or_else(|p| p.into_inner());
        names.iter().find(|(_, n)| **n == self.0).map(|(name, _)| name.clone()).unwrap_or_default()
    }
}

// ---- values -----------------------------------------------------------------

/// The type of a parameter field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ParamKind {
    F32,
    Vec2,
    Vec3,
    Vec4,
}

impl ParamKind {
    /// Number of `f32` components.
    pub fn components(self) -> usize {
        match self {
            Self::F32 => 1,
            Self::Vec2 => 2,
            Self::Vec3 => 3,
            Self::Vec4 => 4,
        }
    }
}

/// A parameter value: up to four floats plus their kind.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ParamValue {
    pub kind: ParamKind,
    pub data: [f32; 4],
    /// `data` is on its way here, between two of the sim's ticks: what a
    /// field that changes at once gets instead ([`newest`](Self::newest)).
    /// `None`: it's there. Only in what's shown, never in the scene.
    pub to: Option<[f32; 4]>,
}

impl ParamValue {
    fn new<T: ParamType>(value: T) -> Self {
        Self { kind: T::KIND, data: value.to_data(), to: None }
    }

    /// Of one to four numbers.
    pub(crate) fn from_numbers(numbers: &[f32]) -> Option<Self> {
        let kind = match numbers.len() {
            1 => ParamKind::F32,
            2 => ParamKind::Vec2,
            3 => ParamKind::Vec3,
            4 => ParamKind::Vec4,
            _ => return None,
        };
        let data = std::array::from_fn(|i| numbers.get(i).copied().unwrap_or(0.0));
        Some(Self { kind, data, to: None })
    }

    /// `by` of the way from `from` to `to` (another type: at once).
    pub(crate) fn between(from: &Self, to: &Self, by: f32) -> Self {
        if from.kind != to.kind || from.data == to.data {
            return *to;
        }
        let data = std::array::from_fn(|i| from.data[i] + (to.data[i] - from.data[i]) * by);
        Self { kind: to.kind, data, to: Some(to.data) }
    }

    /// As it was last set, not on its way there.
    pub(crate) fn newest(&self) -> Self {
        Self { data: self.to.unwrap_or(self.data), to: None, ..*self }
    }
}

impl From<okami_asset::ParamValue> for ParamValue {
    fn from(value: okami_asset::ParamValue) -> Self {
        use okami_asset::ParamValue as V;
        match value {
            V::F32(v) => Self::new(v),
            V::Vec2(v) => Self::new(v),
            V::Vec3(v) => Self::new(v),
            V::Vec4(v) => Self::new(v),
        }
    }
}

mod sealed {
    pub trait Sealed {}
}

/// Rust types that can be a parameter value: `f32`, `Vec2`, `Vec3`, `Vec4`.
pub trait ParamType: sealed::Sealed + Copy {
    const KIND: ParamKind;
    #[doc(hidden)]
    fn to_data(self) -> [f32; 4];
}

macro_rules! param_type {
    ($ty:ty, $kind:ident, |$v:ident| $data:expr) => {
        impl sealed::Sealed for $ty {}
        impl ParamType for $ty {
            const KIND: ParamKind = ParamKind::$kind;
            fn to_data(self) -> [f32; 4] {
                let $v = self;
                $data
            }
        }
    };
}
param_type!(f32, F32, |v| [v, 0.0, 0.0, 0.0]);
param_type!(Vec2, Vec2, |v| [v.x, v.y, 0.0, 0.0]);
param_type!(Vec3, Vec3, |v| [v.x, v.y, v.z, 0.0]);
param_type!(Vec4, Vec4, |v| v.to_array());

// ---- handles ------------------------------------------------------------------

/// A handle to a named shader parameter of type `T`: [`Param::new`]. It
/// refers to the field by *name*, so it keeps working when a shader is
/// reloaded and its struct changes; values for fields the shader doesn't
/// have (or of another type) are ignored. A shader's fields are listed by
/// its backend ([`ShaderBackend::material_params`](crate::ShaderBackend::material_params),
/// [`instance_params`](crate::ShaderBackend::instance_params)).
pub struct Param<T> {
    pub(crate) name: ParamName,
    _type: PhantomData<fn() -> T>,
}

// Manual impls: derive would require `T: Clone` etc.
impl<T> Clone for Param<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Param<T> {}
impl<T> std::fmt::Debug for Param<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Param").field(&self.name).finish()
    }
}

impl<T: ParamType> Param<T> {
    /// The field `name`.
    pub fn new(name: &str) -> Self {
        Self { name: ParamName::intern(name), _type: PhantomData }
    }

    /// The field `name` of `fields` (a shader's, from its backend),
    /// checked to exist with type `T`.
    pub fn checked(fields: &[ParamInfo], name: &str) -> Result<Self, crate::RenderError> {
        use crate::RenderError;
        match fields.iter().find(|f| f.name == name) {
            Some(field) if field.kind == T::KIND => Ok(Self::new(name)),
            Some(field) => {
                Err(RenderError::ParamKindMismatch { name: name.to_owned(), expected: T::KIND, found: field.kind })
            }
            None => {
                let available: Vec<&str> = fields.iter().map(|f| f.name.as_str()).collect();
                Err(RenderError::UnknownParam { name: name.to_owned(), available: available.join(", ") })
            }
        }
    }

    pub(crate) fn value(self, value: T) -> (ParamName, ParamValue) {
        (self.name, ParamValue::new(value))
    }
}

// ---- layouts --------------------------------------------------------------------

/// One field of a parameter struct, for listing (e.g. to build a GUI).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParamInfo {
    pub name: String,
    pub kind: ParamKind,
}

/// The byte layout of a shader's parameter struct, from naga.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ParamLayout {
    /// Struct size in bytes, including trailing padding (= array stride).
    pub size: u32,
    fields: Vec<Field>,
    infos: Vec<ParamInfo>,
}

#[derive(Debug, Clone, PartialEq)]
struct Field {
    name: ParamName,
    kind: ParamKind,
    offset: u32,
}

impl ParamLayout {
    /// No fields (the sky has no `struct Instance`).
    pub(crate) fn empty() -> Self {
        Self { size: 0, fields: Vec::new(), infos: Vec::new() }
    }

    pub(crate) fn infos(&self) -> &[ParamInfo] {
        &self.infos
    }

    pub(crate) fn kind_of(&self, name: ParamName) -> Option<ParamKind> {
        self.field(name).map(|f| f.kind)
    }

    fn field(&self, name: ParamName) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// Write one value into a block laid out by `self`. Unknown names and
    /// mismatched kinds are ignored (e.g. after a hot reload changed the struct).
    pub(crate) fn write(&self, block: &mut [u8], name: ParamName, value: &ParamValue) {
        let Some(field) = self.field(name) else { return };
        if field.kind != value.kind {
            return;
        }
        let bytes: &[u8] = bytemuck::cast_slice(&value.data[..field.kind.components()]);
        let start = field.offset as usize;
        block[start..start + bytes.len()].copy_from_slice(bytes);
    }

    /// Append one block to `out`: zeros, then `values` by name (unknown
    /// names and mismatched kinds are skipped). Draws pack through their
    /// material (`MaterialBackend::pack_instance`), which maps names first.
    #[cfg(test)]
    pub(crate) fn pack(&self, values: &[(ParamName, ParamValue)], out: &mut Vec<u8>) {
        let start = out.len();
        out.resize(start + self.size as usize, 0);
        let block = &mut out[start..];
        for (name, value) in values {
            self.write(block, *name, value);
        }
    }

    /// Read the layout of the struct bound at `@group(group) @binding(binding)`
    /// (or of the element type, if it is bound as an array).
    pub(crate) fn reflect(source: &str, group: u32, binding: u32) -> Result<Self, String> {
        let module = naga::front::wgsl::parse_str(source).map_err(|e| e.emit_to_string(source))?;

        let (_, var) = module
            .global_variables
            .iter()
            .find(|(_, v)| v.binding.as_ref().is_some_and(|b| b.group == group && b.binding == binding))
            .ok_or_else(|| format!("no variable at @group({group}) @binding({binding})"))?;

        let mut ty = &module.types[var.ty];
        if let naga::TypeInner::Array { base, .. } = ty.inner {
            ty = &module.types[base];
        }
        let struct_name = ty.name.clone().unwrap_or_default();
        let naga::TypeInner::Struct { members, span } = &ty.inner else {
            return Err(format!("`{struct_name}` must be a struct"));
        };

        let mut fields = Vec::new();
        let mut infos = Vec::new();
        for member in members {
            let name = member.name.clone().unwrap_or_default();
            if name.starts_with('_') {
                continue; // padding
            }
            let kind = match module.types[member.ty].inner {
                naga::TypeInner::Scalar(s) if s == naga::Scalar::F32 => ParamKind::F32,
                naga::TypeInner::Vector { size, scalar } if scalar == naga::Scalar::F32 => match size {
                    naga::VectorSize::Bi => ParamKind::Vec2,
                    naga::VectorSize::Tri => ParamKind::Vec3,
                    naga::VectorSize::Quad => ParamKind::Vec4,
                },
                _ => {
                    return Err(format!(
                        "field `{struct_name}.{name}` must be f32, vec2<f32>, vec3<f32> or vec4<f32> \
                         (prefix the name with `_` to use it as padding)"
                    ));
                }
            };
            fields.push(Field { name: ParamName::intern(&name), kind, offset: member.offset });
            infos.push(ParamInfo { name, kind });
        }
        Ok(Self { size: *span, fields, infos })
    }
}

/// Whether `source` declares `struct <name>` (ignoring `//` comments).
pub(crate) fn declares_struct(source: &str, name: &str) -> bool {
    source.lines().any(|line| {
        let code = line.split("//").next().unwrap_or("");
        let mut words = code.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty());
        while let Some(word) = words.next() {
            if word == "struct" && words.next() == Some(name) {
                return true;
            }
        }
        false
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = r#"
        struct Material {
            base_color: vec3<f32>,
            glow_color: vec3<f32>,
            pulse_speed: f32,
        };
        @group(1) @binding(0) var<uniform> material: Material;

        struct Instance { velocity: f32, _pad: u32, age: f32 };
        @group(2) @binding(0) var<storage, read> instances: array<Instance>;
    "#;

    #[test]
    fn reflects_uniform_layout_rules() {
        let layout = ParamLayout::reflect(SOURCE, 1, 0).unwrap();
        // vec3 aligns to 16: base_color @0, glow_color @16, pulse_speed fits after it @28.
        let offsets: Vec<u32> = layout.fields.iter().map(|f| f.offset).collect();
        assert_eq!(offsets, [0, 16, 28]);
        assert_eq!(layout.size, 32);
        assert_eq!(layout.infos()[2], ParamInfo { name: "pulse_speed".into(), kind: ParamKind::F32 });
    }

    #[test]
    fn reflects_array_element_and_skips_padding() {
        let layout = ParamLayout::reflect(SOURCE, 2, 0).unwrap();
        let names: Vec<&str> = layout.infos().iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, ["velocity", "age"]);
        assert_eq!(layout.size, 12);
    }

    #[test]
    fn rejects_unsupported_field_types() {
        let source = "struct Material { count: u32 }; @group(1) @binding(0) var<uniform> m: Material;";
        let err = ParamLayout::reflect(source, 1, 0).unwrap_err();
        assert!(err.contains("Material.count"), "{err}");
    }

    #[test]
    fn packs_by_name() {
        let layout = ParamLayout::reflect(SOURCE, 2, 0).unwrap();
        let velocity = Param::<f32>::new("velocity");
        let age = Param::<f32>::new("age");
        let unknown = Param::<f32>::new("nope");
        let values = [age.value(3.0), velocity.value(0.5), unknown.value(9.0)];

        let mut out = Vec::new();
        layout.pack(&values, &mut out);
        let floats: &[f32] = bytemuck::cast_slice(&out);
        assert_eq!(floats.len() * 4, layout.size as usize);
        assert_eq!(floats[0], 0.5); // velocity @0
        assert_eq!(floats[2], 3.0); // age @8 (after the 4-byte padding field)
    }

    #[test]
    fn finds_struct_declarations_outside_comments() {
        assert!(declares_struct("struct Instance { a: f32 }", "Instance"));
        assert!(declares_struct("  struct   Material{", "Material"));
        assert!(!declares_struct("// struct Material { }", "Material"));
        assert!(!declares_struct("struct MaterialX { }", "Material"));
    }
}
