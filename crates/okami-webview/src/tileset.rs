//! A `tileset` node's tiles in the Properties view
//! (docs/design/content-brushes.md, CB2): its texture cut into its grid,
//! each tile a brush or blank. Click a tile: its name, its type (one of the
//! game's content brush types) and the type's properties, each its
//! default until given. Each change is a [`TileEdit`], written into the
//! node's `tiles` table by the inspector ([`with_tile`], `toml_edit`: the
//! rest of the file as written).
//!
//! The inspector sends the node as a [`TilesetModel`] in its `block`
//! message; the extension adds the game's types (`types`, from
//! `OKAMI_DESCRIBE=brush_types`) or why there are none (`types_note`).

use std::collections::BTreeMap;

use egui::{Color32, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::preview::{Preview, Previews};

/// A `tileset` node, as the Properties view shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TilesetModel {
    /// The node's name in its generator (`sheet`).
    pub node: String,
    /// The picture it cuts (a content path), if it's one the view can show.
    #[serde(default)]
    pub texture: Option<String>,
    pub columns: u32,
    pub rows: u32,
    /// The tiles that are brushes, by number (from the top left, row by row).
    #[serde(default, deserialize_with = "numbered")]
    pub tiles: BTreeMap<u32, TileValue>,
    /// The game's content brush types (the extension's).
    #[serde(default)]
    pub types: Vec<BrushTypeInfo>,
    /// Why there are no `types` (yet).
    #[serde(default)]
    pub types_note: Option<String>,
    /// A tile to select (the Brush Palette went to it), once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub select: Option<u32>,
    /// The project's collision layers: what properties of layers offer.
    #[serde(default)]
    pub collision_layers: crate::layers::LayerOptions,
}

/// Tiles by number, their keys strings (as JSON writes them): read as
/// strings first, as serde can't read number keys in a tagged message.
fn numbered<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<u32, TileValue>, D::Error> {
    let by_text = BTreeMap::<String, TileValue>::deserialize(d)?;
    by_text.into_iter().map(|(k, v)| k.parse::<u32>().map(|k| (k, v)).map_err(serde::de::Error::custom)).collect()
}

/// A tile: its brush (its name, its type and the properties given, the
/// type's others its defaults; none: `name` and `kind` empty) and the
/// brush it's a variant of, if any, with the surroundings it's shown in.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TileValue {
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub properties: Map<String, Value>,
    /// The brush it's another look of ("": none).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub variant_of: String,
    /// Each neighbour it names ([`NEIGHBOURS`]): `"empty"` or `"filled"`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub when: BTreeMap<String, String>,
    /// Its look: `"subtiles"`, or "" (a single tile).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub look: String,
    /// The other brushes whose cells it joins.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins: Vec<String>,
}

impl TileValue {
    /// A brush of its own (not only a variant).
    pub fn is_brush(&self) -> bool {
        !self.kind.is_empty()
    }

    pub fn is_subtiles(&self) -> bool {
        self.is_brush() && self.look == "subtiles"
    }
}

/// A cell's neighbours as a variant names them, row by row from the top
/// left (the middle, the cell itself, left out): okami-asset's `Neighbour`.
pub const NEIGHBOURS: [&str; 8] = ["above_left", "above", "above_right", "left", "right", "below_left", "below", "below_right"];

/// A content brush type: its name, the grids it's for and its
/// properties' defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrushTypeInfo {
    pub name: String,
    #[serde(default)]
    pub grid: String,
    #[serde(default)]
    pub properties: Map<String, Value>,
    /// Its properties of collision layers (a set of the project's: a
    /// `mask` it leaves out is the matrix's).
    #[serde(default)]
    pub layer_fields: Vec<String>,
}

/// Tile `tile` of node `node` made `value` (`None`: blank, not a brush).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileEdit {
    pub node: String,
    pub tile: u32,
    pub value: Option<TileValue>,
}

/// The tiles of `node` (in generator `generator`) as `text` writes them.
pub fn tiles_in(text: &str, generator: &str, node: &str) -> BTreeMap<u32, TileValue> {
    let Ok(doc) = text.parse::<toml::Table>() else { return BTreeMap::new() };
    let tiles = doc
        .get("generators")
        .and_then(|g| g.get(generator))
        .and_then(|g| g.get("nodes"))
        .and_then(|n| n.get(node))
        .and_then(|n| n.get("tiles"))
        .and_then(|t| t.as_table());
    let Some(tiles) = tiles else { return BTreeMap::new() };
    tiles
        .iter()
        .filter_map(|(number, tile)| {
            let number = number.parse::<u32>().ok()?;
            let tile = tile.as_table()?;
            let text = |key: &str| tile.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
            let variant_of = text("variant_of");
            let surroundings = |k: &str| !variant_of.is_empty() && NEIGHBOURS.contains(&k);
            let mut properties = Map::new();
            let mut when = BTreeMap::new();
            let look = text("look");
            let look = if look == "single" { String::new() } else { look };
            let joins: Vec<String> =
                tile.get("joins").and_then(|j| j.as_array()).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect()).unwrap_or_default();
            for (key, value) in tile.iter().filter(|(k, _)| !matches!(k.as_str(), "name" | "type" | "variant_of" | "look" | "joins")) {
                if surroundings(key) {
                    if let Some(v) = value.as_str().filter(|v| *v != "any") {
                        when.insert(key.clone(), v.to_owned());
                    }
                } else {
                    properties.insert(key.clone(), serde_json::to_value(value).ok()?);
                }
            }
            Some((number, TileValue { name: text("name"), kind: text("type"), properties, variant_of, when, look, joins }))
        })
        .collect()
}

