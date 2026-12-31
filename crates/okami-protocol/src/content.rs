//! Content kinds and their parameters, described for editors.
//!
//! `okami-content-builder --describe` prints a [`ContentSchema`] as JSON;
//! the VS Code extension hands it to the content browser, whose property
//! inspector edits the TOML files (`textures.toml`, `a.png.toml`) with it.
//! Plain data, so it builds for WebAssembly.

use serde::{Deserialize, Serialize};

/// Every kind of content a build knows.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ContentSchema {
    pub kinds: Vec<ContentKind>,
}

impl ContentSchema {
    /// The kind that compiles files with this extension (any case).
    pub fn kind_for_extension(&self, extension: &str) -> Option<&ContentKind> {
        self.kinds.iter().find(|k| k.extensions.iter().any(|e| e.eq_ignore_ascii_case(extension)))
    }

    /// The kind that compiles a file named `file_name`: it ends in `.` and
    /// one of the kind's extensions (any case; an extension may have
    /// several parts: `main.gen.toml`). Of several such kinds, the one with
    /// the longest: `hills.heightmap.png` is a heightmap, not a texture.
    pub fn kind_for_file(&self, file_name: &str) -> Option<&ContentKind> {
        let name = file_name.to_ascii_lowercase();
        let handled = |e: &&String| {
            name.strip_suffix(&e.to_ascii_lowercase()).is_some_and(|stem| stem.len() > 1 && stem.ends_with('.'))
        };
        let longest = |k: &ContentKind| k.extensions.iter().filter(handled).map(String::len).max();
        // (Of equals, the first.)
        self.kinds.iter().rev().filter_map(|k| Some((longest(k)?, k))).max_by_key(|(length, _)| *length).map(|(_, k)| k)
    }

    /// The kind whose folder settings file is named `file_name`.
    pub fn kind_for_config(&self, file_name: &str) -> Option<&ContentKind> {
        self.kinds.iter().find(|k| k.config == file_name)
    }
}

/// One importer: which files it takes and what can be set.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContentKind {
    /// `"texture"`.
    pub kind: String,
    /// A folder's settings file: `"textures.toml"`.
    pub config: String,
    /// Source extensions, lowercase, without the dot.
    pub extensions: Vec<String>,
    /// The compiled file's extension: `"ktx2"`.
    pub output: String,
    pub properties: Vec<PropertySchema>,
}

/// One parameter: a top-level key of the TOML files.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PropertySchema {
    /// The TOML key: `"max_size"`.
    pub name: String,
    /// What editors call it, when the key made readable (`Max size`)
    /// isn't right: `"sRGB"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// What it does (may be empty).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
    /// The importer's default.
    pub default: PropertyValue,
    #[serde(flatten)]
    pub editor: PropertyEditor,
}

/// A parameter's value, as TOML has them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PropertyValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl PropertyValue {
    /// For showing in a tooltip: `true`, `48`, `6.0`, `"abc"`.
    pub fn display(&self) -> String {
        match self {
            PropertyValue::Bool(b) => b.to_string(),
            PropertyValue::Int(i) => i.to_string(),
            PropertyValue::Float(f) => format!("{f:?}"),
            PropertyValue::Text(s) => format!("{s:?}"),
        }
    }
}

/// How a parameter is edited.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "editor", rename_all = "snake_case")]
pub enum PropertyEditor {
    Bool,
    /// A whole number, a slider when both ends are given.
    Int {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<i64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<i64>,
    },
    Float {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max: Option<f64>,
    },
    Text {
        /// Edited in a box several lines high.
        #[serde(default)]
        multiline: bool,
    },
    /// One of these values, picked from a list.
    Choice { options: Vec<PropertyValue> },
}

impl PropertyEditor {
    /// The plain editor for a value of this type.
    pub fn for_value(value: &PropertyValue) -> Self {
        match value {
            PropertyValue::Bool(_) => PropertyEditor::Bool,
            PropertyValue::Int(_) => PropertyEditor::Int { min: None, max: None },
            PropertyValue::Float(_) => PropertyEditor::Float { min: None, max: None },
            PropertyValue::Text(_) => PropertyEditor::Text { multiline: false },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_shape() {
        let property = PropertySchema {
            name: "glyph_px".into(),
            label: None,
            doc: "Atlas pixels per em.".into(),
            default: PropertyValue::Float(48.0),
            editor: PropertyEditor::Float { min: Some(8.0), max: None },
        };
        let json = serde_json::to_string(&property).unwrap();
        assert_eq!(
            json,
            r#"{"name":"glyph_px","doc":"Atlas pixels per em.","default":48.0,"editor":"float","min":8.0}"#
        );
        assert_eq!(serde_json::from_str::<PropertySchema>(&json).unwrap(), property);
        // A choice's options are plain values, of the setting's own type.
        let choice = PropertyEditor::Choice { options: vec![PropertyValue::Int(512), PropertyValue::Text("x".into())] };
        assert_eq!(serde_json::to_string(&choice).unwrap(), r#"{"editor":"choice","options":[512,"x"]}"#);
        // Untagged values keep their types.
        let values: Vec<PropertyValue> = serde_json::from_str(r#"[true, 3, 3.5, "x"]"#).unwrap();
        assert_eq!(
            values,
            [PropertyValue::Bool(true), PropertyValue::Int(3), PropertyValue::Float(3.5), PropertyValue::Text("x".into())]
        );
    }
}
