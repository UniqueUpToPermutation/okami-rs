//! The project's **render layers** in Project Settings (docs/design/render-stack.md
//! §2): `[modules.<render>] layers`, the passes that draw each, and which
//! cast shadows, read from `config/engine.toml`'s text and edited in it.

use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

use crate::project_settings::{module_of_kind, remove, table_at};

/// The most a project can have (okami-visual's `MAX_LAYERS`: it doesn't
/// build for this one's web page).
pub const MAX_RENDER_LAYERS: usize = 16;
/// The one there is when `layers` is left out.
const DEFAULT_LAYER: &str = "scene";

/// The layers as the file has them.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderLayers {
    /// In the file's order.
    pub names: Vec<String>,
    /// Whether a pass draws each.
    pub drawn: Vec<bool>,
    /// Whether that's after `post`: on the screen as it is, a HUD.
    pub after_post: Vec<bool>,
    /// Those that cast shadows.
    casting: Vec<String>,
}

/// What the Render Layers section changed.
#[derive(Debug, Clone, PartialEq)]
pub enum RenderLayerChange {
    Add(String),
    Remove(String),
    /// It casts shadows (`true`) or doesn't.
    Casts(String, bool),
    /// It's drawn after `post`, over all that is (`true`), or before it.
    AfterPost(String, bool),
}

impl RenderLayers {
    pub fn read(doc: &DocumentMut) -> Self {
        let module = module_of_kind(doc, "render");
        let render = doc.get("modules").and_then(|m| m.get(&module));
        let names = render.and_then(|r| strings(r.get("layers"))).filter(|n| !n.is_empty()).unwrap_or_else(|| vec![DEFAULT_LAYER.into()]);
        let casting = render.and_then(|r| strings(r.get("shadows")?.get("layers"))).unwrap_or_else(|| vec![names[0].clone()]);
        let drawn_by = |pass: &dyn toml_edit::TableLike| {
            let draws = pass.get("type").and_then(Item::as_str) != Some("post");
            draws.then(|| pass.get("layer").and_then(Item::as_str).unwrap_or(&names[0]).to_owned())
        };
        // The layer each pass draws, `None` for `post`.
        let passes: Vec<Option<String>> = match render.and_then(|r| r.get("passes")) {
            // Left out: the first layer's.
            None => vec![Some(names[0].clone())],
            Some(Item::ArrayOfTables(tables)) => tables.iter().map(|t| drawn_by(t)).collect(),
            Some(item) => item.as_array().into_iter().flatten().filter_map(|v| Some(drawn_by(v.as_inline_table()?))).collect(),
        };
        let after = passes.iter().position(Option::is_none).map_or(&[][..], |post| &passes[post..]);
        let among = |passes: &[Option<String>]| names.iter().map(|n| passes.iter().flatten().any(|p| p == n)).collect();
        Self { drawn: among(&passes), after_post: among(after), names, casting }
    }

    pub fn casts(&self, name: &str) -> bool {
        self.casting.iter().any(|n| n == name)
    }
}

fn strings(item: Option<&Item>) -> Option<Vec<String>> {
    Some(item?.as_array()?.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect())
}

