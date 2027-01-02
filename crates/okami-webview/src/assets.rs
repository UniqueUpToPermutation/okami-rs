//! A content folder's files as tiles, shared by the content browser
//! ([`crate::content`]) and the [`AssetPicker`] (the mini content browser
//! an asset field in the Properties view opens): the listing of a folder
//! ([`entries`]), the way up ([`breadcrumb`]), a tile and its preview
//! ([`tile`], [`art`]), and what kind a file is by its name ([`kind_of`]).

use std::collections::{BTreeMap, BTreeSet};

use egui::{
    Align2, Color32, CornerRadius, FontId, Painter, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, Vec2, epaint::RectShape, vec2,
};
use okami_ui::icons;
use serde::Deserialize;

use crate::{
    content::{asset_name, FileInfo, Thumbnail, file_name, folders_down_to, generated_kind, is_library, output_name, parent},
    inside::{Inside, PartKind, split_part_path},
    history,
    preview::{Preview, Previews},
};

/// A content folder's files and folders, as the extension lists them
/// (`content.scanContent`), with where it is: `root` (the extension's key
/// for the folder) tells a drag from another project's content apart.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
pub struct Listing {
    #[serde(default)]
    pub root: String,
    /// Every folder, relative and `/` separated (not the top one, `""`).
    #[serde(default)]
    pub dirs: BTreeSet<String>,
    #[serde(default, deserialize_with = "files_by_path")]
    pub files: BTreeMap<String, FileInfo>,
    /// The built content's thumbnails, by asset path (a file, or
    /// `file#gen.out`): `@thumbnails/index.json`'s items.
    #[serde(default)]
    pub thumbnails: BTreeMap<String, Thumbnail>,
    /// Every scene's and library's generators' outputs, from their texts
    /// (`files`' `text`): [`index_outputs`](Self::index_outputs).
    #[serde(skip)]
    pub outputs: Vec<Output>,
    /// What each scene and library holds, from its text (its animations,
    /// machines and behaviours: [`PartKind`]), by path.
    #[serde(skip)]
    pub insides: BTreeMap<String, Inside>,
}

/// A generator's output in a scene or library of the content folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Output {
    /// The scene or library (`scenes/main.scene.toml`).
    pub file: String,
    /// `<generator>.<output>` (`small.material`).
    pub name: String,
    /// `texture`, `material`, `mesh` (`?` if it doesn't say).
    pub kind: String,
}

impl Output {
    /// How a file names it: `#name` in its own file, else `file#name`.
    pub fn value(&self, from: &str) -> String {
        if self.file == from { format!("#{}", self.name) } else { format!("{}#{}", self.file, self.name) }
    }
}

/// What an asset field's value names.
#[derive(Debug, Clone, PartialEq)]
pub enum AssetRef {
    /// A file of the content folder (maybe missing).
    File(String),
    /// A generator's output: its file (the scene itself for `#gen.out`)
    /// and `gen.out`.
    Output { file: String, name: String },
}

impl AssetRef {
    /// What `value` (a string in scene `scene`) names, if it names an
    /// asset: a file ([`is_asset_path`]), or an output (`#gen.out`, its
    /// scene's own; `file#gen.out`, another's).
    pub fn of(value: &str, listing: &Listing, scene: &str) -> Option<Self> {
        match value.split_once('#') {
            Some((file, name)) => {
                let named = name.contains('.') && !name.starts_with('.') && !name.ends_with('.');
                let well_formed = named && !value.contains(char::is_whitespace);
                let file = if file.is_empty() { scene } else { file };
                (well_formed && !file.is_empty()).then(|| Self::Output { file: file.to_owned(), name: name.to_owned() })
            }
            None => is_asset_path(value, listing).then(|| Self::File(value.to_owned())),
        }
    }

    /// Its path as the content browser and the thumbnails name it (`file`
    /// or `file#gen.out`).
    pub fn path(&self) -> String {
        match self {
            Self::File(path) => path.clone(),
            Self::Output { file, name } => format!("{file}#{name}"),
        }
    }

    /// What kind of asset it is: a file's by its name, an output's as its
    /// generator says (else its thumbnail's, else its name's last part:
    /// `rock.albedo`… `small.material` is a material).
    pub fn kind(&self, listing: &Listing) -> String {
        match self {
            Self::File(path) => kind_of(path),
            Self::Output { file, name } => listing
                .output(file, name)
                .map(|o| o.kind.clone())
                .filter(|k| k != "?")
                .or_else(|| listing.thumbnails.get(&self.path()).map(|t| t.kind.clone()))
                .unwrap_or_else(|| name.rsplit('.').next().unwrap_or_default().to_owned()),
        }
    }

    /// Whether the content folder has it.
    pub fn exists(&self, listing: &Listing) -> bool {
        match self {
            // (The engine's own aren't in the content folder.)
            Self::File(file) | Self::Output { file, .. } if file.starts_with("engine:") => true,
            Self::File(path) => listing.contains(path),
            Self::Output { file, name } => listing.output(file, name).is_some(),
        }
    }
}

fn files_by_path<'de, D: serde::Deserializer<'de>>(d: D) -> Result<BTreeMap<String, FileInfo>, D::Error> {
    let files: Vec<FileInfo> = Vec::deserialize(d)?;
    Ok(files.into_iter().map(|f| (f.path.clone(), f)).collect())
}

impl Listing {
    pub fn mtime(&self, path: &str) -> f64 {
        self.files.get(path).map_or(0.0, |f| f.mtime)
    }

    pub fn contains(&self, path: &str) -> bool {
        self.files.contains_key(path)
    }

    /// Find every scene's and library's outputs ([`outputs`](Self::outputs))
    /// in their texts; one that doesn't read has none.
    pub fn index_outputs(&mut self) {
        self.outputs.clear();
        self.insides.clear();
        for (path, info) in &self.files {
            let Some(text) = info.text.as_deref().filter(|_| crate::content::is_generator(path)) else {
                continue;
            };
            if let Ok(found) = crate::inside::inside(text, |p| self.files.contains_key(p)) {
                let outputs = found.outputs.iter().cloned();
                self.outputs.extend(outputs.map(|(name, kind)| Output { file: path.clone(), name, kind }));
                self.insides.insert(path.clone(), found);
            }
        }
    }

    /// Scene `file`'s parts of `kind` (none if it isn't read).
    pub fn parts(&self, file: &str, kind: PartKind) -> &[String] {
        self.insides.get(file).map_or(&[], |i| i.parts(kind))
    }

    pub fn output(&self, file: &str, name: &str) -> Option<&Output> {
        self.outputs.iter().find(|o| o.file == file && o.name == name)
    }

