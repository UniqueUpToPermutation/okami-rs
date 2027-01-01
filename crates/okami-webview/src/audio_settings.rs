//! The **Audio Settings** in Properties (docs/design/audio.md): the device
//! sound plays on, and the project's buses with their filters in order, read
//! from `config/audio.toml`'s text and edited in it. Or a profile's
//! (`config/profiles/audio/<name>.toml`): the same, with what it changes over them.

use egui::{Align, ComboBox, Label, Layout, RichText, Ui, collapsing_header::CollapsingState};
use okami_ui::{NumberLook, humanize, icons, modify_toggle};
use toml_edit::{Array, DocumentMut, InlineTable, Item, TableLike, Value};

use crate::{
    project_settings::{remove, table_at},
    render_layers::{array_in, insert, remove_at},
    settings_ui::{self, Dragged, Form, Hovered, INDENT},
};

/// The bus there always is, which the speakers play (okami-audio's `MASTER`:
/// it doesn't build for this one's web page, so a test compares the two).
const MASTER: &str = "master";
/// The system's device; and none.
const DEFAULT_DEVICE: &str = "default";
/// What a bus's volume goes between, in dB: silent, to four times as loud.
const VOLUME: std::ops::RangeInclusive<f64> = -60.0..=12.0;

/// A number of a filter.
struct Param {
    name: &'static str,
    range: std::ops::RangeInclusive<f64>,
    /// What it is when it's left out.
    default: f64,
    unit: &'static str,
}

/// A kind of filter a bus can have (okami-audio's `Filter`).
struct Kind {
    /// `kind = "..."`.
    name: &'static str,
    title: &'static str,
    doc: &'static str,
    params: &'static [Param],
}

const KINDS: &[Kind] = &[
    Kind { name: "listener_3d", title: "3D listener", doc: "Places each sound around the scene's Listener3D. Always the first.", params: &[] },
    Kind { name: "listener_2d", title: "2D listener", doc: "Places each sound around the scene's Listener2D. Always the first.", params: &[] },
    Kind { name: "gain", title: "Gain", doc: "Louder, or quieter.", params: &[Param { name: "db", range: VOLUME, default: -6.0, unit: " dB" }] },
    Kind {
        name: "low_pass",
        title: "Low-pass",
        doc: "Muffles: takes away what's above the cutoff.",
        params: &[
            Param { name: "cutoff", range: 20.0..=20_000.0, default: 2_500.0, unit: " Hz" },
            Param { name: "resonance", range: 0.0..=1.0, default: 0.3, unit: "" },
        ],
    },
    Kind {
        name: "delay",
        title: "Delay",
        doc: "Echoes.",
        params: &[
            Param { name: "time", range: 0.01..=2.0, default: 0.35, unit: " s" },
            Param { name: "feedback", range: 0.0..=0.95, default: 0.4, unit: "" },
            Param { name: "mix", range: 0.0..=1.0, default: 0.3, unit: "" },
        ],
    },
];

fn is_listener(kind: &str) -> bool {
    kind.starts_with("listener_")
}

/// The settings as the file has them.
#[derive(Debug, PartialEq)]
struct Audio {
    device: String,
    /// In the file's order, `master` last.
    buses: Vec<Bus>,
}

#[derive(Debug, Default, PartialEq)]
struct Bus {
    name: String,
    volume_db: f64,
    muted: bool,
    /// Its own, if it's given one.
    icon: Option<String>,
    /// `None`: `master`.
    output: Option<String>,
    filters: Vec<Filter>,
}

#[derive(Debug, PartialEq)]
struct Filter {
    kind: String,
    /// The numbers given.
    given: Vec<(String, f64)>,
}

