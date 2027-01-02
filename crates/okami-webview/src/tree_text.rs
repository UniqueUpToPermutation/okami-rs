//! An animation tree's text (`.animation.toml`) with an edit made to it: only
//! what the edit changes is written again, so comments, order and how the rest
//! is laid out stay (the file is for people too).

use okami_animation::{tree::TreeFile, tree_edit::TreeEdit};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Key, RawString, Table, TableLike, Value};

/// The file `text` is, if it reads.
pub fn read(text: &str) -> Result<TreeFile, String> {
    toml::from_str(text).map_err(|err| err.message().to_owned())
}

/// `text` with `edit` made to it.
pub fn edited(text: &str, edit: &TreeEdit) -> Result<String, String> {
    let mut file = read(text)?;
    let mut doc: DocumentMut = text.parse().map_err(|err: toml_edit::TomlError| err.message().to_owned())?;
    // What's renamed keeps its place, and the comments over it.
    rename(&mut doc, edit, &file);
    // (Then who names it is still to be changed.)
    let was = value(&read(&doc.to_string())?)?;
    file.apply(edit)?;
    let new = value(&file)?;
    let (Some(was), Some(new)) = (was.as_table(), new.as_table()) else { return Err("not a table".into()) };
    write_table(doc.as_table_mut(), was, new, 0);
    Ok(doc.to_string())
}

fn rename(doc: &mut DocumentMut, edit: &TreeEdit, file: &TreeFile) {
    let (table, from, to) = match edit {
        TreeEdit::RenameNode { node, to } if !file.nodes.contains_key(to) => (doc.get_mut("nodes"), node, to),
        TreeEdit::RenameParameter { parameter, to } if !file.parameters.contains_key(to) => (doc.get_mut("parameters"), parameter, to),
        TreeEdit::RenameState { node, state, to } => {
            (doc.get_mut("nodes").and_then(|n| n.get_mut(node)).and_then(|n| n.get_mut("states")), state, to)
        }
        _ => return,
    };
    let Some(table) = table.and_then(Item::as_table_like_mut) else { return };
    if table.contains_key(to) {
        return;
    }
    // (Taken out and put back in order, each with the key it was written with.)
    let keys: Vec<String> = table.iter().map(|(key, _)| key.to_owned()).collect();
    let entries: Vec<(Key, Item)> = keys.iter().filter_map(|key| Some((table.key(key)?.clone(), table.remove(key)?))).collect();
    for (key, item) in entries {
        let key = match key.get() == from {
            true => Key::new(to).with_leaf_decor(key.leaf_decor().clone()).with_dotted_decor(key.dotted_decor().clone()),
            false => key,
        };
        table.entry_format(&key).or_insert(item);
    }
}

/// As TOML has it, its numbers as short as they were written: an `f32`'s 0.1
/// isn't 0.10000000149011612.
fn value(file: &TreeFile) -> Result<toml::Value, String> {
    fn shorten(value: &mut toml::Value) {
        match value {
            toml::Value::Float(x) => {
                if let Ok(short) = (*x as f32).to_string().parse() {
                    *x = short;
                }
            }
            toml::Value::Array(items) => items.iter_mut().for_each(shorten),
            toml::Value::Table(table) => table.iter_mut().for_each(|(_, v)| shorten(v)),
            _ => {}
        }
    }
    let mut value = toml::Value::try_from(file).map_err(|err| err.to_string())?;
    shorten(&mut value);
    Ok(value)
}

/// What differs between `was` and `new` written into `table`; `depth`: how
/// many tables it's in.
fn write_table(table: &mut dyn TableLike, was: &toml::Table, new: &toml::Table, depth: usize) {
    for key in was.keys().filter(|key| !new.contains_key(*key)) {
        table.remove(key);
    }
    for (key, new) in new {
        if was.get(key) == Some(new) {
            continue;
        }
        match (table.get_mut(key), was.get(key)) {
            (Some(item), Some(was)) => write_item(item, was, new, depth),
            // (`was` has every default said, which the text may not.)
            (Some(item), None) => *item = made(new, depth, key),
            (None, _) => {
                table.insert(key, made(new, depth, key));
            }
        }
    }
}

fn write_item(item: &mut Item, was: &toml::Value, new: &toml::Value, depth: usize) {
    match (was, new) {
        (toml::Value::Table(was), toml::Value::Table(new)) if item.is_table_like() => {
            match item.as_inline_table_mut() {
                Some(table) => write_inline(table, was, new, depth + 1),
                None => write_table(item.as_table_like_mut().expect("checked"), was, new, depth + 1),
            }
        }
        (toml::Value::Array(was), toml::Value::Array(new)) if item.is_array() => {
            write_array(item.as_array_mut().expect("checked"), was, new);
        }
        _ => match item.as_value_mut() {
            Some(value) => replace(value, new),
            None => *item = Item::Value(inline(new)),
        },
    }
}

