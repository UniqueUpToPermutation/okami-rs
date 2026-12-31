//! Who's seen while nobody has joined (docs/design/multiplayer.md §3, "Players"), in the
//! pixels drawn: a scene's players nobody plays yet are `Disabled`, and not drawn; what
//! else is `Disabled` stands there to be seen, and what's `Hidden` isn't.

use std::path::PathBuf;

use okami_examples::headless::{Headless, Pace, STEP};
use okami_sim::{PLAYERS, PlayerChange};

const SIZE: (u32, u32) = (60, 10);

/// Six boxes side by side, a sixth of the picture each: players 1 to 4, a
/// disabled crate and a hidden one.
fn scene() -> String {
    let mut text = String::from(
        r#"
[[entity]]
name = "camera"
[entity.Transform]
translation = [0, 0, 10]
[entity.Camera]
projection = "orthographic"
height = 1.0
"#,
    );
    let marks = [
        "[entity.PlayedBy]\nplayer = 1",
        "[entity.PlayedBy]\nplayer = 2\n[entity.Disabled]",
        "[entity.PlayedBy]\nplayer = 3\n[entity.Disabled]",
        "[entity.PlayedBy]\nplayer = 4\n[entity.Disabled]",
        "[entity.Disabled]",
        "[entity.Hidden]",
    ];
    for (i, marks) in marks.iter().enumerate() {
        let x = i as f32 - 2.5;
        // What's drawn is under it, as a player's prefab has it.
        text += &format!(
            "[[entity]]\nname = \"box {i}\"\n[entity.Transform]\ntranslation = [{x}, 0, 0]\n{marks}\n\
             [[entity]]\nname = \"look {i}\"\nparent = \"box {i}\"\n[entity.Transform]\n\
             [entity.MeshDraw]\nmesh = \"#box.mesh\"\nmaterial = \"#white.material\"\n"
        );
    }
    text + r#"
[generators.box.outputs.mesh]
value = { op = "cube", size = 0.8 }

[generators.white.outputs.material]
op = "material"
domain = "mesh"
color = [1.0, 1.0, 1.0]
"#
}

/// Whether each box is drawn, by the pixel in its middle.
fn seen(game: &Headless) -> [bool; 6] {
    let pixels = game.pixels().unwrap();
    let width = SIZE.0 as usize;
    std::array::from_fn(|i| pixels[4 * (width * (SIZE.1 as usize / 2) + width * (2 * i + 1) / 12)] > 128)
}

#[test]
fn players_nobody_plays_are_not_drawn() {
    let _alone = crate::alone();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("players_project");
    for folder in ["config", "content/scenes"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::fs::write(dir.join("okami.toml"), "[project]\nname = \"players\"\n").unwrap();
    let config = "[engine]\nmodules = [\"content\", \"render\", \"sim\"]\n[modules.content]\nout = \"target/content\"\n\
                  [modules.sim]\nclear_color = [0.0, 0.0, 0.0]\nscene = \"scenes/main.scene.toml\"\n";
    std::fs::write(dir.join("config/engine.toml"), config).unwrap();
    std::fs::write(dir.join("content/scenes/main.scene.toml"), scene()).unwrap();
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("content/players");
    let mut game =
        Headless::start_at(&dir, |_| Ok(()), |_| {}, SIZE, &out, Pace::Rounds { step: STEP, deltas: 2 }).expect("it starts");
    let rounds = |game: &mut Headless, wanted: [bool; 6], when: &str| {
        for _ in 0..2000 {
            game.round().unwrap();
            if seen(game) == wanted {
                break;
            }
        }
        // And it stays so.
        for _ in 0..30 {
            game.round().unwrap();
            assert_eq!(seen(game), wanted, "{when}");
        }
    };
    // (The disabled crate is seen, the hidden one isn't.)
    rounds(&mut game, [true, false, false, false, true, false], "nobody joined");
    game.send(PLAYERS, PlayerChange::Joined(3)).unwrap();
    rounds(&mut game, [true, false, true, false, true, false], "the third joined");
    game.send(PLAYERS, PlayerChange::Left(3)).unwrap();
    rounds(&mut game, [true, false, false, false, true, false], "and left");
}