    /// The preview of `asset` to show: a picture's or font's own, else its
    /// thumbnail (`@thumbnails/<file>`, asked for once: it's named by what
    /// it's drawn from), if drawn. Paths to ask the extension for go into
    /// `reads`.
    pub fn preview<'p>(&self, asset: &AssetRef, previews: &'p mut Previews, reads: &mut Vec<String>) -> Option<&'p Preview> {
        let path = match asset {
            AssetRef::File(path) if crate::preview::has_preview(path) => {
                if !self.contains(path) {
                    return None;
                }
                if previews.request(path, self.mtime(path)) {
                    reads.push(path.clone());
                }
                path.clone()
            }
            _ => {
                let file = &self.thumbnails.get(&asset.path())?.file;
                let path = format!("@thumbnails/{file}");
                if previews.get(&path).is_none() && previews.request(&path, 0.0) {
                    reads.push(path.clone());
                }
                path
            }
        };
        previews.get(&path)
    }
}


/// What's in `dir`: its folders, then its files, those whose name contains
/// `filter` (any case) and that `keep` keeps.
pub fn entries(
    dirs: &BTreeSet<String>,
    files: &BTreeMap<String, FileInfo>,
    dir: &str,
    filter: &str,
    keep: impl Fn(&str) -> bool,
) -> (Vec<String>, Vec<String>) {
    let filter = filter.to_lowercase();
    let named = |path: &str| filter.is_empty() || file_name(path).to_lowercase().contains(&filter);
    let dirs = dirs.iter().filter(|d| parent(d) == dir && named(d)).cloned().collect();
    let files = files.keys().filter(|f| parent(f) == dir && named(f) && keep(f)).cloned().collect();
    (dirs, files)
}

/// Up (inside a scene: Back, out of it), Top and the folders down to
/// `folder`, as buttons: the folder
/// clicked, if any.
pub fn breadcrumb(ui: &mut Ui, folder: &str, inside: bool) -> Option<String> {
    let mut go = None;
    let up = ui.add_enabled(inside || !folder.is_empty(), egui::Button::new(icons::ARROW_UP.to_string()).frame(false));
    let (what, tip) = if inside { ("Back", "out of it, to its folder") } else { ("Up", "the folder above") };
    if history::named(up, what, tip).clicked() {
        go = Some(if inside { folder.to_owned() } else { parent(folder).to_owned() });
    }
    let top = ui.add(egui::Button::new(icons::HOME.to_string()).frame(false));
    if history::named(top, "Top", "the content folder itself").clicked() {
        go = Some(String::new());
    }
    for dir in folders_down_to(folder).iter().skip(1) {
        ui.weak("›");
        if ui.add(egui::Button::new(file_name(dir)).frame(false)).clicked() {
            go = Some((*dir).to_owned());
        }
    }
    go
}

/// How a tile looks.
#[derive(Debug, Clone, Default)]
pub struct TileLook {
    /// How wide it is, in points.
    pub side: f32,
    /// The file's kind (`texture`), for the icon beside its name.
    pub kind: String,
    pub selected: bool,
    /// The file has settings of its own (a dot in the corner).
    pub has_settings: bool,
    /// The name shown, if not the path's file name (a generator's
    /// output: `rock.albedo`).
    pub label: Option<String>,
}

/// How high the line with a tile's name is, under its picture.
const NAME_ROW: f32 = 28.0;
/// How round the corners of tiles and rows are.
const ROUND: u8 = 6;

/// How big a tile `side` wide is: a picture a little wider than high, and
/// its name.
fn tile_size(side: f32) -> Vec2 {
    vec2(side, (side * 0.9).round() + NAME_ROW)
}

/// A tile's or row's shade and edge. (Of the text's colour, as the settings'
/// cards: they show in a light theme as in a dark one.)
fn surface(visuals: &egui::Visuals, hovered: bool) -> (Color32, Stroke) {
    let text = visuals.text_color();
    (text.gamma_multiply(if hovered { 0.13 } else { 0.06 }), Stroke::new(1.0, text.gamma_multiply(0.09)))
}

/// What's chosen (or would take a drop) has VS Code's blue round it.
fn outline(painter: &Painter, rect: Rect, visuals: &egui::Visuals) {
    painter.rect_stroke(rect, ROUND, Stroke::new(2.0, okami_ui::accent(visuals).0), StrokeKind::Inside);
}

