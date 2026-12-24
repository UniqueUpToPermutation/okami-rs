//! Publishes a made-up engine to the VS Code extension, rebuilding it every
//! few seconds so the graph view has something to follow.
//!
//!     cargo run -p okami-vscode --example demo
//!
//! Two workstreams: `sim` (an LFO into a smoother, its level mailed out)
//! and `render` (receives the level, feeds a draw block). Every 3 s the
//! sim gains or loses a second LFO summed into the smoother.

use std::time::Duration;

use okami_block::{Block, Child, Delivery, Engine, In, Inbox, Io, LinkError, Linker, Out, Outbox, Ports, Workstream};
use okami_vscode::{ClientOptions, Inspection};

/// A slow wave (a sine at `rate`) for the smoother to follow.
#[derive(Ports, Default)]
struct Lfo {
    #[input(default = 0.5)]
    rate: In<f32>,
    #[output]
    out: Out<f32>,
}
#[okami_block::block]
impl Block for Lfo {
    fn process(&mut self, io: &Io) {
        *io.write(self.out) = (io.step() as f32 * *io.read(self.rate)).sin();
    }
}

/// Smooths what comes `in` (the LFOs, summed): the higher `amount`, the
/// slower it follows. Mails each level to the `render` workstream.
#[derive(Ports, Default)]
struct Smooth {
    #[input(name = "in", merge = Sum)]
    input: In<f32>,
    #[input(default = 0.9)]
    amount: In<f32>,
    #[output]
    out: Out<f32>,
    #[outbox]
    level: Outbox<f32>,
}
#[okami_block::block]
impl Block for Smooth {
    fn process(&mut self, io: &Io) {
        let a = *io.read(self.amount);
        let mut out = io.write(self.out);
        *out = a * *out + (1.0 - a) * *io.read(self.input);
        io.send(self.level, *out);
    }
}

/// The `sim` workstream's root: an LFO into a smoother; every 3 s the demo
/// rebuilds it with a second LFO, or without, so the graph view has a
/// change to follow.
#[derive(Ports)]
struct Sim {
    second: bool,
    #[child]
    lfo: Child<Lfo>,
    #[child]
    smooth: Child<Smooth>,
    extra: Option<Child<Lfo>>,
}
impl Sim {
    fn new(second: bool) -> Self {
        Self { second, lfo: Child::default(), smooth: Child::default(), extra: None }
    }
}
#[okami_block::block]
impl Block for Sim {
    fn register(&mut self, r: &mut okami_block::Registrar) {
        if self.second {
            self.extra = Some(r.child("lfo 2", Lfo::default()));
        }
    }
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.lfo].out, l[self.smooth].input)?;
        if let Some(extra) = self.extra {
            l.connect(l[extra].out, l[self.smooth].input)?;
        }
        Ok(())
    }
}

/// Takes the newest level mailed from the sim (older ones are dropped:
/// `latest`) and outputs it.
#[derive(Ports, Default)]
struct Receive {
    #[inbox(latest)]
    level: Inbox<f32>,
    #[output]
    out: Out<f32>,
}
#[okami_block::block]
impl Block for Receive {
    fn process(&mut self, io: &Io) {
        if let Some(level) = io.receive(self.level).last() {
            *io.write(self.out) = level;
        }
    }
}

/// Stands in for drawing: takes a `size` and a `brightness` and does
/// nothing with them.
#[derive(Ports, Default)]
struct Draw {
    #[input]
    size: In<f32>,
    #[input(default = 1.0)]
    brightness: In<f32>,
}
#[okami_block::block]
impl Block for Draw {}

/// The `render` workstream's root: the sim's level, received, sets what's
/// drawn's size.
#[derive(Ports, Default)]
struct Render {
    #[child]
    receive: Child<Receive>,
    #[child]
    draw: Child<Draw>,
}
#[okami_block::block]
impl Block for Render {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.receive].out, l[self.draw].size)
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    let mut engine = Engine::new();
    let sim = engine.add("sim", Workstream::build(Sim::new(false)).expect("builds"));
    let render = engine.add("render", Workstream::build(Render::default()).expect("builds"));
    let level = engine.get(engine.root::<Sim>(sim).unwrap().smooth).unwrap().level;
    let inbox = engine.get(engine.root::<Render>(render).unwrap().receive).unwrap().level;
    engine.connect_mail(level, inbox).expect("same message type");
    let _meter = engine.listen(level, Delivery::Latest).expect("non-real-time");

    let address = okami_vscode::address_from_env().unwrap_or_else(|| okami_vscode::DEFAULT_ADDRESS.to_owned());
    // Its own two workstreams (in this engine, so they're in the graph too).
    let mut remote = Inspection::add(&mut engine, &address, ClientOptions::default()).expect("adds");
    remote.run(&mut engine);
    println!("publishing to {address} (start the okami extension in VS Code); Ctrl-C to stop");

    let mut published = None;
    let mut second = false;
    let mut tick = 0u64;
    loop {
        tick += 1;
        engine.step_all();
        if tick.is_multiple_of(300) {
            second = !second;
            if let Err(err) = engine.rebuild(sim, Sim::new(second)) {
                eprintln!("rebuild failed: {err}");
            }
        }
        if published != Some(engine.revision()) {
            remote.publish(engine.snapshot());
            published = Some(engine.revision());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}