/// [`write_table`] of one on a line: the space before its end stays there,
/// whichever is its last now.
fn write_inline(table: &mut InlineTable, was: &toml::Table, new: &toml::Table, depth: usize) {
    fn last(table: &mut InlineTable) -> Option<&mut toml_edit::Decor> {
        table.iter_mut().last().map(|(_, value)| value.decor_mut())
    }
    let room = last(table).and_then(|d| Some(d.suffix()?.clone()));
    if let Some(decor) = last(table) {
        decor.set_suffix("");
    }
    write_table(table, was, new, depth);
    if let (Some(room), Some(decor)) = (room, last(table)) {
        decor.set_suffix(room);
    }
}

/// `value` is `new` now, with the space and comments round it as they were.
fn replace(value: &mut Value, new: &toml::Value) {
    let decor = value.decor().clone();
    let whole = value.is_integer();
    *value = match new {
        // `0` stays as short once it's 2.
        toml::Value::Float(x) if whole && x.fract() == 0.0 && x.abs() < 1e9 => (*x as i64).into(),
        _ => inline(new),
    };
    *value.decor_mut() = decor;
}

fn write_array(array: &mut Array, was: &[toml::Value], new: &[toml::Value]) {
    if array.len() != was.len() {
        // (Not what was read: written whole.)
        array.clear();
        new.iter().for_each(|v| array.push(inline(v)));
        return;
    }
    let same = was.iter().zip(new).take_while(|(a, b)| a == b).count();
    let rest = was.len().min(new.len()) - same;
    let end = was.iter().rev().zip(new.iter().rev()).take(rest).take_while(|(a, b)| a == b).count();
    let (gone, come) = (was.len() - same - end, new.len() - same - end);
    // What's there both before and after is changed in place.
    let kept = gone.min(come);
    for i in same..same + kept {
        let value = array.get_mut(i).expect("as long as `was`");
        match (&was[i], &new[i]) {
            (toml::Value::Table(was), toml::Value::Table(new)) if value.is_inline_table() => {
                write_inline(value.as_inline_table_mut().expect("checked"), was, new, 2);
            }
            (toml::Value::Array(was), toml::Value::Array(new)) if value.is_array() => write_array(value.as_array_mut().expect("checked"), was, new),
            _ => replace(value, &new[i]),
        }
    }
    for _ in kept..gone {
        array.remove(same + kept);
    }
    // A new one on a line of its own if the others are (and without the
    // comment that may be over its neighbour).
    let neighbour = array.get(0).and_then(|v| v.decor().prefix()).and_then(RawString::as_str).unwrap_or("");
    let before = match neighbour.rfind('\n') {
        Some(line) => neighbour[line..].to_owned(),
        None if array.is_empty() => String::new(),
        None => " ".to_owned(),
    };
    for (i, value) in new.iter().enumerate().take(same + come).skip(same + kept) {
        let mut value = inline(value);
        value.decor_mut().set_prefix(if i == 0 && !before.starts_with('\n') { "" } else { &before });
        array.insert_formatted(i, value);
    }
}

/// A value on one line.
fn inline(value: &toml::Value) -> Value {
    match value {
        toml::Value::String(s) => s.as_str().into(),
        toml::Value::Integer(i) => (*i).into(),
        // (Whole ones as people write them: 90, not 90.0.)
        toml::Value::Float(x) if x.fract() == 0.0 && x.abs() < 1e9 => (*x as i64).into(),
        toml::Value::Float(x) => (*x).into(),
        toml::Value::Boolean(on) => (*on).into(),
        toml::Value::Datetime(at) => at.to_string().into(),
        toml::Value::Array(items) => items.iter().map(inline).collect::<Array>().into(),
        toml::Value::Table(table) => table.iter().map(|(k, v)| (Key::new(k), inline(v))).collect::<InlineTable>().into(),
    }
}

/// Something new: a node's a table of its own, with a line for each point and
/// transition; `[layout]` and the like too; the rest on a line.
fn made(value: &toml::Value, depth: usize, key: &str) -> Item {
    let toml::Value::Table(new) = value else {
        let mut value = inline(value);
        if matches!(key, "points" | "transitions")
            && let Some(array) = value.as_array_mut().filter(|a| !a.is_empty())
        {
            array.iter_mut().for_each(|v| v.decor_mut().set_prefix("\n  "));
            array.set_trailing("\n");
            array.set_trailing_comma(true);
        }
        return Item::Value(value);
    };
    if depth == 0 {
        let mut table = Table::new();
        for (key, value) in new {
            table.insert(key, made(value, 1, key));
        }
        // (`[nodes]` has nothing but tables in it.)
        table.set_implicit(key == "nodes");
        return Item::Table(table);
    }
    // A node, by what it's made of; not a parameter or a state.
    if depth == 1 && new.contains_key("op") {
        let mut table = Table::new();
        let op = std::iter::once("op").filter_map(|op| new.get_key_value(op));
        for (key, value) in op.chain(new.iter().filter(|(key, _)| *key != "op")) {
            table.insert(key, made(value, 2, key));
        }
        table.decor_mut().set_prefix("\n");
        return Item::Table(table);
    }
    Item::Value(inline(value))
}

#[cfg(test)]
mod tests {
    use okami_animation::tree::{NodeTable, ParameterTable, PartTable, TreeTransitionTable};

    use super::*;