/// A small button in the bottom-right corner of a tile's picture (`tile`:
/// the tile's rect), there while the pointer's on the tile, showing
/// `glyph`, saying `tip` on hover; `salt` names it (the tile's path). Made
/// after the tile, so it's on top: a click on it isn't the tile's.
pub fn corner_button(ui: &mut Ui, tile: Rect, salt: &str, glyph: char, tip: &str) -> Response {
    let button = Rect::from_min_size(tile.right_bottom() - vec2(28.0, NAME_ROW + 28.0), Vec2::splat(22.0));
    let response = ui.interact(button, ui.scope_id().with(("corner", salt)), Sense::click()).on_hover_text(tip);
    if ui.is_rect_visible(button) && ui.rect_contains_pointer(tile) {
        let visuals = ui.visuals();
        let (fill, color) = if response.hovered() { okami_ui::accent(visuals) } else { (visuals.window_fill, visuals.text_color()) };
        let painter = ui.painter_at(tile);
        painter.rect(button, 4.0, fill, visuals.window_stroke, StrokeKind::Inside);
        painter.text(button.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(14.0), color);
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response
}

/// One file as a card: its picture to the edges, and under it its kind's
/// icon and its name (elided to fit; the whole path on hover).
pub fn tile(ui: &mut Ui, path: &str, look: &TileLook, preview: Option<&Preview>) -> Response {
    let (rect, response) = ui.allocate_exact_size(tile_size(look.side), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let visuals = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    let (fill, edge) = surface(&visuals, ui.rect_contains_pointer(rect));
    painter.rect_filled(rect, ROUND, fill);
    let (picture, name_row) = rect.split_top_bottom_at_y(rect.bottom() - NAME_ROW);
    let corners = CornerRadius { nw: ROUND, ne: ROUND, sw: 0, se: 0 };
    art(&painter, picture, corners, path, preview, &visuals);
    if look.has_settings {
        painter.circle_filled(picture.right_top() + vec2(-10.0, 10.0), 4.0, okami_ui::accent(&visuals).0);
    }

    let (glyph, color) = kind_glyph(path, &look.kind).unwrap_or((icons::FILE_BINARY, visuals.weak_text_color()));
    painter.text(name_row.left_center() + vec2(15.0, 0.0), Align2::CENTER_CENTER, glyph, FontId::proportional(13.0), on_surface(color, &visuals));
    let color = if look.selected { visuals.strong_text_color() } else { visuals.widgets.inactive.text_color() };
    let name = look.label.as_deref().unwrap_or(asset_name(file_name(path)));
    let name = elided(ui, name, FontId::proportional(12.0), color, look.side - 33.0);
    painter.galley(name_row.left_center() + vec2(26.0, -name.size().y / 2.0), name, color);

    if look.selected {
        outline(&painter, rect, &visuals);
    } else {
        painter.rect_stroke(rect, ROUND, edge, StrokeKind::Inside);
    }
    response.on_hover_text(path)
}

/// A row: an icon, and a name beside it, chosen or not.
fn row(ui: &mut Ui, size: Vec2, (glyph, color): (char, Color32), name: &str, chosen: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals().clone();
        let painter = ui.painter_at(rect);
        let (fill, edge) = surface(&visuals, response.hovered());
        painter.rect(rect, ROUND, fill, edge, StrokeKind::Inside);
        painter.text(rect.left_center() + vec2(17.0, 0.0), Align2::CENTER_CENTER, glyph, FontId::proportional(15.0), on_surface(color, &visuals));
        let text = if chosen { visuals.strong_text_color() } else { visuals.widgets.inactive.text_color() };
        let name = elided(ui, name, FontId::proportional(13.0), text, size.x - 40.0);
        painter.galley(rect.left_center() + vec2(31.0, -name.size().y / 2.0), name, text);
        if chosen {
            outline(&painter, rect, &visuals);
        }
    }
    response
}

/// A kind's colour where it's an icon beside text: darker in a light theme, to
/// stand out on it.
fn on_surface(color: Color32, visuals: &egui::Visuals) -> Color32 {
    if visuals.dark_mode { color } else { color.lerp_to_gamma(Color32::BLACK, 0.3) }
}

/// How big a [`folder_row`] is.
const FOLDER_ROW: Vec2 = vec2(158.0, 32.0);

/// A folder: a row with its name. One a drag from outside is over
/// (`drag_hover`: where it is) is outlined: it would drop there.
pub fn folder_row(ui: &mut Ui, path: &str, drag_hover: Option<egui::Pos2>) -> Response {
    let icon = (icons::FOLDER, ui.visuals().weak_text_color());
    let response = row(ui, FOLDER_ROW, icon, file_name(path), false);
    if drag_hover.is_some_and(|p| response.rect.contains(p)) {
        outline(ui.painter(), response.rect, ui.visuals());
    }
    response.on_hover_text(path)
}

/// The icon of a file (or a generator's output, `path` with a `#`) by its
/// name and `kind`, and its colour; `None`: nothing we know.
fn kind_glyph(path: &str, kind: &str) -> Option<(char, Color32)> {
    let (file, kind) = match path.split_once('#') {
        // (An output: only its kind says what it is.)
        Some(_) if split_part_path(path).is_none() => (format!("output.{kind}.toml"), kind),
        _ => (path.to_owned(), kind),
    };
    if let Some(glyph) = file_glyph(&file) {
        return Some(glyph);
    }
    let of_file = kind_of(&file);
    let (glyph, [r, g, b]) = match if kind.is_empty() { of_file.as_str() } else { kind } {
        _ if of_file == "prefab" => ("package", [0x75, 0xBE, 0xFF]),
        "scene" => ("globe", [0x75, 0xBE, 0xFF]),
        "texture" | "heightmap" | "weights" | "density" => ("file-media", [0xD4, 0x5A, 0x97]),
        "font" => ("text-size", [0x8A, 0x9B, 0xA8]),
        "mesh" | "gltf" => ("symbol-structure", [0xA9, 0x8B, 0xF0]),
        _ => return None,
    };
    Some((icons::by_name(glyph)?, Color32::from_rgb(r, g, b)))
}

/// The icon a file without a picture of its own is drawn with, by its
/// name, and its colour (VS Code's for that kind of symbol); `None`: the
/// plain file icon.
pub fn file_glyph(path: &str) -> Option<(char, Color32)> {
    if let Some((_, kind, _)) = split_part_path(path) {
        return Some(part_glyph(kind));
    }
    let name = file_name(path).to_ascii_lowercase();
    if [".function.toml", ".wgsl", ".rs"].iter().any(|end| name.ends_with(end)) {
        // VS Code's function/method symbol, in its purple (symbolIcon.functionForeground).
        return Some((icons::by_name("symbol-method")?, Color32::from_rgb(0xB1, 0x80, 0xD7)));
    }
    if kind_of(&name) == "sound" {
        return Some((icons::by_name("music")?, Color32::from_rgb(0x4E, 0xC9, 0xB0)));
    }
    if name.ends_with(".animation.toml") {
        return Some((icons::by_name("person")?, Color32::from_rgb(0x9B, 0xE0, 0x8F)));
    }
    // A generator's, by what it makes, in its file icon's colour (the
    // extension's `media/icons`).
    if is_library(&name) {
        let (glyph, [r, g, b]) = match generated_kind(&name) {
            Some("material") => ("circle-large-filled", [0xE8, 0x95, 0x4A]),
            Some("mesh") => ("symbol-structure", [0xA9, 0x8B, 0xF0]),
            Some("texture") => ("file-media", [0xD4, 0x5A, 0x97]),
            Some("particles") => ("sparkle", [0x6C, 0xC4, 0xE0]),
            Some("brushes") => ("paintcan", [0xF0, 0xC9, 0x4A]),
            _ => ("type-hierarchy-sub", [0xE8, 0x95, 0x4A]),
        };
        return Some((icons::by_name(glyph)?, Color32::from_rgb(r, g, b)));
    }
    None
}

/// A tile's picture, filling `area`: the preview (an image, a font's
/// "Aa"), or an icon (a file, a warning when the preview failed).
pub fn art(painter: &Painter, area: Rect, corners: impl Into<CornerRadius>, path: &str, preview: Option<&Preview>, visuals: &egui::Visuals) {
    let corners = corners.into();
    painter.rect_filled(area, corners, visuals.extreme_bg_color.gamma_multiply(0.4));
    let side = area.height();
    let icon = |glyph: char, color: Color32| {
        painter.text(area.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(side * 0.45), color);
    };
    if let Some((texture, size)) = preview.and_then(|p| p.picture(painter.ctx())) {
        let (image, uv) = placed(area, vec2(size[0] as f32, size[1] as f32));
        let corners = if image == area { corners } else { CornerRadius::ZERO };
        painter.add(RectShape::filled(image, corners, Color32::WHITE).with_texture(texture, uv));
        return;
    }
    match preview {
        Some(Preview::Image { .. } | Preview::Loop { .. }) => {} // drawn
        Some(Preview::Font { family }) => {
            let font = FontId::new(side * 0.38, family.clone());
            painter.text(area.center(), Align2::CENTER_CENTER, "Aa", font, visuals.strong_text_color());
        }
        Some(Preview::Failed(_)) => icon(icons::WARNING, visuals.warn_fg_color),
        Some(Preview::Requested) => icon(icons::FILE_MEDIA, visuals.weak_text_color()),
        None => match file_glyph(path) {
            Some((glyph, color)) => icon(glyph, color),
            None => icon(icons::FILE_BINARY, visuals.weak_text_color()),
        },
    }
}

/// Where a picture of `size` goes in `area`, and which part of it: about
/// the area's shape, it fills it, its edges cut; else the whole of it, as
/// big as fits (a strip of tiles isn't cut to one).
fn placed(area: Rect, size: Vec2) -> (Rect, Rect) {
    let whole = Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    let scale = area.size() / size;
    let fill = area.size() / (size * scale.max_elem());
    if fill.min_elem() >= 0.85 {
        (area, Rect::from_center_size(whole.center(), fill))
    } else {
        (Rect::from_center_size(area.center(), size * scale.min_elem()), whole)
    }
}

/// `text` on one line, cut with "…" to fit `width`.
pub(crate) fn elided(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    ui.painter().layout_job(job)
}

/// A scene part's icon and colour (VS Code's symbol colours): an
/// animation's a play button, a state machine's a hierarchy, a
/// behaviour's an event.
pub fn part_glyph(kind: PartKind) -> (char, Color32) {
    match kind {
        PartKind::Animation => (icons::by_name("play-circle").unwrap_or(icons::PULSE), Color32::from_rgb(0x4E, 0xC9, 0xB0)),
        PartKind::Machine => (icons::by_name("git-compare").unwrap_or(icons::SYMBOL_CLASS), Color32::from_rgb(0x75, 0xBE, 0xFF)),
        PartKind::Behaviour => (icons::by_name("symbol-event").unwrap_or(icons::PULSE), Color32::from_rgb(0xEE, 0x9D, 0x28)),
    }
}

/// A scene part (an animation, state machine or behaviour) as the content
/// browser and the pickers show one: no preview, so a flat row, its icon
/// left of its name (its section says what kind it is). `tip` (its
/// [`crate::inside::part_path`], say) shows on hover.
pub fn part_row(ui: &mut Ui, tip: &str, kind: PartKind, name: &str, selected: bool, width: f32) -> Response {
    row(ui, vec2(width, PART_ROW), part_glyph(kind), name, selected).on_hover_text(tip)
}

/// A [`part_row`]'s height.
pub const PART_ROW: f32 = 28.0;

/// A field naming one of the scene's parts of `kind` (`value`; `None`:
/// unset), as an [`asset_field`] shows an asset: a small tile (its icon,
/// name, kind; a warning when the scene has no part by that name).
/// Clicking it opens a picker of the scene's parts of that kind (`names`),
/// and `none` (its label) when it may be unset. Returns what was chosen:
/// `Some(Some(name))`, or `Some(None)` for none.
pub fn part_field(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, kind: PartKind, value: Option<&str>, names: &[String], none: Option<&str>) -> Option<Option<String>> {
    part_field_opening(ui, salt, kind, value, names, none, None).chosen
}

/// What was done to a [`part_field_opening`].
pub struct PartField {
    pub response: Response,
    /// The part picked, or none.
    pub chosen: Option<Option<String>>,
    /// Its open button was clicked.
    pub open: bool,
}

/// A [`part_field`] with an open button after the part's name (if the scene has it), `open` its tip:
/// and what was done to it.
pub fn part_field_opening(
    ui: &mut Ui,
    salt: impl std::hash::Hash + std::fmt::Debug,
    kind: PartKind,
    value: Option<&str>,
    names: &[String],
    none: Option<&str>,
    open: Option<&str>,
) -> PartField {
    let height = 30.0;
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let id = ui.make_persistent_id(("okami-part-field", salt));
    let found = value.is_none_or(|v| names.iter().any(|n| n == v));
    let open = open.filter(|_| found && value.is_some());
    let mut named = rect.left() + 28.0; // where its name ends
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals().clone();
        let widget = visuals.widgets.style(&response);
        let painter = ui.painter_at(rect);
        painter.rect(rect, 4.0, widget.weak_bg_fill, widget.bg_stroke, egui::StrokeKind::Inside);
        let (glyph, color) = if found { part_glyph(kind) } else { (icons::WARNING, visuals.warn_fg_color) };
        let glyph_at = egui::pos2(rect.left() + 14.0, rect.center().y);
        let glyph_color = if value.is_some() { color } else { visuals.weak_text_color() };
        painter.text(glyph_at, Align2::CENTER_CENTER, glyph, FontId::proportional(15.0), glyph_color);
        let left = rect.left() + 28.0;
        let room = rect.right() - left - 20.0 - if open.is_some() { OPEN_BUTTON + 4.0 } else { 0.0 };
        let (text, color, font) = match value {
            Some(v) if found => (v.to_owned(), visuals.strong_text_color(), FontId::proportional(13.0)),
            Some(v) => (format!("{v}: no such {} in this scene", kind.word()), visuals.warn_fg_color, FontId::proportional(13.0)),
            None => (none.unwrap_or("none").to_owned(), visuals.weak_text_color(), FontId::proportional(13.0)),
        };
        let text = elided(ui, &text, font, color, room);
        named = left + text.size().x;
        painter.galley(egui::pos2(left, rect.center().y - text.size().y / 2.0), text, color);
        painter.text(egui::pos2(rect.right() - 10.0, rect.center().y), Align2::CENTER_CENTER, icons::CHEVRON_DOWN, FontId::proportional(12.0), visuals.weak_text_color());
    }
    let response = response.on_hover_text(format!("The scene's {}: click to choose", kind.word()));
    // After the field, so it's on top: a click on it doesn't open the picker.
    let opened = open.is_some_and(|tip| {
        let at = egui::pos2(named + 4.0 + OPEN_BUTTON / 2.0, rect.center().y);
        open_button(ui, Rect::from_center_size(at, Vec2::splat(OPEN_BUTTON)), id.with("open"), tip)
    });
    let popup_id = id.with("popup");
    let mut chosen = None;
    egui::Popup::from_toggle_button_response(&response)
        .id(popup_id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width.max(260.0))
        .show(|ui| {
            let filter_id = popup_id.with("filter");
            let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id)).unwrap_or_default();
            if names.len() > 6 {
                ui.add(egui::TextEdit::singleline(&mut filter).hint_text("Filter").desired_width(f32::INFINITY));
                ui.separator();
            }
            let wanted = filter.to_lowercase();
            // (Unset already: choosing none would change nothing.)
            if let Some(label) = none.filter(|_| value.is_some())
                && ui.selectable_label(false, label).clicked()
            {
                chosen = Some(None);
            }
            egui::ScrollArea::vertical().max_height(260.0).auto_shrink([false, true]).show(ui, |ui| {
                if names.is_empty() {
                    ui.weak(format!("The scene has no {} yet: make one in the {} tab.", kind.word(), kind.tab()));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    for name in names.iter().filter(|n| wanted.is_empty() || n.to_lowercase().contains(&wanted)) {
                        let path = crate::inside::part_path("this scene", kind, name);
                        if part_row(ui, &path, kind, name, value == Some(name.as_str()), 160.0).clicked() {
                            chosen = Some(Some(name.clone()));
                        }
                    }
                });
            });
            ui.data_mut(|d| d.insert_temp(filter_id, filter));
        });
    if chosen.is_some() {
        egui::Popup::close_id(ui.ctx(), popup_id);
    }
    PartField { response, chosen: chosen.filter(|c| c.as_deref() != value), open: opened }
}