/// `change` written into the render module's table (made if need be).
pub fn edit(doc: &mut DocumentMut, change: &RenderLayerChange) {
    let now = RenderLayers::read(doc);
    let module = module_of_kind(doc, "render");
    match change {
        RenderLayerChange::Add(name) => {
            let table = table_at(doc, &["modules", &module]);
            let layers = array_in(table, "layers", || now.names.iter().map(Value::from).collect());
            insert(layers, layers.len(), Value::from(name));
            let passes = array_in(table, "passes", default_passes);
            let at = post(passes).unwrap_or(passes.len());
            insert(passes, at, pass("color", Some(name), true));
            insert(passes, at + 1, pass("transparent", Some(name), false));
        }
        RenderLayerChange::Remove(name) => {
            // (The first stays: passes that name none are its.)
            if now.names.first() == Some(name) {
                return;
            }
            let table = table_at(doc, &["modules", &module]);
            take(array_in(table, "layers", Array::new), |v| v.as_str() == Some(name));
            if table.contains_key("passes") {
                take(array_in(table, "passes", Array::new), |v| is_of(v, name));
            }
            let casts_no_more = |shadows: Option<&mut Item>| {
                if let Some(casting) = shadows.and_then(|s| s.get_mut("layers")).and_then(Item::as_array_mut) {
                    take(casting, |v| v.as_str() == Some(name));
                }
            };
            casts_no_more(table.get_mut("shadows"));
            // Nor in a render profile.
            let profiles = table.get_mut("profiles").and_then(Item::as_table_like_mut);
            for (_, profile) in profiles.into_iter().flat_map(|p| p.iter_mut()) {
                casts_no_more(profile.get_mut("shadows"));
            }
        }
        RenderLayerChange::AfterPost(name, on) => {
            let table = table_at(doc, &["modules", &module]);
            let passes = array_in(table, "passes", default_passes);
            // Left out, it's at the end.
            if post(passes).is_none() {
                insert(passes, passes.len(), pass("post", None, false));
            }
            let its: Vec<usize> = passes.iter().enumerate().filter(|(_, v)| is_of(v, name)).map(|(i, _)| i).collect();
            // From the last: the others' places stay.
            let moved: Vec<(Value, String)> = its.into_iter().rev().map(|at| remove_at(passes, at)).collect();
            let at = if *on { passes.len() } else { post(passes).unwrap_or(passes.len()) };
            for (value, about) in moved {
                insert(passes, at, value);
                let next = before(passes, at + 1);
                set_before(passes, at + 1, format!("{about}{next}"));
            }
        }
        RenderLayerChange::Casts(name, on) => {
            let casting: Vec<&String> = now.names.iter().filter(|n| if *n == name { *on } else { now.casts(n) }).collect();
            if casting[..] == [&now.names[0]] {
                // What it is when it's left out.
                remove(doc.as_table_mut(), &["modules".into(), module, "shadows".into()], "layers");
            } else {
                let table = table_at(doc, &["modules", &module, "shadows"]);
                let casting: Array = casting.into_iter().map(Value::from).collect();
                let decor = table.get("layers").and_then(Item::as_value).map(|old| old.decor().clone());
                let mut value = Value::Array(casting);
                if let Some(decor) = decor {
                    *value.decor_mut() = decor;
                }
                table.insert("layers", Item::Value(value));
            }
        }
    }
}

/// Whether pass `value` names layer `name`.
fn is_of(value: &Value, name: &str) -> bool {
    value.as_inline_table().and_then(|t| t.get("layer")).and_then(Value::as_str) == Some(name)
}

/// Which of `passes` is `post`.
fn post(passes: &Array) -> Option<usize> {
    passes.iter().position(|v| v.as_inline_table().and_then(|t| t.get("type")).and_then(Value::as_str) == Some("post"))
}

/// The array `key` of `table`: made by `make` if there's none, and out of
/// `[[key]]` tables (which lose their comments).
fn array_in<'a>(table: &'a mut Table, key: &str, make: impl FnOnce() -> Array) -> &'a mut Array {
    let array = match table.remove_entry(key) {
        Some((name, Item::Value(Value::Array(array)))) => {
            table.insert_formatted(&name, Item::Value(Value::Array(array)));
            return table.get_mut(key).and_then(Item::as_array_mut).expect("put there above");
        }
        Some((_, Item::ArrayOfTables(tables))) => {
            let mut array = tables.into_array();
            multiline(&mut array);
            array
        }
        _ => make(),
    };
    table.insert(key, Item::Value(Value::Array(array)));
    table.get_mut(key).and_then(Item::as_array_mut).expect("put there above")
}

/// What `passes` is when it's left out, written out (okami-visual's
/// `RenderStack::default`).
fn default_passes() -> Array {
    let mut passes: Array = [pass("color", None, false), pass("transparent", None, false), pass("post", None, false)].into_iter().collect();
    multiline(&mut passes);
    passes
}

/// One value a line.
fn multiline(array: &mut Array) {
    array.iter_mut().for_each(|value| value.decor_mut().set_prefix("\n  "));
    array.set_trailing("\n");
    array.set_trailing_comma(true);
}

fn pass(kind: &str, layer: Option<&str>, clear_depth: bool) -> Value {
    let mut pass = InlineTable::new();
    pass.insert("type", kind.into());
    if let Some(layer) = layer {
        pass.insert("layer", layer.into());
    }
    if clear_depth {
        pass.insert("depth", "clear".into());
    }
    Value::InlineTable(pass)
}

