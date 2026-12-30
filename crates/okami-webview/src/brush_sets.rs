//! The brush sets of an entity's `BrushSets` (`okami_sim::brush::BrushSets`):
//! a row per set it names, ✕ to take it away, and a button to add one of
//! those there are: the game's (the extension says them), and those made in
//! content (from the content folder's listing). A set the entity always has
//! (a CSG object's `material brushes`) is a row that can't be taken away: it
//! isn't in the file.

use egui::{Align2, Color32, FontId, Rect, RichText, Sense, StrokeKind, Ui, Vec2, pos2, vec2};
use okami_ui::icons;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::assets::{self, Listing, add_button};
use crate::content::{asset_name, file_name, generated_kind, output_name};

/// What there is to add to a `sets` field (the extension's `withSetOptions`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SetOptions {
    /// The game's brush sets.
    #[serde(default)]
    pub names: Vec<String>,
    /// The sets it always has, never written: shown first, locked.
    #[serde(default)]
    pub built_in: Vec<String>,
    /// Sets made in content too (a pixel grid's).
    #[serde(default)]
    pub content: bool,
    /// The game's sets it can't use, by what they're for: counted under the
    /// list, so one missing from it isn't a riddle.
    #[serde(default)]
    pub elsewhere: Vec<Elsewhere>,
}

/// Brush sets for something else than the entity.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Elsewhere {
    /// What they're for (`voxel grids`).
    pub what: String,
    pub names: Vec<String>,
}

/// The sets made in content, as a grid names them (`tiles.brushes.toml`; an
/// output of a file of several, `level.gen.toml#tiles.brushes`).
fn made_in_content(listing: Option<&Listing>) -> impl Iterator<Item = String> {
    listing.into_iter().flat_map(|l| &l.outputs).filter(|o| o.kind == "brushes").map(|o| match generated_kind(&o.file) {
        Some("brushes") => o.file.clone(),
        _ => format!("{}#{}", o.file, o.name),
    })
}

/// The sets not in the list, by what they're for; content's are pixel grids'.
fn elsewhere(options: &SetOptions, listing: Option<&Listing>) -> Vec<Elsewhere> {
    let mut all = options.elsewhere.clone();
    let content: Vec<String> = if options.content { Vec::new() } else { made_in_content(listing).collect() };
    if !content.is_empty() {
        let what = "pixel grids";
        match all.iter_mut().find(|e| e.what == what) {
            Some(pixels) => pixels.names.extend(content),
            None => all.push(Elsewhere { what: what.to_owned(), names: content }),
        }
    }
    all
}

/// The sets a field's value names.
fn named(value: Option<&Value>) -> Vec<String> {
    let items = value.and_then(Value::as_array);
    items.map_or(Vec::new(), |items| items.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
}

/// The sets there are to add to `named`: the game's in their order, then
/// content's.
fn offered(options: &SetOptions, listing: Option<&Listing>, named: &[String]) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let content = made_in_content(listing.filter(|_| options.content));
    for name in options.names.iter().cloned().chain(content) {
        if !named.contains(&name) && !options.built_in.contains(&name) && !all.contains(&name) {
            all.push(name);
        }
    }
    all
}

fn list(names: impl IntoIterator<Item = String>) -> Value {
    Value::Array(names.into_iter().map(Value::String).collect())
}

/// How wide the rows and the button are, at most.
const WIDTH: f32 = 260.0;

/// How a set is shown: its icon and colour, its name, and a quieter word on
/// it. A set made in content by its generator's name, its path under it.
struct Look {
    icon: (char, Color32),
    name: String,
    note: Option<String>,
}

impl Look {
    fn of(set: &str) -> Self {
        // The Brush Palette's kind of thing, as a `.brushes.toml` file is drawn.
        let icon = assets::file_glyph("set.brushes.toml").unwrap_or((icons::EDIT, Color32::GRAY));
        let (name, path) = match set.split_once('#') {
            Some((file, output)) => {
                let name = output_name(output, "brushes");
                (name, format!("{}#{name}", asset_name(file)))
            }
            None => (asset_name(file_name(set)), asset_name(set).to_owned()),
        };
        Self { icon, name: name.to_owned(), note: (name != path).then_some(path) }
    }