/// A button `width` wide that opens a list of things to add: `glyph`, `label`, a chevron.
pub fn add_button(ui: &mut Ui, glyph: char, label: &str, width: f32) -> Response {
    let button = egui::Button::new(format!("{glyph} {label}")).truncate().right_text(icons::CHEVRON_DOWN.to_string());
    ui.add_sized(vec2(width, 28.0), button)
}

/// An [`add_button`] to choose one of `offered` with: a scene's
/// behaviour graphs, then the game's behaviours in Rust, each under a heading when there are both.
/// Which was chosen, by its place in `offered`.
pub fn behaviour_field(ui: &mut Ui, salt: &str, offered: &[crate::entity::Offered], width: f32) -> Option<usize> {
    let id = ui.make_persistent_id(("okami-behaviour-field", salt));
    let response = add_button(ui, part_glyph(PartKind::Behaviour).0, "Add behaviour", width);
    let response = response.on_hover_text("The scene's behaviours, and the game's written in Rust: click to choose");
    let popup_id = id.with("popup");
    let mut chosen = None;
    egui::Popup::from_toggle_button_response(&response)
        .id(popup_id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width.max(332.0)) // two columns of rows
        .show(|ui| {
            let filter_id = popup_id.with("filter");
            let mut filter: String = ui.data_mut(|d| d.get_temp(filter_id)).unwrap_or_default();
            if offered.len() > 6 {
                ui.add(egui::TextEdit::singleline(&mut filter).hint_text("Filter").desired_width(f32::INFINITY));
                ui.separator();
            }
            let wanted = filter.to_lowercase();
            egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
                for (rust, heading) in [(false, "In this scene"), (true, "In Rust")] {
                    // A Rust type's name in words, found by either.
                    let label = |o: &crate::entity::Offered| if o.rust { okami_ui::spaced(&o.name) } else { o.name.clone() };
                    let found = |name: &str| name.to_lowercase().contains(&wanted);
                    let shown: Vec<_> = offered
                        .iter()
                        .enumerate()
                        .filter(|(_, o)| o.rust == rust && (found(&o.name) || found(&label(o))))
                        .collect();
                    if shown.is_empty() {
                        continue;
                    }
                    ui.weak(heading);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                        for (i, one) in shown {
                            if part_row(ui, &one.tip, PartKind::Behaviour, &label(one), false, 160.0).clicked() {
                                chosen = Some(i);
                            }
                        }
                    });
                }
            });
            ui.data_mut(|d| d.insert_temp(filter_id, filter));
        });
    if chosen.is_some() {
        egui::Popup::close_id(ui.ctx(), popup_id);
    }
    chosen
}

