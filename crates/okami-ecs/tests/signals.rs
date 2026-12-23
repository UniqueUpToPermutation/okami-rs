//! The game's signals, checked as a scene loads (docs/design/behaviours.md
//! §9). A test program of its own: they're the process's.

use okami_asset::{
    Registry,
    import::{Importer, LoadContext},
};
use okami_behaviour::{BehaviourEnum, declare_signals};
use okami_ecs::{PrefabImporter, PrefabParams};

#[derive(Debug, Clone, Copy, PartialEq, Eq, BehaviourEnum)]
enum Signal {
    Open,
    RollDone,
}

fn load(signal: &str) -> Result<(), String> {
    let text = format!(
        "[[entity]]\n[entity.Behaviour]\ngraph = \"b\"\n[behaviours.b.nodes]\n\
         t = {{ op = \"on\", signal = \"open\", then = \"s\" }}\ns = {{ op = \"send\", signal = \"{signal}\", to = \"self\" }}\n"
    );
    let compiled = PrefabImporter::compile(text.as_bytes(), &PrefabParams::default()).map_err(|e| e.to_string())?;
    PrefabImporter::load(&compiled, &LoadContext::new(Registry::new())).map(|_| ()).map_err(|e| e.to_string())
}

#[test]
fn only_the_games_signals_are_signals() {
    assert_eq!(load("anything"), Ok(()), "no game here: nobody knows them");
    declare_signals(Signal::CHOICES.iter().copied());
    assert_eq!(load("roll_done"), Ok(()));
    let e = load("rolldone").unwrap_err();
    assert!(e.contains("behaviour `b`: node `s`: there's no signal `rolldone`: the game's are open, roll_done"), "{e}");
}