/// What's before a value of an array in the text, in two: up to the end of
/// the line, where a comment is about the value before it; and the rest.
fn split(before: &str) -> (&str, &str) {
    before.split_at(before.find('\n').unwrap_or(0))
}

fn before(array: &Array, at: usize) -> String {
    let text = match array.get(at) {
        Some(value) => value.decor().prefix().and_then(|p| p.as_str()),
        None => array.trailing().as_str(),
    };
    text.unwrap_or_default().to_owned()
}

fn set_before(array: &mut Array, at: usize, text: String) {
    match array.get_mut(at) {
        Some(value) => value.decor_mut().set_prefix(text),
        None => array.set_trailing(text),
    }
}

/// `value` put at `at`, on a line of its own if the others are; comments
/// stay with what they're about.
fn insert(array: &mut Array, at: usize, mut value: Value) {
    let next = before(array, at);
    let (about_previous, rest) = split(&next);
    let first = before(array, 0);
    let own = match first.rfind('\n') {
        Some(line) if !array.is_empty() => format!("{about_previous}\n{}", &first[line + 1..]),
        _ => if at == 0 { "" } else { " " }.to_owned(),
    };
    set_before(array, at, rest.to_owned());
    value.decor_mut().set_prefix(own);
    array.insert_formatted(at, value);
}

/// Those of `array` that `gone` says taken out, the comments on their lines too.
fn take(array: &mut Array, gone: impl Fn(&Value) -> bool) {
    // From the last: the others' places stay.
    let going: Vec<usize> = array.iter().enumerate().filter(|(_, v)| gone(v)).map(|(i, _)| i).collect();
    for at in going.into_iter().rev() {
        remove_at(array, at);
    }
}