/// What kind of asset a file is, by its name (`meshes/cube.mesh.toml` →
/// `mesh`, `a.png` → `texture`), for tiles where the importers' schema
/// isn't at hand. Unknown: the part of the name after its first dot.
pub fn kind_of(path: &str) -> String {
    let name = file_name(path).to_lowercase();
    let suffix = name.find('.').map_or("", |i| &name[i + 1..]);
    let kind = match suffix.rsplit('.').next().unwrap_or("") {
        "png" if suffix.ends_with("heightmap.png") => "heightmap",
        "ktx2" if suffix.ends_with("weights.ktx2") => "weights",
        "ktx2" if suffix.ends_with("density.ktx2") => "density",
        "png" | "jpg" | "jpeg" | "ktx2" | "hdr" | "exr" => "texture",
        "ttf" | "otf" => "font",
        "wav" | "ogg" | "mp3" | "flac" => "sound",
        "wgsl" | "rs" => "shader",
        "toml" => match suffix.strip_suffix(".toml").and_then(|s| s.rsplit('.').next()) {
            Some(kind) if !kind.is_empty() => return kind.to_owned(),
            _ => "settings",
        },
        _ => "",
    };
    if kind.is_empty() { suffix.to_owned() } else { kind.to_owned() }
}

/// Whether `value` (a text value in a scene) names an asset: a file in
/// `listing`, or something with a folder and an extension (an asset that
/// isn't there: shown as missing). A generator's output
/// (`#cube.mesh`, `textures.gen.toml#rock.albedo`) isn't a file: no.
pub fn is_asset_path(value: &str, listing: &Listing) -> bool {
    if value.contains('#') {
        return false;
    }
    if listing.contains(value) {
        return true;
    }
    let name = file_name(value);
    value.contains('/')
        && !value.contains(char::is_whitespace)
        && name.rfind('.').is_some_and(|i| i > 0 && i + 1 < name.len())
}

/// The mini content browser an asset field opens: the content folder's
/// folders and the files of one kind, as the content browser shows them;
/// a file clicked is chosen. Kept per field in egui's memory.
#[derive(Debug, Clone, Default)]
pub struct AssetPicker {
    /// The folder shown.
    pub folder: String,
    pub filter: String,
}

/// The tiles' side in the picker.
const PICKER_TILE: f32 = 76.0;

