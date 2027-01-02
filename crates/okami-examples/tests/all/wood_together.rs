//! A host and somebody who joins it, loading the same big wood at the same time
//! (docs/design/lod.md §8): over the real network, both in this process.

use std::{
    collections::BTreeSet,
    fmt::Write as _,
    net::UdpSocket,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use okami_block::{Block, In, Io, Ports};
use okami_ecs::Query;
use okami_examples::{headless::Headless, project_dir};
use okami_sim::{
    Game, ScenePlay,
    brush::{BrushMade, MadeKey},
};

/// Trees in a row along x, a metre apart, the two players at its ends.
const TREES: u32 = 12_000;
/// How many are made a step: an entity each.
const BATCH: usize = 2000;

fn project(name: &str, shared: bool) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("wood together").join(name);
    let _ = std::fs::remove_dir_all(&dir);
    crate::copy(&project_dir("wood"), &dir);
    let mut text = String::new();
    for (player, x) in [(1, 0), (2, TREES)] {
        let _ = write!(
            text,
            "[[entity]]\nname = \"player {player}\"\n[entity.Transform]\ntranslation = [{x}, 2, 20]\n[entity.Server]\npredicted = true\n[entity.PlayedBy]\nplayer = {player}\n{}\
             [[entity]]\nname = \"eyes {player}\"\nparent = \"player {player}\"\n[entity.Transform]\n[entity.Camera]\n",
            if player == 1 { "" } else { "[entity.Disabled]\n" },
        );
    }
    let positions: String = (0..TREES).map(|x| format!("[{x},0,0],")).collect();
    let _ = write!(
        text,
        "[[entity]]\nname = \"trees\"\n[entity.Transform]\n{}[entity.PointBrushes]\nbrush = 1\npalette.1 = {{ type = \"prefab\", prefab = \"#trees.one\" }}\n\
         [entity.Points]\npositions = [{positions}]\n\
         [generators.trees.outputs]\none = {{ op = \"entity\", components = {{ Transform = {{ scale = [1, 1, 1] }} }} }}\n",
        if shared { "[entity.Server]\n" } else { "" },
    );
    std::fs::write(dir.join("content/scenes/main.scene.toml"), text).unwrap();
    dir
}

/// What one of the two had as each of its ticks began, from its scene's first tree on.
#[derive(Default)]
struct Seen {
    counts: Vec<usize>,
    first: Vec<u32>,
}

/// Looks, in the sim: several ticks may go by in a round.
#[derive(Ports)]
struct Watch {
    #[input]
    made: In<Query<(BrushMade,)>>,
    #[input]
    plays: In<Query<(ScenePlay,)>>,
    /// Of a scene that's another's, the host's.
    joined: bool,
    /// A tick is several steps on a client, those stepped again and its own: whether one is under way.
    #[state]
    under_way: bool,
    seen: Arc<Mutex<Seen>>,
}

#[okami_block::block]
impl Block for Watch {
    fn process(&mut self, io: &Io) {
        let (made, plays) = (io.read(self.made), io.read(self.plays));
        let made = made.view();
        let Some(world) = made.world() else { return };
        if std::mem::replace(&mut self.under_way, world.is_again()) {
            return;
        }
        let Some((root, _)) = plays.view().iter().find(|(_, (play,))| play.from_host == self.joined) else { return };
        let trees: Vec<u32> = made
            .iter()
            .filter(|(e, _)| world.scene_of(*e) == root)
            .filter_map(|(_, (made,))| if let MadeKey::Point { point } = made.key { Some(point) } else { None })
            .collect();
        let mut seen = self.seen.lock().unwrap();
        if trees.is_empty() {
            return;
        }
        if seen.counts.is_empty() {
            seen.first = trees.iter().copied().collect::<BTreeSet<_>>().into_iter().collect();
        }
        seen.counts.push(trees.len());
    }
}

/// Play until all the trees are there, `go_on` says so, and at most a minute.
fn play(who: &str, shared: bool, network: &str, mut go_on: impl FnMut() -> bool) -> Seen {
    let dir = project(&format!("{} {who}", if shared { "shared" } else { "scenery" }), shared);
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (watched, joined) = (seen.clone(), who == "guest");
    let game = move |game: &mut Game<'_>| {
        let seen = watched.clone();
        game.add("watch", move || Watch { made: In::default(), plays: In::default(), joined, under_way: false, seen: seen.clone() });
        Ok(())
    };
    let mut engine =
        Headless::start_networked(&dir, game, |_| {}, (32, 32), Path::new(&dir.join("out")), toml::from_str(network).unwrap()).unwrap();
    let (started, there) = (Instant::now(), || seen.lock().unwrap().counts.last().copied().unwrap_or(0));
    while there() < TREES as usize || go_on() {
        engine.round().unwrap();
        assert!(started.elapsed() < Duration::from_secs(60), "{who}: {} of {TREES} trees", there());
    }
    std::mem::take(&mut *seen.lock().unwrap())
}

/// Who joins, as the host's test starts it: a program of its own, as what's loaded is known once a program.
#[test]
#[ignore = "run by the others here"]
fn guest() {
    let Ok(address) = std::env::var(GUEST) else { return };
    let (address, shared) = address.split_once(' ').unwrap();
    let seen = play("guest", shared == "true", &format!("join = \"{address}\""), || false);
    println!("{SEEN}{}", serde_json::to_string(&(&seen.counts, &seen.first)).unwrap());
}

/// The environment variable telling a guest the host's address and whether the wood is shared.
const GUEST: &str = "OKAMI_TEST_GUEST";
/// What a guest saw comes after this.
const SEEN: &str = "SEEN ";

fn together(shared: bool) {
    let _alone = crate::alone();
    let address = UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let mut guest = Command::new(std::env::current_exe().unwrap())
        .args(["wood_together::guest", "--exact", "--ignored", "--nocapture"])
        .env(GUEST, format!("{address} {shared}"))
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let hosts = play("host", shared, &format!("host = \"{address}\""), || guest.try_wait().unwrap().is_none());
    let said = guest.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&said.stdout).into_owned();
    let seen = said.lines().find_map(|line| Some(line.split_once(SEEN)?.1)).unwrap_or_else(|| panic!("the guest: {said}"));
    let (counts, first): (Vec<usize>, Vec<u32>) = serde_json::from_str(seen).unwrap();
    let guests = Seen { counts, first };
    println!("host {:?}\nguest {:?}", distinct(&hosts.counts), distinct(&guests.counts));
    println!("first {:?} {:?}, {:?} {:?}", hosts.first.first(), hosts.first.last(), guests.first.first(), guests.first.last());
    for seen in [&hosts, &guests] {
        // Both players stand among trees from the first on, whoever's computer it is.
        assert!([0, 1, 100, TREES - 100, TREES - 1].iter().all(|tree| seen.first.contains(tree)), "{:?}..{:?}", seen.first.first(), seen.first.last());
        // Never more at once than a step's.
        let most = seen.counts.iter().scan(0, |before, &now| Some(now.saturating_sub(std::mem::replace(before, now)))).max().unwrap();
        assert!(most <= BATCH, "{most} in one tick: {:?}", distinct(&seen.counts));
    }
    assert_eq!(hosts.first, guests.first, "the same ones first");
}

fn distinct(counts: &[usize]) -> Vec<usize> {
    let mut counts = counts.to_vec();
    counts.dedup();
    counts
}

#[test]
fn a_wood_of_scenery_fills_in_alike_for_host_and_guest() {
    together(false);
}

#[test]
fn a_shared_wood_fills_in_alike_for_host_and_guest() {
    together(true);
}
