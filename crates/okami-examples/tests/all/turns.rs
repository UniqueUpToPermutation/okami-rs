//! The engine without threads (docs/design/web.md), on real projects: the
//! sim, content and the renderer never find each other's mail missing.

use std::path::PathBuf;

use okami_examples::{GameFn, headless::{Headless, STEP}, project_dir};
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
