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
}

/// Tiles by number, their keys strings (as JSON writes them): read as
/// strings first, as serde can't read number keys in a tagged message.
fn numbered<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<u32, TileValue>, D::Error> {
    let by_text = BTreeMap::<String, TileValue>::deserialize(d)?;
    by_text.into_iter().map(|(k, v)| k.parse::<u32>().map(|k| (k, v)).map_err(serde::de::Error::custom)).collect()
}

/// A tile's brush: its name, its type and the properties given (the
/// type's others are its defaults).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TileValue {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub properties: Map<String, Value>,
}

/// A content brush type: its name, the grids it's for and its
/// properties' defaults.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrushTypeInfo {
    pub name: String,
    #[serde(default)]
    pub grid: String,
    #[serde(default)]
    pub properties: Map<String, Value>,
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
            let mut properties = Map::new();
            for (key, value) in tile.iter().filter(|(k, _)| *k != "name" && *k != "type") {
                properties.insert(key.clone(), serde_json::to_value(value).ok()?);
            }
            let text = |key: &str| tile.get(key).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
            Some((number, TileValue { name: text("name"), kind: text("type"), properties }))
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
            fields.insert("name", tile.name.as_str().into());
            fields.insert("type", tile.kind.as_str().into());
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
    /// The selected tile's name and its string properties, as being typed.
    name: String,
    typed: BTreeMap<String, String>,
    error: Option<String>,
    edits: Vec<TileEdit>,
}

impl TilesetForm {
    pub fn new(model: TilesetModel) -> Self {
        let mut form =
            Self { model, selected: None, name: String::new(), typed: BTreeMap::new(), error: None, edits: Vec::new() };
        form.select(None);
        form
    }

    /// The node again (its text changed): the same node keeps its tile
    /// selected and what's typed.
    pub fn set_model(&mut self, model: TilesetModel) {
        let same = model.node == self.model.node;
        self.model = model;
        if !same {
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

    /// The type names offered: the game's, then any the file uses that it
    /// doesn't have.
    fn type_names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            self.model.types.iter().filter(|t| t.grid.is_empty() || t.grid == "pixels").map(|t| t.name.clone()).collect();
        for tile in self.model.tiles.values() {
            if !names.contains(&tile.kind) {
                names.push(tile.kind.clone());
            }
        }
        names
    }

    fn defaults(&self, kind: &str) -> Option<&Map<String, Value>> {
        self.model.types.iter().find(|t| t.name == kind).map(|t| &t.properties)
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
        let taken = |name: &str| self.model.tiles.iter().any(|(k, t)| *k != n && t.name == name);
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
            "{} × {} tiles, {} of them brushes. Click a tile to make it a brush.",
            self.model.columns,
            self.model.rows,
            self.model.tiles.len()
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
        // Blank tiles dimmed: the brushes stand out.
        for n in 0..columns * rows {
            if !self.model.tiles.contains_key(&n) {
                painter.rect_filled(cell_rect(n).shrink(0.5), 0.0, Color32::from_black_alpha(110));
            }
        }
        let hovered = response.hover_pos().filter(|p| rect.contains(*p)).map(|p| {
            let at = p - rect.min;
            let (c, r) = (((at.x / cell.x) as u32).min(columns - 1), ((at.y / cell.y) as u32).min(rows - 1));
            r * columns + c
        });
        if let Some(n) = hovered {
            painter.rect_stroke(cell_rect(n).shrink(1.0), 2.0, Stroke::new(1.0, accent.gamma_multiply(0.6)), StrokeKind::Inside);
            let tip = match self.model.tiles.get(&n) {
                Some(tile) => format!("{n}: {} ({})", tile.name, tile.kind),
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
            self.select(Some(n));
        }
    }

    fn tile_form(&mut self, ui: &mut Ui, n: u32) {
        let tile = self.model.tiles.get(&n).cloned();
        ui.separator();
        ui.strong(format!("Tile {n}"));
        let types = self.type_names();
        let current = tile.as_ref().map(|t| t.kind.clone());
        let mut chosen = current.clone();
        egui::Grid::new(("tile", n)).num_columns(2).spacing([8.0, 4.0]).show(ui, |ui| {
            ui.label("Type");
            egui::ComboBox::from_id_salt(("tile type", n))
                .selected_text(current.as_deref().unwrap_or("none: blank"))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut chosen, None, "none: blank");
                    for kind in &types {
                        ui.selectable_value(&mut chosen, Some(kind.clone()), kind);
                    }
                });
            ui.end_row();
            if let Some(tile) = &tile {
                ui.label("Name");
                let field = ui.text_edit_singleline(&mut self.name);
                if field.lost_focus() {
                    let name = self.name.trim().to_owned();
                    let taken = self.model.tiles.iter().any(|(k, t)| *k != n && t.name == name);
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
            }
        });
        if chosen != current {
            match chosen {
                None => self.edit(n, None),
                Some(kind) => {
                    let defaults = self.defaults(&kind).cloned().unwrap_or_default();
                    let (name, mut properties) = match &tile {
                        Some(t) => (t.name.clone(), t.properties.clone()),
                        None => (self.fresh_name(n), Map::new()),
                    };
                    // Only what the new type has (it refuses the rest).
                    if !defaults.is_empty() || self.defaults(&kind).is_some() {
                        properties.retain(|k, _| defaults.contains_key(k));
                    }
                    self.name = name.clone();
                    self.edit(n, Some(TileValue { name, kind, properties }));
                }
            }
            return;
        }
        if let Some(err) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, err);
        }
        let Some(tile) = tile else { return };
        let defaults = self.defaults(&tile.kind).cloned();
        if defaults.is_none() && !self.model.types.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, format!("The game has no brush type `{}`.", tile.kind));
        }
        // The type's properties, then any it doesn't have that the tile gives.
        let mut keys: Vec<String> = defaults.iter().flat_map(|d| d.keys().cloned()).collect();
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

[generators.tiles.outputs.brushes]
kind = "brushes"
tiles = "sheet"
"##;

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
            value: Some(TileValue { name: "dirt".into(), kind: "collider".into(), properties: Map::new() }),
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
            value: Some(TileValue { name: "coin".into(), kind: "pickup".into(), properties }),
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
            value: Some(TileValue { name: "brick".into(), kind: "collider".into(), properties: Map::new() }),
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
            types: vec![BrushTypeInfo { name: "collider".into(), grid: "pixels".into(), properties: Map::new() }],
            types_note: None,
        };
        let mut form = TilesetForm::new(model);
        form.select(Some(5));
        assert_eq!(form.fresh_name(5), "tile5");
        form.edit(5, Some(TileValue { name: form.fresh_name(5), kind: "collider".into(), properties: Map::new() }));
        let edits = form.take_edits();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].tile, 5);
        assert_eq!(form.type_names(), ["collider", "pickup"], "the game's, then the file's others");
    }
}