/// The one at `at` taken out; the comment that was on its line with it.
fn remove_at(array: &mut Array, at: usize) -> (Value, String) {
    let (own, next) = (before(array, at), before(array, at + 1));
    let value = array.remove(at);
    let lines = own.contains('\n');
    let kept = if lines { format!("{}{}", split(&own).0, split(&next).1) } else { next.clone() };
    // (The first of a line has no space before it.)
    set_before(array, at, if at == 0 && kept == " " { String::new() } else { kept });
    (value, if lines { split(&next).0.to_owned() } else { String::new() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(text: &str, change: RenderLayerChange) -> String {
        let mut doc: DocumentMut = text.parse().unwrap();
        edit(&mut doc, &change);
        doc.to_string()
    }

    fn read(text: &str) -> RenderLayers {
        RenderLayers::read(&text.parse().unwrap())
    }

    fn add(name: &str) -> RenderLayerChange {
        RenderLayerChange::Add(name.into())
    }

    fn take_away(name: &str) -> RenderLayerChange {
        RenderLayerChange::Remove(name.into())
    }

    fn casts(name: &str, on: bool) -> RenderLayerChange {
        RenderLayerChange::Casts(name.into(), on)
    }

    const ADDED: &str = r#"[modules.render]
vsync = true
layers = ["scene", "weapon"]
passes = [
  { type = "color" },
  { type = "transparent" },
  { type = "color", layer = "weapon", depth = "clear" },
  { type = "transparent", layer = "weapon" },
  { type = "post" },
]
"#;

    #[test]
    fn a_layer_added_is_drawn_over_the_others_before_post() {
        let text = change("[modules.render]\nvsync = true\n", add("weapon"));
        assert_eq!(text, ADDED);
        let layers = read(&text);
        assert_eq!((layers.names.len(), &layers.drawn[..]), (2, &[true, true][..]));
        assert!(layers.casts("scene") && !layers.casts("weapon"));
        // Another, over that one; and away again.
        let two = change(&text, add("hud"));
        assert!(two.contains("layer = \"weapon\" },\n  { type = \"color\", layer = \"hud\", depth = \"clear\" },"), "{two}");
        assert_eq!(change(&two, take_away("hud")), ADDED);
        assert_eq!(change(&two, take_away("scene")), two, "the first stays");
        // No render table; the module under another name.
        assert_eq!(read(""), RenderLayers { names: vec!["scene".into()], drawn: vec![true], after_post: vec![false], casting: vec!["scene".into()] });
        assert!(change("[modules.eyes]\nkind = \"render\"\n", add("a")).contains("[modules.eyes]\nkind = \"render\"\nlayers = [\"scene\", \"a\"]"));
    }

    #[test]
    fn comments_stay_with_their_passes() {
        let text = r#"[modules.render]
layers = ["scene"] # them all
passes = [
  { type = "color" }, # what's solid
  # and
  { type = "transparent" }, # what isn't
  { type = "post" }, # tone mapping
]
"#;
        let added = change(text, add("gun"));
        assert!(added.contains("# what isn't\n  { type = \"color\", layer = \"gun\", depth = \"clear\" },\n"), "{added}");
        assert!(added.contains("layer = \"gun\" },\n  { type = \"post\" }, # tone mapping\n]"), "{added}");
        assert_eq!(change(&added, take_away("gun")), text);
        // Without a `post`: at the end.
        let text = "[modules.render]\nlayers = [\"a\"]\npasses = [\n  { type = \"color\" }, # solid\n]\n";
        let added = change(text, add("b"));
        assert!(added.ends_with("# solid\n  { type = \"color\", layer = \"b\", depth = \"clear\" },\n  { type = \"transparent\", layer = \"b\" },\n]\n"), "{added}");
        assert_eq!(change(&added, take_away("b")), text);
        // Tables of their own become a list.
        let text = "[modules.render]\nlayers = [\"a\"]\n\n[[modules.render.passes]]\ntype = \"color\"\n";
        assert!(!read("[modules.render]\nlayers = [\"a\", \"b\"]\n\n[[modules.render.passes]]\ntype = \"color\"\n").drawn[1]);
        assert_eq!(read(&change(text, add("b"))).drawn, [true, true]);
    }

    #[test]
    fn a_hud_is_moved_past_post_and_back() {
        let after = |name: &str, on| RenderLayerChange::AfterPost(name.into(), on);
        let hud = change(ADDED, after("weapon", true));
        let end = "  { type = \"transparent\" },\n  { type = \"post\" },\n  { type = \"color\", layer = \"weapon\", depth = \"clear\" },\n  { type = \"transparent\", layer = \"weapon\" },\n]\n";
        assert!(hud.ends_with(end), "{hud}");
        assert_eq!((read(ADDED).after_post, read(&hud).after_post), (vec![false, false], vec![false, true]));
        assert_eq!(change(&hud, after("weapon", false)), ADDED);
        // With the comments on their lines.
        let noted = ADDED.replace("depth = \"clear\" },", "depth = \"clear\" }, # over it all").replace("{ type = \"post\" },", "{ type = \"post\" }, # tone");
        let hud = change(&noted, after("weapon", true));
        assert!(hud.contains("\"post\" }, # tone\n  { type = \"color\", layer = \"weapon\", depth = \"clear\" }, # over it all\n"), "{hud}");
        assert_eq!(change(&hud, after("weapon", false)), noted);
        // `post` left out.
        let bare = "[modules.render]\nlayers = [\"a\", \"b\"]\npasses = [{ type = \"color\" }, { type = \"color\", layer = \"b\" }]\n";
        assert!(change(bare, after("b", true)).contains("[{ type = \"color\" }, { type = \"post\" }, { type = \"color\", layer = \"b\" }]"), "{}", change(bare, after("b", true)));
    }

    #[test]
    fn what_casts_shadows_is_written_unless_its_the_default() {
        let both = change(ADDED, casts("weapon", true));
        assert_eq!(both, format!("{ADDED}\n[modules.render.shadows]\nlayers = [\"scene\", \"weapon\"]\n"));
        assert_eq!(change(&both, casts("weapon", false)), ADDED);
        let weapon = change(&both, casts("scene", false));
        assert!(read(&weapon).casts("weapon") && !read(&weapon).casts("scene"));
        // Gone, it casts nothing: nor does anything else.
        assert!(change(&weapon, take_away("weapon")).contains("[modules.render.shadows]\nlayers = []"));
    }

    #[test]
    fn the_default_passes_are_written_a_line_each() {
        assert_eq!(default_passes().to_string().trim(), "[\n  { type = \"color\" },\n  { type = \"transparent\" },\n  { type = \"post\" },\n]");
    }
}
