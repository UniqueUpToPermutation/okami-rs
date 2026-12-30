//! State machines edited (`[[machine]]`, `[[state]]`, `[[transition]]`), as
//! the State Machines view and Properties ask.

use okami_animation::{edit::MachineEdit, machine::ANY};
use toml::{Table, Value};

use super::{good_name, list_mut, number, set_or_remove, text_of};

fn place(at: &[f32; 2]) -> Result<Value, String> {
    if at.iter().all(|x| x.is_finite()) { Ok(Value::Array(at.iter().copied().map(number).collect())) } else { Err("a state's place is two numbers".into()) }
}

fn new(values: &[(&str, &str)]) -> Table {
    values.iter().map(|&(key, value)| (key.to_owned(), Value::from(value))).collect()
}

/// Animation `name` is called `to` (`None`: it's gone) in the states and
/// transitions playing it.
pub(super) fn rename_animation(parts: &mut Table, name: &str, to: Option<&str>) {
    for state in parts.get_mut("state").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_table_mut) {
        let Some(animations) = state.get_mut("animations").and_then(Value::as_array_mut) else { continue };
        match to {
            Some(to) => animations.iter_mut().filter(|a| a.as_str() == Some(name)).for_each(|a| *a = Value::from(to)),
            None => animations.retain(|a| a.as_str() != Some(name)),
        }
        if animations.is_empty() {
            state.remove("animations");
        }
    }
    for transition in parts.get_mut("transition").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_table_mut) {
        if transition.get("animation").and_then(Value::as_str) == Some(name) {
            set_or_remove(transition, "animation", to.map(Value::from));
        }
    }
}