    const FILE: &str = include_str!("../../okami-examples/projects/third_person/content/person.animation.toml");

    /// The lines an edit took and the ones it put there.
    fn lines(before: &str, after: &str) -> (Vec<String>, Vec<String>) {
        let only = |a: &str, b: &str| a.lines().filter(|l| !b.lines().any(|o| o == *l)).map(str::to_owned).collect();
        (only(before, after), only(after, before))
    }

    fn edit(text: &str, edit: TreeEdit) -> String {
        let out = edited(text, &edit).unwrap_or_else(|why| panic!("{edit:?}: {why}"));
        let (mut wanted, got) = (read(text).unwrap(), read(&out).unwrap_or_else(|why| panic!("{why}\n{out}")));
        wanted.apply(&edit).unwrap();
        assert_eq!(got, wanted, "the text says what the edit does");
        out
    }

    #[test]
    fn a_point_moved_changes_its_line_only() {
        let Some(NodeTable::Blend2d { by, mut points }) = read(FILE).unwrap().nodes.remove("move") else { panic!() };
        points[11].speed = Some(0.7);
        points[1].at = okami_animation::Value::vector(&[0.0, 1.1]);
        let out = edit(FILE, TreeEdit::SetNode { node: "move".into(), table: NodeTable::Blend2d { by: by.clone(), points: points.clone() } });
        let (gone, come) = lines(FILE, &out);
        assert_eq!(gone.len(), 2);
        assert_eq!(come, [r#"  { at = [0, 1.1], clip = "Walk_Loop" },"#, r#"  { at = [-1.5, 0], clip = "Jog_Left_Loop", speed = 0.7 },"#]);
        // One taken out, and one put in.
        points.remove(2);
        let out = edit(&out, TreeEdit::SetNode { node: "move".into(), table: NodeTable::Blend2d { by: by.clone(), points: points.clone() } });
        points.push(PartTable { clip: Some("Jump_Loop".into()), at: okami_animation::Value::vector(&[9.0, 0.5]), ..Default::default() });
        let out = edit(&out, TreeEdit::SetNode { node: "move".into(), table: NodeTable::Blend2d { by, points } });
        assert!(out.contains("\n  { at = [9, 0.5], clip = \"Jump_Loop\" }"), "{out}");
        assert!(out.contains("  # No clips yet of walking sideways"), "the comment inside stays");
    }

    #[test]
    fn what_is_renamed_keeps_its_place_and_comments() {
        let out = edit(FILE, TreeEdit::RenameNode { node: "move".into(), to: "go".into() });
        assert!(out.contains("[nodes.go]                   # `at`"), "{out}");
        assert!(out.find("[nodes.ahead]") < out.find("[nodes.go]") && out.find("[nodes.go]") < out.find("[nodes.feet]"));
        assert!(out.contains("states.move = { node = \"go\" }"));
        let out = edit(&out, TreeEdit::RenameState { node: "feet".into(), state: "move".into(), to: "on_foot".into() });
        assert!(out.contains("states.on_foot = { node = \"go\" }\nstates.turn_left"), "{out}");
        let out = edit(&out, TreeEdit::RenameParameter { parameter: "turning".into(), to: "swing".into() });
        assert!(out.contains("swing = { from = \"turning\", smooth = 0.15 }    # degrees a second"), "{out}");
        assert!(read(&out).unwrap().build().is_ok());
    }

    #[test]
    fn new_ones_read_like_the_rest() {
        let clip = NodeTable::Clip { clip: "Wave".into(), speed: None, looping: None, moves: None };
        let out = edit(FILE, TreeEdit::SetNode { node: "wave".into(), table: clip });
        assert!(out.ends_with("\n\n[nodes.wave]\nop = \"clip\"\nclip = \"Wave\"\n"), "{out}");
        let out = edit(&out, TreeEdit::SetParameter { parameter: "tired".into(), table: ParameterTable::Value(okami_animation::Value::number(0.25)) });
        assert!(out.contains("\ntired = 0.25\n"), "{out}");
        let out = edit(&out, TreeEdit::Places { places: vec![("wave".into(), [10.0, 20.0]), ("feet/fall".into(), [1.0, 2.0])] });
        assert!(out.ends_with("[layout]\n\"feet/fall\" = [1, 2]\nwave = [10, 20]\n"), "{out}");
        let out = edit(&out, TreeEdit::SetState { node: "feet".into(), state: "wave".into(), part: PartTable { node: Some("wave".into()), ..Default::default() } });
        assert!(out.contains("states.wave = { node = \"wave\" }"), "{out}");
        let go = TreeTransitionTable { from: "move".into(), to: "wave".into(), when: Default::default(), on_finish: true, duration: 0.2 };
        let out = edit(&out, TreeEdit::SetTransition { node: "feet".into(), index: 11, table: go });
        assert_eq!(out.matches("\n  { ").count(), FILE.matches("\n  { ").count() + 1, "{out}");
        let out = edit(&out, TreeEdit::DeleteNode { node: "ahead".into() });
        assert!(!out.contains("[nodes.ahead]") && !out.contains("node = \"ahead\""));
    }
}