/// What a profile can set of the project's: each has a pencil.
#[derive(Debug, Clone, PartialEq)]
enum Part {
    Device,
    /// Of this bus: `muted`, `filters` (all of them), `volume_db` or `output`.
    Bus(String, &'static str),
}

/// What the page changed.
#[derive(Debug, Clone, PartialEq)]
enum Change {
    Device(String),
    AddBus(String),
    RemoveBus(String),
    /// In a profile: this is set there (to what it is now), or as in the project's settings.
    Modify(Part, bool),
    Volume(String, f64),
    Mute(String, bool),
    /// `None`: as one without its own.
    Icon(String, Option<&'static str>),
    /// `master`: into it, as when it's left out.
    Output(String, String),
    AddFilter(String, &'static str),
    RemoveFilter(String, usize),
    /// Before the one before it.
    FilterUp(String, usize),
    /// A filter's number.
    Set(String, usize, &'static str, f64),
}

fn number(item: &Item) -> Option<f64> {
    item.as_float().or_else(|| Some(item.as_integer()? as f64))
}

impl Filter {
    fn read(table: &dyn TableLike) -> Self {
        let kind = table.get("kind").and_then(Item::as_str).unwrap_or_default().to_owned();
        Self { kind, given: table.iter().filter_map(|(k, v)| Some((k.to_owned(), number(v)?))).collect() }
    }
}

impl Audio {
    fn read(doc: &DocumentMut) -> Self {
        let mut buses: Vec<Bus> = Vec::new();
        for (name, item) in doc.get("buses").and_then(Item::as_table_like).into_iter().flat_map(|t| t.iter()) {
            let filters = match item.get("filters") {
                Some(Item::ArrayOfTables(tables)) => tables.iter().map(|t| Filter::read(t)).collect(),
                Some(item) => item.as_array().into_iter().flatten().filter_map(|v| Some(Filter::read(v.as_inline_table()?))).collect(),
                None => Vec::new(),
            };
            buses.push(Bus {
                name: name.to_owned(),
                volume_db: item.get("volume_db").and_then(number).unwrap_or(0.0),
                muted: item.get("muted").and_then(Item::as_bool).unwrap_or(false),
                icon: item.get("icon").and_then(Item::as_str).map(str::to_owned),
                output: item.get("output").and_then(Item::as_str).map(str::to_owned),
                filters,
            });
        }
        let master = buses.iter().position(|b| b.name == MASTER).map(|at| buses.remove(at));
        buses.push(master.unwrap_or_else(|| Bus { name: MASTER.into(), ..Bus::default() }));
        Self { device: doc.get("device").and_then(Item::as_str).unwrap_or(DEFAULT_DEVICE).to_owned(), buses }
    }

    /// Whether what's in bus `from` ends up in bus `to` (or is it).
    fn reaches(&self, from: &str, to: &str) -> bool {
        let mut at = from;
        // (A loop, written by hand, ends too.)
        for _ in 0..=self.buses.len() {
            if at == to {
                return true;
            }
            let Some(bus) = self.buses.iter().find(|b| b.name == at && b.name != MASTER) else { return false };
            at = bus.output.as_deref().unwrap_or(MASTER);
        }
        false
    }
}

/// What `over` says, over `under`: tables into each other, the rest in its
/// place (okami-engine's `overlay`, by which a profile is read).
fn overlay(under: &mut dyn TableLike, over: &dyn TableLike) {
    for (key, item) in over.iter() {
        match (under.get_mut(key).and_then(Item::as_table_like_mut), item.as_table_like()) {
            (Some(under), Some(over)) => overlay(under, over),
            _ => _ = under.insert(key, item.clone()),
        }
    }
}

/// What `doc` says of bus `name`.
fn bus_item<'a>(doc: &'a DocumentMut, name: &str, key: &str) -> Option<&'a Item> {
    doc.get("buses")?.get(name)?.get(key)
}

/// Whether bus `name` is the project's, not one a profile over `base` adds.
/// (The master always is, named there or not.)
fn inherited(base: &DocumentMut, name: &str) -> bool {
    name == MASTER || base.get("buses").and_then(|buses| buses.get(name)).is_some()
}

/// `change` written into a profile's file, which goes over `base`.
fn edit_profile(doc: &mut DocumentMut, base: &DocumentMut, change: &Change) {
    match change {
        Change::Modify(Part::Device, true) => {
            let device = base.get("device").cloned().unwrap_or_else(|| Item::Value(DEFAULT_DEVICE.into()));
            doc.insert("device", device);
        }
        Change::Modify(Part::Device, false) => _ = doc.remove("device"),
        Change::Modify(Part::Bus(bus, key), true) => {
            let now = bus_item(base, bus, key).cloned().unwrap_or_else(|| {
                Item::Value(match *key {
                    "filters" => Array::new().into(),
                    "output" => MASTER.into(),
                    "muted" => false.into(),
                    _ => 0.0.into(),
                })
            });
            table_at(doc, &["buses", bus]).insert(key, now);
        }
        Change::Modify(Part::Bus(bus, key), false) => _ = remove(doc.as_table_mut(), &["buses".into(), bus.clone()], key),
        // Left out, it would be the project's.
        Change::Mute(bus, false) if inherited(base, bus) => _ = table_at(doc, &["buses", bus]).insert("muted", Item::Value(false.into())),
        Change::Output(bus, output) if output == MASTER && inherited(base, bus) => {
            table_at(doc, &["buses", bus]).insert("output", Item::Value(MASTER.into()));
        }
        Change::AddFilter(bus, _) | Change::RemoveFilter(bus, _) | Change::FilterUp(bus, _) | Change::Set(bus, ..) => {
            // A list goes in the place of the project's whole: its own copy.
            let projects = bus_item(base, bus, "filters");
            if let Some(filters) = projects
                && bus_item(doc, bus, "filters").is_none()
            {
                table_at(doc, &["buses", bus]).insert("filters", filters.clone());
            }
            edit(doc, change);
            if inherited(base, bus) && bus_item(doc, bus, "filters").is_none() {
                table_at(doc, &["buses", bus]).insert("filters", Item::Value(Array::new().into()));
            }
        }
        _ => edit(doc, change),
    }
}

/// The buses `text` (`config/audio.toml`) names, `master` last. One that
/// doesn't read: only that.
pub(crate) fn bus_names(text: &str) -> Vec<String> {
    let doc = text.parse::<DocumentMut>().unwrap_or_default();
    Audio::read(&doc).buses.into_iter().map(|bus| bus.name).collect()
}

/// `change` written into the file.
fn edit(doc: &mut DocumentMut, change: &Change) {
    let set = |doc: &mut DocumentMut, path: &[&str], name: &str, value: Value| {
        let table = table_at(doc, path);
        match table.get_mut(name).and_then(Item::as_value_mut) {
            Some(old) => replace(old, value),
            None => _ = table.insert(name, Item::Value(value)),
        }
    };
    match change {
        Change::Device(device) => set(doc, &[], "device", device.as_str().into()),
        Change::AddBus(name) => _ = table_at(doc, &["buses", name]),
        Change::RemoveBus(name) => {
            let buses = table_at(doc, &["buses"]);
            buses.set_implicit(true);
            buses.remove(name);
            // What went into it goes to the master.
            for (_, bus) in buses.iter_mut() {
                if let Some(bus) = bus.as_table_like_mut()
                    && bus.get("output").and_then(Item::as_str) == Some(name)
                {
                    bus.remove("output");
                }
            }
            if buses.is_empty() {
                doc.remove("buses");
            }
        }
        // (Nothing it goes back to.)
        Change::Modify(..) => {}
        Change::Volume(bus, db) => set(doc, &["buses", bus], "volume_db", (*db).into()),
        Change::Mute(bus, true) => set(doc, &["buses", bus], "muted", true.into()),
        Change::Mute(bus, false) => _ = table_at(doc, &["buses", bus]).remove("muted"),
        Change::Icon(bus, Some(icon)) => set(doc, &["buses", bus], "icon", (*icon).into()),
        Change::Icon(bus, None) => _ = table_at(doc, &["buses", bus]).remove("icon"),
        Change::Output(bus, output) if output == MASTER => _ = table_at(doc, &["buses", bus]).remove("output"),
        Change::Output(bus, output) => set(doc, &["buses", bus], "output", output.as_str().into()),
        Change::AddFilter(bus, kind) => {
            let filters = filters_of(doc, bus);
            let mut filter = InlineTable::new();
            filter.insert("kind", (*kind).into());
            let listens = filters.get(0).and_then(Value::as_inline_table).is_some_and(|f| is_listener(&Filter::read(f).kind));
            if !is_listener(kind) {
                insert(filters, filters.len(), filter.into());
            } else if listens {
                // One listener a bus: the other in its place.
                replace(filters.get_mut(0).expect("there's one"), filter.into());
            } else {
                insert(filters, 0, filter.into());
            }
        }
        Change::RemoveFilter(bus, at) => {
            let filters = filters_of(doc, bus);
            if *at < filters.len() {
                remove_at(filters, *at);
            }
            if filters.is_empty() {
                table_at(doc, &["buses", bus]).remove("filters");
            }
        }
        Change::FilterUp(bus, at) => {
            let filters = filters_of(doc, bus);
            if *at > 0 && *at < filters.len() {
                // The values alone: each line's place and spacing stay.
                let (mut above, mut below) = (filters.get(at - 1).cloned().expect("in it"), filters.get(*at).cloned().expect("in it"));
                std::mem::swap(above.decor_mut(), below.decor_mut());
                filters.replace_formatted(at - 1, below);
                filters.replace_formatted(*at, above);
            }
        }
        Change::Set(bus, at, name, value) => {
            let Some(filter) = filters_of(doc, bus).get_mut(*at).and_then(Value::as_inline_table_mut) else { return };
            match filter.get_mut(name) {
                Some(old) => replace(old, (*value).into()),
                None => {
                    // (The space before the `}` was the last one's.)
                    if let Some((_, last)) = filter.iter_mut().last() {
                        last.decor_mut().set_suffix("");
                    }
                    filter.insert(*name, (*value).into());
                }
            }
        }
    }
}

fn filters_of<'a>(doc: &'a mut DocumentMut, bus: &str) -> &'a mut Array {
    array_in(table_at(doc, &["buses", bus]), "filters", Array::new)
}

