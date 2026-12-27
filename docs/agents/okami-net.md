# okami-net: hosting and joining

The design is [multiplayer](../design/multiplayer.md) §8. The `network` module
(`okami_net::register`) adds nothing unless it's told to host or join.

```text
 network-reader (its own thread)  ReadSocket ──mail──▶ network
 network (its own thread)
 ├─ begin     AwaitPackets: datagrams (HEARD), what the sim sends (STATES, INPUTS, HELD: the state a guest has, told the host in every `Inputs`; it's sent what changed since), or 25 ms passed (2 ms while pretending)
 ├─ parallel  Session
 │   ├─ host | guest      HEARD → OUTGOING; mail to the sim: ROLE, TIMING, PLAYERS, CHANGE_SCENE, HOSTS_STATE, PLAYERS_INPUT
 │   ├─ pretend network   OUTGOING → ON_THE_WIRE, later or never
 │   └─ write socket
 └─ end       Repeat
```

- **The same game** (`same.rs`): `ToHost::Join` carries a `Build` (MD5s of the program's file,
  and of `content/` with the sim's settings), made when the module is configured, only for who hosts or
  joins. `Host` answers another with `Refused`, and logs why once per run.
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

Tests: `tests/join.rs` (the module over real sockets, a third of the messages lost, a stand-in
sim, which must provide `SHOULD_LOOP` or it's stepped once); okami-demos' `app/tests/network.rs`
(two whole games, `Headless::start_networked`: the guest sees the host's runner jump and take a coin, the host sees the guest's go, and both have it end in the same place; `OKAMI_SAVE_NETWORK=<folder>` saves what each sees). **Two games need two processes**: the asset registry
is the process's, so of two in one only the first hears that an asset loaded.
