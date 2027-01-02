//! okami-examples' tests, one program: a program per file would link the
//! engine, and its debug info, once each.
//!
//! The asset and component registries are global, so the tests share them
//! and run **one at a time**: each starts with [`alone`]. (In parallel, one
//! project's content answers for another's, and scenes never load.)

mod between;
mod billboards;
mod occlusion;
mod editor;
mod cutscene;
mod doorway;
mod third_person;
mod first_person;
mod editor_helper;
mod golden;
mod locomotion;
mod mannequin;
mod players;
mod scene_generators;
mod scene_session;
mod sculpt;
mod turns;
mod wood_together;

use std::{sync::{Mutex, MutexGuard}, time::{Duration, Instant}};

/// Wait for the other tests: hold what this returns until the test's end.
fn alone() -> MutexGuard<'static, ()> {
    static RUNNING: Mutex<()> = Mutex::new(());
    // A test that failed holding it doesn't fail the others.
    RUNNING.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A folder and all in it, for a test to change.
fn copy(from: &std::path::Path, to: &std::path::Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let (from, to) = (entry.as_ref().unwrap().path(), to.join(entry.unwrap().file_name()));
        if from.is_dir() { copy(&from, &to) } else { std::fs::write(to, std::fs::read(from).unwrap()).unwrap() }
    }
}

/// Of what each round drew, and when: what can be judged for being between two ticks, with none
/// if the machine is too slow. After a round that took long the newest tick may be all there is to
/// show, and the sim gives up the ticks it missed. The picture is up to 0.1 s and a tick late, so
/// that's seen for as long after: only rounds with nothing but quick ones in the 0.2 s before count.
fn in_time<T: Copy>(seen: &[(Instant, T)]) -> Vec<T> {
    let Some(&(mut quick_since, _)) = seen.first() else { return Vec::new() };
    let mut judged = Vec::new();
    for pair in seen.windows(2) {
        let (before, (at, drawn)) = (pair[0].0, pair[1]);
        if at - before >= Duration::from_millis(60) {
            quick_since = at;
        } else if at - quick_since >= Duration::from_millis(200) {
            judged.push(drawn);
        }
    }
    if judged.is_empty() {
        eprintln!("this machine is too slow to check what's drawn between ticks");
    }
    judged
}
