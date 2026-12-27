//! Hosting and joining, by the module, over real sockets on this computer: a sim that
//! only writes down what it's told stands in for the game.

use std::{
    net::{Ipv4Addr, UdpSocket},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use okami_asset::{Transform, glam::Vec3};
use okami_block::{Block, Inbox, Io, Out, Outbox, Ports, SHOULD_LOOP, Workstream};
use okami_ecs::{Entity, Parent, PlayedBy, PrefabIndex, Role, Server, StateReader, StateWriter, World};
use okami_engine::{Configure, EngineConfig, Module, ModuleConfig, ModuleError, Project, Registry, Runtime, Schedule, Settings};
use okami_net::{Build, MAX_DATAGRAM, ToGuest, ToHost, encode, decode};
use okami_sim::{CHANGE_SCENE, ChangeScene, CLIENTS_INPUT, HOSTS_STATE, MULTIPLAYER, MULTIPLAYER_REQUESTS, Multiplayer, MultiplayerMode, MultiplayerRequest, PLAYERS_INPUT, PlayersInput, SHARED_STATE, STATE_HELD, SharedScene, StateHeld, StepInput, SceneState, ScenePlaying, PLAYERS, PlayerChange, ROLE, SCENE_PLAYING, TIMING, Timing};

/// What the sim was told, and the scenes it's to say it plays.
#[derive(Default, Debug)]
struct Told {
    role: Option<Role>,
    timing: Option<Timing>,
    scenes: Vec<String>,
    players: Vec<PlayerChange>,
    play: Vec<&'static str>,
    played: u64,
    /// The states it's to share, and those of the host's.
    share: Vec<SharedScene>,
    states: Vec<SceneState>,
    /// Where everything is, by those.
    here: Vec<Transform>,
    /// What its player does, one a step, and what the others did.
    does: Vec<StepInput>,
    others: Vec<PlayersInput>,
    /// What the game asks for, and how that goes.
    ask: Vec<MultiplayerRequest>,
    multiplayer: Multiplayer,
}

#[derive(Ports)]
struct FakeSim {
    told: Arc<Mutex<Told>>,
    #[inbox(provides = ROLE)]
    role: Inbox<Role>,
    #[inbox(provides = TIMING)]
    timing: Inbox<Timing>,
    #[inbox(provides = PLAYERS)]
    players: Inbox<PlayerChange>,
    #[inbox(provides = CHANGE_SCENE)]
    scene: Inbox<ChangeScene>,
    #[outbox(provides = SCENE_PLAYING)]
    playing: Outbox<ScenePlaying>,
    #[outbox(provides = SHARED_STATE)]
    shared: Outbox<SharedScene>,
    #[outbox(provides = STATE_HELD)]
    held: Outbox<Option<StateHeld>>,
    /// The scene it plays, as the host says it is.
    world: World,
    root: Entity,
    reader: StateReader,
    #[inbox(provides = HOSTS_STATE)]
    hosts: Inbox<SceneState>,
    #[outbox(provides = CLIENTS_INPUT)]
    did: Outbox<StepInput>,
    #[inbox(provides = PLAYERS_INPUT)]
    others: Inbox<PlayersInput>,
    #[outbox(provides = MULTIPLAYER_REQUESTS)]
    ask: Outbox<MultiplayerRequest>,
    #[inbox(provides = MULTIPLAYER)]
    multiplayer: Inbox<Multiplayer>,
    #[output(provides = SHOULD_LOOP)]
    again: Out<bool>,
}

#[okami_block::block]
impl Block for FakeSim {
    fn process(&mut self, io: &Io) {
        let mut told = self.told.lock().unwrap();
        told.role = io.receive(self.role).last().or(told.role);
        told.timing = io.receive(self.timing).last().or(told.timing);
        told.players.extend(io.receive(self.players));
        told.scenes.extend(io.receive(self.scene).filter(|s| s.from_host.is_some()).map(|s| s.scene));
        for scene in std::mem::take(&mut told.play) {
            told.played += 1;
            io.send(self.playing, ScenePlaying { scene: scene.to_owned(), play: told.played });
        }
        // One a step, as a sim's ticks are: of several at once only the newest is sent.
        if !told.share.is_empty() {
            io.send(self.shared, told.share.remove(0));
        }
        for state in io.receive(self.hosts) {
            if self.reader.read(&mut self.world, self.root, &state.bytes).is_some() {
                io.send(self.held, Some(StateHeld { play: state.play, tick: state.tick }));
                // (It goes with what the player did in a tick, nothing here.)
                io.send(self.did, StepInput { play: state.play, tick: state.tick, bytes: [].into() });
                told.here = places(&self.world);
            }
            told.states.push(state);
        }
        if !told.does.is_empty() {
            io.send(self.did, told.does.remove(0));
        }
        told.others.extend(io.receive(self.others));
        for asked in std::mem::take(&mut told.ask) {
            io.send(self.ask, asked);
        }
        if let Some(now) = io.receive(self.multiplayer).last() {
            told.multiplayer = now;
        }
        *io.write(self.again) = true;
    }
}

/// How many things are in the scene: too many for one datagram.
const MANY: u32 = 60;

/// A scene of [`MANY`] shared things, and its root.
fn scene() -> (World, Entity) {
    let mut world = World::new();
    let root = world.spawn();
    for index in 1..=MANY {
        let e = world.spawn();
        world.insert(e, Parent::new(root));
        world.insert(e, PrefabIndex { instance: root, index });
        world.insert(e, Server::default());
        world.insert(e, PlayedBy { player: 9 });
        world.insert(e, Transform::from_translation(Vec3::X * index as f32));
    }
    (world, root)
}

/// Where everything is, in the order of the file.
fn places(world: &World) -> Vec<Transform> {
    let mut all: Vec<_> = world.storage::<PrefabIndex>().unwrap().iter().map(|(e, i)| (i.index, *world.get::<Transform>(e).unwrap())).collect();
    all.sort_by_key(|(index, _)| *index);
    all.into_iter().map(|(_, at)| at).collect()
}

struct FakeSimModule(Arc<Mutex<Told>>);

impl Module for FakeSimModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let (mut world, root) = scene();
        world.set_role(Role::Client { player: 2 });
        let sim = FakeSim {
            held: Outbox::default(),
            world,
            root,
            reader: StateReader::default(),
            told: self.0.clone(),
            role: Inbox::default(),
            timing: Inbox::default(),
            players: Inbox::default(),
            scene: Inbox::default(),
            playing: Outbox::default(),
            shared: Outbox::default(),
            hosts: Inbox::default(),
            did: Outbox::default(),
            others: Inbox::default(),
            ask: Outbox::default(),
            multiplayer: Inbox::default(),
            again: Out::default(),
        };
        cx.add_workstream("sim", Workstream::build(sim)?, Schedule::Turn(okami_engine::Stage::Simulate))?;
        Ok(())
    }
}

