//! Brush sets (docs/design/content-brushes.md): a generator's `brushes`
//! output, its `tileset` node's tiles as brushes, compiles to a TOML file
//! listing them, `@brushes/<key>.toml`, which this loads as a
//! [`BrushSet`]. Brush sets have no source files of their own: a
//! generator file makes them.
//!
//! ```toml
//! [generators.tiles.nodes.sheet]
//! op = "tileset"
//! texture = "image"      # a texture parameter (a picture), or an output
//! columns = 4
//! rows = 2
//!
//! [generators.tiles.nodes.sheet.tiles]
//! 0 = { name = "ground", type = "surface" }
//! 1 = { name = "dirt", type = "collider", variant_of = "ground", above = "filled" }
//! 3 = { name = "coin", type = "pickup", value = 1 }   # the rest: the type's properties
//! 8 = { variant_of = "ground", above = "empty", left = "empty" }   # a variant only
//!
//! [generators.tiles.outputs.brushes]
//! kind = "brushes"
//! tiles = "sheet"
//! material = "#tile.material"
//! ```
//!
//! builds into
//!
//! ```toml
//! material = "#tile.material"
//! texture = "icons/platformer.png"
//! columns = 4
//! rows = 2
//!
//! [[brush]]
//! name = "coin"
//! type = "pickup"
//! tile = 3
//! uv_rect = [0.751953, 0.001953, 0.998047, 0.498047]
//! properties = { value = 1 }
//!
//! [[brush]]
//! name = "ground"
//! ...
//! [[brush.variant]]
//! tile = 8
//! uv_rect = [...]
//! when = { above = "empty", left = "empty" }
//! ```
//!
//! **Variants** (owner, 2026-12-22): a tile with `variant_of` is another
//! look of that brush (a `surface`'s corners and edges), shown when its
//! surroundings hold: each of the eight neighbours ([`Neighbour`]) it
//! names `"empty"` or `"filled"` (left out: either). A variant tile with
//! no `name` and `type` is only that, not a brush of its own.
//!
//! A `#` name in it (`material`, `texture`) is a part of the generator
//! file that made it, resolved when it loads ([`LoadContext::resolve`]).

use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::Arc;

use okami_block::Tag;
use serde::{Deserialize, Serialize};

use super::{CompileContext, ContentError, Importer, LoadContext};
use crate::{
    Asset, LoadRequest, Loaded, Material, Release, Resource,
    graph::{self, Constant, Input, MaterialGraph, ParamDefault},
};

/// The registry's folder of built brush sets: `@brushes/<key>.toml`.
pub const BRUSHES: &str = "@brushes";

/// A brush set, loaded: its brushes, what draws their tiles, and the
/// texture they're cut from (for icons).
#[derive(Debug, Clone)]
pub struct BrushSet {
    /// What draws a tile: a sprite material reading [`texture`](Self::texture).
    /// `None`: the set names none.
    pub material: Option<Resource<Material>>,
    /// The texture's name, as content names it (a picture's path, an
    /// output's full part): for the editor's icons.
    pub texture: String,
    pub columns: u32,
    pub rows: u32,
    /// In tile order.
    pub brushes: Vec<ContentBrush>,
}

impl BrushSet {
    /// The brush named `name`.
    pub fn brush(&self, name: &str) -> Option<&ContentBrush> {
        self.brushes.iter().find(|b| &*b.name == name)
    }
}

/// One brush of a set: a tile given a name, a type and properties.
#[derive(Debug, Clone, PartialEq)]
pub struct ContentBrush {
    /// What a grid's palette calls it.
    pub name: Arc<str>,
    /// Its brush type: the game's (`pickup`), or the engine's (`sprite`,
    /// `collider`).
    pub kind: Arc<str>,
    /// Its tile, numbered from the top left, row by row.
    pub tile: u32,
    /// Its tile's place in the texture, `[u0, v0, u1, v1]`, (u0, v0) its
    /// top left; half a texel in when the texture's size was known.
    pub uv_rect: [f32; 4],
    /// The rest of its table: given to its type.
    pub properties: toml::Table,
    /// Its other looks, by their surroundings, in tile order.
    pub variants: Vec<TileVariant>,
}

/// Another look of a brush: a tile shown when the cells around it are as
/// `when` says (each neighbour named filled or empty; the rest either).
#[derive(Debug, Clone, PartialEq)]
pub struct TileVariant {
    pub tile: u32,
    pub uv_rect: [f32; 4],
    /// Each neighbour it cares about, and whether it's filled.
    pub when: Vec<(Neighbour, bool)>,
}

/// One of a cell's eight neighbours on a pixel grid (above: +y).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Neighbour {
    AboveLeft,
    Above,
    AboveRight,
    Left,
    Right,
    BelowLeft,
    Below,
    BelowRight,
}

impl Neighbour {
    pub const ALL: [Neighbour; 8] = [
        Neighbour::AboveLeft,
        Neighbour::Above,
        Neighbour::AboveRight,
        Neighbour::Left,
        Neighbour::Right,
        Neighbour::BelowLeft,
        Neighbour::Below,
        Neighbour::BelowRight,
    ];

