# okami-net: hosting and joining

The design is [multiplayer](../design/multiplayer.md) §8. The `network` module
(`okami_net::register`) hosts, joins and leaves **while the game runs**, as it's asked
(`okami_sim::MULTIPLAYER_REQUESTS`: a behaviour's `host_game`, `join_game`, `leave_game`), and tells the
sim how that goes (`MULTIPLAYER`: the `multiplayer` node). Its workstreams are always there, waiting
while nobody asks; in a browser, not at all (`available` stays false).

```text
 network-reader (its own thread)  ReadSocket ──mail──▶ network   (its socket mailed to it: SOCKETS)
 network (its own thread)
 ├─ begin     AwaitPackets: datagrams (HEARD), what the sim sends (STATES, INPUTS, HELD: the state a guest has, told the host in every `Inputs`; it's sent what changed since), what the game asks for (ASKED), or 25 ms passed (2 ms while pretending)
 ├─ parallel  Session
 │   ├─ connection        ASKED → LINK: which end this is, and its socket; MULTIPLAYER to the sim
 │   ├─ host, guest       both always there, each at work while it's its end; HEARD → HOSTS_OUTGOING, GUESTS_OUTGOING; mail to the sim: ROLE, TIMING, PLAYERS, CHANGE_SCENE, HOSTS_STATE, PLAYERS_INPUT
 │   ├─ pretend network   both → ON_THE_WIRE, later or never
 │   └─ write socket
 └─ end       Repeat
```

- **A link** (`connection.rs`, `Link`) is one time of hosting or joining, numbered: `Host`, `Guest`
  and `PretendNetwork` start afresh when the number changes. From one end to the other goes through a step of
  `Alone`, so the sim hears the role it leaves. A port that's taken or an address nobody knows is tried
  again, quickly for a second, then once a second, and said (`Multiplayer::problem`).
- **Asked to host with no address in the settings, it listens on every network** (`0.0.0.0`), and says this
  computer's own address there for others to type.
- **It listens a moment after the program starts**, not before: the build is worked out in the first step.
- **The same game** (`same.rs`): `ToHost::Join` carries a `Build` (MD5s of the program's file,
  and of `content/` with the sim's settings), made in the `connection` block's first step, on the network's
  thread. `Host` answers another with `Refused`, and logs why once per run.
- **Settings:** `[modules.network] host`, `join`, `port` (7777), `pretend = { delay, jitter,
  loss }`; `OKAMI_HOST`, `OKAMI_JOIN`, `OKAMI_PRETEND` win for one run. `OKAMI_HOST=1` hears only
  this computer; `0.0.0.0` every network it's on.
- **Only the two socket blocks know it's UDP.** `ReadSocket` is a workstream because a thread
  waiting on a socket can't be woken by mail. A UDP socket can't be shut down either: stopping
  sends it an empty datagram from itself. Windows reports a send that reached nobody as an error
  of the *next read* (`ConnectionReset`): ignored.
- **Messages** (`message.rs`): `okam`, the version, then JSON. `ToHost`, `ToGuest`. Change
  `VERSION` with their meaning. Anybody can send anything: what can't be read is nothing.
- **States** (`encode_state`, `Piece`, `Pieces`) aren't JSON: after the version a 0 byte, where JSON has
  its `{`; then play, tick, index and count, and the bytes. `Host` sends only the newest it finds
  waiting; `Pieces` keeps at most 8 unfinished.
- **Inputs** (`encode_inputs`, `Inputs`) aren't either: a 1 byte, run, the tick the guest is at, the first one's number, then each one's play, tick,
  length and bytes. `Guest` keeps what `ToGuest::Got` hasn't confirmed, says it all again every
  15 ms, and answers a `Welcome` by going on from the number in it. One bigger than a datagram is dropped, and logged.
- **`Got`'s `spare`**: how many ticks before the last moment that was: the state after tick n is sent as
  n + 1 begins, so what comes then is in time for n + 2. The sim's `Lead` goes by it. Each tick is said, input or not.
- **`run`**, a random number per run of a guest's program: the same address with another is
  somebody new, and answers to an earlier run are ignored.
- **The scene** comes from the sim's `SCENE_PLAYING` (an outbox that *provides* its tag, so
  nothing warns when no network asks). On a client, `DefaultScene` ignores scene changes but
  `ChangeScene::from_host`: the game's own `load_scene` does nothing there.
- **Goodbye** is a shutdown block; the host going is only noticed by its silence.

Tests: okami-demos' `app/tests/menu_multiplayer.rs` (hosting, and joining by a typed address, from its menu);
`tests/join.rs` (the module over real sockets, a third of the messages lost, a stand-in
sim, which must provide `SHOULD_LOOP` or it's stepped once); okami-demos' `app/tests/network.rs`
(two whole games, `Headless::start_networked`: the guest sees the host's runner jump and take a coin, the host sees the guest's go, and both have it end in the same place; `OKAMI_SAVE_NETWORK=<folder>` saves what each sees). **Two games need two processes**: the asset registry
is the process's, so of two in one only the first hears that an asset loaded.

## Windows and ports

Windows lets one socket have a port on `127.0.0.1` and another the same port on every address (`0.0.0.0`); macOS
and Linux refuse. What's sent to `127.0.0.1` goes to the first: so a second host was let in, and the datagram that wakes
its reader went to the other game, for ever (CI's Windows, 2026-12-27, `join.rs`). `Connection::open` tries the port on
`127.0.0.1` first, and the reader looks up every `LISTEN` (250 ms) whether it's woken or not.