/// Edit the machines ([`MachineEdit`]).
pub fn edit(parts: &mut Table, edit: &MachineEdit) -> Result<(), String> {
    use MachineEdit as E;
    let (E::AddMachine { name: machine }
    | E::RenameMachine { name: machine, .. }
    | E::DeleteMachine { name: machine }
    | E::SetInitial { machine, .. }
    | E::AddState { machine, .. }
    | E::RenameState { machine, .. }
    | E::DeleteState { machine, .. }
    | E::SetAnimations { machine, .. }
    | E::Places { machine, .. }
    | E::AddTransition { machine, .. }
    | E::SetTransition { machine, .. }
    | E::DeleteTransition { machine, .. }) = edit;
    let own = |t: &Value| text_of(t, "machine") == Some(machine);
    let is = |t: &Value, name: &str| own(t) && text_of(t, "name") == Some(name);

    // The three lists, each put back at the end (an empty one isn't there).
    let mut machines = std::mem::take(list_mut(parts, "machine")?);
    let mut states = std::mem::take(list_mut(parts, "state")?);
    let mut transitions = std::mem::take(list_mut(parts, "transition")?);
    let there = |machines: &[Value], name: &str| machines.iter().position(|m| text_of(m, "name") == Some(name));
    let known = |states: &[Value], name: &str| {
        if states.iter().any(|s| is(s, name)) { Ok(()) } else { Err(format!("`{machine}` has no state `{name}`")) }
    };
    let free = |states: &[Value], name: &str| {
        good_name(name)?;
        if name == ANY || states.iter().any(|s| is(s, name)) { Err(format!("a state can't be called `{name}`: the name is taken")) } else { Ok(()) }
    };
    let from_known = |states: &[Value], name: &str| if name == ANY { Ok(()) } else { known(states, name) };
    let index_of = |transitions: &[Value], index: usize| {
        let mut all = transitions.iter().enumerate().filter(|(_, t)| own(t));
        all.nth(index).map(|(i, _)| i).ok_or("the transitions changed meanwhile")
    };
    let at = match edit {
        E::AddMachine { .. } => 0,
        _ => there(&machines, machine).ok_or_else(|| format!("there's no state machine `{machine}`"))?,
    };

    match edit {
        E::AddMachine { name } => {
            good_name(name)?;
            if there(&machines, name).is_some() {
                return Err(format!("there's a state machine `{name}` already"));
            }
            machines.push(Value::Table(new(&[("name", name)])));
        }
        E::RenameMachine { to, .. } => {
            good_name(to)?;
            if there(&machines, to).is_some() {
                return Err(format!("there's a state machine `{to}` already"));
            }
            machines[at]["name"] = Value::from(to.as_str());
            for table in states.iter_mut().chain(&mut transitions).filter(|t| own(t)) {
                table["machine"] = Value::from(to.as_str());
            }
        }
        E::DeleteMachine { .. } => {
            machines.remove(at);
            states.retain(|s| !own(s));
            transitions.retain(|t| !own(t));
        }
        E::SetInitial { state, .. } => {
            known(&states, state)?;
            set(&mut machines[at], "initial", Some(Value::from(state.as_str())));
        }
        E::AddState { name, place: to, .. } => {
            free(&states, name)?;
            let mut state = new(&[("machine", machine), ("name", name)]);
            state.insert("place".into(), place(to)?);
            states.push(Value::Table(state));
        }
        E::RenameState { name, to, .. } => {
            known(&states, name)?;
            free(&states, to)?;
            let to = Value::from(to.as_str());
            states.iter_mut().filter(|s| is(s, name)).for_each(|s| set(s, "name", Some(to.clone())));
            for transition in transitions.iter_mut().filter(|t| own(t)) {
                for end in ["from", "to"] {
                    if text_of(transition, end) == Some(name) {
                        set(transition, end, Some(to.clone()));
                    }
                }
            }
            if text_of(&machines[at], "initial") == Some(name) {
                set(&mut machines[at], "initial", Some(to));
            }
        }
        E::DeleteState { name, .. } => {
            known(&states, name)?;
            states.retain(|s| !is(s, name));
            transitions.retain(|t| !own(t) || (text_of(t, "from") != Some(name) && text_of(t, "to") != Some(name)));
            if text_of(&machines[at], "initial") == Some(name) {
                set(&mut machines[at], "initial", None);
            }
        }
        E::SetAnimations { name, animations, .. } => {
            known(&states, name)?;
            let list = (!animations.is_empty()).then(|| Value::Array(animations.iter().map(|a| Value::from(a.as_str())).collect()));
            states.iter_mut().filter(|s| is(s, name)).for_each(|s| set(s, "animations", list.clone()));
        }
        E::Places { places, .. } => {
            for (name, to) in places {
                known(&states, name)?;
                let to = place(to)?;
                states.iter_mut().filter(|s| is(s, name)).for_each(|s| set(s, "place", Some(to.clone())));
            }
        }
        E::AddTransition { from, to, trigger, .. } => {
            from_known(&states, from)?;
            known(&states, to)?;
            good_name(trigger)?;
            transitions.push(Value::Table(new(&[("machine", machine), ("from", from), ("to", to), ("trigger", trigger)])));
        }
        E::SetTransition { index, from, to, trigger, on_finish, duration, animation, .. } => {
            let i = index_of(&transitions, *index)?;
            let transition = &mut transitions[i];
            if let Some(from) = from {
                from_known(&states, from)?;
                set(transition, "from", Some(Value::from(from.as_str())));
            }
            if let Some(to) = to {
                known(&states, to)?;
                set(transition, "to", Some(Value::from(to.as_str())));
            }
            if let Some(trigger) = trigger {
                good_name(trigger)?;
                set(transition, "trigger", Some(Value::from(trigger.as_str())));
                set(transition, "on_finish", None);
            }
            match on_finish {
                Some(true) => {
                    set(transition, "trigger", None);
                    set(transition, "on_finish", Some(Value::Boolean(true)));
                }
                Some(false) => {
                    set(transition, "on_finish", None);
                    if text_of(transition, "trigger").is_none() {
                        let trigger = format!("to {}", text_of(transition, "to").unwrap_or_default());
                        set(transition, "trigger", Some(Value::from(trigger)));
                    }
                }
                None => {}
            }
            if text_of(transition, "from") == Some(ANY) && transition.get("on_finish").and_then(Value::as_bool) == Some(true) {
                return Err("from any state, a transition waits for a trigger".into());
            }
            if let Some(duration) = duration {
                if !(duration.is_finite() && *duration >= 0.0) {
                    return Err("a transition takes 0 seconds or more".into());
                }
                set(transition, "duration", (*duration > 0.0).then(|| number(*duration)));
            }
            if let Some(animation) = animation {
                set(transition, "animation", animation.as_deref().map(Value::from));
            }
        }
        E::DeleteTransition { index, .. } => {
            let i = index_of(&transitions, *index)?;
            transitions.remove(i);
        }
    }
    for (part, list) in [("machine", machines), ("state", states), ("transition", transitions)] {
        *list_mut(parts, part)? = list;
    }
    Ok(())
}

fn set(table: &mut Value, key: &str, value: Option<Value>) {
    if let Some(table) = table.as_table_mut() {
        set_or_remove(table, key, value);
    }
}
