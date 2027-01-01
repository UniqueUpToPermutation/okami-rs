//! The `vscode-writer` and `vscode-reader` workstreams (`Inspection`) against a fake
//! host (a `TcpListener` in the test), on threads of their own.

use std::{
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

use okami_block::{Block, Child, Delivery, Engine, In, LinkError, Linker, Out, Ports, Workstream};
use okami_vscode::{
    ClientOptions, Inspection, Status,
    protocol::{ClientMessage, PROTOCOL_VERSION},
    visualizers::VISUALIZERS,
};

#[derive(Ports, Default)]
struct Source {
    #[output]
    out: Out<f32>,
}
#[okami_block::block]
impl Block for Source {}

#[derive(Ports, Default)]
struct Sink {
    #[input]
    input: In<f32>,
}
#[okami_block::block]
impl Block for Sink {}

#[derive(Ports, Default)]
struct Pair {
    #[child]
    source: Child<Source>,
    #[child]
    sink: Child<Sink>,
}
#[okami_block::block]
impl Block for Pair {
    fn link(&mut self, l: &mut Linker) -> Result<(), LinkError> {
        l.connect(l[self.source].out, l[self.sink].input)
    }
}

fn engine() -> Engine {
    let mut engine = Engine::new();
    engine.add("main", Workstream::build(Pair::default()).unwrap());
    engine
}

fn options() -> ClientOptions {
    ClientOptions { retry: Duration::from_millis(20), ..Default::default() }
}

/// The test engine with the connection's workstreams added and running.
fn connect(address: String, options: ClientOptions) -> (Engine, Inspection) {
    let mut engine = engine();
    let mut client = Inspection::add(&mut engine, address, options).unwrap();
    client.run(&mut engine);
    (engine, client)
}

struct Host {
    lines: BufReader<TcpStream>,
}

impl Host {
    fn accept(listener: &TcpListener) -> Self {
        let (stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        Self { lines: BufReader::new(stream) }
    }

    fn next(&mut self) -> ClientMessage {
        let mut line = String::new();
        self.lines.read_line(&mut line).expect("a message within 5 s");
        serde_json::from_str(&line).unwrap_or_else(|e| panic!("{e}: {line:?}"))
    }

    fn send(&mut self, line: &str) {
        let stream = self.lines.get_mut();
        stream.write_all(line.as_bytes()).unwrap();
        stream.write_all(b"\n").unwrap();
    }
}

fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn sends_hello_then_snapshots() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (engine, client) = connect(listener.local_addr().unwrap().to_string(), options());
    client.publish(engine.snapshot());

    let mut host = Host::accept(&listener);
    match host.next() {
        ClientMessage::Hello { protocol, app, pid } => {
            assert_eq!((protocol, app.as_str(), pid), (PROTOCOL_VERSION, "okami", std::process::id()));
        }
        other => panic!("expected hello, got {other:?}"),
    }
    let ClientMessage::Snapshot { engine: graph } = host.next() else { panic!("expected a snapshot") };
    let ws = &graph.workstreams[0];
    assert_eq!(ws.label, "main");
    let paths: Vec<&str> = ws.blocks.iter().map(|b| b.path.as_str()).collect();
    assert_eq!(paths, ["", "source", "sink"]);
    assert_eq!(ws.links.len(), 1);
    // Interface IDs are "<uuid>:<16 hex digits>", and links use them.
    let out = &ws.blocks[1].interfaces[0];
    assert_eq!((out.kind.as_str(), out.id.len()), ("out", 36 + 1 + 16));
    assert_eq!(ws.links[0].from, out.id);
    // The connection is in the graph: both its workstreams, linked.
    let labels: Vec<&str> = graph.workstreams.iter().map(|w| w.label.as_str()).collect();
    assert_eq!(labels, ["main", "vscode-writer", "vscode-reader"]);
    assert!(graph.mail_links.iter().any(|l| l.to.is_some()), "{:?}", graph.mail_links);
    wait_for("connected status", || client.is_connected());

    // Garbage and unknown messages are ignored; a request is answered.
    host.send("this is not json");
    host.send(r#"{"type":"from_the_future","x":1}"#);
    host.send(r#"{"type":"request_snapshot"}"#);
    let ClientMessage::Snapshot { engine: again } = host.next() else { panic!("expected a snapshot") };
    assert_eq!(again, graph);
}

#[test]
fn reconnects_and_resends_the_latest() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut engine, client) = connect(listener.local_addr().unwrap().to_string(), options());
    client.publish(engine.snapshot());

    let mut host = Host::accept(&listener);
    assert!(matches!(host.next(), ClientMessage::Hello { .. }));
    assert!(matches!(host.next(), ClientMessage::Snapshot { .. }));
    drop(host);
    wait_for("disconnected status", || matches!(client.status(), Status::Connecting(_)));

    // Published while nobody listens: delivered on reconnecting.
    let ws = engine.workstreams().next().unwrap().0;
    engine.rebuild(ws, Pair::default()).unwrap();
    client.publish(engine.snapshot());

    let mut host = Host::accept(&listener);
    assert!(matches!(host.next(), ClientMessage::Hello { .. }));
    let ClientMessage::Snapshot { engine: graph } = host.next() else { panic!("expected a snapshot") };
    assert_eq!(graph.revision, engine.revision());
}

#[test]
fn no_host_is_harmless() {
    // Bind and drop, so the port is (almost certainly) closed.
    let address = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().to_string();
    let (engine, client) = connect(address, options());
    client.publish(engine.snapshot());
    wait_for("a failed attempt", || matches!(client.status(), Status::Connecting(Some(_))));
    let start = Instant::now();
    drop(client); // stops both workstreams, promptly
    assert!(start.elapsed() < Duration::from_secs(2), "took {:?} to stop", start.elapsed());
}

#[test]
fn flush_waits_until_the_host_has_the_snapshot() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let (engine, client) = connect(address, options());
    client.publish(engine.snapshot());
    let host = std::thread::spawn(move || {
        let mut host = Host::accept(&listener);
        assert!(matches!(host.next(), ClientMessage::Hello { .. }));
        assert!(matches!(host.next(), ClientMessage::Snapshot { .. }));
        host // keep the connection open until joined
    });
    assert!(client.flush(Duration::from_secs(5)), "sent");
    host.join().unwrap();
}