impl AssetPicker {
    /// Draw it: the way up, a filter, then the folders holding assets of
    /// `kind`, those files, and the outputs of that kind of the scenes and
    /// libraries there (`current`, an [`AssetRef::path`], highlighted).
    /// Previews are asked for as with the content browser (`reads`: paths
    /// whose bytes to ask the extension for). Returns the value to write
    /// for the asset clicked, as scene `scene` names it (its own outputs
    /// `#gen.out`).
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        listing: &Listing,
        kind: &str,
        current: &str,
        scene: &str,
        previews: &mut Previews,
        reads: &mut Vec<String>,
    ) -> Option<String> {
        let mut chosen = None;
        if !self.folder.is_empty() && !listing.dirs.contains(&self.folder) {
            self.folder.clear();
        }
        ui.horizontal(|ui| {
            if let Some(folder) = breadcrumb(ui, &self.folder, false) {
                self.folder = folder;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter").desired_width(90.0));
            });
        });
        ui.separator();
        // A file named by its kind (`player.mesh.toml`) is that asset if it
        // makes only one; else its outputs are, each.
        let several = |path: &str| listing.outputs.iter().filter(|o| o.file == path).nth(1).is_some();
        let of_kind = |path: &str| kind_of(path) == kind && !(is_library(path) && several(path));
        let outputs_of_kind: Vec<&Output> =
            listing.outputs.iter().filter(|o| o.kind == kind && !(is_library(&o.file) && of_kind(&o.file))).collect();
        // Folders with something to choose in them, at any depth.
        let below = |dir: &str, path: &str| path.starts_with(&format!("{dir}/"));
        let useful = |dir: &str| {
            listing.files.keys().any(|f| below(dir, f) && of_kind(f)) || outputs_of_kind.iter().any(|o| below(dir, &o.file))
        };
        let (dirs, files) = entries(&listing.dirs, &listing.files, &self.folder, &self.filter, of_kind);
        let dirs: Vec<String> = dirs.into_iter().filter(|d| useful(d)).collect();
        let filter = self.filter.to_lowercase();
        // This scene's own first, then the others' here, in file order.
        let mut outputs: Vec<&Output> = outputs_of_kind
            .iter()
            .copied()
            .filter(|o| parent(&o.file) == self.folder && (filter.is_empty() || o.name.to_lowercase().contains(&filter)))
            .collect();
        outputs.sort_by_key(|o| (o.file != scene, &o.file));
        egui::ScrollArea::vertical().max_height(300.0).auto_shrink([false, true]).show(ui, |ui| {
            if dirs.is_empty() && files.is_empty() && outputs.is_empty() {
                ui.weak(if kind.is_empty() { "Nothing here.".to_owned() } else { format!("No {kind} here.") });
            }
            let wrapped = |ui: &mut Ui, contents: &mut dyn FnMut(&mut Ui)| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                    contents(ui);
                });
            };
            if !dirs.is_empty() {
                wrapped(ui, &mut |ui| {
                    for dir in &dirs {
                        if folder_row(ui, dir, None).clicked() {
                            self.folder = dir.clone();
                        }
                    }
                });
                ui.add_space(4.0);
            }
            if !files.is_empty() {
                wrapped(ui, &mut |ui| {
                    for file in &files {
                        let look = TileLook { side: PICKER_TILE, kind: kind_of(file), selected: file == current, ..TileLook::default() };
                        // Its own picture, else its thumbnail (a scene's).
                        let preview = listing.preview(&AssetRef::File(file.clone()), previews, reads);
                        if tile(ui, file, &look, preview).clicked() {
                            chosen = Some(file.clone());
                        }
                    }
                });
            }
            // Outputs under the file they're from.
            for outputs in outputs.chunk_by(|a, b| a.file == b.file) {
                let file = &outputs[0].file;
                ui.add_space(4.0);
                ui.weak(if file == scene { "This scene" } else { asset_name(file_name(file)) }).on_hover_text(file);
                wrapped(ui, &mut |ui| {
                    for output in outputs {
                        let asset = AssetRef::Output { file: output.file.clone(), name: output.name.clone() };
                        let path = asset.path();
                        let look = TileLook {
                            side: PICKER_TILE,
                            kind: kind.to_owned(),
                            selected: path == current,
                            label: Some(output_name(&output.name, kind).to_owned()),
                            ..TileLook::default()
                        };
                        let preview = listing.preview(&asset, previews, reads);
                        if tile(ui, &path, &look, preview).clicked() {
                            chosen = Some(output.value(scene));
                        }
                    }
                });
            }
        });
        chosen
    }
}

/// What an [`asset_field`] did this frame.
pub struct AssetField {
    /// The whole field's (for drop zones).
    pub response: Response,
    /// The value chosen in its picker.
    pub chosen: Option<String>,
    /// Its open button was clicked: the asset's [`AssetRef::path`].
    pub open: Option<String>,
}

/// An asset field: the asset `value` names (a file, or a generator's
/// output: [`AssetRef`]; in scene `scene`) as a small tile (its preview,
/// name, kind and where it is; a warning if the content folder hasn't it).
/// Clicking it opens an [`AssetPicker`] for assets of the same kind below
/// it. `drag_hover`: where a drag from outside is (over the field: it's
/// highlighted, the drop would land there).
/// A button after its name opens the asset itself. `kind`: what it takes,
/// for one that's empty (it says so, and picks one).
#[allow(clippy::too_many_arguments)]
pub fn asset_field(
    ui: &mut Ui,
    value: &str,
    kind: Option<&str>,
    scene: &str,
    listing: &Listing,
    previews: &mut Previews,
    reads: &mut Vec<String>,
    drag_hover: Option<egui::Pos2>,
) -> AssetField {
    field(ui, value, kind, scene, listing, previews, reads, drag_hover)
}

/// [`asset_field`] for a file of the kind `kind` ([`kind_of`]) that needn't be
/// one: empty, it says so, and picks one.
pub fn file_field(
    ui: &mut Ui,
    value: &str,
    kind: &str,
    listing: &Listing,
    previews: &mut Previews,
    reads: &mut Vec<String>,
) -> AssetField {
    field(ui, value, Some(kind), "", listing, previews, reads, None)
}

/// How tall an asset's field is.
pub(crate) const ASSET_FIELD: f32 = 40.0;