/// `text` with `edit` made: tile `edit.tile` of node `edit.node` (in
/// generator `generator`) an inline table in its `tiles` table (made if
/// there's none), or taken out; the tiles kept in number order.
pub fn with_tile(text: &str, generator: &str, edit: &TileEdit) -> Result<String, String> {
    let mut doc = text.parse::<toml_edit::DocumentMut>().map_err(|err| err.message().to_owned())?;
    let node = doc
        .get_mut("generators")
        .and_then(|g| g.get_mut(generator))
        .and_then(|g| g.get_mut("nodes"))
        .and_then(|n| n.get_mut(&edit.node))
        .and_then(|n| n.as_table_like_mut())
        .ok_or_else(|| format!("no node `{}` in `[generators.{generator}]`", edit.node))?;
    if node.get("tiles").is_none() {
        if edit.value.is_none() {
            return Ok(doc.to_string());
        }
        let mut tiles = toml_edit::Table::new();
        tiles.set_implicit(false);
        node.insert("tiles", toml_edit::Item::Table(tiles));
    }
    let tiles = node
        .get_mut("tiles")
        .and_then(|t| t.as_table_like_mut())
        .ok_or_else(|| format!("node `{}`'s `tiles` isn't a table", edit.node))?;
    let key = edit.tile.to_string();
    match &edit.value {
        None => {
            tiles.remove(&key);
        }
        Some(tile) => {
            let mut fields = toml_edit::InlineTable::new();
            if tile.is_brush() {
                fields.insert("name", tile.name.as_str().into());
                fields.insert("type", tile.kind.as_str().into());
                if !tile.look.is_empty() {
                    fields.insert("look", tile.look.as_str().into());
                }
                if !tile.joins.is_empty() {
                    fields.insert("joins", tile.joins.iter().map(String::as_str).collect::<toml_edit::Array>().into());
                }
            }
            if !tile.variant_of.is_empty() {
                fields.insert("variant_of", tile.variant_of.as_str().into());
                for n in NEIGHBOURS {
                    if let Some(v) = tile.when.get(n) {
                        fields.insert(n, v.as_str().into());
                    }
                }
            }
            for (k, v) in &tile.properties {
                fields.insert(k, toml_value(v).ok_or_else(|| format!("`{k}` can't be written as TOML"))?);
            }
            tiles.insert(&key, toml_edit::value(fields));
        }
    }
    let number = |k: &toml_edit::Key| k.get().parse::<u32>().unwrap_or(u32::MAX);
    match node.get_mut("tiles") {
        Some(toml_edit::Item::Table(t)) => t.sort_values_by(|a, _, b, _| number(a).cmp(&number(b))),
        Some(toml_edit::Item::Value(toml_edit::Value::InlineTable(t))) => t.sort_values_by(|a, _, b, _| number(a).cmp(&number(b))),
        _ => {}
    }
    Ok(doc.to_string())
}

/// A JSON value as TOML (none for `null`).
fn toml_value(value: &Value) -> Option<toml_edit::Value> {
    Some(match value {
        Value::Bool(b) => (*b).into(),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64()?.into(),
        },
        Value::String(s) => s.as_str().into(),
        Value::Array(items) => {
            let array: toml_edit::Array = items.iter().map(toml_value).collect::<Option<_>>()?;
            array.into()
        }
        Value::Object(map) => {
            let mut table = toml_edit::InlineTable::new();
            for (k, v) in map {
                table.insert(k, toml_value(v)?);
            }
            table.into()
        }
        Value::Null => return None,
    })
}

/// The Properties view's tile grid and the clicked tile's form.
pub struct TilesetForm {
    model: TilesetModel,
    selected: Option<u32>,
    /// The model's `select` last obeyed: the same again isn't (the user
    /// may have clicked another tile since).
    obeyed: Option<u32>,
    /// The selected tile's name and its string properties, as being typed.
    name: String,
    typed: BTreeMap<String, String>,
    error: Option<String>,
    edits: Vec<TileEdit>,
}

impl TilesetForm {
    pub fn new(model: TilesetModel) -> Self {
        let select = model.select;
        let mut form = Self {
            model,
            selected: None,
            obeyed: select,
            name: String::new(),
            typed: BTreeMap::new(),
            error: None,
            edits: Vec::new(),
        };
        form.select(select);
        form
    }

    /// The node again (its text changed): the same node keeps its tile
    /// selected and what's typed.
    pub fn set_model(&mut self, model: TilesetModel) {
        let same = model.node == self.model.node;
        let asked = model.select.filter(|t| model.select != self.obeyed && *t < model.columns.max(1) * model.rows.max(1));
        self.obeyed = model.select;
        self.model = model;
        if let Some(tile) = asked {
            self.select(Some(tile));
        } else if !same {
            self.select(None);
        } else if let Some(n) = self.selected {
            let name = self.model.tiles.get(&n).map(|t| t.name.clone()).unwrap_or_default();
            if self.name.is_empty() || self.model.tiles.contains_key(&n) {
                self.name = name;
            }
        }
    }

    pub fn take_edits(&mut self) -> Vec<TileEdit> {
        std::mem::take(&mut self.edits)
    }

    /// The picture to ask for, if any.
    pub fn texture(&self) -> Option<&str> {
        self.model.texture.as_deref()
    }