/// `old` becomes `value`; its comment and spacing stay.
fn replace(old: &mut Value, value: Value) {
    let decor = old.decor().clone();
    *old = value;
    *old.decor_mut() = decor;
}

/// Why `name` can't be a new bus, if it can't.
fn bus_name_problem(name: &str, audio: &Audio) -> Option<String> {
    if name.is_empty() {
        Some("Type its name".into())
    } else if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
        Some("A bus is letters, digits, `_` and `-`".into())
    } else if audio.buses.iter().any(|b| b.name == name) {
        Some(format!("There's a bus `{name}` already"))
    } else {
        None
    }
}

/// A profile (`own`) and the settings it goes over.
#[derive(Clone, Copy)]
struct Over<'a> {
    base: &'a DocumentMut,
    own: &'a DocumentMut,
}

/// Whether `part` can be edited: set by the profile (`over`), or there's
/// nothing it would inherit.
fn modified(over: Option<Over<'_>>, part: &Part) -> bool {
    over.is_none_or(|over| match part {
        Part::Device => over.own.contains_key("device"),
        Part::Bus(bus, key) => !inherited(over.base, bus) || bus_item(over.own, bus, key).is_some(),
    })
}

/// The pencil of `part`, where a profile inherits it.
fn pencil(ui: &mut Ui, over: Option<Over<'_>>, part: Part, change: &mut Option<Change>) {
    let Some(over) = over else { return };
    if matches!(&part, Part::Bus(bus, _) if !inherited(over.base, bus)) {
        return;
    }
    let on = modified(Some(over), &part);
    let hover = if on { "Stop modifying: as in the project's settings (removes it from this profile)" } else { "Modify: set it in this profile" };
    if modify_toggle(ui, on, hover) {
        *change = Some(Change::Modify(part, !on));
    }
}

/// When an edit counts, for the page's header.
pub(crate) const WHEN: (&str, &str) =
    ("On restart", "Heard the next time the game starts. For ▶ in the scene editor, close and reopen the project's scenes.");
/// What a profile's page is.
pub(crate) const PROFILE_INFO: &str =
    "What this profile changes of the project's settings, for the scenes that ask for it: with an AudioProfile component, on any entity. Click a pencil to set a value here.";

/// The page's fields being typed in or dragged.
#[derive(Default)]
pub struct AudioPage {
    device: Option<String>,
    new_bus: String,
    dragged: Dragged,
}

/// What a bus's card is drawn from.
#[derive(Clone, Copy)]
struct Shown<'a> {
    audio: &'a Audio,
    over: Option<Over<'a>>,
    form: Form,
}