#[allow(clippy::too_many_arguments)]
fn field(
    ui: &mut Ui,
    value: &str,
    of: Option<&str>,
    scene: &str,
    listing: &Listing,
    previews: &mut Previews,
    reads: &mut Vec<String>,
    drag_hover: Option<egui::Pos2>,
) -> AssetField {
    let height = ASSET_FIELD;
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let drop_here = drag_hover.is_some_and(|p| rect.contains(p));
    let asset = AssetRef::of(value, listing, scene).unwrap_or_else(|| AssetRef::File(value.to_owned()));
    let found = asset.exists(listing);
    let kind = of.map_or_else(|| asset.kind(listing), str::to_owned);
    let preview = listing.preview(&asset, previews, reads).cloned();
    let none = value.is_empty();
    let mut named = rect.left() + height + 5.0; // where its name ends
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals().clone();
        let widget = if drop_here { &visuals.widgets.active } else { visuals.widgets.style(&response) };
        let fill = if drop_here { visuals.selection.bg_fill } else { widget.weak_bg_fill };
        let painter = ui.painter_at(rect);
        painter.rect(rect, 4.0, fill, widget.bg_stroke, egui::StrokeKind::Inside);
        let square = Rect::from_min_size(rect.min + vec2(3.0, 3.0), Vec2::splat(height - 6.0));
        let missing = Preview::Failed(String::new());
        let (name, from) = match &asset {
            AssetRef::File(_) if none => ("None".to_owned(), String::new()),
            // (One that isn't there as it's written: its ending may be what's wrong.)
            AssetRef::File(path) => (if found { asset_name(file_name(path)) } else { file_name(path) }.to_owned(), parent(path).to_owned()),
            AssetRef::Output { file, name } => {
                // (One that isn't there has no kind under it.)
                let name = if found { output_name(name, &kind) } else { name };
                (name.to_owned(), if file == scene { "this scene".to_owned() } else { file.clone() })
            }
        };
        if !none {
            art(&painter, square, 4.0, &asset.path(), if found { preview.as_ref() } else { Some(&missing) }, &visuals);
        }
        let left = square.right() + 8.0;
        let room = rect.right() - left - 20.0;
        let beside = if found { OPEN_BUTTON + 4.0 } else { 0.0 };
        let name = elided(ui, &name, FontId::proportional(13.0), visuals.strong_text_color(), room - beside);
        named = left + name.size().x;
        painter.galley(egui::pos2(left, rect.top() + 4.0), name, visuals.strong_text_color());
        let below = match (&asset, found) {
            _ if none => format!("Click to choose a {kind}"),
            (_, true) if from.is_empty() => kind.clone(),
            (_, true) => format!("{kind} · {}", asset_name(&from)),
            (AssetRef::File(_), false) => "not in the content folder".to_owned(),
            (AssetRef::Output { .. }, false) => format!("no such output in {}", file_name(&from)),
        };
        let color = if found || none { visuals.weak_text_color() } else { visuals.warn_fg_color };
        let below = elided(ui, &below, FontId::proportional(11.0), color, room);
        painter.galley(egui::pos2(left, rect.top() + 21.0), below, color);
        painter.text(
            egui::pos2(rect.right() - 10.0, rect.center().y),
            Align2::CENTER_CENTER,
            icons::CHEVRON_DOWN,
            FontId::proportional(12.0),
            visuals.weak_text_color(),
        );
    }
    // After the field, so it's on top: a click on it doesn't open the picker.
    let button = Rect::from_center_size(egui::pos2(named + 4.0 + OPEN_BUTTON / 2.0, rect.top() + 12.0), Vec2::splat(OPEN_BUTTON));
    let open = found && open_button(ui, button, response.id.with("open"), "Open it");
    let response = if none { response } else { response.on_hover_text(RichText::new(value).monospace()) };

    let popup_id = egui::Popup::default_response_id(&response);
    let was_open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let mut chosen = None;
    egui::Popup::from_toggle_button_response(&response)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(width.max(300.0))
        .show(|ui| {
            let mut picker: AssetPicker = ui.data_mut(|d| d.get_temp(popup_id)).unwrap_or_default();
            if !was_open {
                // Opened: where the current asset (or its file) is.
                let file = match &asset {
                    AssetRef::File(path) => path,
                    AssetRef::Output { file, .. } => file,
                };
                picker = AssetPicker { folder: parent(file).to_owned(), filter: String::new() };
            }
            chosen = picker.ui(ui, listing, &kind, &asset.path(), scene, previews, reads);
            ui.data_mut(|d| d.insert_temp(popup_id, picker));
        });
    if chosen.is_some() {
        egui::Popup::close_id(ui.ctx(), popup_id);
    }
    AssetField { response, chosen: chosen.filter(|c| c != value), open: open.then(|| asset.path()) }
}

/// The side of an [`open_button`] beside a name.
pub const OPEN_BUTTON: f32 = 20.0;

