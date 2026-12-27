//! The engine without threads (docs/design/web.md), on real projects: the
//! sim, content and the renderer never find each other's mail missing.

use std::{path::PathBuf, time::{Duration, Instant}};

use okami_sim::Timing;
use okami_examples::{GameFn, headless::{Headless, Pace, STEP}, project_dir};
use okami_visual::{MeshBackend, static_mesh::MeshDraw};

fn start(name: &str, game: GameFn, deltas: i64) -> Headless {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join(name);
    Headless::start(&project_dir(name), game, (64, 36), &out, deltas).unwrap_or_else(|err| panic!("{name}: {err}"))
}

/// Were the sim passed over for want of a delta, or the frame drawn without
/// one, the scene's time would stand still for a round.
#[test]
fn every_round_draws_a_new_step() {
    let _alone = crate::alone();
    for deltas in [2, 3] {
        let mut engine = start("sky", okami_examples::sky::game, deltas);
        let mut last: Option<f64> = None;
        let mut stepped = 0;
        for round in 0..500 {
            engine.round().unwrap();
            // 0 until the scene starts.
            let time = engine.time().filter(|t| *t > 0.0);
            if let (Some(last), Some(time)) = (last, time) {
                let step = time - last;
                assert!((step - STEP).abs() < 1e-4, "round {round}, {deltas} deltas: {step} s");
                stepped += 1;
            }
            assert!(last.is_none() || time.is_some());
            last = time;
        }
        assert!(stepped > 300, "{deltas} deltas: the scene hardly ran ({stepped} steps)");
    }
}

/// A CSG object's meshes are made by the sim and go through content: content
/// has its turn between the two, so none is ever drawn a frame late.
#[test]
fn a_mesh_made_in_code_is_drawn_in_the_round_that_makes_it() {
    let _alone = crate::alone();
    let mut engine = start("csg", okami_examples::csg::game, 2);
    let mut drawn = 0;
    for round in 0..200 {
        engine.round().unwrap();
        let world = engine.scene().world();
        let Some(draws) = world.storage::<MeshDraw>() else { continue };
        for (entity, draw) in draws.iter() {
            let there = world.asset::<MeshBackend>(draw.mesh.key()).is_some();
            assert!(there, "round {round}: {entity:?}'s mesh {} isn't on the GPU", draw.mesh.path());
            drawn += 1;
        }
    }
    assert!(drawn > 0, "nothing was drawn");
}

/// With a fixed tick, rounds at the display's rate: a round draws between the
/// last two ticks, whether it stepped the sim or not, and the scene keeps the
/// clock's time.
#[test]
fn rounds_draw_between_fixed_ticks() {
    let _alone = crate::alone();
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content").join("sky");
    // Rounds oftener than ticks, and ticks oftener than rounds.
    for (rate, round) in [(30.0, 7), (120.0, 20)] {
        let game = okami_examples::sky::game;
        let mut engine = Headless::start_at(&project_dir("sky"), game, |_| {}, (64, 36), &out, Pace::Ticks(rate)).unwrap();
        let mut seen: Vec<(Instant, f64)> = Vec::new();
        let began = Instant::now();
        while seen.first().is_none_or(|(first, _)| first.elapsed() < Duration::from_secs(1)) {
            assert!(began.elapsed() < Duration::from_secs(20), "the scene never started");
            engine.round().unwrap();
            if let Some(time) = engine.time().filter(|&t| t > 0.0) {
                seen.push((Instant::now(), time));
            }
            std::thread::sleep(Duration::from_millis(round));
        }
        assert!(seen.windows(2).all(|w| w[1].1 >= w[0].1), "{rate} ticks: never back");
        let on_a_tick = |t: f64| ((t * rate) - (t * rate).round()).abs() < 0.01;
        // Of the rounds that came in time: after a longer wait than the picture may be late by
        // (0.1 s: a slow machine), the newest tick is all there is to show.
        let in_time: Vec<f64> = seen.windows(2).filter(|w| w[1].0 - w[0].0 < Duration::from_millis(60)).map(|w| w[1].1).collect();
        let between = in_time.iter().filter(|t| !on_a_tick(**t)).count();
        assert!(between * 2 >= in_time.len(), "{rate} ticks: {between} of {} rounds between two", in_time.len());
        // Once it's under way, as much time goes by in the scene as on the clock: unless a round
        // took so long that the sim gave up the ticks it missed (`max_dt`), as it should.
        if in_time.len() + 1 < seen.len() {
            eprintln!("{rate} ticks: this machine is too slow to check the scene's time");
            continue;
        }
        let (&(from, a), &(to, b)) = (&seen[seen.len() / 4], seen.last().unwrap());
        let (clock, scene) = ((to - from).as_secs_f64(), b - a);
        assert!((clock - scene).abs() < 0.1, "{rate} ticks: {scene} s in {clock} s");
    }
}

/// From a step a round to ticks and back, twice: the scene goes on from where
/// it was, never back, and is drawn as it is once it's a step a round again.
#[test]
fn the_timing_changes_between_rounds() {
    let _alone = crate::alone();
    let mut engine = start("sky", okami_examples::sky::game, 2);
    while engine.time().is_none_or(|t| t <= 0.0) {
        engine.round().unwrap();
    }
    let mut last = 0.0;
    let mut rounds = |engine: &mut Headless, count: usize| -> Vec<f64> {
        let mut steps = Vec::new();
        for _ in 0..count {
            engine.round().unwrap();
            let time = engine.time().unwrap();
            assert!(time >= last, "back from {last} to {time}");
            steps.push(time - last);
            last = time;
            std::thread::sleep(Duration::from_millis(5));
        }
        steps
    };
    for _ in 0..2 {
        // The first may wait for the deltas of the last ticks.
        let steps = rounds(&mut engine, 30);
        assert!(steps[10..].iter().all(|s| (s - STEP).abs() < 1e-4), "a step a round: {steps:?}");
        engine.set_timing(Timing::Fixed { rate: Some(20.0) }).unwrap();
        let steps = rounds(&mut engine, 80);
        let between = steps[20..].iter().filter(|s| **s > 0.0 && **s < 0.045).count();
        assert!(between > 30, "drawn between ticks: {steps:?}");
        engine.set_timing(Timing::Variable).unwrap();
    }
}