impl AudioPage {
    /// The page; the file's new text, if something was changed. A profile's
    /// goes over `base`.
    pub fn ui(&mut self, ui: &mut Ui, doc: &DocumentMut, base: Option<&DocumentMut>) -> Option<String> {
        let whole = base.map(|base| {
            let mut whole = base.clone();
            overlay(whole.as_table_mut(), doc.as_table());
            whole
        });
        let audio = Audio::read(whole.as_ref().unwrap_or(doc));
        let over = base.map(|base| Over { base, own: doc });
        let shown = Shown { audio: &audio, over, form: Form::new(ui) };
        let mut change = None;
        settings_ui::section(ui, "Output", None, |_| {});
        self.device_ui(ui, shown, &mut change);
        let about = "A Sound names the bus it plays on. A bus's sound goes through its filters, from the top, then its volume, into another bus.";
        settings_ui::section(ui, "Buses", Some(about), |ui| {
            let problem = |name: &str| bus_name_problem(name, &audio);
            if let Some(name) = settings_ui::add_named(ui, "Add a bus", "New bus", &mut self.new_bus, problem) {
                change = Some(Change::AddBus(name));
            }
        });
        for bus in &audio.buses {
            settings_ui::card(ui, |ui| self.bus_ui(ui, shown, bus, &mut change));
            ui.add_space(4.0);
        }
        let mut doc = doc.clone();
        match base {
            Some(base) => edit_profile(&mut doc, base, &change?),
            None => edit(&mut doc, &change?),
        }
        Some(doc.to_string())
    }

    fn device_ui(&mut self, ui: &mut Ui, shown: Shown<'_>, change: &mut Option<Change>) {
        let now = &shown.audio.device;
        let mut typed = self.device.clone().unwrap_or_else(|| now.clone());
        let tip = "Where sound plays: `default`, the system's; `none`, silent; or part of a device's name (`Headphones`).";
        let note = shown.over.map(|_| "Only if the game starts with this profile: `[profiles]` in config/engine.toml. A scene asking for it doesn't change the device.");
        let field = part_row(ui, shown, Part::Device, ("Device", tip, note), change, |ui| {
            let width = ui.available_width();
            ui.add(egui::TextEdit::singleline(&mut typed).desired_width(width)).on_hover_text(tip)
        });
        if field.changed() {
            self.device = Some(typed);
        }
        if !field.has_focus()
            && let Some(typed) = self.device.take()
        {
            let typed = typed.trim();
            let device = if typed.is_empty() { DEFAULT_DEVICE } else { typed };
            if device != now {
                *change = Some(Change::Device(device.into()));
            }
        }
    }