    fn select(&mut self, tile: Option<u32>) {
        self.selected = tile;
        self.name = tile.and_then(|n| self.model.tiles.get(&n)).map(|t| t.name.clone()).unwrap_or_default();
        self.typed.clear();
        self.error = None;
    }

    fn count(&self) -> u32 {
        self.model.columns.max(1) * self.model.rows.max(1)
    }

    /// The other five tiles of the 2 × 3 block a subtile brush at `anchor`
    /// takes, if it fits in the sheet.
    fn block(&self, anchor: u32) -> Option<[u32; 5]> {
        let c = self.model.columns.max(1);
        (anchor % c + 1 < c && anchor / c + 2 < self.model.rows.max(1))
            .then(|| [anchor + 1, anchor + c, anchor + c + 1, anchor + 2 * c, anchor + 2 * c + 1])
    }

    /// The subtile brush whose block tile `n` is part of (not its anchor).
    fn claimed_by(&self, n: u32) -> Option<u32> {
        self.model.tiles.iter().filter(|(_, t)| t.is_subtiles()).map(|(k, _)| *k).find(|&a| self.block(a).is_some_and(|b| b.contains(&n)))
    }

    /// The type names offered: the game's, then any the file uses that it
    /// doesn't have.
    fn type_names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            self.model.types.iter().filter(|t| t.grid.is_empty() || t.grid == "pixels").map(|t| t.name.clone()).collect();
        for tile in self.model.tiles.values().filter(|t| t.is_brush()) {
            if !names.contains(&tile.kind) {
                names.push(tile.kind.clone());
            }
        }
        names
    }

    fn defaults(&self, kind: &str) -> Option<&Map<String, Value>> {
        self.model.types.iter().find(|t| t.name == kind).map(|t| &t.properties)
    }

    fn layer_fields(&self, kind: &str) -> Vec<String> {
        self.model.types.iter().find(|t| t.name == kind).map_or_else(Vec::new, |t| t.layer_fields.clone())
    }

    fn edit(&mut self, tile: u32, value: Option<TileValue>) {
        self.edits.push(TileEdit { node: self.model.node.clone(), tile, value: value.clone() });
        // Shown at once; the file's text confirms it.
        match value {
            Some(value) => self.model.tiles.insert(tile, value),
            None => self.model.tiles.remove(&tile),
        };
    }

    /// A name for tile `n` no other tile has.
    fn fresh_name(&self, n: u32) -> String {
        let taken = |name: &str| self.model.tiles.iter().any(|(k, t)| *k != n && t.is_brush() && t.name == name);
        let base = format!("tile{n}");
        let mut name = base.clone();
        let mut i = 2;
        while taken(&name) {
            name = format!("{base}_{i}");
            i += 1;
        }
        name
    }

    pub fn ui(&mut self, ui: &mut Ui, previews: &Previews) {
        ui.heading(format!("Tileset {}", self.model.node));
        ui.weak(format!(
            "{} × {} tiles, {} of them brushes. Click a tile to make it a brush, or another look of one.",
            self.model.columns,
            self.model.rows,
            self.model.tiles.values().filter(|t| t.is_brush()).count()
        ));
        ui.add_space(4.0);
        self.grid(ui, previews);
        ui.add_space(6.0);
        if let Some(note) = &self.model.types_note {
            ui.weak(note);
        }
        match self.selected {
            Some(n) if n < self.count() => self.tile_form(ui, n),
            _ => {
                ui.weak("No tile selected.");
            }
        }
    }

    /// The picture with the grid over it; a click selects a tile.
    fn grid(&mut self, ui: &mut Ui, previews: &Previews) {
        let (columns, rows) = (self.model.columns.max(1), self.model.rows.max(1));
        let picture = self.model.texture.as_deref().and_then(|p| previews.get(p));
        let aspect = match picture {
            Some(Preview::Image { size, .. }) if size[1] > 0 => size[0] as f32 / size[1] as f32,
            _ => columns as f32 / rows as f32,
        };
        let width = ui.available_width().min(420.0);
        let size = vec2(width, (width / aspect).min(420.0));
        let size = vec2(size.y * aspect, size.y);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let painter = ui.painter_at(rect);
        match picture {
            Some(Preview::Image { texture, .. }) => {
                painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);
                painter.image(texture.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            }
            Some(Preview::Failed(err)) => {
                painter.rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
                response.clone().on_hover_text(format!("No picture: {err}"));
            }
            _ => {
                painter.rect_filled(rect, 0.0, ui.visuals().faint_bg_color);
            }
        }
        let cell = vec2(rect.width() / columns as f32, rect.height() / rows as f32);
        let cell_rect = |n: u32| {
            let at = rect.min + vec2((n % columns) as f32 * cell.x, (n / columns) as f32 * cell.y);
            Rect::from_min_size(at, cell)
        };
        let line = Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color.gamma_multiply(0.8));
        for c in 1..columns {
            let x = rect.min.x + c as f32 * cell.x;
            painter.line_segment([Pos2::new(x, rect.min.y), Pos2::new(x, rect.max.y)], line);
        }
        for r in 1..rows {
            let y = rect.min.y + r as f32 * cell.y;
            painter.line_segment([Pos2::new(rect.min.x, y), Pos2::new(rect.max.x, y)], line);
        }
        let accent = ui.visuals().selection.stroke.color;
        // Blank tiles dimmed: the brushes stand out (a subtile block's are
        // its brush's).
        for n in 0..columns * rows {
            if !self.model.tiles.contains_key(&n) && self.claimed_by(n).is_none() {
                painter.rect_filled(cell_rect(n).shrink(0.5), 0.0, Color32::from_black_alpha(110));
            }
        }
        // Each subtile brush's block, outlined.
        for (&anchor, _) in self.model.tiles.iter().filter(|(_, t)| t.is_subtiles()) {
            if self.block(anchor).is_some() {
                let block = cell_rect(anchor).union(cell_rect(anchor + 2 * columns + 1));
                painter.rect_stroke(block.shrink(1.5), 3.0, Stroke::new(1.5, accent.gamma_multiply(0.8)), StrokeKind::Inside);
            }
        }
        let hovered = response.hover_pos().filter(|p| rect.contains(*p)).map(|p| {
            let at = p - rect.min;
            let (c, r) = (((at.x / cell.x) as u32).min(columns - 1), ((at.y / cell.y) as u32).min(rows - 1));
            r * columns + c
        });
        if let Some(n) = hovered {
            painter.rect_stroke(cell_rect(n).shrink(1.0), 2.0, Stroke::new(1.0, accent.gamma_multiply(0.6)), StrokeKind::Inside);
            let claimed = self.claimed_by(n).and_then(|a| self.model.tiles.get(&a)).map(|t| t.name.clone());
            let tip = match self.model.tiles.get(&n) {
                _ if claimed.is_some() => format!("{n}: part of {}'s subtiles", claimed.unwrap_or_default()),
                Some(tile) if tile.is_subtiles() => format!("{n}: {} ({}), in subtiles", tile.name, tile.kind),
                Some(tile) if tile.is_brush() && !tile.variant_of.is_empty() => {
                    format!("{n}: {} ({}), a variant of {}", tile.name, tile.kind, tile.variant_of)
                }
                Some(tile) if tile.is_brush() => format!("{n}: {} ({})", tile.name, tile.kind),
                Some(tile) => format!("{n}: a variant of {}", tile.variant_of),
                None => format!("{n}: blank"),
            };
            response.clone().on_hover_text_at_pointer(tip);
        }
        if let Some(n) = self.selected.filter(|n| *n < columns * rows) {
            painter.rect_stroke(cell_rect(n).shrink(1.0), 2.0, Stroke::new(2.0, accent), StrokeKind::Inside);
        }
        if response.clicked()
            && let Some(n) = hovered
        {
            // A subtile block's tile selects its brush.
            self.select(Some(self.claimed_by(n).unwrap_or(n)));
        }
    }

    fn tile_form(&mut self, ui: &mut Ui, n: u32) {
        let tile = self.model.tiles.get(&n).cloned();
        ui.separator();
        ui.strong(format!("Tile {n}"));
        let types = self.type_names();
        let mut looked: Option<String> = None;
        let current = tile.as_ref().filter(|t| t.is_brush()).map(|t| t.kind.clone());
        let mut chosen = current.clone();
        egui::Grid::new(("tile", n)).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Type");
            egui::ComboBox::from_id_salt(("tile type", n))
                .selected_text(current.as_deref().unwrap_or("none: not a brush"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut chosen, None, "none: not a brush");
                    for kind in &types {
                        ui.selectable_value(&mut chosen, Some(kind.clone()), kind);
                    }
                });
            ui.end_row();
            if let Some(tile) = tile.as_ref().filter(|t| t.is_brush()) {
                ui.label("Name");
                let field = ui.text_edit_singleline(&mut self.name);
                if field.lost_focus() {
                    let name = self.name.trim().to_owned();
                    let taken = self.model.tiles.iter().any(|(k, t)| *k != n && t.is_brush() && t.name == name);
                    if name.is_empty() {
                        self.error = Some("a brush needs a name".into());
                    } else if taken {
                        self.error = Some(format!("another tile is already `{name}`"));
                    } else if name != tile.name {
                        self.error = None;
                        let mut value = tile.clone();
                        value.name = name;
                        self.edit(n, Some(value));
                    }
                }
                ui.end_row();
                ui.label("Look").on_hover_text(
                    "A single tile (and its variants), or subtiles: a 2 × 3 block from this tile, \
                     its icon, its inner corners, and a 2 × 2 island below",
                );
                let mut look = tile.look.clone();
                egui::ComboBox::from_id_salt(("tile look", n))
                    .selected_text(if look == "subtiles" { "subtiles (2 × 3)" } else { "single tile" })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut look, String::new(), "single tile");
                        ui.selectable_value(&mut look, "subtiles".to_owned(), "subtiles (2 × 3)");
                    });
                ui.end_row();
                if look != tile.look {
                    looked = Some(look);
                }
            }
        });
        if let Some(look) = looked
            && let Some(tile) = &tile
        {
            if look == "subtiles" {
                let taken = self.block(n).map(|b| b.into_iter().find(|t| self.model.tiles.contains_key(t)));
                match taken {
                    None => self.error = Some("its 2 × 3 block runs past the sheet's edge".into()),
                    Some(Some(t)) => self.error = Some(format!("its 2 × 3 block needs tile {t}, which is taken")),
                    Some(None) if self.model.tiles.values().any(|t| t.variant_of == tile.name) => {
                        self.error = Some("it has variants: subtiles have none".into());
                    }
                    Some(None) => {
                        self.error = None;
                        self.edit(n, Some(TileValue { look, ..tile.clone() }));
                        return;
                    }
                }
            } else {
                self.error = None;
                self.edit(n, Some(TileValue { look, ..tile.clone() }));
                return;
            }
        }
        if chosen != current {
            let kept = tile.clone().unwrap_or_default();
            match chosen {
                // Not a brush: still a variant, or blank.
                None if !kept.variant_of.is_empty() => {
                    self.edit(n, Some(TileValue { name: String::new(), kind: String::new(), properties: Map::new(), ..kept }))
                }
                None => self.edit(n, None),
                Some(kind) => {
                    let defaults = self.defaults(&kind).cloned().unwrap_or_default();
                    let (name, mut properties) = match tile.as_ref().filter(|t| t.is_brush()) {
                        Some(t) => (t.name.clone(), t.properties.clone()),
                        None => (self.fresh_name(n), Map::new()),
                    };
                    // Only what the new type has (it refuses the rest).
                    if !defaults.is_empty() || self.defaults(&kind).is_some() {
                        properties.retain(|k, _| defaults.contains_key(k));
                    }
                    self.name = name.clone();
                    self.edit(n, Some(TileValue { name, kind, properties, ..kept }));
                }
            }
            return;
        }
        if self.joins_ui(ui, n, tile.as_ref()) || self.variant_ui(ui, n, tile.as_ref()) {
            return;
        }
        if let Some(err) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
        }
        let Some(tile) = tile.filter(|t| t.is_brush()) else { return };
        let defaults = self.defaults(&tile.kind).cloned();
        if defaults.is_none() && !self.model.types.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, format!("The game has no brush type `{}`.", tile.kind));
        }
        // The type's properties, then any it doesn't have that the tile gives.
        let mut keys: Vec<String> = defaults.iter().flat_map(|d| d.keys().cloned()).collect();
        let layer_fields = self.layer_fields(&tile.kind);
        keys.extend(layer_fields.iter().filter(|k| !keys.contains(k)).cloned().collect::<Vec<_>>());
        keys.extend(tile.properties.keys().filter(|k| !keys.contains(k)).cloned().collect::<Vec<_>>());
        if keys.is_empty() {
            ui.weak("Its type has no properties.");
            return;
        }
        ui.add_space(4.0);
        ui.strong("Properties");
        let mut changed: Option<(String, Option<Value>)> = None;
        egui::Grid::new(("tile properties", n)).num_columns(3).spacing([8.0, 4.0]).show(ui, |ui| {
            for key in &keys {
                let own = tile.properties.get(key);
                let default = defaults.as_ref().and_then(|d| d.get(key));
                // Collision layers: the project's, as checkboxes (a mask
                // left out is its layers' row of the matrix).
                if layer_fields.contains(key) {
                    ui.label(key);
                    let options = &self.model.collision_layers;
                    let matrix = (key == "mask").then(|| options.row(tile.properties.get("layers").or_else(|| defaults.as_ref().and_then(|d| d.get("layers")))));
                    let value = own.or(default).filter(|v| !v.is_null());
                    ui.push_id(("layers", key), |ui| {
                        if let Some(value) = crate::layers::layers_field(ui, value, options, matrix.as_deref()) {
                            changed = Some((key.clone(), (!value.is_null()).then_some(value)));
                        }
                    });
                    if own.is_none() {
                        ui.weak("default");
                    } else if key != "mask" && ui.small_button("↺").on_hover_text("Back to the type's default").clicked() {
                        changed = Some((key.clone(), None));
                    } else {
                        ui.label("");
                    }
                    ui.end_row();
                    continue;
                }
                let Some(shown) = own.or(default).cloned() else { continue };
                ui.label(key);
                if let Some(value) = self.value_ui(ui, n, key, &shown) {
                    changed = Some((key.clone(), Some(value)));
                }
                if own.is_some() && default.is_some() {
                    if ui.small_button("↺").on_hover_text("Back to the type's default").clicked() {
                        changed = Some((key.clone(), None));
                    }
                } else if own.is_none() {
                    ui.weak("default");
                } else {
                    ui.weak("not the type's").on_hover_text("Its type has no such property: the brush won't make anything");
                }
                ui.end_row();
            }
        });
        if let Some((key, value)) = changed {
            let mut tile = tile.clone();
            let default = defaults.as_ref().and_then(|d| d.get(&key));
            match value {
                Some(v) if Some(&v) != default => {
                    tile.properties.insert(key, v);
                }
                _ => {
                    tile.properties.remove(&key);
                }
            }
            self.edit(n, Some(tile));
        }
    }

    /// The brushes a tile may be a variant of: the set's single-tile
    /// brushes (and whatever one already names), not itself.
    fn variant_targets(&self, n: u32) -> Vec<String> {
        let mut names: Vec<String> = self
            .model
            .tiles
            .iter()
            .filter(|(k, t)| **k != n && t.is_brush() && !t.is_subtiles())
            .map(|(_, t)| t.name.clone())
            .collect();
        if let Some(of) = self.model.tiles.get(&n).map(|t| &t.variant_of).filter(|v| !v.is_empty())
            && !names.contains(of)
        {
            names.push(of.clone());
        }
        names
    }

    /// Tile `n` as another look of a brush: which, and the 3 × 3 of
    /// neighbours it's shown in (each clicked through any, empty, filled).
    /// `true` if it made an edit.
    fn variant_ui(&mut self, ui: &mut Ui, n: u32, tile: Option<&TileValue>) -> bool {
        let targets = self.variant_targets(n);
        let current = tile.map(|t| t.variant_of.clone()).unwrap_or_default();
        if targets.is_empty() && current.is_empty() {
            return false;
        }
        let mut chosen = current.clone();
        ui.add_space(4.0);
        egui::Grid::new(("tile variant", n)).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Variant of").on_hover_text("Another look of a brush, shown when its surroundings hold");
            egui::ComboBox::from_id_salt(("variant of", n)).selected_text(if current.is_empty() { "none" } else { &current }).show_ui(
                ui,
                |ui| {
                    ui.selectable_value(&mut chosen, String::new(), "none");
                    for name in &targets {
                        ui.selectable_value(&mut chosen, name.clone(), name);
                    }
                },
            );
            ui.end_row();
        });
        if chosen != current {
            let mut value = tile.cloned().unwrap_or_default();
            value.variant_of = chosen;
            if value.variant_of.is_empty() {
                value.when.clear();
            }
            let blank = !value.is_brush() && value.variant_of.is_empty();
            self.edit(n, (!blank).then_some(value));
            return true;
        }
        let Some(tile) = tile.filter(|t| !t.variant_of.is_empty()) else { return false };
        ui.weak(format!("Shown where the neighbours are as marked (· either, ○ empty, ■ {} or what it joins):", tile.variant_of));
        let mut clicked: Option<&str> = None;
        egui::Grid::new(("surroundings", n)).spacing([2.0, 2.0]).show(ui, |ui| {
            let size = vec2(26.0, 26.0);
            for row in 0..3 {
                for column in 0..3 {
                    if (row, column) == (1, 1) {
                        ui.add_sized(size, egui::Label::new(egui::RichText::new("◆").weak()));
                        continue;
                    }
                    let at = row * 3 + column;
                    let name = NEIGHBOURS[if at > 4 { at - 1 } else { at }];
                    let (glyph, tip) = match tile.when.get(name).map(String::as_str) {
                        Some("empty") => ("○", "empty"),
                        Some("filled") => ("■", "filled"),
                        _ => ("·", "either"),
                    };
                    let button = ui.add_sized(size, egui::Button::new(glyph));
                    if button.on_hover_text(format!("{}: {tip}", name.replace('_', " "))).clicked() {
                        clicked = Some(name);
                    }
                }
                ui.end_row();
            }
        });
        let Some(name) = clicked else { return false };
        let mut value = tile.clone();
        match value.when.get(name).map(String::as_str) {
            None => value.when.insert(name.to_owned(), "empty".into()),
            Some("empty") => value.when.insert(name.to_owned(), "filled".into()),
            _ => value.when.remove(name),
        };
        self.edit(n, Some(value));
        true
    }

    /// What brush `n` joins besides itself: a box per other brush, for a
    /// brush whose look depends on its neighbours (subtiles, variants).
    /// `true` if it made an edit.
    fn joins_ui(&mut self, ui: &mut Ui, n: u32, tile: Option<&TileValue>) -> bool {
        let Some(tile) = tile.filter(|t| t.is_brush()) else { return false };
        let varied = self.model.tiles.values().any(|t| t.variant_of == tile.name);
        if !tile.is_subtiles() && !varied {
            return false;
        }
        let others: Vec<String> =
            self.model.tiles.iter().filter(|(k, t)| **k != n && t.is_brush()).map(|(_, t)| t.name.clone()).collect();
        if others.is_empty() {
            return false;
        }
        ui.add_space(4.0);
        ui.label("Joins").on_hover_text("Cells of these count as its own when it looks at its neighbours");
        let mut joins = tile.joins.clone();
        ui.horizontal_wrapped(|ui| {
            for name in &others {
                let mut on = joins.contains(name);
                if ui.checkbox(&mut on, name).changed() {
                    if on {
                        joins.push(name.clone());
                    } else {
                        joins.retain(|j| j != name);
                    }
                }
            }
        });
        if joins == tile.joins {
            return false;
        }
        self.edit(n, Some(TileValue { joins, ..tile.clone() }));
        true
    }

    /// One property's editor: its new value when a change is made.
    fn value_ui(&mut self, ui: &mut Ui, n: u32, key: &str, value: &Value) -> Option<Value> {
        let settled = |r: &egui::Response| r.drag_stopped() || r.lost_focus() || (r.changed() && !r.dragged() && !r.has_focus());
        match value {
            Value::Bool(b) => {
                let mut b = *b;
                ui.checkbox(&mut b, "").changed().then_some(Value::Bool(b))
            }
            Value::Number(num) if num.is_i64() || num.is_u64() => {
                let mut i = num.as_i64().unwrap_or(i64::MAX);
                let id = ui.make_persistent_id(("int", n, key));
                let mut shown: i64 = ui.data(|d| d.get_temp(id)).unwrap_or(i);
                let r = ui.add(egui::DragValue::new(&mut shown));
                ui.data_mut(|d| d.insert_temp(id, shown));
                if settled(&r) && shown != i {
                    i = shown;
                    ui.data_mut(|d| d.remove::<i64>(id));
                    return Some(Value::from(i));
                }
                if !r.dragged() && !r.has_focus() {
                    ui.data_mut(|d| d.remove::<i64>(id));
                }
                None
            }
            Value::Number(num) => {
                let f = num.as_f64().unwrap_or(0.0);
                let id = ui.make_persistent_id(("float", n, key));
                let mut shown: f64 = ui.data(|d| d.get_temp(id)).unwrap_or(f);
                let r = ui.add(egui::DragValue::new(&mut shown).speed(0.01));
                ui.data_mut(|d| d.insert_temp(id, shown));
                if settled(&r) && shown != f {
                    ui.data_mut(|d| d.remove::<f64>(id));
                    return Some(Value::from(shown));
                }
                if !r.dragged() && !r.has_focus() {
                    ui.data_mut(|d| d.remove::<f64>(id));
                }
                None
            }
            Value::String(s) => {
                let typed = self.typed.entry(key.to_owned()).or_insert_with(|| s.clone());
                let r = ui.text_edit_singleline(typed);
                if !r.has_focus() && !r.lost_focus() {
                    *typed = s.clone();
                }
                (r.lost_focus() && *typed != *s).then(|| Value::String(typed.clone()))
            }
            Value::Array(items) if is_colour(key, items) => {
                let c: Vec<f32> = items.iter().map(|v| v.as_f64().unwrap_or(1.0) as f32).collect();
                let mut rgba = egui::Rgba::from_rgba_unmultiplied(c[0], c[1], c[2], c.get(3).copied().unwrap_or(1.0));
                let r = egui::widgets::color_picker::color_edit_button_rgba(ui, &mut rgba, egui::color_picker::Alpha::OnlyBlend);
                let now = [rgba.r(), rgba.g(), rgba.b(), rgba.a()];
                (r.changed() && now[..c.len()] != c[..]).then(|| {
                    Value::Array(now[..c.len()].iter().map(|x| Value::from((f64::from(*x) * 1000.0).round() / 1000.0)).collect())
                })
            }
            other => {
                ui.weak(other.to_string()).on_hover_text("Edit it in the file's text");
                None
            }
        }
    }
}

