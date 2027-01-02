//! How often the sim's step allocates, in every example once it's running, has
//! a limit: what a step needs only for itself is in its blocks' scratch memory
//! (`Io::scratch`), and what it hands on reuses its buffers, so steps take as
//! long as each other. A number that grows is a list made anew each step.
//!
//! The renderer isn't limited: most of what it allocates is wgpu's own, and
//! differs by GPU and driver. (A test binary of its own: an allocator is the
//! whole program's.)

use std::{
    alloc::{GlobalAlloc, Layout, System},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use okami_examples::{EXAMPLES, headless::Headless, project_dir};

/// The system's allocator, counting what every thread asks it for.
struct Counting;

static ASKED: AtomicU64 = AtomicU64::new(0);

// SAFETY: every call goes to `System` as it came.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ASKED.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        ASKED.fetch_add(1, Relaxed);
        unsafe { System.realloc(at, layout, size) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// How many times a step may allocate: what it did when this was written
/// (2026-12-30) and a tenth more. About 50 are rayon's, one for each block of
/// the Parallel phase. Went over? Look for a list made each step
/// (`io.scratch()`), or raise it knowingly. Went well under? Lower it.
const LIMITS: &[(&str, u64)] = &[
    ("chess", 60),
    ("csg", 60),
    ("cutscene", 112),
    ("fence", 60),
    ("first_person", 96),
    ("garden", 60),
    ("lights", 80),
    ("doorway", 128),
    ("locomotion", 84),
    ("mannequin", 70),
    ("notes", 125),
    ("post", 60),
    ("signals", 83),
    ("sky", 82),
    ("sounds", 76),
    ("sprites", 84),
    ("static_mesh", 85),
    ("tentacles", 94),
    ("wood", 60),
    ("terrain", 76),
    ("text", 106),
    ("third_person", 108),
];

#[test]
fn a_sim_step_hardly_allocates() {
    let mut over = Vec::new();
    for example in EXAMPLES {
        let name = example.name;
        let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("allocations").join(name);
        let mut engine = Headless::start(&project_dir(name), example.game, (64, 36), &out, 2).unwrap_or_else(|e| panic!("{name}: {e}"));
        // The scene loaded and started, every buffer as big as it gets.
        for _ in 0..200 {
            engine.round().unwrap();
        }
        let mut steps = Vec::with_capacity(200);
        let mut before = ASKED.load(Relaxed);
        for _ in 0..200 {
            engine
                .round_by(|label| {
                    let now = ASKED.load(Relaxed);
                    if label == "sim" {
                        steps.push(now - before);
                    }
                    before = now;
                })
                .unwrap();
            before = ASKED.load(Relaxed);
        }
        steps.sort_unstable();
        let (usual, often) = (steps[steps.len() / 2], steps[steps.len() * 95 / 100]);
        println!("{name}: usually {usual}, 95% of steps at most {often}, never more than {}", steps[steps.len() - 1]);
        match LIMITS.iter().find(|(limited, _)| *limited == name) {
            Some(&(_, limit)) if often <= limit => {}
            Some((_, limit)) => over.push(format!("{name}: {often} a step, more than {limit}")),
            None => over.push(format!("{name}: no limit in LIMITS ({often} a step)")),
        }
    }
    assert!(over.is_empty(), "the sim allocates more than it may:\n{}", over.join("\n"));
}
