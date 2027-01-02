//! **Where a node is written in okami's own code**
//! (docs/design/materials.md §2.8): the Rust that builds a mesh primitive
//! or works on a whole texture, to show in the inspector, and the file and
//! line of the engine's functions, to open.

use std::path::Path;

use super::library::ENGINE;

/// A place in okami's source code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourcePlace {
    /// From the okami repository's root, `/` separated.
    pub file: String,
    /// From 1.
    pub line: u32,
}

/// This crate, from the repository's root.
const CRATE: &str = "crates/okami-asset";

/// A file of this crate and its text. (`include_str!` puts the text in the
/// program as it's compiled, so what's shown is what runs.)
macro_rules! file {
    ($path:literal) => {
        ($path, include_str!(concat!("../../", $path)))
    };
}

type File = (&'static str, &'static str);

const GEOMETRY: File = file!("src/mesh/geometry.rs");
const SKINNED: File = file!("src/mesh/skinned.rs");
const LINES: File = file!("src/graph/lines.rs");
const BAKE: File = file!("src/graph/bake.rs");
const FUNCTIONS: File = file!("src/functions.rs");

/// The ops that are a Rust function of their own: op, file, function.
/// (The others are an instruction, or a few lines among others.)
const OPS: &[(&str, File, &str)] = &[
    ("cube", GEOMETRY, "cube"),
    ("quad", GEOMETRY, "quad"),
    ("sphere", GEOMETRY, "uv_sphere"),
    ("tuft", GEOMETRY, "tuft"),
    ("tube", SKINNED, "tube"),
    ("pipe", LINES, "pipe"),
    ("ribbon", LINES, "ribbon"),
    ("numbered", LINES, "numbered"),
    ("curve", LINES, "curved"),
    ("resample", LINES, "resampled"),
    ("blur", BAKE, "blur"),
    ("autolevels", BAKE, "autolevels"),
    ("height_normal", BAKE, "height_normal"),
];

/// The Rust function that is the built-in op `op`, and where it is; `None`
/// for one that isn't a function of its own.
pub fn op_source(op: &str) -> Option<(String, SourcePlace)> {
    let (_, (file, text), name) = OPS.iter().find(|(o, ..)| *o == op)?;
    let (code, line) = cut(text, name)?;
    Some((code, SourcePlace { file: format!("{CRATE}/{file}"), line }))
}

/// Where the engine's function at `path` (`engine:functions/fbm`) is
/// written; `None` for a project's.
pub fn function_place(path: &str) -> Option<SourcePlace> {
    let path = path.strip_prefix(ENGINE)?;
    if super::library::ENGINE_FUNCTIONS.iter().any(|(p, _)| *p == path) {
        return Some(SourcePlace { file: format!("{CRATE}/content/{path}.wgsl"), line: 1 });
    }
    let (file, text) = FUNCTIONS;
    let (_, line) = cut(text, path.strip_prefix("functions/")?)?;
    Some(SourcePlace { file: format!("{CRATE}/{file}"), line })
}

impl SourcePlace {
    /// Whether the okami this program was compiled from is (still) there
    /// to open.
    pub fn is_there(&self) -> bool {
        // Where Cargo found this crate when compiling it: the repository's
        // `crates/okami-asset`.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2);
        root.is_some_and(|root| root.join(&self.file).is_file())
    }
}

/// Function `name` in Rust file `text`, its comments and attributes with
/// it, without the indentation it has there; and the line of its `fn`, from
/// 1. Goes by the layout rustfmt gives: it ends at the `}` under its start.
fn cut(text: &str, name: &str) -> Option<(String, u32)> {
    let lines: Vec<&str> = text.lines().collect();
    let named = format!("fn {name}(");
    let at = lines.iter().position(|line| {
        let line = line.trim_start();
        line.find(&named).is_some_and(|i| i == 0 || (line.starts_with("pub") && line[..i].ends_with(' ')))
    })?;
    let indent = lines[at].len() - lines[at].trim_start().len();
    let before = lines[..at].iter().rev().take_while(|l| ["///", "#["].iter().any(|s| l.trim_start().starts_with(s))).count();
    let end = at + lines[at..].iter().position(|l| l.len() == indent + 1 && l.ends_with('}'))?;
    let code: Vec<&str> = lines[at - before..=end].iter().map(|l| l.get(indent..).unwrap_or_default()).collect();
    Some((code.join("\n") + "\n", at as u32 + 1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{engine_functions, ops};

    /// Renaming or moving one of these functions must change the table.
    #[test]
    fn every_op_listed_is_found_whole() {
        for (op, (file, text), name) in OPS {
            assert!(ops::builtin(op).is_some(), "{op} is an op");
            let (code, place) = op_source(op).unwrap_or_else(|| panic!("{op}: no fn {name} in {file}"));
            balanced(&code, name);
            assert!(text.lines().nth(place.line as usize - 1).unwrap().contains(&format!("fn {name}(")), "{op}: {place:?}");
            assert!(place.is_there(), "{place:?}");
        }
        for op in ops::MESH_PRIMITIVES.iter().chain(&ops::MESHES_ALONG) {
            assert!(op_source(op).is_some(), "`{op}` makes a mesh: its code can be shown");
        }
        assert!(op_source("mul").is_none() && op_source("fbm").is_none());
    }

    /// As many `{` as `}`, starting at the function.
    fn balanced(code: &str, name: &str) {
        assert_eq!(code.matches('{').count(), code.matches('}').count(), "{code}");
        assert_eq!(code.matches(&format!("fn {name}(")).count(), 1, "{code}");
        assert!(!code.starts_with(' ') && code.ends_with("}\n"), "{code}");
    }

    #[test]
    fn every_engine_function_has_its_place() {
        for path in engine_functions() {
            let place = function_place(&path).unwrap_or_else(|| panic!("{path}: no place"));
            assert!(place.is_there(), "{place:?}");
        }
        assert_eq!(function_place("functions/mine"), None);
    }
}
