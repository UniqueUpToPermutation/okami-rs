//! okami-examples' tests, one program: a program per file would link the
//! engine, and its debug info, once each.
//!
//! The asset and component registries are global, so the tests share them
//! and run **one at a time**: each starts with [`alone`]. (In parallel, one
//! project's content answers for another's, and scenes never load.)

mod between;
mod editor;
mod editor_helper;
mod golden;
mod turns;

use std::sync::{Mutex, MutexGuard};

/// Wait for the other tests: hold what this returns until the test's end.
fn alone() -> MutexGuard<'static, ()> {
    static RUNNING: Mutex<()> = Mutex::new(());
    // A test that failed holding it doesn't fail the others.
    RUNNING.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
