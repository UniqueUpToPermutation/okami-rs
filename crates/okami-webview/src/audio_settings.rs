//! The **Audio Settings** in Properties (docs/design/audio.md): the device
//! sound plays on, and the project's buses with their filters in order, read
//! from `config/audio.toml`'s text and edited in it.

use egui::{ComboBox, DragValue, RichText, Ui};
use okami_ui::icons;
use toml_edit::{Array, DocumentMut, InlineTable, Item, TableLike, Value};

use crate::{
    project_settings::table_at,
    render_layers::{array_in, insert, remove_at},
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

/// What the page changed.
#[derive(Debug, Clone, PartialEq)]
enum Change {
    Device(String),
    AddBus(String),
    RemoveBus(String),
    Volume(String, f64),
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
        Change::Volume(bus, db) => set(doc, &["buses", bus], "volume_db", (*db).into()),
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

/// The page's fields being typed in or dragged.
#[derive(Default)]
pub struct AudioPage {
    device: Option<String>,
    new_bus: String,
    /// The number being typed or dragged, until it's let go: whose, and what it's at.
    dragged: Option<(String, f64)>,
}

impl AudioPage {
    /// The page; the file's new text, if something was changed.
    pub fn ui(&mut self, ui: &mut Ui, doc: &DocumentMut) -> Option<String> {
        let audio = Audio::read(doc);
        let mut change = None;
        ui.weak("Heard the next time the game starts. For ▶ in the scene editor, close and reopen the project's scenes.");
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new("Output").strong()).id_salt("audio output").default_open(true).show(ui, |ui| {
            ui.horizontal(|ui| {
                let tip = "Where sound plays: `default`, the system's; `none`, silent; or part of a device's name (`Headphones`).";
                ui.label("Device").on_hover_text(tip);
                let mut typed = self.device.clone().unwrap_or_else(|| audio.device.clone());
                let field = ui.add(egui::TextEdit::singleline(&mut typed).desired_width(180.0)).on_hover_text(tip);
                if field.changed() {
                    self.device = Some(typed);
                }
                if !field.has_focus()
                    && let Some(typed) = self.device.take()
                {
                    let typed = typed.trim();
                    let device = if typed.is_empty() { DEFAULT_DEVICE } else { typed };
                    if device != audio.device {
                        change = Some(Change::Device(device.into()));
                    }
                }
            });
        });
        egui::CollapsingHeader::new(RichText::new("Buses").strong()).id_salt("audio buses").default_open(true).show(ui, |ui| {
            ui.weak("A Sound names the bus it plays on. A bus's sound goes through its filters, from the top, then its volume, into another bus.");
            for bus in &audio.buses {
                ui.add_space(4.0);
                ui.group(|ui| {
                    ui.set_width(ui.available_width());
                    self.bus_ui(ui, &audio, bus, &mut change);
                });
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let field = ui.add(egui::TextEdit::singleline(&mut self.new_bus).hint_text("new bus").desired_width(140.0));
                let name = self.new_bus.trim().to_owned();
                let problem = bus_name_problem(&name, &audio);
                let good = problem.is_none();
                let add = ui.add_enabled(good, egui::Button::new("Add")).on_disabled_hover_text(problem.unwrap_or_default());
                if add.clicked() || (field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && good) {
                    self.new_bus.clear();
                    change = Some(Change::AddBus(name));
                }
            });
        });
        let mut doc = doc.clone();
        edit(&mut doc, &change?);
        Some(doc.to_string())
    }

    fn bus_ui(&mut self, ui: &mut Ui, audio: &Audio, bus: &Bus, change: &mut Option<Change>) {
        let name = &bus.name;
        ui.horizontal(|ui| {
            // A mixer's faders; the speakers for what they play.
            let icon = if name == MASTER { "unmute" } else { "settings" };
            if let Some(icon) = icons::by_name(icon) {
                ui.label(icon.to_string());
            }
            ui.strong(name);
            if name == MASTER {
                ui.weak("what the speakers play");
            } else {
                let remove = ui.small_button(icons::CLOSE.to_string());
                if remove.on_hover_text(format!("Remove bus `{name}` (what plays on it, or goes into it, goes to `{MASTER}`)")).clicked() {
                    *change = Some(Change::RemoveBus(name.clone()));
                }
            }
        });
        let listener = bus.filters.first().is_some_and(|f| is_listener(&f.kind));
        for (i, filter) in bus.filters.iter().enumerate() {
            let kind = KINDS.iter().find(|k| k.name == filter.kind);
            ui.horizontal_wrapped(|ui| {
                let up = i > usize::from(listener);
                let button = ui.add_enabled(up, egui::Button::new(icons::ARROW_UP.to_string()).small());
                if button.on_hover_text("Before the one above").clicked() {
                    *change = Some(Change::FilterUp(name.clone(), i));
                }
                if ui.small_button(icons::CLOSE.to_string()).on_hover_text("Remove this filter").clicked() {
                    *change = Some(Change::RemoveFilter(name.clone(), i));
                }
                let Some(kind) = kind else {
                    ui.colored_label(ui.visuals().warn_fg_color, format!("{} no filter `{}`", icons::WARNING, filter.kind));
                    return;
                };
                ui.label(kind.title).on_hover_text(kind.doc);
                for param in kind.params {
                    let value = filter.given.iter().find(|(n, _)| n == param.name).map_or(param.default, |(_, v)| *v);
                    if let Some(value) = self.number_ui(ui, format!("{name}/{i}/{}", param.name), value, param) {
                        *change = Some(Change::Set(name.clone(), i, param.name, value));
                    }
                }
            });
        }
        ui.horizontal(|ui| {
            ui.menu_button(format!("{} Filter", icons::ADD), |ui| {
                for kind in KINDS {
                    if ui.button(kind.title).on_hover_text(kind.doc).clicked() {
                        *change = Some(Change::AddFilter(name.clone(), kind.name));
                        ui.close();
                    }
                }
            });
            ui.label("Volume").on_hover_text("0: as it is; -6: about half as loud; -60: silent (`volume_db`)");
            let volume = Param { name: "volume_db", range: VOLUME, default: 0.0, unit: " dB" };
            if let Some(db) = self.number_ui(ui, format!("{name}/volume"), bus.volume_db, &volume) {
                *change = Some(Change::Volume(name.clone(), db));
            }
            if name != MASTER {
                ui.label("into");
                let output = bus.output.as_deref().unwrap_or(MASTER);
                ComboBox::from_id_salt(("bus output", name)).selected_text(output).width(80.0).show_ui(ui, |ui| {
                    // Not one it's in itself: sound would go round.
                    for to in audio.buses.iter().filter(|to| !audio.reaches(&to.name, name)) {
                        if ui.selectable_label(to.name == output, &to.name).clicked() && to.name != output {
                            *change = Some(Change::Output(name.clone(), to.name.clone()));
                        }
                    }
                });
            }
        });
    }

    /// A number to drag or type; what it's become once it's let go (one edit,
    /// and one undo, not one a pixel). `id` says whose it is.
    fn number_ui(&mut self, ui: &mut Ui, id: String, now: f64, param: &Param) -> Option<f64> {
        let mut value = self.dragged.as_ref().filter(|(of, _)| *of == id).map_or(now, |(_, value)| *value);
        let (low, high) = (*param.range.start(), *param.range.end());
        // Frequencies are felt by their ratios.
        let speed = if high > 1000.0 { value.abs().max(low) * 0.01 } else { (high - low) * 0.005 };
        let drag = DragValue::new(&mut value).range(param.range.clone()).speed(speed).max_decimals(2).suffix(param.unit);
        let named = if param.name == "volume_db" { String::new() } else { format!("{} ", param.name) };
        let drag = ui.add(drag.prefix(named).update_while_editing(false));
        if drag.changed() {
            self.dragged = Some((id.clone(), value));
        }
        if drag.dragged() || drag.has_focus() || self.dragged.as_ref().is_none_or(|(of, _)| *of != id) {
            return None;
        }
        let (_, value) = self.dragged.take()?;
        // As it's shown.
        let value = (value * 100.0).round() / 100.0;
        (value != now).then_some(value)
    }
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

    #[test]
    fn a_bus_added_and_removed() {
        let music = change(FILE, Change::AddBus("music".into()));
        assert!(music.ends_with("\n[buses.music]\n"), "{music}");
        assert_eq!(change("", Change::AddBus("music".into())), "[buses.music]\n");
        let quiet = change(&music, Change::Volume("music".into(), -6.0));
        assert!(quiet.ends_with("[buses.music]\nvolume_db = -6.0\n"), "{quiet}");
        assert!(change("", Change::Volume(MASTER.into(), -6.0)).contains("[buses.master]\nvolume_db = -6.0"));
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
        assert!(["unmute", "settings"].iter().all(|name| icons::by_name(name).is_some()));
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
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| assert_eq!(page.ui(ui, &doc), None));
            out.textures_delta.clear();
        }
    }
}