#[test]
fn flush_without_a_host_returns_at_once() {
    let address = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().to_string()
    };
    let (engine, client) = connect(address, ClientOptions { retry: Duration::from_secs(60), ..options() });
    client.publish(engine.snapshot());
    let start = Instant::now();
    assert!(!client.flush(Duration::from_secs(30)));
    assert!(start.elapsed() < Duration::from_secs(5), "waited {:?} for a host that isn't there", start.elapsed());
}

#[test]
fn stopping_while_connected_ends_the_blocked_read() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (engine, client) = connect(listener.local_addr().unwrap().to_string(), options());
    client.publish(engine.snapshot());
    let mut host = Host::accept(&listener);
    assert!(matches!(host.next(), ClientMessage::Hello { .. }));
    wait_for("connected status", || client.is_connected());
    // The link is blocked reading the host, which says nothing.
    let start = Instant::now();
    drop(client);
    assert!(start.elapsed() < Duration::from_secs(2), "took {:?} to stop", start.elapsed());
}

/// What VS Code turns on reaches the engine's blocks, by tag; and again
/// with a new snapshot, for a block added since.
#[test]
fn the_visualizers_turned_on_are_passed_on() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut engine, client) = connect(listener.local_addr().unwrap().to_string(), options());
    let heard = engine.listen_tag(VISUALIZERS, Delivery::default()).unwrap();
    let mut host = Host::accept(&listener);
    host.send(r#"{"type":"visualizers","shown":["navigation"]}"#);
    let mut shown = None;
    wait_for("the visualizers", || {
        shown = heard.drain().last();
        shown.is_some()
    });
    let shown = shown.unwrap();
    assert!(shown.has("navigation") && !shown.has("colliders"));
    client.publish(engine.snapshot());
    wait_for("them again", || heard.drain().last() == Some(shown.clone()));
}

/// A block added (a link made) while the connection waits for something to
/// write hears what's on with the next snapshot, though nothing else is said.
#[test]
fn a_block_added_later_hears_the_visualizers_with_the_next_snapshot() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let (mut engine, client) = connect(listener.local_addr().unwrap().to_string(), options());
    let first = engine.listen_tag(VISUALIZERS, Delivery::default()).unwrap();
    let mut host = Host::accept(&listener);
    host.send(r#"{"type":"visualizers","shown":["navigation"]}"#);
    wait_for("the visualizers", || first.drain().last().is_some());
    // Long enough that the writer is asleep again, waiting for mail.
    std::thread::sleep(Duration::from_millis(100));
    let late = engine.listen_tag(VISUALIZERS, Delivery::default()).unwrap();
    client.publish(engine.snapshot());
    wait_for("the visualizers, by the one added later", || late.drain().last().is_some_and(|shown| shown.has("navigation")));
}
