//! Modules' **settings files** and their **profiles** (docs/design/profiles.md).
//!
//! ```text
//! config/
//! ├── engine.toml                     which modules, and the settings of those without a file
//! ├── render.toml                     the settings of the modules of kind `render`
//! └── profiles/render/outdoors.toml   a profile: what it says is laid over render.toml
//! ```
//!
//! The same for every kind of module: nothing here knows `render`. A module
//! that wants a page in VS Code says what it has ([`ConfigInfo`]) where it's
//! registered ([`Registry::configure`](crate::Registry::configure)).

use std::collections::BTreeMap;

use okami_protocol::{
    content::{PropertyEditor, PropertySchema, PropertyValue},
    scene::{ConfigPage, SettingsSection},
};
use serde::Serialize;

use crate::{ENGINE_CONFIG, Settings};

/// The folder of every module's profiles, each kind's in a folder of its own.
pub const PROFILES_DIR: &str = "config/profiles";

/// The settings file of the modules of `kind`: `config/render.toml`.
pub fn config_file(kind: &str) -> String {
    format!("config/{kind}.toml")
}

/// The file of their profile `name`: `config/profiles/render/outdoors.toml`.
pub fn profile_file(kind: &str, name: &str) -> String {
    format!("{PROFILES_DIR}/{kind}/{name}.toml")
}

/// Whose settings `file` has: a kind of module, and which of its profiles
/// (`None`: its settings file). `None` for any other file, `config/engine.toml` too.
pub fn config_of(file: &str) -> Option<(&str, Option<&str>)> {
    if file == ENGINE_CONFIG {
        return None;
    }
    if let Some(profile) = file.strip_prefix(PROFILES_DIR) {
        let (kind, name) = profile.strip_prefix('/')?.strip_suffix(".toml")?.split_once('/')?;
        return (!name.contains('/')).then_some((kind, Some(name)));
    }
    let kind = file.strip_prefix("config/")?.strip_suffix(".toml")?;
    (!kind.contains('/')).then_some((kind, None))
}

/// What a kind of module's files say, each as it's written.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ConfigFiles {
    /// Its settings file.
    pub settings: toml::Table,
    /// Its profiles, by name: only what each changes.
    pub profiles: BTreeMap<String, toml::Table>,
    /// The profile it starts with (`[profiles]` in `config/engine.toml`).
    pub start: Option<String>,
}

impl ConfigFiles {
    /// The settings a module gets: its file's, with those of the profile it
    /// starts with over them. Fails, naming it, if there's no such profile.
    pub fn read(&self) -> Result<Settings, String> {
        let mut table = self.settings.clone();
        if let Some(name) = &self.start {
            overlay(&mut table, self.profiles.get(name).ok_or_else(|| format!("there's no profile `{name}`"))?);
        }
        Ok(Settings::new(table).with_profiles(self.profiles.clone()))
    }
}

/// Lays `over` over `under`: a table is merged, key by key; anything else
/// (a list too) is replaced.
pub fn overlay(under: &mut toml::Table, over: &toml::Table) {
    for (key, value) in over {
        match (under.get_mut(key), value) {
            (Some(toml::Value::Table(under)), toml::Value::Table(over)) => overlay(under, over),
            _ => drop(under.insert(key.clone(), value.clone())),
        }
    }
}

/// A module's settings as VS Code shows them: an item in the Projects
/// view (with the module's profiles under it) and its page in Properties.
///
/// ```
/// use okami_engine::{ConfigInfo, PropertiesExt, infer_properties};
///
/// #[derive(Default, serde::Serialize)]
/// struct PulseSettings {
///     rate: f64,
/// }
/// let info = ConfigInfo::new("Pulse Settings")
///     .icon("pulse")
///     .about("How fast it beats")
///     .section("", "Pulse", infer_properties(&PulseSettings::default()).doc("rate", "Beats a second."));
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct ConfigInfo {
    title: String,
    icon: String,
    about: String,
    sections: Vec<(Vec<String>, String, Vec<PropertySchema>)>,
}

impl ConfigInfo {
    pub fn new(title: &str) -> Self {
        Self { title: title.to_owned(), icon: "settings".to_owned(), about: String::new(), sections: Vec::new() }
    }

    /// A codicon's name (<https://microsoft.github.io/vscode-codicons>).
    pub fn icon(mut self, icon: &str) -> Self {
        self.icon = icon.to_owned();
        self
    }

    /// What's in it, in a few words.
    pub fn about(mut self, about: &str) -> Self {
        self.about = about.to_owned();
        self
    }

    /// The settings in the file's table `path` (`shadows`, `a.b`; empty: at
    /// its top), under a heading.
    pub fn section(mut self, path: &str, title: &str, properties: Vec<PropertySchema>) -> Self {
        let path = path.split('.').filter(|key| !key.is_empty()).map(str::to_owned).collect();
        self.sections.push((path, title.to_owned(), properties));
        self
    }