/// A program: its engine, the sim stepped by [`Program::until`], the network on threads.
struct Program {
    runtime: Runtime,
    told: Arc<Mutex<Told>>,
}

impl Program {
    fn start(project: &str, network: &str) -> Self {
        let told = Arc::new(Mutex::new(Told::default()));
        let mut registry = Registry::new();
        let given = told.clone();
        registry.add("sim", move |_| Ok(Box::new(FakeSimModule(given.clone()))));
        okami_net::register(&mut registry);
        let mut runtime = Runtime::start(project_of(project, network), &registry);
        runtime.startup();
        assert_eq!(runtime.failed().first().map(|f| f.to_string()), None);
        Self { runtime, told }
    }

    fn told<T>(&self, of: impl Fn(&Told) -> T) -> T {
        of(&self.told.lock().unwrap())
    }
}

/// The project `name`, with these settings of the network's.
fn project_of(name: &str, network: &str) -> Project {
    let module = |name: &str, settings: &str| ModuleConfig {
        name: name.into(),
        kind: name.into(),
        settings: Settings::new(settings.parse().unwrap()),
    };
    let mut config = EngineConfig::parse("[engine]\nmodules = []").unwrap();
    config.modules = vec![module("sim", "server_tick_rate = 30.0\nmax_players = 3"), module("network", network)];
    (config.vscode, config.threads) = (None, false);
    Project::in_memory(".", name, config)
}

