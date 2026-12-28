//! # okami-protocol
//!
//! The wire protocol between okami (the client) and an inspection host
//! (the VS Code extension). Plain serde types and nothing else, so it
//! builds everywhere, including WebAssembly: the app sends these and the
//! extension's graph view (`okami-webview`, in a webview) reads them.
//! Specified in `docs/agents/okami-vscode.md`;
//! keep that page and `tools/okami-vscode` in step with this file.
//!
//! One JSON object per line (UTF-8, `\n`-terminated), each with a `type`
//! field. Unknown types and unknown fields are ignored on both sides, so
//! either side can grow without breaking the other. A breaking change bumps
//! [`PROTOCOL_VERSION`].
//!
//! IDs travel as strings: block IDs as UUIDs, interface IDs as
//! `"<uuid>:<key as 16 hex digits>"`. (Keys are 64-bit; JavaScript numbers
//! would silently round them.)

use serde::{Deserialize, Serialize};

pub mod content;
pub mod material;
pub mod preview;
pub mod scene;

/// Sent in [`ClientMessage::Hello`]. Bump on incompatible changes.
pub const PROTOCOL_VERSION: u32 = 1;

/// okami → host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    /// First message on every connection.
    Hello {
        protocol: u32,
        /// Shown by the host, e.g. `"okami"`.
        app: String,
        /// Tells several running copies apart.
        pid: u32,
    },
    /// The engine's whole structure. Sent after `hello`, whenever it
    /// changes, and when the host asks.
    Snapshot { engine: EngineGraph },
}

/// host → okami.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    /// Send the current snapshot again.
    RequestSnapshot,
    /// The debug visualizers turned on, by name: all of them, each time one
    /// changes and on connecting. Names this version doesn't know are
    /// ignored.
    Visualizers { shown: Vec<String> },
    /// Anything this version doesn't know (ignored).
    #[serde(other)]
    Unknown,
}

/// The block engine's structure (`okami_block::EngineSnapshot`) on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineGraph {
    pub revision: u64,
    pub workstreams: Vec<WorkstreamGraph>,
    /// Mailbox links the engine made, usually across workstreams. `to` is
    /// `null` for a listener outside any block.
    pub mail_links: Vec<EngineMailLink>,
    /// Warnings: interfaces requesting a tag nothing provides, as
    /// messages. Missing from older engines.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unresolved_tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkstreamGraph {
    pub id: u32,
    pub label: String,
    /// A Codicon name (`"globe"`), chosen by whoever added the workstream.
    /// Missing: show a generic one. Missing from older engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub realtime: bool,
    pub root: String,
    /// Root first, parents before children.
    pub blocks: Vec<BlockNode>,
    /// Port links: output → input, same step, order execution.
    pub links: Vec<Link>,
    /// Mailbox links inside this tree: outbox → inbox, next step.
    pub mail_links: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockNode {
    pub id: String,
    pub label: String,
    pub path: String,
    pub type_name: String,
    pub parent: Option<String>,
    pub children: Vec<String>,
    /// Position in execution order (0 runs first).
    pub order: usize,
    pub interfaces: Vec<InterfaceNode>,
    /// In a workstream with phases: `begin`, `parallel` or `end`, for every
    /// block in that phase (the root's children with a phase are the
    /// phases themselves). Missing without phases, and from older engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// What the block does: its Rust type's doc comment, as Markdown.
    /// Missing when it has none, and from older engines.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InterfaceNode {
    pub id: String,
    pub label: String,
    pub path: String,
    /// `in`, `out`, `inbox` or `outbox`.
    pub kind: String,
    pub type_name: String,
    /// `single`, `append` or `sum`.
    pub merge: String,
    pub exposed: bool,
    pub knob: bool,
    /// What the type is made of, if it says (`Describe`). Missing from
    /// older engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub schema: Option<TypeSchema>,
    /// The name of the tag it provides, and of the one it requests
    /// (linking by tag). Missing when none, and from older engines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provides: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requests: Option<String>,
}

/// A type's structure, for showing it as a tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TypeSchema {
    /// The full Rust type name.
    pub name: String,
    /// `value` (no parts), `struct`, `enum`, `list` or `unknown` (not
    /// described).
    pub kind: String,
    /// A struct's fields.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldSchema>,
    /// An enum's variants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<VariantSchema>,
    /// A list's item type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<Box<TypeSchema>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldSchema {
    /// `0`, `1`, ... for tuple fields.
    pub name: String,
    #[serde(rename = "type")]
    pub ty: TypeSchema,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VariantSchema {
    pub name: String,
    /// Empty for a unit variant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldSchema>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub from: String,
    pub to: String,
    /// Made by a tag rather than by hand. Missing when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub by_tag: bool,
}

fn is_false(b: &bool) -> bool {
    !b
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineMailLink {
    pub from: String,
    pub to: Option<String>,
    /// Made by a tag rather than by hand. Missing when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub by_tag: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The JSON shape the extension relies on (docs/agents/okami-vscode.md).
    #[test]
    fn wire_shape() {
        let hello = ClientMessage::Hello { protocol: 1, app: "okami".into(), pid: 7 };
        assert_eq!(serde_json::to_string(&hello).unwrap(), r#"{"type":"hello","protocol":1,"app":"okami","pid":7}"#);
        let request: HostMessage = serde_json::from_str(r#"{"type":"request_snapshot"}"#).unwrap();
        assert_eq!(request, HostMessage::RequestSnapshot);
        let shown: HostMessage = serde_json::from_str(r#"{"type":"visualizers","shown":["navigation"]}"#).unwrap();
        assert_eq!(shown, HostMessage::Visualizers { shown: vec!["navigation".into()] });
        let future: HostMessage = serde_json::from_str(r#"{"type":"select_block","id":"x"}"#).unwrap();
        assert_eq!(future, HostMessage::Unknown);
    }

    /// Interfaces from engines without schemas still parse; schemas travel
    /// compactly (empty parts left out).
    #[test]
    fn schemas_are_optional_and_compact() {
        let old = r#"{"id":"a","label":"in","path":"in","kind":"in","type_name":"f32","merge":"single","exposed":true,"knob":false}"#;
        let node: InterfaceNode = serde_json::from_str(old).unwrap();
        assert_eq!(node.schema, None);

        let value = TypeSchema { name: "u8".into(), kind: "value".into(), fields: vec![], variants: vec![], item: None };
        let note = TypeSchema {
            name: "Note".into(),
            kind: "struct".into(),
            fields: vec![FieldSchema { name: "key".into(), ty: value }],
            variants: vec![],
            item: None,
        };
        let json = serde_json::to_string(&note).unwrap();
        assert_eq!(json, r#"{"name":"Note","kind":"struct","fields":[{"name":"key","type":{"name":"u8","kind":"value"}}]}"#);
        assert_eq!(serde_json::from_str::<TypeSchema>(&json).unwrap(), note);
    }

    /// A workstream's icon is optional: older engines send none, and none
    /// is left out.
    #[test]
    fn icons_are_optional() {
        let old = r#"{"id":1,"label":"sim","realtime":false,"root":"r","blocks":[],"links":[],"mail_links":[]}"#;
        let mut ws: WorkstreamGraph = serde_json::from_str(old).unwrap();
        assert_eq!(ws.icon, None);
        assert_eq!(serde_json::to_string(&ws).unwrap(), old);
        ws.icon = Some("globe".into());
        assert!(serde_json::to_string(&ws).unwrap().contains(r#""icon":"globe""#));
    }
}