    pub(crate) fn page(&self, kind: &str) -> ConfigPage {
        ConfigPage { kind: kind.to_owned(), file: config_file(kind), title: self.title.clone(), icon: self.icon.clone(), about: self.about.clone() }
    }

    pub(crate) fn sections(&self, kind: &str) -> impl Iterator<Item = SettingsSection> {
        let file = config_file(kind);
        self.sections.iter().map(move |(path, title, properties)| SettingsSection {
            file: file.clone(),
            path: path.clone(),
            title: title.clone(),
            properties: properties.clone(),
        })
    }
}

/// `params`' top-level fields as properties, in declaration order: name,
/// type and default from its TOML form, plain editors, no docs. Fields
/// TOML can't hold as one value (tables, arrays) are left out: they can
/// still be set by hand in the files.
///
/// Importers usually start from this and add docs and ranges with
/// [`PropertiesExt`].
pub fn infer_properties<P: Serialize>(params: &P) -> Vec<PropertySchema> {
    // Through toml_edit, which keeps the keys in the order they were
    // written (declaration order); `toml::Table` would sort them.
    let Ok(text) = toml::to_string(params) else { return Vec::new() };
    let Ok(doc) = text.parse::<toml_edit::DocumentMut>() else { return Vec::new() };
    doc.iter()
        .filter_map(|(name, item)| {
            let default = match item.as_value()? {
                toml_edit::Value::Boolean(b) => PropertyValue::Bool(*b.value()),
                toml_edit::Value::Integer(i) => PropertyValue::Int(*i.value()),
                toml_edit::Value::Float(f) => PropertyValue::Float(*f.value()),
                toml_edit::Value::String(s) => PropertyValue::Text(s.value().clone()),
                _ => return None,
            };
            Some(PropertySchema {
                name: name.to_owned(),
                label: None,
                doc: String::new(),
                editor: PropertyEditor::for_value(&default),
                default,
            })
        })
        .collect()
}

/// Refining inferred properties by name. Names that aren't there are
/// ignored (a test should catch them: see the importers' tests).
pub trait PropertiesExt {
    /// Set a property's description.
    fn doc(self, name: &str, doc: &str) -> Self;
    /// Set how a property is edited.
    fn editor(self, name: &str, editor: PropertyEditor) -> Self;
    /// Name it for editors (when the key made readable isn't right).
    fn label(self, name: &str, label: &str) -> Self;
}

impl PropertiesExt for Vec<PropertySchema> {
    fn doc(mut self, name: &str, doc: &str) -> Self {
        if let Some(p) = self.iter_mut().find(|p| p.name == name) {
            p.doc = doc.to_owned();
        }
        self
    }

    fn editor(mut self, name: &str, editor: PropertyEditor) -> Self {
        if let Some(p) = self.iter_mut().find(|p| p.name == name) {
            p.editor = editor;
        }
        self
    }

    fn label(mut self, name: &str, label: &str) -> Self {
        if let Some(p) = self.iter_mut().find(|p| p.name == name) {
            p.label = Some(label.to_owned());
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Default)]
    struct Params {
        on: bool,
        count: u32,
        scale: f64,
        name: String,
        nested: Vec<u8>,
    }

    #[test]
    fn infers_types_and_defaults() {
        let props = infer_properties(&Params { count: 3, ..Default::default() }).doc("count", "How many.");
        let names: Vec<_> = props.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["on", "count", "scale", "name"], "declaration order; the list is left out");
        assert_eq!(props[1].default, PropertyValue::Int(3));
        assert_eq!(props[1].doc, "How many.");
        assert_eq!(props[2].editor, PropertyEditor::Float { min: None, max: None });
    }

    #[test]
    fn a_files_path_says_whose_settings_it_has() {
        assert_eq!(config_of("config/render.toml"), Some(("render", None)));
        assert_eq!(config_of(&profile_file("render", "low")), Some(("render", Some("low"))));
        for other in ["config/engine.toml", "okami.toml", "config/a/b.toml", "config/profiles/low.toml", "config/profiles/a/b/c.toml", "config/x.txt"] {
            assert_eq!(config_of(other), None, "{other}");
        }
    }

    #[test]
    fn a_profile_changes_only_what_it_says() {
        let table = |text: &str| text.parse::<toml::Table>().unwrap();
        let low = table("list = [3]\n[a]\nx = 9\n");
        let mut files = ConfigFiles { settings: table("list = [1, 2]\n[a]\nx = 1\ny = 2\n"), profiles: [("low".to_owned(), low)].into(), start: None };
        let settings = files.read().unwrap();
        assert_eq!(settings.table(), &files.settings);
        let whole = table("list = [3]\n[a]\nx = 9\ny = 2\n");
        assert_eq!(settings.profile("low").unwrap().table(), &whole);
        assert!(settings.profile("lwo").is_none());
        files.start = Some("low".into());
        assert_eq!(files.read().unwrap().table(), &whole);
        files.start = Some("lwo".into());
        assert!(files.read().unwrap_err().contains("`lwo`"));
    }
}