    /// The one a CSG object always has: a material's ball.
    fn built_in(set: &str) -> Self {
        let icon = assets::file_glyph("set.material.toml").unwrap_or((icons::CIRCLE_FILLED, Color32::GRAY));
        Self { icon, name: set.to_owned(), note: Some("Built in: the object's materials".to_owned()) }
    }
}

/// One set, on a row of its own: its icon, its name, the note under it, and
/// ✕ at the end if it can be taken away. Whether ✕ was clicked.
fn row(ui: &mut Ui, look: &Look, removable: bool, tip: &str) -> bool {
    let height = if look.note.is_some() { 38.0 } else { 26.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width().min(WIDTH), height), Sense::hover());
    let visuals = ui.visuals().clone();
    let painter = ui.painter_at(rect);
    painter.rect(rect, 4.0, visuals.extreme_bg_color, visuals.widgets.noninteractive.bg_stroke, StrokeKind::Inside);
    let (glyph, color) = look.icon;
    painter.text(pos2(rect.left() + 17.0, rect.center().y), Align2::CENTER_CENTER, glyph, FontId::proportional(16.0), color);
    let end = if removable { 30.0 } else { 8.0 };
    let (left, width) = (rect.left() + 34.0, rect.width() - 34.0 - end);
    let line = |text: &str, size: f32, color: Color32, middle: f32| {
        let galley = assets::elided(ui, text, FontId::proportional(size), color, width);
        painter.galley(pos2(left, middle - galley.size().y * 0.5), galley, color);
    };
    match &look.note {
        Some(note) => {
            line(&look.name, 13.5, visuals.strong_text_color(), rect.top() + 12.5);
            line(note, 11.0, visuals.weak_text_color(), rect.top() + 27.5);
        }
        None => line(&look.name, 13.5, visuals.strong_text_color(), rect.center().y),
    }
    response.on_hover_text(tip);
    if !removable {
        return false;
    }
    let close = Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), Vec2::splat(20.0));
    let button = egui::Button::new(icons::CLOSE.to_string()).small().frame_when_inactive(false);
    ui.put(close, button).on_hover_text("Take this brush set away").clicked()
}

