//! A **particle effect** in the inspector (docs/design/particles.md): what
//! [`MaterialInspector`](crate::MaterialInspector) shows for one instead of
//! a graph, in two tabs.
//!
//! - **Parameters**: its settings, and under them its tracks, over a
//!   particle's life (a [`TimelineApp`]: what the Timeline shows a scene's
//!   with).
//! - **Particle function**: what starts each particle and what moves it
//!   ([`Role`]), each chosen in a picker from the particles' functions there
//!   are, and its code. A variable clicked in it is seen in the preview:
//!   every particle a dot, coloured by its own value.
//!
//! What's chosen is read from the file's text, saved or not, and so is the
//! preview; the places to click are of the file as last saved.

use egui::{RichText, Ui};
use okami_protocol::material::{InspectedFunction, MaterialInspection, SEEN_RANGE};

use crate::{
    TimelineApp,
    assets::{AssetField, Listing, file_field},
    code_text,
    content::{FileInfo, folders_down_to, parent},
    effect_tracks,
    live_preview::{LivePreview, Showing},
    preview::Previews,
};

/// What a function's file is called, after its path.
const WGSL: &str = ".wgsl";

/// Which of an effect's two functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Role {
    Start,
    #[default]
    Update,
}

impl Role {
    /// As the file names it.
    pub fn word(self) -> &'static str {
        match self {
            Role::Start => "start",
            Role::Update => "update",
        }
    }
}

/// What the Particle function tab asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    /// The function at `path` for `role`: a change of the file.
    Use { role: Role, path: String },
    /// A function's file (`particles/embers_update.wgsl`), in a text editor.
    Open(String),
}

/// A variable seen in the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    role: Role,
    /// Its function: seen only while it's the effect's.
    path: String,
    id: String,
    /// Which time its place is reached in a frame, from 0.
    time: u32,
}

/// An effect's own state in the inspector: see the [module docs](self).
#[derive(Default)]
pub struct EffectView {
    pub tracks: TimelineApp,
    role: Role,
    seen: Option<Seen>,
}

impl EffectView {
    /// The function `role` is in `text`, the effect's file (else as inspected).
    fn path(role: Role, inspection: &MaterialInspection, text: Option<&str>) -> String {
        match text.map(|text| effect_tracks::setting(text, &inspection.output, role.word())) {
            Some(Ok(path)) => path.unwrap_or_else(|| format!("engine:particles/{}", role.word())),
            _ => Self::saved(role, inspection).to_owned(),
        }
    }

    /// And in the file as last saved: what was inspected.
    fn saved(role: Role, inspection: &MaterialInspection) -> &str {
        inspection.effect.as_ref().map_or("", |e| match role {
            Role::Start => &e.start,
            Role::Update => &e.update,
        })
    }