/// A colour: a `color`/`colour` of three or four numbers.
fn is_colour(key: &str, items: &[Value]) -> bool {
    let named = key.contains("color") || key.contains("colour");
    named && (items.len() == 3 || items.len() == 4) && items.iter().all(Value::is_number)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r##"[generators.tiles.parameters]
image = { type = "texture", default = "icons/platformer.png" }

[generators.tiles.nodes.sheet]
op = "tileset"
texture = "image"
columns = 4
rows = 2

[generators.tiles.nodes.sheet.tiles]
0 = { name = "ground", type = "collider" }
3 = { name = "coin", type = "pickup", value = 1 }   # worth one

[generators.tiles.nodes.set]
op = "brush_set"
tiles = "sheet"

[generators.tiles.outputs]
brushes = "set"
"##;

    #[test]
    fn a_tile_asked_for_is_selected_once() {
        let model = |select| TilesetModel {
            node: "sheet".into(),
            texture: None,
            columns: 4,
            rows: 2,
            tiles: tiles_in(FILE, "tiles", "sheet"),
            types: Vec::new(),
            types_note: None,
            select,
            collision_layers: Default::default(),
        };
        let mut form = TilesetForm::new(model(None));
        assert_eq!(form.selected, None);
        form.set_model(model(Some(3)));
        assert_eq!((form.selected, form.name.as_str()), (Some(3), "coin"));
        // Another tile clicked; the same model again doesn't take it back.
        form.select(Some(0));
        form.set_model(model(Some(3)));
        assert_eq!(form.selected, Some(0));
        // Past the sheet: ignored.
        form.set_model(model(Some(99)));
        assert_eq!(form.selected, Some(0));
        // A form made with it selects it at once.
        assert_eq!(TilesetForm::new(model(Some(3))).selected, Some(3));
    }

        #[test]
    fn reads_the_tiles_as_written() {
        let tiles = tiles_in(FILE, "tiles", "sheet");
        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[&3].name, "coin");
        assert_eq!(tiles[&3].kind, "pickup");
        assert_eq!(tiles[&3].properties["value"], Value::from(1));
        assert!(tiles[&0].properties.is_empty());
    }

    #[test]
    fn a_tile_is_written_in_number_order_and_the_rest_kept() {
        let edit = TileEdit {
            node: "sheet".into(),
            tile: 1,
            value: Some(TileValue { name: "dirt".into(), kind: "collider".into(), properties: Map::new(), ..TileValue::default() }),
        };
        let after = with_tile(FILE, "tiles", &edit).unwrap();
        let zero = after.find("0 = ").unwrap();
        let one = after.find("1 = { name = \"dirt\", type = \"collider\" }").expect(&after);
        let three = after.find("3 = ").unwrap();
        assert!(zero < one && one < three, "{after}");
        assert!(after.contains("# worth one"), "comments kept: {after}");
        // Blank again: taken out.
        let blank = with_tile(&after, "tiles", &TileEdit { node: "sheet".into(), tile: 1, value: None }).unwrap();
        assert_eq!(blank, FILE);
    }

    #[test]
    fn a_property_is_written_beside_name_and_type() {
        let mut properties = Map::new();
        properties.insert("value".into(), Value::from(5));
        properties.insert("color".into(), serde_json::json!([1.0, 0.5, 0.0, 1.0]));
        let edit = TileEdit {
            node: "sheet".into(),
            tile: 3,
            value: Some(TileValue { name: "coin".into(), kind: "pickup".into(), properties, ..TileValue::default() }),
        };
        let after = with_tile(FILE, "tiles", &edit).unwrap();
        let tiles = tiles_in(&after, "tiles", "sheet");
        assert_eq!(tiles[&3].properties["value"], Value::from(5));
        assert_eq!(tiles[&3].properties["color"], serde_json::json!([1.0, 0.5, 0.0, 1.0]));
    }

    #[test]
    fn a_node_without_tiles_gets_its_table() {
        let file = FILE.replace(
            "[generators.tiles.nodes.sheet.tiles]\n0 = { name = \"ground\", type = \"collider\" }\n3 = { name = \"coin\", type = \"pickup\", value = 1 }   # worth one\n",
            "",
        );
        let edit = TileEdit {
            node: "sheet".into(),
            tile: 2,
            value: Some(TileValue { name: "brick".into(), kind: "collider".into(), properties: Map::new(), ..TileValue::default() }),
        };
        let after = with_tile(&file, "tiles", &edit).unwrap();
        assert_eq!(tiles_in(&after, "tiles", "sheet")[&2].name, "brick");
        assert!(after.contains("[generators.tiles.nodes.sheet.tiles]"), "{after}");
    }

    #[test]
    fn choosing_a_type_for_a_blank_tile_makes_a_named_brush() {
        let model = TilesetModel {
            node: "sheet".into(),
            texture: None,
            columns: 4,
            rows: 2,
            tiles: tiles_in(FILE, "tiles", "sheet"),
            types: vec![BrushTypeInfo { name: "collider".into(), grid: "pixels".into(), properties: Map::new(), layer_fields: Vec::new() }],
            types_note: None,
            select: None,
            collision_layers: Default::default(),
        };
        let mut form = TilesetForm::new(model);
        form.select(Some(5));
        assert_eq!(form.fresh_name(5), "tile5");
        form.edit(5, Some(TileValue { name: form.fresh_name(5), kind: "collider".into(), ..TileValue::default() }));
        let edits = form.take_edits();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].tile, 5);
        assert_eq!(form.type_names(), ["collider", "pickup"], "the game's, then the file's others");
    }

    #[test]
    fn a_variant_is_read_and_written_with_its_surroundings() {
        let file = FILE.replace(
            "3 = {",
            "1 = { name = \"dirt\", type = \"collider\", variant_of = \"ground\", above = \"filled\" }\n8 = { variant_of = \"ground\", above = \"empty\", left = \"any\" }\n3 = {",
        );
        let tiles = tiles_in(&file, "tiles", "sheet");
        assert_eq!(tiles[&1].variant_of, "ground");
        assert_eq!(tiles[&1].when.get("above").map(String::as_str), Some("filled"));
        assert!(tiles[&1].properties.is_empty(), "surroundings aren't properties");
        assert!(!tiles[&8].is_brush());
        assert_eq!(tiles[&8].when.len(), 1, "`any` is left out");
        let mut corner = tiles[&8].clone();
        corner.when.insert("left".into(), "empty".into());
        let after = with_tile(&file, "tiles", &TileEdit { node: "sheet".into(), tile: 8, value: Some(corner) }).unwrap();
        assert!(after.contains("8 = { variant_of = \"ground\", above = \"empty\", left = \"empty\" }"), "{after}");
        let mut model_tiles = tiles_in(&after, "tiles", "sheet");
        model_tiles.get_mut(&0).unwrap().kind = "sprite".into();
        let model = TilesetModel {
            node: "sheet".into(),
            texture: None,
            columns: 4,
            rows: 4,
            tiles: model_tiles,
            types: Vec::new(),
            types_note: None,
            select: None,
            collision_layers: Default::default(),
        };
        let form = TilesetForm::new(model);
        assert_eq!(form.variant_targets(8), ["ground", "dirt", "coin"], "the set's single-tile brushes");
        assert_eq!(form.variant_targets(0), ["dirt", "coin"], "not itself");
        assert_eq!(form.type_names(), ["sprite", "collider", "pickup"], "a variant only has no type");
    }

    #[test]
    fn a_subtile_brush_is_written_with_its_look_and_joins_and_claims_its_block() {
        let file = FILE.replace("rows = 2", "rows = 3").replace(
            "0 = { name = \"ground\", type = \"collider\" }",
            "0 = { name = \"ground\", type = \"collider\", look = \"subtiles\", joins = [\"coin\"] }",
        );
        let tiles = tiles_in(&file, "tiles", "sheet");
        assert!(tiles[&0].is_subtiles());
        assert_eq!(tiles[&0].joins, ["coin"]);
        assert!(tiles[&0].properties.is_empty(), "look and joins aren't properties");
        let mut single = tiles[&0].clone();
        single.look.clear();
        single.joins.push("dirt".into());
        let after = with_tile(&file, "tiles", &TileEdit { node: "sheet".into(), tile: 0, value: Some(single) }).unwrap();
        assert!(after.contains("0 = { name = \"ground\", type = \"collider\", joins = [\"coin\", \"dirt\"] }"), "{after}");
        let model = TilesetModel { node: "sheet".into(), texture: None, columns: 4, rows: 3, tiles, types: Vec::new(), types_note: None, select: None, collision_layers: Default::default() };
        let form = TilesetForm::new(model);
        assert_eq!(form.block(0), Some([1, 4, 5, 8, 9]));
        assert_eq!(form.block(3), None, "past the right edge");
        assert_eq!(form.block(4), None, "past the bottom");
        assert_eq!(form.claimed_by(5), Some(0));
        assert_eq!(form.claimed_by(0), None, "its anchor is the brush's own");
        assert_eq!(form.claimed_by(3), None);
        assert_eq!(form.variant_targets(3), Vec::<String>::new(), "no variants of a subtile brush");
    }
}