    /// A bus's card: its name, and, unless it's closed, its settings.
    fn bus_ui(&mut self, ui: &mut Ui, shown: Shown<'_>, bus: &Bus, change: &mut Option<Change>) {
        let over = shown.over;
        let name = &bus.name;
        let inherits = over.map_or(name == MASTER, |over| inherited(over.base, name));
        let mut open = CollapsingState::load_with_default_open(ui.ctx(), ui.scope_id().with(("bus", name)), true);
        let row = Hovered::next(ui, ("bus row", name));
        if row.row.clicked() {
            open.toggle(ui);
        }
        let remove = || Some(Change::RemoveBus(name.clone()));
        ui.horizontal(|ui| {
            settings_ui::chevron(ui, open.is_open());
            // (A profile changes how it sounds, not how one of the project's looks.)
            if over.is_some() && inherits {
                ui.add(Label::new(bus_glyph(bus.icon.as_deref()).to_string()).selectable(false));
            } else if let Some(icon) = pick_icon(ui, bus) {
                *change = Some(Change::Icon(name.clone(), icon));
            }
            let text = RichText::new(name).strong();
            ui.add(Label::new(if bus.muted { text.weak() } else { text }).selectable(false));
            if name == MASTER {
                settings_ui::info(ui, "What the speakers play: every bus ends up in it.");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                mute_ui(ui, bus, over, change);
                // (One of the project's isn't a profile's to remove.)
                if !inherits {
                    let tip = format!("Remove this bus (what plays on it, or goes into it, goes to `{MASTER}`)");
                    if row.button(ui, icons::CLOSE, true, &tip) {
                        *change = remove();
                    }
                }
            });
        });
        if !inherits {
            row.row.context_menu(|ui| {
                if ui.button("Remove").clicked() {
                    *change = remove();
                }
            });
        }
        open.show_body_unindented(ui, |ui| {
            let volume = Param { name: "volume_db", range: VOLUME, default: 0.0, unit: " dB" };
            let tip = "0: as it is; -6: about half as loud; -60: silent (`volume_db`)";
            let part = Part::Bus(name.clone(), "volume_db");
            let db = part_row(ui, shown, part, ("Volume", tip, None), change, |ui| self.number_ui(ui, &format!("{name}/volume"), bus.volume_db, &volume));
            if let Some(db) = db {
                *change = Some(Change::Volume(name.clone(), db));
            }
            if name != MASTER {
                output_ui(ui, shown, bus, change);
            }
            self.filters_ui(ui, shown, bus, change);
        });
    }

    /// What a bus's sound goes through, each with its numbers below it.
    fn filters_ui(&mut self, ui: &mut Ui, shown: Shown<'_>, bus: &Bus, change: &mut Option<Change>) {
        let name = &bus.name;
        // (They're one list: modified all together.)
        let part = Part::Bus(name.clone(), "filters");
        let on = modified(shown.over, &part);
        let tip = "What the bus's sound goes through, in order, before its volume.";
        let added = part_row(ui, shown, part, ("Filters", tip, None), change, |ui| {
            if bus.filters.is_empty() {
                ui.weak("None");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), add_filter).inner
        });
        if let Some(kind) = added {
            *change = Some(Change::AddFilter(name.clone(), kind));
        }
        let listener = bus.filters.first().is_some_and(|f| is_listener(&f.kind));
        for (i, filter) in bus.filters.iter().enumerate() {
            let kind = KINDS.iter().find(|k| k.name == filter.kind);
            let params = kind.map_or(&[][..], |kind| kind.params);
            let mut open = CollapsingState::load_with_default_open(ui.ctx(), ui.scope_id().with(("filter", name, i)), true);
            let row = Hovered::next(ui, ("filter row", name, i));
            if row.row.clicked() && !params.is_empty() {
                open.toggle(ui);
            }
            let (up, down) = (i > usize::from(listener), i + 1 < bus.filters.len() && !(listener && i == 0));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.add_space(INDENT);
                if params.is_empty() {
                    ui.add_space(settings_ui::CHEVRON + 6.0);
                } else {
                    settings_ui::chevron(ui, open.is_open());
                }
                match kind {
                    Some(kind) => settings_ui::name(ui, kind.title, kind.doc, !on),
                    None => _ = ui.colored_label(ui.visuals().warn_fg_color, format!("{} no filter `{}`", icons::WARNING, filter.kind)),
                }
                if on {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if row.button(ui, icons::CLOSE, true, "Remove this filter") {
                            *change = Some(Change::RemoveFilter(name.clone(), i));
                        }
                        if row.button(ui, icons::ARROW_UP, up, "Before the one above") {
                            *change = Some(Change::FilterUp(name.clone(), i));
                        }
                    });
                }
            });
            if on {
                row.row.context_menu(|ui| {
                    if ui.add_enabled(up, egui::Button::new("Move Up")).clicked() {
                        *change = Some(Change::FilterUp(name.clone(), i));
                    }
                    if ui.add_enabled(down, egui::Button::new("Move Down")).clicked() {
                        *change = Some(Change::FilterUp(name.clone(), i + 1));
                    }
                    if ui.button("Remove").clicked() {
                        *change = Some(Change::RemoveFilter(name.clone(), i));
                    }
                });
            }
            open.show_body_unindented(ui, |ui| {
                for param in params {
                    let value = filter.given.iter().find(|(n, _)| n == param.name).map_or(param.default, |(_, v)| *v);
                    let label = |ui: &mut Ui| settings_ui::name(ui, &humanize(param.name), "", true);
                    let id = format!("{name}/{i}/{}", param.name);
                    let set = shown.form.row(ui, 2.25, label, |ui| ui.add_enabled_ui(on, |ui| self.number_ui(ui, &id, value, param)).inner);
                    if let Some(value) = set {
                        *change = Some(Change::Set(name.clone(), i, param.name, value));
                    }
                }
            });
        }
    }

    fn number_ui(&mut self, ui: &mut Ui, id: &str, now: f64, param: &Param) -> Option<f64> {
        // Frequencies are felt by their ratios.
        let ratios = *param.range.end() > 1000.0;
        let look = NumberLook { ratios, digits: if ratios { 0 } else { 2 }, unit: param.unit };
        self.dragged.number(ui, id, now, param.range.clone(), look)
    }
}

/// A row for something a profile can set: its pencil and name (with what
/// hovering it says, and what an ⓘ does), and `control`, off till it's set there.
fn part_row<R>(
    ui: &mut Ui,
    shown: Shown<'_>,
    part: Part,
    (name, tip, note): (&str, &str, Option<&str>),
    change: &mut Option<Change>,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    let on = modified(shown.over, &part);
    let label = |ui: &mut Ui| {
        pencil(ui, shown.over, part, change);
        settings_ui::name(ui, name, tip, !on);
        if let Some(note) = note {
            settings_ui::info(ui, note);
        }
    };
    shown.form.row(ui, 0.0, label, |ui| ui.add_enabled_ui(on, control).inner)
}

/// The bus another goes into.
fn output_ui(ui: &mut Ui, shown: Shown<'_>, bus: &Bus, change: &mut Option<Change>) {
    let (name, output) = (&bus.name, bus.output.as_deref().unwrap_or(MASTER));
    let part = Part::Bus(name.clone(), "output");
    let chosen = part_row(ui, shown, part, ("Output", "The bus this one's sound goes into (`output`)", None), change, |ui| {
        let mut chosen = None;
        let width = ui.available_width();
        let icon = |name: &str| shown.audio.buses.iter().find(|b| b.name == name).and_then(|b| b.icon.as_deref());
        let label = |name: &str| bus_label(name, icon(name));
        ComboBox::from_id_salt(("bus output", name)).selected_text(label(output)).width(width).show_ui(ui, |ui| {
            // Not one it's in itself: sound would go round.
            for to in shown.audio.buses.iter().filter(|to| !shown.audio.reaches(&to.name, name)) {
                if ui.selectable_label(to.name == output, label(&to.name)).clicked() && to.name != output {
                    chosen = Some(to.name.clone());
                }
            }
        });
        chosen
    });
    if let Some(to) = chosen {
        *change = Some(Change::Output(name.clone(), to));
    }
}

/// The icon of a bus that isn't given one: a mixer's sliders.
const BUS_ICON: &str = "settings";