/// A small icon button at `rect`, the arrow up and to the right, that opens what it's
/// beside: whether it was clicked.
pub fn open_button(ui: &mut Ui, rect: Rect, id: egui::Id, tip: &str) -> bool {
    let response = ui.interact(rect, id, Sense::click()).on_hover_text(tip).on_hover_cursor(egui::CursorIcon::PointingHand);
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let hovered = response.hovered();
        if hovered {
            ui.painter().rect_filled(rect, 4.0, visuals.selection.bg_fill);
        }
        let color = if hovered { visuals.selection.stroke.color } else { visuals.text_color() };
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, icons::LINK_EXTERNAL, FontId::proportional(14.0), color);
    }
    response.clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing() -> Listing {
        serde_json::from_str(
            r#"{"root":"/p/content","dirs":["meshes","meshes/old","textures"],"files":[
                {"path":"meshes/cube.mesh.toml","mtime":1},{"path":"meshes/old/ball.mesh.toml","mtime":1},
                {"path":"textures/logo.png","mtime":2},{"path":"scenes/a.gen.toml"}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn functions_have_an_icon() {
        assert!(file_glyph("functions/Rim.Function.toml").is_some());
        assert_eq!(file_glyph("textures/a.png"), None);
    }

    /// A file's icon is its name's, an output's its kind's.
    #[test]
    fn kinds_have_icons() {
        let scene = kind_glyph("scenes/a.scene.toml", "scene").unwrap();
        assert_ne!(kind_glyph("prefabs/a.prefab.toml", "scene").unwrap(), scene, "a prefab isn't a scene to play");
        assert!(kind_glyph("textures/a.png", "").is_some());
        let mesh = kind_glyph("ball.mesh.toml", "mesh");
        assert!(mesh.is_some());
        assert_eq!(kind_glyph("scenes/a.scene.toml#ball.mesh", "mesh"), mesh);
        assert_eq!(kind_glyph("lib.gen.toml#rock.albedo", "texture"), kind_glyph("rock.texture.toml", "texture"));
        assert_eq!(kind_glyph("data.bin", ""), None);
    }

    /// A picture about its tile's shape fills it, keeping its own; one much
    /// longer is shown whole.
    #[test]
    fn pictures_fill_their_tiles() {
        let area = Rect::from_min_size(egui::pos2(10.0, 10.0), vec2(100.0, 90.0));
        let (image, uv) = placed(area, vec2(256.0, 256.0));
        assert_eq!((image, uv.width()), (area, 1.0));
        assert!((uv.height() - 0.9).abs() < 1e-4);
        let (image, uv) = placed(area, vec2(400.0, 100.0));
        assert_eq!((image.size(), image.center(), uv.size()), (vec2(100.0, 25.0), area.center(), vec2(1.0, 1.0)));
    }

    #[test]
    fn kinds_by_name() {
        assert_eq!(kind_of("scenes/main.gen.toml"), "gen");
        assert_eq!(kind_of("ui/logo.PNG"), "texture");
        assert_eq!(kind_of("fonts/Noto.ttf"), "font");
        assert_eq!(kind_of("textures.toml"), "settings");
        assert_eq!(kind_of("data.bin"), "bin");
        assert_eq!(kind_of("README"), "");
    }

    /// A scene's and a library's outputs are assets like files: found in
    /// their texts, with their kinds, named `#gen.out` in their own file.
    #[test]
    fn generator_outputs_are_assets() {
        let mut l: Listing = serde_json::from_str(
            r#"{"root":"/p/content","dirs":["scenes"],"files":[
                {"path":"scenes/a.scene.toml","text":"[[entity]]\n[generators.box.outputs.mesh]\n[generators.small.outputs.material]\nop = \"material\"\n"},
                {"path":"scenes/lib.gen.toml","text":"[generators.rock.outputs.albedo]\n"}],
               "thumbnails":{"scenes/lib.gen.toml#rock.albedo":{"file":"r.png","kind":"texture"}}}"#,
        )
        .unwrap();
        l.index_outputs();
        let scene = "scenes/a.scene.toml";
        let own = AssetRef::of("#small.material", &l, scene).unwrap();
        assert_eq!(own, AssetRef::Output { file: scene.into(), name: "small.material".into() });
        assert_eq!((own.kind(&l), own.exists(&l)), ("material".to_owned(), true));
        let other = AssetRef::of("scenes/lib.gen.toml#rock.albedo", &l, scene).unwrap();
        assert_eq!((other.kind(&l), other.path()), ("texture".to_owned(), "scenes/lib.gen.toml#rock.albedo".to_owned()));
        let gone = AssetRef::of("#gone.mesh", &l, scene).unwrap();
        assert!(!gone.exists(&l), "an output its file doesn't have: still an asset field, shown missing");
        assert_eq!(gone.kind(&l), "mesh", "by its name");
        assert_eq!(AssetRef::of("#nothing", &l, scene), None);
        assert_eq!(l.output(scene, "box.mesh").unwrap().value(scene), "#box.mesh");
        assert_eq!(l.output("scenes/lib.gen.toml", "rock.albedo").unwrap().value(scene), "scenes/lib.gen.toml#rock.albedo");

        // The output's thumbnail is what's shown.
        let (mut previews, mut reads) = (Previews::default(), Vec::new());
        l.preview(&other, &mut previews, &mut reads);
        l.preview(&other, &mut previews, &mut reads);
        assert_eq!(reads, ["@thumbnails/r.png"], "asked for once");
    }

    #[test]
    fn asset_paths_and_entries() {
        let l = listing();
        assert!(is_asset_path("meshes/cube.mesh.toml", &l));
        assert!(is_asset_path("meshes/gone.mesh.toml", &l), "missing, but a path");
        let ours = AssetRef::of("engine:prefabs/first_person.prefab.toml", &l, "a.scene.toml").unwrap();
        assert!(ours.exists(&l), "the engine's own is never missing");
        assert!(!is_asset_path("camera", &l) && !is_asset_path("center", &l) && !is_asset_path("a b/c.d", &l));
        assert!(!is_asset_path("scenes/main.gen.toml#cube.mesh", &l), "a generator's output: not a file");
        let (dirs, files) = entries(&l.dirs, &l.files, "meshes", "", |f| kind_of(f) == "mesh");
        assert_eq!((dirs, files), (vec!["meshes/old".to_owned()], vec!["meshes/cube.mesh.toml".to_owned()]));
        let (_, files) = entries(&l.dirs, &l.files, "meshes", "BALL", |_| true);
        assert!(files.is_empty());
    }

    /// The field and its picker draw (closed and open), and ask for the
    /// preview once.
    #[test]
    fn a_field_and_its_picker_draw() {
        let l = listing();
        let ctx = egui::Context::default();
        let mut previews = Previews::default();
        let mut reads = Vec::new();
        let mut picker = AssetPicker { folder: "meshes".into(), filter: String::new() };
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                icons::install(ui.ctx());
                let AssetField { chosen, open, .. } = asset_field(ui, "textures/logo.png", None, "scenes/a.scene.toml", &l, &mut previews, &mut reads, None);
                assert_eq!((chosen, open), (None, None));
                let AssetField { chosen, open, .. } = asset_field(ui, "#box.mesh", None, "scenes/a.scene.toml", &l, &mut previews, &mut reads, None);
                assert_eq!((chosen, open), (None, None));
                let current = "meshes/cube.mesh.toml";
                assert_eq!(picker.ui(ui, &l, "mesh", current, "scenes/a.scene.toml", &mut previews, &mut reads), None);
            });
            output.textures_delta.clear();
        }
        // Only what has a preview (images, fonts) is read: not the mesh.
        assert_eq!(reads, ["textures/logo.png"]);
    }

    /// The picker shows a scene's thumbnail, as the content browser does.
    #[test]
    fn the_picker_asks_for_files_thumbnails() {
        let l: Listing = serde_json::from_str(
            r#"{"root":"/p/content","dirs":["scenes"],"files":[{"path":"scenes/a.scene.toml"},{"path":"scenes/b.scene.toml"}],
               "thumbnails":{"scenes/b.scene.toml":{"file":"b.png","kind":"scene"}}}"#,
        )
        .unwrap();
        let ctx = egui::Context::default();
        let (mut previews, mut reads) = (Previews::default(), Vec::new());
        let mut picker = AssetPicker { folder: "scenes".into(), filter: String::new() };
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                icons::install(ui.ctx());
                picker.ui(ui, &l, "scene", "", "scenes/a.scene.toml", &mut previews, &mut reads);
            });
            output.textures_delta.clear();
        }
        assert_eq!(reads, ["@thumbnails/b.png"]);
    }

    /// The button in a field opens its asset (and not the picker); one
    /// that isn't there has none.
    #[test]
    fn a_fields_button_opens_its_asset() {
        let l = listing();
        for (value, opened) in [("meshes/cube.mesh.toml", Some("meshes/cube.mesh.toml")), ("meshes/gone.mesh.toml", None)] {
            let ctx = egui::Context::default();
            let (mut previews, mut reads) = (Previews::default(), Vec::new());
            let (mut open, mut at, mut popup) = (None, egui::Pos2::ZERO, false);
            let mut frame = |events: Vec<egui::Event>| {
                let mut output = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
                    icons::install(ui.ctx());
                    let field = asset_field(ui, value, None, "scenes/a.scene.toml", &l, &mut previews, &mut reads, None);
                    at = field.response.rect.center();
                    open = open.take().or(field.open);
                    popup = egui::Popup::is_any_open(ui.ctx());
                });
                output.textures_delta.clear();
                let button = output.shapes.iter().find_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) if text.galley.text() == icons::LINK_EXTERNAL.to_string() => {
                        Some(text.visual_bounding_rect().center())
                    }
                    _ => None,
                });
                button.unwrap_or(at)
            };
            let at = frame(vec![]);
            let button = |pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
            for event in [egui::Event::PointerMoved(at), button(true), button(false)] {
                frame(vec![event]);
            }
            frame(vec![]);
            assert_eq!(open.as_deref(), opened);
            assert_eq!(popup, opened.is_none(), "missing: the click is the field's, to choose another");
        }
    }
}