/// The editor of a field of brush sets holding `value`: the new value, if
/// one was added or taken away.
pub fn sets_field(ui: &mut Ui, value: Option<&Value>, options: &SetOptions, listing: Option<&Listing>) -> Option<Value> {
    let named = named(value);
    let mut changed = None;
    ui.vertical(|ui| {
        for name in &options.built_in {
            row(ui, &Look::built_in(name), false, "Always there, made of the materials its faces use. Drop a material on a face to add one.");
        }
        for (i, name) in named.iter().enumerate() {
            if ui.push_id(i, |ui| row(ui, &Look::of(name), true, name)).inner {
                changed = Some(list(named.iter().enumerate().filter(|(k, _)| *k != i).map(|(_, n)| n.clone())));
            }
        }
        if named.is_empty() {
            ui.weak("None added: every brush is offered.");
        }
        let button = add_button(ui, icons::ADD, "Add brush set", ui.available_width().min(WIDTH));
        egui::Popup::menu(&button).show(|ui| {
            let offered = offered(options, listing, &named);
            if offered.is_empty() {
                ui.weak("No other brush sets for this.");
            }
            for name in offered {
                let Look { icon: (glyph, color), name: shown, .. } = Look::of(&name);
                let button = egui::Button::new((RichText::new(glyph).color(color), shown));
                if ui.add(button).on_hover_text(&name).clicked() {
                    changed = Some(list(named.iter().cloned().chain([name])));
                }
            }
            // Those it can't use: how many, and which on hover.
            let others = elsewhere(options, listing);
            if !others.is_empty() {
                ui.separator();
            }
            for Elsewhere { what, names } in others {
                let sets = if names.len() == 1 { "set" } else { "sets" };
                let text = RichText::new(format!("{} {sets} for {what} not shown", names.len())).weak();
                ui.add(egui::Label::new(text).extend()).on_hover_text(names.join("\n"));
            }
        });
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::Output;

    #[test]
    fn the_sets_to_add_are_those_it_lacks() {
        let output = |file: &str, name: &str, kind: &str| Output { file: file.into(), name: name.into(), kind: kind.into() };
        let listing = Listing {
            outputs: vec![
                output("platformer/tiles.brushes.toml", "tiles.brushes", "brushes"),
                output("level.gen.toml", "grass.brushes", "brushes"),
                output("level.gen.toml", "grass.material", "material"),
            ],
            ..Listing::default()
        };
        let options = SetOptions { names: vec!["maze".into(), "blocks".into()], built_in: vec![], content: true, elsewhere: vec![] };
        let maze = named(Some(&serde_json::json!(["maze"])));
        assert_eq!(offered(&options, Some(&listing), &maze), ["blocks", "platformer/tiles.brushes.toml", "level.gen.toml#grass.brushes"]);
        // One content already said by the helper, once.
        let known = SetOptions { names: vec!["platformer/tiles.brushes.toml".into()], ..options.clone() };
        assert_eq!(offered(&known, Some(&listing), &[]), ["platformer/tiles.brushes.toml", "level.gen.toml#grass.brushes"]);
        // A CSG object's: the face brushes' only, never the one it always has.
        let faces = SetOptions { names: vec!["material brushes".into(), "lamps".into()], built_in: vec!["material brushes".into()], content: false, elsewhere: vec![] };
        assert_eq!(offered(&faces, Some(&listing), &[]), ["lamps"]);
        // Content's are then told as pixel grids', with the game's.
        let others = |what: &str, names: &[&str]| Elsewhere { what: what.into(), names: names.iter().map(|n| n.to_string()).collect() };
        let content = ["platformer/tiles.brushes.toml", "level.gen.toml#grass.brushes"];
        assert_eq!(elsewhere(&faces, Some(&listing)), [others("pixel grids", &content)]);
        let told = SetOptions { elsewhere: vec![others("voxel grids", &["maze"]), others("pixel grids", &["tiles"])], ..faces };
        assert_eq!(elsewhere(&told, Some(&listing)), [others("voxel grids", &["maze"]), others("pixel grids", &["tiles", content[0], content[1]])]);
        assert_eq!(elsewhere(&options, Some(&listing)), [], "offered: not elsewhere");
    }

    #[test]
    fn a_set_made_in_content_is_shown_by_its_name_and_path() {
        let shown = |set: &str| (Look::of(set).name, Look::of(set).note);
        assert_eq!(shown("maze"), ("maze".into(), None));
        assert_eq!(shown("platformer/tiles.brushes.toml"), ("tiles".into(), Some("platformer/tiles".into())));
        assert_eq!(shown("levels/cave.gen.toml#rock.brushes"), ("rock".into(), Some("levels/cave#rock".into())));
    }

    /// Clicks ✕ and the button's list as a person does.
    #[test]
    fn sets_are_taken_away_and_added_by_clicks() {
        let ctx = egui::Context::default();
        let options = SetOptions { names: vec!["lamps".into(), "plants".into()], built_in: vec!["material brushes".into()], content: false, elsewhere: vec![] };
        let value = serde_json::json!(["lamps"]);
        // Each frame's text and where it's drawn, and what changed.
        let frame = |events: Vec<egui::Event>| {
            let mut changed = None;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 400.0))),
                events,
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                icons::install(ui.ctx());
                changed = sets_field(ui, Some(&value), &options, None);
            });
            output.textures_delta.clear();
            let texts: Vec<(String, egui::Pos2)> = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.pos + t.galley.size() * 0.5)),
                    _ => None,
                })
                .collect();
            (texts, changed)
        };
        let at = |texts: &[(String, egui::Pos2)], text: &str| {
            texts.iter().find(|(t, _)| t.contains(text)).unwrap_or_else(|| panic!("`{text}` in {texts:?}")).1
        };
        let click = |pos: egui::Pos2| {
            let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            frame(vec![egui::Event::PointerMoved(pos)]);
            let down = frame(vec![button(true)]).1;
            let up = frame(vec![button(false)]).1;
            let (texts, after) = frame(vec![]);
            (texts, down.or(up).or(after))
        };
        // Off everything: what's drawn.
        let (texts, changed) = click(egui::pos2(290.0, 390.0));
        assert_eq!(changed, None);
        at(&texts, "material brushes");
        assert_eq!(texts.iter().filter(|(t, _)| *t == icons::CLOSE.to_string()).count(), 1, "only the one it names goes");
        assert_eq!(click(at(&texts, &icons::CLOSE.to_string())).1, Some(serde_json::json!([])));
        let (open, changed) = click(at(&texts, "Add brush set"));
        assert_eq!(changed, None);
        assert_eq!(click(at(&open, "plants")).1, Some(serde_json::json!(["lamps", "plants"])));
    }
}