/// Those to give one, a row at a time.
const BUS_ICONS: &[&str] = &[
    BUS_ICON, "music", "mic", "megaphone", "broadcast", "bell", "radio-tower", "pulse",
    "globe", "home", "map", "compass", "cloud", "flame", "sparkle-filled", "beaker",
    "person", "organization", "comment-discussion", "robot", "squirrel", "smiley", "bug", "eye",
    "game", "target", "shield", "key", "rocket", "gift", "star-full", "heart-filled",
    "window", "layout", "inbox", "layers", "combine", "record", "play", "tools",
];

/// A bus's icon: its own (`icon`), if the font has it.
fn bus_glyph(icon: Option<&str>) -> char {
    icon.or(Some(BUS_ICON)).and_then(icons::by_name).or_else(|| icons::by_name(BUS_ICON)).unwrap_or(icons::SYMBOL_ARRAY)
}

/// A bus where one's chosen: its icon, and its name as it's written.
pub(crate) fn bus_label(name: &str, icon: Option<&str>) -> String {
    format!("{}  {name}", bus_glyph(icon))
}

/// A bus's icon, clicked to give it another; the one picked.
fn pick_icon(ui: &mut Ui, bus: &Bus) -> Option<Option<&'static str>> {
    let button = settings_ui::icon_button(ui, bus_glyph(bus.icon.as_deref()), None).on_hover_text("Choose its icon (`icon`)");
    let mut picked = None;
    egui::Popup::menu(&button).show(|ui| {
        egui::Grid::new("bus icons").spacing([2.0, 2.0]).min_col_width(0.0).show(ui, |ui| {
            for row in BUS_ICONS.chunks(8) {
                for &name in row {
                    let now = bus.icon.as_deref().unwrap_or(BUS_ICON) == name;
                    let icon = RichText::new(bus_glyph(Some(name))).size(16.0);
                    let tip = if name == BUS_ICON { "The usual one" } else { name };
                    if ui.add(egui::Button::selectable(now, icon).min_size(egui::Vec2::splat(26.0))).on_hover_text(tip).clicked() && !now {
                        picked = Some((name != BUS_ICON).then_some(name));
                    }
                }
                ui.end_row();
            }
        });
    });
    picked
}

/// A bus's speaker, crossed out while it's muted: click to mute it or not.
/// (From the right: its pencil comes after it.)
fn mute_ui(ui: &mut Ui, bus: &Bus, over: Option<Over<'_>>, change: &mut Option<Change>) {
    let part = Part::Bus(bus.name.clone(), "muted");
    let on = modified(over, &part);
    let (icon, tip) = match bus.muted {
        true => ("mute", "Muted: silent, with all that goes into it. Its sounds stay on it. Click to hear it again."),
        false => ("unmute", "Mute this bus, with all that goes into it, whatever its volume (`muted`)"),
    };
    let color = bus.muted.then_some(ui.visuals().warn_fg_color);
    let speaker = ui.add_enabled_ui(on, |ui| settings_ui::icon_button(ui, icons::by_name(icon).unwrap_or(icons::CLOSE), color));
    if speaker.inner.on_hover_text(tip).on_disabled_hover_text("As in the project's settings: click the pencil to set it here").clicked() {
        *change = Some(Change::Mute(bus.name.clone(), !bus.muted));
    }
    pencil(ui, over, part, change);
}

/// The + that adds a filter: the kind picked.
fn add_filter(ui: &mut Ui) -> Option<&'static str> {
    let button = settings_ui::icon_button(ui, icons::ADD, None).on_hover_text("Add a filter");
    let mut picked = None;
    egui::Popup::menu(&button).show(|ui| {
        for kind in KINDS {
            if ui.button(kind.title).on_hover_text(kind.doc).clicked() {
                picked = Some(kind.name);
            }
        }
    });
    picked
}
#[cfg(test)]
mod tests {
    use super::*;

    fn change(text: &str, change: Change) -> String {
        let mut doc: DocumentMut = text.parse().unwrap();
        edit(&mut doc, &change);
        doc.to_string()
    }

    fn read(text: &str) -> Audio {
        Audio::read(&text.parse().unwrap())
    }

    const FILE: &str = r#"device = "default" # the system's

# In the world.
[buses.world]
filters = [
    { kind = "listener_3d" }, # placed
    { kind = "delay", time = 0.3 }, # an echo
]

[buses.steps]
output = "world"
"#;