    /// Its name in a tile's table (`above_left`).
    pub fn name(self) -> &'static str {
        match self {
            Neighbour::AboveLeft => "above_left",
            Neighbour::Above => "above",
            Neighbour::AboveRight => "above_right",
            Neighbour::Left => "left",
            Neighbour::Right => "right",
            Neighbour::BelowLeft => "below_left",
            Neighbour::Below => "below",
            Neighbour::BelowRight => "below_right",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|n| n.name() == name)
    }

    /// Where it is from the cell: (x, y), y up.
    pub fn offset(self) -> (i32, i32) {
        match self {
            Neighbour::AboveLeft => (-1, 1),
            Neighbour::Above => (0, 1),
            Neighbour::AboveRight => (1, 1),
            Neighbour::Left => (-1, 0),
            Neighbour::Right => (1, 0),
            Neighbour::BelowLeft => (-1, -1),
            Neighbour::Below => (0, -1),
            Neighbour::BelowRight => (1, -1),
        }
    }
}

impl Asset for BrushSet {
    type Data = ();
    const KIND: &'static str = "brushes";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::brushes::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::brushes::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::brushes::release");
}

/// The compiled file: see the [module docs](self).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrushFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    material: Option<String>,
    texture: String,
    columns: u32,
    rows: u32,
    #[serde(default, rename = "brush")]
    brushes: Vec<BrushEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BrushEntry {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    tile: u32,
    uv_rect: [f32; 4],
    #[serde(default, skip_serializing_if = "toml::Table::is_empty")]
    properties: toml::Table,
    #[serde(default, rename = "variant", skip_serializing_if = "Vec::is_empty")]
    variants: Vec<VariantEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct VariantEntry {
    tile: u32,
    uv_rect: [f32; 4],
    /// Neighbour name: `"empty"` or `"filled"`.
    #[serde(default)]
    when: std::collections::BTreeMap<String, String>,
}

/// Brush sets: see the [module docs](self).
pub struct BrushesImporter;

/// Nothing to set: the generator says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BrushesParams {}

impl Importer for BrushesImporter {
    type Params = BrushesParams;
    type Asset = BrushSet;

    const KIND: &'static str = "brushes";
    const CONFIG: &'static str = "brushes.toml";
    /// None: brush sets are generators' outputs.
    const EXTENSIONS: &'static [&'static str] = &[];
    const OUTPUT: &'static str = "brushes";
    const VERSION: u32 = 2;

    fn compile(_source: &[u8], _params: &BrushesParams) -> Result<Vec<u8>, ContentError> {
        Err(ContentError::Invalid(
            "a brush set is a generator's output (`kind = \"brushes\"` in a `.gen.toml`), not a file of its own".into(),
        ))
    }

    fn load(compiled: &[u8], cx: &LoadContext) -> Result<(BrushSet, ()), ContentError> {
        let text = std::str::from_utf8(compiled).map_err(|_| ContentError::Invalid("a brush set isn't UTF-8".into()))?;
        let file: BrushFile =
            toml::from_str(text).map_err(|err| ContentError::Invalid(format!("not a brush set (rebuild the content): {err}")))?;
        let full = |name: &str| if name.starts_with('#') { LoadContext::resolve(name) } else { Ok(name.to_owned()) };
        let material = file.material.as_deref().map(|m| cx.load::<Material>(m)).transpose()?;
        let set = BrushSet {
            material,
            texture: full(&file.texture).unwrap_or(file.texture.clone()),
            columns: file.columns,
            rows: file.rows,
            brushes: file
                .brushes
                .into_iter()
                .map(|b| ContentBrush {
                    name: b.name.into(),
                    kind: b.kind.into(),
                    tile: b.tile,
                    uv_rect: b.uv_rect,
                    properties: b.properties,
                    variants: b
                        .variants
                        .into_iter()
                        .map(|v| TileVariant {
                            tile: v.tile,
                            uv_rect: v.uv_rect,
                            when: v
                                .when
                                .iter()
                                .filter_map(|(k, s)| Some((Neighbour::from_name(k)?, s == "filled")))
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
        };
        Ok((set, ()))
    }
}

/// A `brushes` output's split graph built: the compiled file's bytes. Its
/// one output is its tileset node, whose texture is a texture parameter
/// (a picture's path, an output's part) and whose `columns` and `rows` are
/// numbers written in; `cx` reads a picture's size, to keep each tile's
/// rectangle half a texel in.
pub fn build_brushes(graph: &MaterialGraph, material: Option<&str>, cx: &CompileContext) -> Result<Vec<u8>, ContentError> {
    let bad = |message: String| ContentError::Invalid(message);
    let node = match graph.graph.output.as_slice() {
        [(_, Input::Ref(r))] if r.path.is_empty() => graph.graph.node(&r.base),
        _ => None,
    }
    .ok_or_else(|| bad("`tiles` is a `tileset` node, by its name".into()))?;
    let at = |input: &str| node.inputs.iter().find(|(n, _)| n == input).map(|(_, i)| i);
    let count = |input: &str| -> Result<u32, ContentError> {
        match at(input) {
            Some(Input::Constant(Constant::F32(n))) if *n >= 1.0 && n.fract() == 0.0 && *n <= 4096.0 => Ok(*n as u32),
            Some(Input::Constant(Constant::F32(n))) => Err(bad(format!("`{}.{input}`: a whole number from 1, not {n}", node.id))),
            _ => Err(bad(format!("`{}.{input}`: how many tiles, a number written in", node.id))),
        }
    };
    let (columns, rows) = (count("columns")?, count("rows")?);
    let texture = match at("texture") {
        Some(Input::Ref(r)) if r.path.is_empty() => graph.parameters.iter().find(|p| p.name == r.base).and_then(|p| match &p.default {
            ParamDefault::Texture(Some(path)) => Some(path.clone()),
            _ => None,
        }),
        _ => None,
    }
    .ok_or_else(|| bad(format!("`{}.texture`: a texture parameter with a default (a picture), or an output", node.id)))?;

    // Half a texel in, so filtering never reaches a neighbour: known for a
    // picture in the content folder.
    let size = (!texture.contains('#'))
        .then(|| cx.read(&texture).ok())
        .flatten()
        .and_then(|bytes| image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok());
    let inset = size.map_or([0.0, 0.0], |(w, h)| [0.5 / w as f32, 0.5 / h as f32]);
    let rect = |tile: u32| {
        let (w, h) = (1.0 / columns as f32, 1.0 / rows as f32);
        let (u, v) = ((tile % columns) as f32 * w, (tile / columns) as f32 * h);
        [u + inset[0], v + inset[1], u + w - inset[0], v + h - inset[1]]
    };

    let mut brushes = Vec::new();
    let mut variants: Vec<(String, VariantEntry)> = Vec::new();
    let mut names = BTreeSet::new();
    for (key, value) in node.tiles.iter().flatten() {
        let place = format!("`{}.tiles.{key}`", node.id);
        let tile: u32 = key.parse().map_err(|_| bad(format!("{place}: a tile is named by its number (0, 1, ...)")))?;
        if tile >= columns * rows {
            return Err(bad(format!("{place}: the tileset has {} tiles (0 to {})", columns * rows, columns * rows - 1)));
        }
        let Some(table) = value.as_table() else {
            return Err(bad(format!("{place}: a table, `{{ name = \"coin\", type = \"pickup\" }}`")));
        };
        let text = |key: &str| table.get(key).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()).map(str::to_owned);
        // A variant: its brush and its surroundings (not properties).
        let variant_of = text("variant_of");
        let mut when = std::collections::BTreeMap::new();
        if let Some(of) = &variant_of {
            for n in Neighbour::ALL {
                match table.get(n.name()).map(|v| v.as_str()) {
                    None | Some(Some("any")) => {}
                    Some(Some(s @ ("empty" | "filled"))) => {
                        when.insert(n.name().to_owned(), s.to_owned());
                    }
                    Some(_) => {
                        return Err(bad(format!("{place}: `{}` is \"empty\", \"filled\" or \"any\"", n.name())));
                    }
                }
            }
            variants.push((of.clone(), VariantEntry { tile, uv_rect: rect(tile), when }));
        }
        let (name, kind) = (text("name"), text("type"));
        if variant_of.is_some() && name.is_none() && kind.is_none() {
            continue;
        }
        let name = name.ok_or_else(|| bad(format!("{place}: no `name`: what the palette calls the brush")))?;
        let kind = kind.ok_or_else(|| bad(format!("{place}: no `type`: the brush type it is (`collider`, `pickup`)")))?;
        if !names.insert(name.clone()) {
            return Err(bad(format!("{place}: another tile's brush is called `{name}`: one name each")));
        }
        let surroundings = |k: &str| variant_of.is_some() && Neighbour::from_name(k).is_some();
        let properties = table
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "name" | "type" | "variant_of") && !surroundings(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        brushes.push(BrushEntry { name, kind, tile, uv_rect: rect(tile), properties, variants: Vec::new() });
    }
    brushes.sort_by_key(|b| b.tile);
    variants.sort_by_key(|(_, v)| v.tile);
    for (of, variant) in variants {
        let brush = brushes.iter_mut().find(|b| b.name == of).ok_or_else(|| {
            bad(format!("`{}.tiles.{}`: `variant_of = \"{of}\"`, yet no tile's brush is called that", node.id, variant.tile))
        })?;
        brush.variants.push(variant);
    }
    let file = BrushFile { material: material.map(str::to_owned), texture, columns, rows, brushes };
    toml::to_string(&file).map(String::into_bytes).map_err(|err| bad(format!("couldn't write the brush set: {err}")))
}

/// `bytes` shared as a brush set: its path, `@brushes/<key>.toml`.
pub fn share_brushes(bytes: Vec<u8>, cx: &CompileContext) -> Result<String, ContentError> {
    let path = format!("{BRUSHES}/{:016x}.toml", graph::fnv1a(&bytes));
    cx.share(&path, bytes)?;
    Ok(path)
}