/// Step `programs`' sims until `done`, for ten seconds at most.
fn until(programs: &mut [&mut Program], what: &str, done: impl Fn(&[&mut Program]) -> bool) {
    let start = Instant::now();
    while !done(programs) {
        assert!(start.elapsed() < Duration::from_secs(10), "never: {what}; told: {:#?}", programs.iter().map(|p| p.told.clone()).collect::<Vec<_>>());
        programs.iter_mut().for_each(|p| p.runtime.round());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A port nobody has (just now).
fn port() -> u16 {
    UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap().local_addr().unwrap().port()
}

/// A bad network, both ways: messages late, out of order, and many lost.
const BAD: &str = "pretend = { delay = 20.0, jitter = 30.0, loss = 30.0 }";

#[test]
fn guests_join_follow_the_host_and_leave() {
    let port = port();
    let joining = format!("join = \"127.0.0.1:{port}\"\n{BAD}");
    // Joining before there's a host: it asks until there is.
    let mut second = Program::start("demo", &joining);
    let mut host = Program::start("demo", &format!("host = \"127.0.0.1\"\nport = {port}\n{BAD}"));
    host.told.lock().unwrap().play.push("scenes/menu.scene.toml");
    let fixed = Some(Timing::Fixed { rate: Some(30.0) });
    until(&mut [&mut host, &mut second], "the second joins", |p| {
        p[1].told(|t| t.scenes == ["scenes/menu.scene.toml"]) && p[0].told(|t| !t.players.is_empty())
    });
    assert_eq!(host.told(|t| (t.role, t.timing)), (Some(Role::Host { player: 1 }), fixed));
    assert_eq!(second.told(|t| (t.role, t.timing)), (Some(Role::Client { player: 2 }), fixed));
    assert_eq!(host.told(|t| t.players.clone()), [PlayerChange::Joined(2)]);

    // Each tick's state goes to them, in pieces: one that's lost, that tick's is.
    // All of it moves at first, then one thing a tick: once the first are there, they aren't sent again.
    let (mut world, root) = scene();
    let mut writer = StateWriter::default();
    writer.follow(&world, root);
    let things: Vec<Entity> = world.storage::<PrefabIndex>().unwrap().iter().map(|(e, _)| e).collect();
    let mut share = |world: &World, tick| {
        host.told.lock().unwrap().share.push(SharedScene { play: 1, changes: writer.write(world, tick, 0.03).into() });
    };
    for tick in 0..150 {
        for &thing in if tick == 0 { &things[..] } else { &things[tick as usize % things.len()..][..1] } {
            world.insert(thing, Transform::from_translation(Vec3::Y * (tick + 1) as f32));
        }
        share(&world, tick);
    }
    (150..400).for_each(|tick| share(&world, tick));
    let end = places(&world);
    until(&mut [&mut host, &mut second], "everything's where the host has it", |p| p[1].told(|t| t.here == end));
    until(&mut [&mut host, &mut second], "nothing's said any more", |p| p[1].told(|t| t.states.last().unwrap().bytes.len() < 16));
    second.told(|t| {
        let sizes: Vec<usize> = t.states.iter().map(|s| s.bytes.len()).collect();
        assert!(sizes[0] > 2 * MAX_DATAGRAM, "everything, in pieces: {sizes:?}");
        assert!(sizes.iter().filter(|&&size| size < sizes[0] / 2).count() > sizes.len() / 2, "then less: {sizes:?}");
    });

    // What its player does all comes, though a third is lost: each once, in order.
    let did = |tick| StepInput { play: 1, tick, bytes: vec![tick as u8; 90].into() };
    second.told.lock().unwrap().does.extend((0..60).map(did));
    until(&mut [&mut host, &mut second], "the input comes", |p| p[0].told(|t| t.others.len() >= 60));
    let all: Vec<PlayersInput> = (0..60).map(|tick| PlayersInput { player: 2, input: did(tick) }).collect();
    assert!(host.told(|t| t.others == all));

    // A third; everybody hears of it. The host goes to another scene, and to it again.
    let mut third = Program::start("demo", &joining);
    host.told.lock().unwrap().play.push("scenes/level.scene.toml");
    until(&mut [&mut host, &mut second, &mut third], "the third joins", |p| {
        p[2].told(|t| t.scenes.last().is_some_and(|s| s.contains("level")) && t.players.len() == 2)
            && p[1].told(|t| t.players.len() == 2 && t.scenes.len() == 2)
    });
    assert_eq!(third.told(|t| t.role), Some(Role::Client { player: 3 }));
    host.told.lock().unwrap().play.push("scenes/level.scene.toml");
    until(&mut [&mut host, &mut second, &mut third], "the level again", |p| p[1].told(|t| t.scenes.len() == 3));

    // The second says goodbye, or if that's lost isn't heard any more: its number is
    // free for whoever's next.
    second.runtime.shut_down();
    until(&mut [&mut host, &mut third], "the second has gone", |p| {
        [0, 1].iter().all(|&i| p[i].told(|t| t.players.last() == Some(&PlayerChange::Left(2))))
    });
    let mut fourth = Program::start("demo", &joining);
    until(&mut [&mut host, &mut fourth], "another joins", |p| p[1].told(|t| t.role.is_some()));
    assert_eq!(fourth.told(|t| t.role), Some(Role::Client { player: 2 }));

    // The host goes: the game goes on alone, the others' players off.
    host.runtime.shut_down();
    until(&mut [&mut fourth], "alone again", |p| p[0].told(|t| t.role == Some(Role::Alone)));
    assert_eq!(fourth.told(|t| t.timing), Some(Timing::Variable));
    let on = fourth.told(|t| {
        t.players.iter().fold(std::collections::BTreeSet::from([1]), |mut on, change| {
            match change {
                PlayerChange::Joined(n) => on.insert(*n),
                PlayerChange::Left(n) => on.remove(n),
            };
            on
        })
    });
    assert_eq!(on, [1].into());
    third.runtime.shut_down();
    fourth.runtime.shut_down();
}

/// The game changes who it plays with while it runs, as a menu does.
#[test]
fn a_game_hosts_joins_and_leaves_as_it_asks() {
    let port = port();
    let here = format!("host = \"127.0.0.1\"\nport = {port}");
    let mut one = Program::start("demo", &here);
    let mut two = Program::start("demo", &format!("port = {port}"));
    let ask = |program: &Program, asked| program.told.lock().unwrap().ask.push(asked);
    let goes = |program: &Program| program.told(|t| t.multiplayer.clone());
    one.told.lock().unwrap().play.push("scenes/menu.scene.toml");
    until(&mut [&mut one, &mut two], "both say how it goes", |p| goes(p[0]).address == "127.0.0.1" && goes(p[1]).available);
    let alone = Multiplayer { available: true, players: 1, limit: 3, ..Multiplayer::default() };
    assert_eq!(goes(&one), Multiplayer { doing: MultiplayerMode::Hosting, address: "127.0.0.1".into(), ..alone.clone() });
    assert_eq!((goes(&two), two.told(|t| t.role)), (alone.clone(), None), "played alone until it asks");

    ask(&two, MultiplayerRequest::Join("127.0.0.1".into()));
    until(&mut [&mut one, &mut two], "it joins", |p| goes(p[0]).players == 2 && goes(p[1]).players == 2);
    assert_eq!(two.told(|t| (t.role, t.timing)), (Some(Role::Client { player: 2 }), Some(Timing::Fixed { rate: Some(30.0) })));
    assert_eq!(two.told(|t| t.scenes.clone()), ["scenes/menu.scene.toml"], "started before it was asked");

    // It leaves: both know at once, and it steps once a frame again.
    ask(&two, MultiplayerRequest::Leave);
    let start = Instant::now();
    until(&mut [&mut one, &mut two], "it's gone", |p| goes(p[0]).players == 1 && p[1].told(|t| t.role) == Some(Role::Alone));
    assert!(start.elapsed() < Duration::from_secs(3), "it said goodbye");
    assert_eq!((goes(&two), two.told(|t| t.timing)), (alone.clone(), Some(Timing::Variable)));

    // The port is taken: that's said, and it hosts once it's free. Then that way round.
    ask(&two, MultiplayerRequest::Host);
    until(&mut [&mut one, &mut two], "it can't host", |p| goes(p[1]).problem.contains("is taken"));
    ask(&one, MultiplayerRequest::Leave);
    until(&mut [&mut one, &mut two], "it can", |p| p[1].told(|t| t.role) == Some(Role::Host { player: 1 }));
    assert_eq!((one.told(|t| (t.role, t.timing)), goes(&one)), ((Some(Role::Alone), Some(Timing::Variable)), alone));
    ask(&one, MultiplayerRequest::Join(format!("127.0.0.1:{port}")));
    until(&mut [&mut one, &mut two], "the other way round", |p| p[0].told(|t| t.role) == Some(Role::Client { player: 2 }));

    // The host stops: the one that joined is alone, and says that nobody answers. Not an address: said too.
    ask(&two, MultiplayerRequest::Leave);
    until(&mut [&mut one, &mut two], "nobody answers", |p| p[0].told(|t| t.role) == Some(Role::Alone) && goes(p[0]).problem.contains("no answer"));
    ask(&one, MultiplayerRequest::Join("no such place".into()));
    until(&mut [&mut one, &mut two], "no address", |p| goes(p[0]).problem.contains("no such place"));
    one.runtime.shut_down();
    two.runtime.shut_down();
}

/// Anybody can send anything to a host.
#[test]
fn a_full_game_takes_nobody_until_somebody_leaves() {
    let port = port();
    let mut host = Program::start("demo", &format!("host = \"127.0.0.1\"\nport = {port}"));
    until(&mut [&mut host], "it hosts", |p| p[0].told(|t| t.role.is_some()));
    let mut buffer = [0; 2048];
    let mut say = |socket: &UdpSocket, what: &ToHost| {
        socket.send(&encode(what)).unwrap();
        // (Whoever is in hears who's playing in between.)
        loop {
            let length = socket.recv(&mut buffer).unwrap();
            match decode::<ToGuest>(&buffer[..length]).unwrap().unwrap() {
                ToGuest::Now { .. } => {}
                answer => return answer,
            }
        }
    };
    let guests: Vec<UdpSocket> = (0..3)
        .map(|_| {
            let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            socket.connect((Ipv4Addr::LOCALHOST, port)).unwrap();
            socket
        })
        .collect();
    let join = |run: u64| ToHost::Join { run, build: Build::of(&project_of("demo", "")).unwrap() };
    let welcome = |run, player| ToGuest::Welcome { run, player, tick_rate: 30.0, input: 0 };
    assert_eq!(say(&guests[0], &join(1)), welcome(1, 2));
    assert_eq!(say(&guests[1], &join(2)), welcome(2, 3));
    // Three play: the limit. Those in are still answered.
    assert!(matches!(say(&guests[2], &join(3)), ToGuest::Refused { run: 3, why } if why.contains("full (3")));
    assert_eq!(say(&guests[1], &join(2)), welcome(2, 3));
    guests[0].send(&encode(&ToHost::Leave)).unwrap();
    until(&mut [&mut host], "one left", |p| p[0].told(|t| t.players.contains(&PlayerChange::Left(2))));
    assert_eq!(say(&guests[2], &join(3)), welcome(3, 2));
    host.runtime.shut_down();
}

#[test]
fn a_host_stands_nonsense_and_refuses_another_game() {
    let port = port();
    let mut host = Program::start("demo", &format!("host = \"127.0.0.1\"\nport = {port}"));
    until(&mut [&mut host], "it hosts", |p| p[0].told(|t| t.role.is_some()));
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    socket.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    socket.connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    for nonsense in [&b""[..], b"hello", b"okam", b"okam\x07\x00{\"Join\":", &[0xff; 1200]] {
        socket.send(nonsense).unwrap();
    }
    let mut buffer = [0; 2048];
    let same = Build::of(&project_of("demo", "")).unwrap();
    let mut ask = |build: Build| {
        socket.send(&encode(&ToHost::Join { run: 7, build })).unwrap();
        let length = socket.recv(&mut buffer).unwrap();
        decode::<ToGuest>(&buffer[..length]).unwrap().unwrap()
    };
    let mut why = |build: Build| match ask(build) {
        ToGuest::Refused { run: 7, why } => why,
        other => panic!("{other:?}"),
    };
    assert!(why(Build { project: "another".into(), ..same.clone() }).contains("another"));
    assert!(why(Build { program: "0".into(), ..same.clone() }).contains("another build"));
    assert!(why(Build { content: "0".into(), ..same.clone() }).contains("content"));
    assert_eq!(ask(same), ToGuest::Welcome { run: 7, player: 2, tick_rate: 30.0, input: 0 });
    host.runtime.shut_down();
}