    #[test]
    fn buses_are_read_the_master_always_there() {
        let audio = read(FILE);
        let names: Vec<_> = audio.buses.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["world", "steps", "master"]);
        assert_eq!(audio.buses[0].filters[1], Filter { kind: "delay".into(), given: vec![("time".into(), 0.3)] });
        assert!(audio.reaches("steps", "world") && audio.reaches("steps", "master") && !audio.reaches("world", "steps"));
        // Written another way, and a loop.
        let audio = read("buses = { a = { output = \"b\", volume_db = -3 }, b = { output = \"a\" } }\n");
        assert_eq!((audio.device.as_str(), audio.buses[0].volume_db), ("default", -3.0));
        assert!(!audio.reaches("a", "master"));
        assert_eq!(read("[[buses.a.filters]]\nkind = \"gain\"\n").buses[0].filters.len(), 1);
    }

    #[test]
    fn an_edit_leaves_the_rest_of_the_file_as_it_is() {
        let bus = || "world".to_owned();
        assert_eq!(change(FILE, Change::Device("none".into())), FILE.replace("\"default\" #", "\"none\" #"));
        assert_eq!(change("", Change::Device("none".into())), "device = \"none\"\n");
        assert_eq!(change(FILE, Change::Set(bus(), 1, "time", 0.5)), FILE.replace("0.3", "0.5"));
        assert_eq!(change(FILE, Change::Set(bus(), 1, "mix", 0.5)), FILE.replace("time = 0.3", "time = 0.3, mix = 0.5"));
        let gain = change(FILE, Change::AddFilter(bus(), "gain"));
        assert_eq!(gain, FILE.replace("# an echo\n", "# an echo\n    { kind = \"gain\" },\n"));
        assert_eq!(change(&gain, Change::RemoveFilter(bus(), 2)), FILE);
        let up = change(&gain, Change::FilterUp(bus(), 2));
        let kinds: Vec<_> = read(&up).buses.remove(0).filters.into_iter().map(|f| f.kind).collect();
        assert_eq!(kinds, ["listener_3d", "gain", "delay"]);
        // Another listener takes its place, at the front.
        let flat = change(FILE, Change::AddFilter(bus(), "listener_2d"));
        assert_eq!(flat, FILE.replace("listener_3d", "listener_2d"));
        let steps = change(FILE, Change::AddFilter("steps".into(), "delay"));
        let steps = change(&steps, Change::AddFilter("steps".into(), "listener_3d"));
        assert_eq!(read(&steps).buses[1].filters[0].kind, "listener_3d");
    }

    /// A profile's page shows the whole, and writes only what it changes.
    #[test]
    fn a_profile_says_only_what_it_changes() {
        let base: DocumentMut = FILE.parse().unwrap();
        let change = |own: &str, change: Change| {
            let mut doc: DocumentMut = own.parse().unwrap();
            edit_profile(&mut doc, &base, &change);
            let mut whole = base.clone();
            overlay(whole.as_table_mut(), doc.as_table());
            (doc.to_string(), Audio::read(&whole))
        };
        let bus = || "world".to_owned();
        let (own, whole) = change("", Change::Volume(bus(), -6.0));
        assert_eq!(own, "[buses.world]\nvolume_db = -6.0\n");
        assert_eq!((whole.buses[0].volume_db, whole.buses[0].filters.len(), whole.buses.len()), (-6.0, 2, 3));
        // The filters: all of them, then changed.
        let (own, whole) = change(&own, Change::Set(bus(), 1, "time", 0.9));
        assert!(!own.contains("device") && own.contains("volume_db = -6.0"), "{own}");
        assert_eq!(whole.buses[0].filters[1].given, [("time".to_owned(), 0.9)]);
        assert_eq!(whole.buses[0].filters[0].kind, "listener_3d");
        // Taken away, every one: none, not the project's.
        let (own, _) = change("", Change::RemoveFilter(bus(), 0));
        let (own, whole) = change(&own, Change::RemoveFilter(bus(), 0));
        assert!(whole.buses[0].filters.is_empty(), "{own}");
        let (own, whole) = change("", Change::Output("steps".into(), MASTER.into()));
        assert_eq!((own.as_str(), whole.buses[1].output.as_deref()), ("[buses.steps]\noutput = \"master\"\n", Some(MASTER)));
        // As the project has it again.
        let modify = |bus: &str, key, on| Change::Modify(Part::Bus(bus.into(), key), on);
        assert_eq!(change(&own, modify("steps", "output", false)).0, "");
        assert_eq!(change("device = \"none\"\n", Change::Modify(Part::Device, false)).0, "");
        // The pencil sets what it is already, until it's edited.
        let as_it_was = Audio::read(&base);
        let parts = [Part::Device, Part::Bus(bus(), "filters"), Part::Bus(bus(), "volume_db"), Part::Bus(bus(), "muted"), Part::Bus("steps".into(), "output"), Part::Bus(MASTER.into(), "filters")];
        for part in parts {
            let (own, whole) = change("", Change::Modify(part.clone(), true));
            assert!(!own.is_empty(), "{part:?}");
            assert_eq!(whole.buses, as_it_was.buses, "{own}");
            assert_eq!(change(&own, Change::Modify(part, false)).0, "");
        }
        // Still modified at what it would be anyway.
        let (own, _) = change("", modify("world", "output", true));
        assert_eq!(change(&own, Change::Output(bus(), MASTER.into())).0, "[buses.world]\noutput = \"master\"\n");
        // One the project mutes, heard in this profile.
        let (own, whole) = change("", Change::Mute(bus(), true));
        assert!(own == "[buses.world]\nmuted = true\n" && whole.buses[0].muted, "{own}");
        assert_eq!(change(&own, Change::Mute(bus(), false)).0, "[buses.world]\nmuted = false\n");
        // A bus of its own.
        let (own, whole) = change("", Change::AddBus("cave".into()));
        assert!(whole.buses.iter().any(|b| b.name == "cave"));
        assert_eq!(change(&own, Change::RemoveBus("cave".into())).0, "");
    }

    #[test]
    fn a_bus_added_and_removed() {
        let music = change(FILE, Change::AddBus("music".into()));
        assert!(music.ends_with("\n[buses.music]\n"), "{music}");
        assert_eq!(change("", Change::AddBus("music".into())), "[buses.music]\n");
        let quiet = change(&music, Change::Volume("music".into(), -6.0));
        assert!(quiet.ends_with("[buses.music]\nvolume_db = -6.0\n"), "{quiet}");
        assert!(change("", Change::Volume(MASTER.into(), -6.0)).contains("[buses.master]\nvolume_db = -6.0"));
        let muted = change(&music, Change::Mute("music".into(), true));
        assert!(muted.ends_with("[buses.music]\nmuted = true\n") && read(&muted).buses[2].muted, "{muted}");
        assert_eq!(change(&muted, Change::Mute("music".into(), false)), music);
        // What went into one removed goes to the master.
        let gone = read(&change(FILE, Change::RemoveBus("world".into())));
        assert_eq!((gone.buses[0].name.as_str(), &gone.buses[0].output), ("steps", &None));
        assert_eq!(change("[buses.a]\n", Change::RemoveBus("a".into())), "");
        let into = change(&music, Change::Output("music".into(), "world".into()));
        assert!(into.ends_with("output = \"world\"\n"));
        assert_eq!(change(&into, Change::Output("music".into(), MASTER.into())), music);
        // Inline tables aren't lost.
        let inline = change("buses = { a = { volume_db = 2.0 } }\n", Change::AddBus("b".into()));
        assert_eq!(read(&inline).buses.iter().map(|b| b.volume_db).collect::<Vec<_>>(), [2.0, 0.0, 0.0], "{inline}");
        assert!(bus_name_problem("master", &read("")).is_some() && bus_name_problem("a b", &read("")).is_some());
    }

    #[test]
    fn the_buses_icons_are_in_the_font() {
        assert!(["unmute", "mute"].iter().chain(BUS_ICONS).all(|name| icons::by_name(name).is_some()));
        // One it hasn't (written by hand) is the usual one.
        assert_eq!((bus_glyph(Some("trombone")), bus_glyph(None)), (bus_glyph(Some(BUS_ICON)), bus_glyph(Some(BUS_ICON))));
    }

    #[test]
    fn a_bus_is_given_an_icon() {
        let text = change("[buses.world]\n", Change::Icon("world".into(), Some("globe")));
        assert_eq!(text, "[buses.world]\nicon = \"globe\"\n");
        assert_eq!(read(&text).buses[0].icon.as_deref(), Some("globe"));
        toml::from_str::<std::collections::BTreeMap<String, okami_audio::Buses>>(&text).unwrap(); // the engine reads it
        assert_eq!(change(&text, Change::Icon("world".into(), None)), "[buses.world]\n");
    }

    /// This table of filters is the audio engine's.
    #[test]
    fn the_filters_are_the_engines() {
        use okami_audio::NodeDesc;
        assert_eq!(MASTER, okami_audio::MASTER);
        let node = |name: &str| match name {
            "gain" => Some(NodeDesc::Gain),
            "low_pass" => Some(NodeDesc::LowPass),
            "delay" => Some(NodeDesc::Delay),
            _ => None,
        };
        for kind in KINDS {
            let mut text = format!("kind = \"{}\"\n", kind.name);
            kind.params.iter().for_each(|p| text.push_str(&format!("{} = {:?}\n", p.name, p.default)));
            toml::from_str::<okami_audio::Filter>(&text).unwrap();
            let params = node(kind.name).map_or(&[][..], |n| n.params());
            assert_eq!(params.len(), kind.params.len(), "{}", kind.name);
            for (engine, here) in params.iter().zip(kind.params) {
                assert_eq!((&*engine.name, &*engine.unit), (here.name, here.unit));
                let numbers = [*here.range.start(), *here.range.end(), here.default].map(|n| n as f32);
                assert_eq!([engine.min, engine.max, engine.default], numbers, "{} {}", kind.name, here.name);
            }
        }
    }

    /// Every part of the page drawn, and nothing edited by that.
    #[test]
    fn the_page_shows() {
        let ctx = egui::Context::default();
        okami_ui::icons::install(&ctx);
        let doc: DocumentMut = FILE.parse().unwrap();
        let mut page = AudioPage::default();
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| assert_eq!(page.ui(ui, &doc, None), None));
            out.textures_delta.clear();
            let profile: DocumentMut = "[buses.world]\nvolume_db = -6\n[buses.cave]\n".parse().unwrap();
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| assert_eq!(page.ui(ui, &profile, Some(&doc)), None));
            out.textures_delta.clear();
        }
    }

    /// A slider dragged is one edit, made when it's let go.
    #[test]
    fn a_drag_is_one_edit() {
        let ctx = egui::Context::default();
        okami_ui::icons::install(&ctx);
        let doc: DocumentMut = "[buses.world]\n".parse().unwrap();
        let mut page = AudioPage::default();
        let mut frame = |events: Vec<egui::Event>| {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(400.0, 600.0)));
            let mut edit = None;
            let input = egui::RawInput { screen_rect, events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| edit = page.ui(ui, &doc, None).or(edit.take()));
            out.textures_delta.clear();
            edit
        };
        let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
        frame(Vec::new());
        // Down the sliders' column, till it's the volume's.
        let dragged = (0..300).step_by(4).find_map(|y| {
            let at = |x: f32| egui::pos2(x, y as f32);
            let mut early = frame(vec![egui::Event::PointerMoved(at(200.0))]);
            early = early.or(frame(vec![button(at(200.0), true)]));
            for x in [210.0, 220.0, 230.0] {
                early = early.or(frame(vec![egui::Event::PointerMoved(at(x))]));
            }
            assert_eq!(early, None, "not while it's held");
            let edit = frame(vec![button(at(230.0), false)]).or(frame(Vec::new()));
            // (A menu it opened instead, closed.)
            frame(vec![egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() }]);
            edit
        });
        let text = dragged.expect("the slider was dragged");
        assert!(text.starts_with("[buses.world]\nvolume_db = "), "{text}");
        assert_eq!(frame(Vec::new()), None, "once");
    }
}
