//! A particle effect's tracks (docs/design/particles.md, *Tracks*) read from
//! and written into its generator file's text, keeping the rest of it:
//! `[generators.embers.outputs.particles.tracks]`, a list of keys by name.
//! The [`TimelineApp`](crate::TimelineApp) in its inspector shows and edits them.
//! Its functions too ([`setting`], [`with_setting`]).

use okami_animation::{Interpolation, Key, MAIN, Track};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, TableLike, Value};

/// Two keys this close are at one time.
const SAME_TIME: f32 = 1e-4;

/// A track's name, and it, or what's wrong with it.
pub(crate) type Named = (String, Result<Track, String>);

/// Track `name` of `output`, as the Timeline has tracks.
pub(crate) fn track(output: &str, name: &str, keys: Vec<Key>) -> Track {
    Track { animation: MAIN.to_owned(), entity: output.to_owned(), field: format!("life.{name}"), keys }
}

/// The tracks `output` (`embers.particles`) of the file `text` has, by name,
/// in the file's order; one that can't be used says why. `Err`: the text
/// isn't TOML.
pub(crate) fn read(text: &str, output: &str) -> Result<Vec<Named>, String> {
    let mut doc = parse(text)?;
    let Some(particles) = particles(&mut doc, output) else { return Ok(Vec::new()) };
    let Some(tracks) = particles.get("tracks").and_then(Item::as_table_like) else { return Ok(Vec::new()) };
    Ok(tracks
        .iter()
        .map(|(name, keys)| {
            let track = keys_of(keys).map(|keys| track(output, name, keys)).and_then(|t| {
                t.check()?;
                match t.keys.iter().find(|k| k.time > 1.0) {
                    Some(key) => Err(format!("the key at {}: a particle's life is from 0 to 1", key.time)),
                    None => Ok(t),
                }
            });
            (name.to_owned(), track)
        })
        .collect())
}

/// `text` with the keys of `output`'s track `name` as `change` makes them
/// (none yet: from no keys; none left: the track goes). They're put in
/// order; of two at one time, the later in the list stays.
pub(crate) fn edit(text: &str, output: &str, name: &str, change: impl FnOnce(&mut Vec<Key>)) -> Result<String, String> {
    let mut doc = parse(text)?;
    let particles = particles(&mut doc, output).ok_or_else(|| format!("the file has no `{output}`"))?;
    let mut keys = match particles.get("tracks").and_then(|t| t.get(name)) {
        Some(item) => keys_of(item)?,
        None => Vec::new(),
    };
    change(&mut keys);
    let mut sorted: Vec<Key> = Vec::new();
    for key in keys {
        sorted.retain(|k| (k.time - key.time).abs() >= SAME_TIME);
        sorted.push(key);
    }
    sorted.sort_by(|a, b| a.time.total_cmp(&b.time));

    if sorted.is_empty() {
        let empty = match particles.get_mut("tracks").and_then(Item::as_table_like_mut) {
            Some(tracks) => {
                tracks.remove(name);
                tracks.is_empty()
            }
            None => false,
        };
        if empty {
            particles.remove("tracks");
        }
        return Ok(doc.to_string());
    }
    if particles.get("tracks").is_none() {
        particles.insert("tracks", Item::Table(Table::new()));
    }
    let tracks = particles.get_mut("tracks").and_then(Item::as_table_like_mut).ok_or("`tracks` isn't a table")?;
    let written = Value::Array(written(&sorted));
    match tracks.get_mut(name).and_then(Item::as_value_mut) {
        // (What's round it, a comment after it, stays.)
        Some(had) => {
            let round = had.decor().clone();
            *had = written;
            *had.decor_mut() = round;
        }
        None => _ = tracks.insert(name, Item::Value(written)),
    }
    Ok(doc.to_string())
}

/// The text `output`'s setting `key` is in the file `text` (`update`: its
/// function's path); `None`: it says none.
pub(crate) fn setting(text: &str, output: &str, key: &str) -> Result<Option<String>, String> {
    let mut doc = parse(text)?;
    let particles = particles(&mut doc, output).ok_or_else(|| format!("the file has no `{output}`"))?;
    Ok(particles.get(key).and_then(Item::as_str).map(str::to_owned))
}

/// `text` with it set to `value`.
pub(crate) fn with_setting(text: &str, output: &str, key: &str, value: &str) -> Result<String, String> {
    let mut doc = parse(text)?;
    let particles = particles(&mut doc, output).ok_or_else(|| format!("the file has no `{output}`"))?;
    match particles.get_mut(key).and_then(Item::as_value_mut) {
        // (A comment after it stays.)
        Some(had) => {
            let round = had.decor().clone();
            *had = value.into();
            *had.decor_mut() = round;
        }
        None => _ = particles.insert(key, Item::Value(value.into())),
    }
    Ok(doc.to_string())
}

fn parse(text: &str) -> Result<DocumentMut, String> {
    text.parse::<DocumentMut>().map_err(|e| e.message().to_owned())
}

/// The table with the settings of `output`: its own, or the node's it names.
fn particles<'a>(doc: &'a mut DocumentMut, output: &str) -> Option<&'a mut dyn TableLike> {
    let (generator, name) = output.split_once('.')?;
    let generator = doc.get_mut("generators")?.get_mut(generator)?;
    let node = {
        let output = generator.get("outputs")?.get(name)?;
        let named = output.get("value").unwrap_or(output).as_str().map(str::to_owned);
        named.filter(|node| generator.get("nodes").and_then(|n| n.get(node)).is_some())
    };
    let item = match node {
        Some(node) => generator.get_mut("nodes")?.get_mut(&node)?,
        None => generator.get_mut("outputs")?.get_mut(name)?,
    };
    item.as_table_like_mut()
}