    /// The variable seen: its place in its function's variables, and it;
    /// `None`: none, or it's not there any more.
    fn seen<'a>(&'a self, inspection: &'a MaterialInspection) -> Option<(usize, &'a InspectedFunction, &'a Seen)> {
        let seen = self.seen.as_ref().filter(|s| s.role == self.role && Self::saved(s.role, inspection) == s.path)?;
        let function = inspection.functions.iter().find(|f| f.path == seen.path)?;
        Some((function.variables.iter().position(|v| v.id == seen.id)?, function, seen))
    }

    #[cfg(test)]
    pub fn see(&mut self, path: &str, id: &str, time: u32) {
        self.seen = Some(Seen { role: self.role, path: path.into(), id: id.into(), time });
    }

    /// What the preview shows while the Particle function tab is in front.
    pub fn showing(&self, inspection: &MaterialInspection) -> Option<Showing> {
        let (i, function, seen) = self.seen(inspection)?;
        let time = if function.variables[i].repeats { format!("@{}", seen.time) } else { String::new() };
        Some(Showing::Node(format!("{}/{}{time}", seen.role.word(), seen.id)))
    }

    /// The Particle function tab.
    pub fn function_tab(
        &mut self,
        ui: &mut Ui,
        inspection: &MaterialInspection,
        text: Option<&str>,
        live: &mut LivePreview,
        previews: &mut Previews,
    ) -> Option<Asked> {
        let mut asked = None;
        ui.horizontal(|ui| {
            for (role, name, tip) in [
                (Role::Update, "Every frame", "`update`: moves each particle, every frame"),
                (Role::Start, "At the start", "`start`: gives each particle its place and speed, once, when it's born"),
            ] {
                ui.selectable_value(&mut self.role, role, name).on_hover_text(tip);
            }
        });
        let role = self.role;
        let path = Self::path(role, inspection, text);
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(420.0));
            let listing = listing(&inspection.functions);
            let field = file_field(ui, &format!("{path}{WGSL}"), "shader", &listing, previews, &mut Vec::new());
            let AssetField { chosen, open, .. } = field;
            if let Some(chosen) = chosen {
                self.seen = None; // (a variable of the one it had)
                asked = Some(Asked::Use { role, path: chosen.strip_suffix(WGSL).unwrap_or(&chosen).to_owned() });
            } else if let Some(file) = open {
                asked = Some(Asked::Open(file));
            }
        });
        ui.add_space(4.0);

        let Some(function) = inspection.functions.iter().find(|f| f.path == path) else {
            ui.weak("Save (Ctrl+S) to read it.");
            return asked;
        };
        if let Some(error) = &function.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let saved = Self::saved(role, inspection) == path;
        let places: Vec<_> = if saved { function.variables.iter().map(|v| v.start..v.end).collect() } else { Vec::new() };
        let now = self.seen(inspection).map(|(i, _, seen)| (i, seen.time));
        let code = function.code.as_deref().unwrap_or_default();
        self.seen_bar(ui, function, saved, now, live);
        ui.separator();
        let clicked = egui::ScrollArea::both()
            .auto_shrink(false)
            .show(ui, |ui| code_text::code_to_pick(ui, code, &places, now.map(|(i, _)| i)))
            .inner;
        if let Some((i, _)) = clicked
            && now.map(|(at, _)| at) != Some(i)
        {
            self.seen = Some(Seen { role, path, id: function.variables[i].id.clone(), time: 0 });
            set_range(live, [0.0, 1.0]);
        }
        asked
    }

    /// The variable seen (`now`: which, and which time): what its colours say.
    fn seen_bar(&mut self, ui: &mut Ui, function: &InspectedFunction, saved: bool, now: Option<(usize, u32)>, live: &mut LivePreview) {
        let Some((i, mut time)) = now else {
            ui.weak(match () {
                _ if !saved => "Save (Ctrl+S) to click its variables.",
                _ if function.variables.is_empty() => "",
                _ => "Click a variable to see its value for every particle in the preview.",
            });
            return;
        };
        let variable = &function.variables[i];
        let name = function.code.as_deref().and_then(|c| c.get(variable.start..variable.end)).unwrap_or_default();
        let mut done = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(name).monospace().strong());
            if variable.repeats {
                ui.label("the");
                crate::material::nth_time(ui, &mut time);
                ui.label("time it's reached,");
            }
            let mut range = range(live);
            let before = range;
            ui.label("black at");
            ui.add(egui::DragValue::new(&mut range[0]).speed(0.02).max_decimals(3));
            ui.label("to white at");
            ui.add(egui::DragValue::new(&mut range[1]).speed(0.02).max_decimals(3));
            if range != before {
                set_range(live, range);
            }
            done = ui.button("Show the effect").on_hover_text("Stop showing this variable").clicked();
        });
        ui.weak("Each dot is a particle. A vector is red, green and blue; magenta: not reached.");
        if done {
            self.seen = None;
        } else if let Some(seen) = &mut self.seen {
            seen.time = time;
        }
    }
}

/// The values drawn black and white.
fn range(live: &LivePreview) -> [f32; 2] {
    let value = |name, default| live.value(name).and_then(|v| v.first().copied()).unwrap_or(default);
    [value(SEEN_RANGE[0], 0.0), value(SEEN_RANGE[1], 1.0)]
}

fn set_range(live: &mut LivePreview, to: [f32; 2]) {
    let now = range(live);
    for i in 0..2 {
        if now[i] != to[i] {
            live.set(SEEN_RANGE[i], vec![to[i]]);
        }
    }
}

/// `functions` as files to pick: the engine's in a folder of their own.
fn listing(functions: &[InspectedFunction]) -> Listing {
    let mut listing = Listing::default();
    for function in functions {
        let path = format!("{}{WGSL}", function.path);
        listing.dirs.extend(folders_down_to(parent(&path)).into_iter().filter(|d| !d.is_empty()).map(str::to_owned));
        listing.files.insert(path.clone(), FileInfo { path, ..Default::default() });
    }
    listing
}