fn keys_of(item: &Item) -> Result<Vec<Key>, String> {
    #[derive(serde::Deserialize)]
    struct Keys {
        keys: Vec<Key>,
    }
    // Either way of writing them (`[[...]]` too), read as the build does.
    let mut doc = DocumentMut::new();
    doc.insert("keys", item.clone());
    toml::from_str::<Keys>(&doc.to_string()).map(|k| k.keys).map_err(|e| e.message().to_owned())
}

/// As short as it reads back the same (`0.1`, not its f64).
fn number(x: f32) -> f64 {
    x.to_string().parse().unwrap_or(f64::from(x))
}

/// The keys, one a line.
fn written(keys: &[Key]) -> Array {
    let mut list = Array::new();
    for key in keys {
        let mut table = InlineTable::new();
        table.insert("time", number(key.time).into());
        if let Some(value) = key.value {
            let value = match value.as_slice() {
                [x] => number(*x).into(),
                all => Value::Array(all.iter().copied().map(number).collect()),
            };
            table.insert("value", value);
        }
        if key.interpolation != Interpolation::default() {
            table.insert("interpolation", key.interpolation.word().into());
        }
        let mut value = Value::InlineTable(table);
        value.decor_mut().set_prefix("\n  ");
        list.push_formatted(value);
    }
    list.set_trailing("\n");
    list.set_trailing_comma(true);
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_animation::Value as KeyValue;

    const EMBERS: &str = "# Over a fire.
[generators.embers.outputs.particles]
op = \"particles\"
rate = 90.0  # a lot
material = \"material\"

[generators.embers.outputs.material]
op = \"material\"
";

    fn key(time: f32, value: f32) -> Key {
        Key::new(time, KeyValue::number(value), Interpolation::default())
    }

    #[test]
    fn tracks_are_added_changed_and_removed_keeping_the_file() {
        assert_eq!(read(EMBERS, "embers.particles").unwrap(), []);
        let one = edit(EMBERS, "embers.particles", "size", |k| k.extend([key(1.0, 0.0), key(0.0, 0.1)])).unwrap();
        let tracks = "\n[generators.embers.outputs.particles.tracks]\nsize = [\n  { time = 0.0, value = 0.1 },\n  { time = 1.0, value = 0.0 },\n]\n";
        assert_eq!(one, EMBERS.replace("\n[generators.embers.outputs.material]", &format!("{tracks}\n[generators.embers.outputs.material]")));
        let had = read(&one, "embers.particles").unwrap();
        assert_eq!((had[0].0.as_str(), had[0].1.as_ref().unwrap().keys.len()), ("size", 2));
        // A key moved onto another takes its place.
        let moved = edit(&one, "embers.particles", "size", |k| {
            let mut key = k.remove(0);
            key.time = 1.0;
            k.push(key);
        });
        assert_eq!(read(&moved.unwrap(), "embers.particles").unwrap()[0].1.as_ref().unwrap().keys, [key(1.0, 0.1)]);
        // The last key gone, the track and its table are.
        assert_eq!(edit(&one, "embers.particles", "size", Vec::clear).unwrap(), EMBERS);
    }

    #[test]
    fn a_function_is_chosen_keeping_the_file() {
        assert_eq!(setting(EMBERS, "embers.particles", "update"), Ok(None));
        let one = with_setting(EMBERS, "embers.particles", "update", "particles/swirl").unwrap();
        assert_eq!(one, EMBERS.replace("material = \"material\"\n", "material = \"material\"\nupdate = \"particles/swirl\"\n"));
        let noted = one.replace("swirl\"", "swirl\"  # round");
        let two = with_setting(&noted, "embers.particles", "update", "engine:particles/over_life").unwrap();
        assert_eq!(two, noted.replace("particles/swirl", "engine:particles/over_life"));
        assert_eq!(setting(&two, "embers.particles", "update").unwrap().as_deref(), Some("engine:particles/over_life"));
        assert!(with_setting(EMBERS, "embers.other", "update", "x").is_err());
    }

    #[test]
    fn a_node_or_an_inline_table_has_them_too() {
        let node = "[generators.a.nodes.fire]\nop = \"particles\"\n\n[generators.a.outputs]\nparticles = \"fire\"\n";
        let made = edit(node, "a.particles", "size", |k| k.push(key(0.5, 2.0))).unwrap();
        assert!(made.contains("[generators.a.nodes.fire.tracks]"), "{made}");
        assert_eq!(read(&made, "a.particles").unwrap().len(), 1);
        let inline = "[generators.a]\noutputs = { particles = { op = \"particles\" } }\n";
        let made = edit(inline, "a.particles", "size", |k| k.push(key(0.5, 2.0))).unwrap();
        assert_eq!(read(&made, "a.particles").unwrap().len(), 1, "{made}");
    }

    #[test]
    fn a_track_that_cant_be_used_says_why() {
        let text = EMBERS.replace("rate", "tracks = { size = [{ time = 2.0, value = 1.0 }], spin = 3 }\nrate");
        let read = read(&text, "embers.particles").unwrap();
        assert!(read[0].1.as_ref().unwrap_err().contains("0 to 1"));
        assert!(read[1].1.is_err());
        assert!(super::read("[", "embers.particles").is_err());
        assert!(edit(&text, "embers.other", "size", |_| ()).is_err());
    }
}
