//! The `network` engine module: hosts or joins, when it's told to.

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
    time::Duration,
};

use okami_block::{Block, Io, Phase, Phased, Ports, Registrar, Repeat, Workstream};
use okami_engine::{Configure, Module, ModuleError, Schedule};
use okami_sim::SimSettings;
use serde::Deserialize;

use crate::{
    AwaitPackets, Connection, Guest, Host, Pretend, PretendNetwork, ReadSocket, Report, TELL_EVERY, WriteSocket,
    connection::{Farewell, say_goodbye},
};

/// Host a game: `1` for programs on this computer, or the address to listen on
/// (`0.0.0.0`: every network this computer is on).
pub const HOST_VAR: &str = "OKAMI_HOST";
/// Join the game hosted at this address (`127.0.0.1`, `192.168.0.5:7777`).
pub const JOIN_VAR: &str = "OKAMI_JOIN";
/// A bad network to test with ([`Pretend::parse`]): `100,20,5`.
pub const PRETEND_VAR: &str = "OKAMI_PRETEND";

/// The network's workstreams' names.
pub const WORKSTREAM: &str = "network";
pub const READER: &str = "network-reader";

/// While it pretends, it wakes this often: how exact its delays are.
const PRETENDING: Duration = Duration::from_millis(2);

/// `[modules.network]`. The environment variables win, for one run.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NetworkSettings {
    /// The address to host at from the start ([`HOST_VAR`]); empty: it doesn't, unless the game asks to
    /// (then at every network this computer is on).
    pub host: String,
    /// The address of the host to join from the start ([`JOIN_VAR`]); empty: none.
    pub join: String,
    /// The port, where an address has none.
    pub port: u16,
    pub pretend: Pretend,
}

impl Default for NetworkSettings {
    fn default() -> Self {
        Self { host: String::new(), join: String::new(), port: 7777, pretend: Pretend::default() }
    }
}

impl NetworkSettings {
    /// With what `variable` (the environment) says instead.
    fn with(mut self, variable: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let (host, join) = (variable(HOST_VAR), variable(JOIN_VAR));
        if host.is_some() || join.is_some() {
            (self.host, self.join) = (host.unwrap_or_default(), join.unwrap_or_default());
        }
        if let Some(pretend) = variable(PRETEND_VAR) {
            self.pretend = Pretend::parse(&pretend).map_err(|err| format!("{PRETEND_VAR}: {err}"))?;
        }
        self.pretend = self.pretend.checked()?;
        if self.host == "1" {
            self.host = Ipv4Addr::LOCALHOST.to_string();
        }
        if !self.host.is_empty() && !self.join.is_empty() {
            return Err("it can host a game or join one, not both".into());
        }
        Ok(self)
    }

    /// `text` (`host`, `host:port`) as an address.
    pub(crate) fn address(&self, text: &str) -> Result<SocketAddr, String> {
        if let Ok(ip) = text.parse::<IpAddr>() {
            return Ok(SocketAddr::new(ip, self.port));
        }
        if let Ok(at) = text.parse::<SocketAddr>() {
            return Ok(at);
        }
        // What can't be a computer's name isn't looked up: that can take the system many seconds,
        // and holds this thread up.
        let name = text.rsplit_once(':').map_or(text, |(name, _)| name);
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_')) {
            return Err(format!("{text:?} is no address that can be found"));
        }
        let found = if text.contains(':') { text.to_socket_addrs() } else { (text, self.port).to_socket_addrs() };
        found.map_err(|_| format!("{text:?} is no address that can be found"))?.next().ok_or_else(|| format!("{text:?} is no address"))
    }
}

/// The network's work each step: the [`Connection`] says which end this program is; that one
/// ([`Host`] or [`Guest`]; the other does nothing) hears what came and says what's to be said; then that's sent, by way of the
/// [`PretendNetwork`]; and the sim is told how it goes ([`Report`]).
#[derive(okami_block::BlockDoc)]
pub struct Session {
    connection: Option<Connection>,
    pretend: Pretend,
    max_players: u32,
}

impl Session {
    pub fn new(connection: Connection, pretend: Pretend, max_players: u32) -> Self {
        Self { connection: Some(connection), pretend, max_players }
    }
}

impl Ports for Session {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        Self::BLOCK_DOC
    }
}

#[okami_block::block]
impl Block for Session {
    fn register(&mut self, r: &mut Registrar<'_>) {
        if let Some(connection) = self.connection.take() {
            r.child("connection", connection);
        }
        r.child("host", Host::default());
        r.child("guest", Guest::default());
        r.child("pretend network", PretendNetwork::new(self.pretend));
        r.child("write socket", WriteSocket::default());
        r.child("report", Report::new(self.max_players));
    }
}

type Root = Phased<AwaitPackets, Session, Repeat>;

/// Says goodbye to the host, if there's one, so it needn't wait to notice: in the shutdown
/// workstream, once the network's has stopped.
#[derive(Ports)]
struct SayGoodbye {
    farewell: Farewell,
}

#[okami_block::block]
impl Block for SayGoodbye {
    fn process(&mut self, _io: &Io) {
        say_goodbye(&self.farewell);
    }
}

/// The `network` module: see the [crate docs](crate).
pub struct NetworkModule {
    settings: NetworkSettings,
}

impl NetworkModule {
    pub fn new(settings: NetworkSettings) -> Self {
        Self { settings }
    }
}

impl Module for NetworkModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let settings = self.settings.clone().with(|name| std::env::var(name).ok().filter(|v| !v.trim().is_empty()))?;
        // A web page has no UDP: the game is told of nobody who can do it.
        if cfg!(target_family = "wasm") {
            return Ok(());
        }
        // What the config asks for is checked now, rather than once it runs.
        for address in [&settings.host, &settings.join].into_iter().filter(|a| !a.is_empty()) {
            settings.address(address)?;
        }
        let sim = match cx.project().engine().modules.iter().find(|m| m.kind == "sim") {
            Some(sim) => sim.settings.parse::<SimSettings>()?,
            None => return Err("there's no sim to play with others".into()),
        };
        let farewell = Farewell::default();
        cx.add_shutdown(SayGoodbye { farewell: farewell.clone() });
        let connection = Connection::new(settings.clone(), sim.server_tick_rate, sim.max_players, cx.project().clone(), farewell);
        let session = Session::new(connection, settings.pretend, sim.max_players);
        if !settings.pretend.is_off() {
            let Pretend { delay, jitter, loss } = settings.pretend;
            log::info!("network: pretending what's sent takes {delay} to {} ms and {loss}% is lost", delay + jitter);
        }
        let longest = if settings.pretend.is_off() { TELL_EVERY / 4 } else { PRETENDING };
        let root: Root = Phased::new(AwaitPackets::new(longest), session, Repeat::default())
            .named(Phase::Begin, "await packets")
            .named(Phase::Parallel, "session");
        let network = cx.add_workstream(WORKSTREAM, Workstream::build(root)?, Schedule::Thread)?;
        let reader = cx.add_workstream(READER, Workstream::build(ReadSocket::default())?, Schedule::Thread)?;
        let mut engine = cx.engine();
        engine.set_icon(network, "broadcast")?;
        engine.set_icon(reader, "plug")?;
        let inbox = engine.get(engine.root::<Root>(network)?.begin)?.arrived;
        let outbox = engine.root::<ReadSocket>(reader)?.heard;
        engine.connect_mail(outbox, inbox)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_environment_wins_for_one_run() {
        let config = NetworkSettings { host: "0.0.0.0".into(), ..NetworkSettings::default() };
        let with = |name: &'static str, value: &'static str| config.clone().with(move |n| (n == name).then(|| value.to_owned()));
        assert_eq!(config.clone().with(|_| None).unwrap(), config);
        assert_eq!(with(HOST_VAR, "1").unwrap().host, "127.0.0.1");
        let joining = with(JOIN_VAR, "10.0.0.2").unwrap();
        assert_eq!((joining.host.as_str(), joining.join.as_str()), ("", "10.0.0.2"));
        assert_eq!(with(PRETEND_VAR, "100").unwrap().pretend.delay, 100.0);
        assert!(with(PRETEND_VAR, "slow").is_err());
        assert!(config.with(|name| (name != PRETEND_VAR).then(|| "1".to_owned())).is_err(), "both");
    }

    #[test]
    fn an_address_may_leave_the_port_out() {
        let settings = NetworkSettings::default();
        let address = |text: &str| settings.address(text).map(|a| a.to_string());
        assert_eq!(address("10.0.0.2").as_deref(), Ok("10.0.0.2:7777"));
        assert_eq!(address("10.0.0.2:80").as_deref(), Ok("10.0.0.2:80"));
        assert_eq!(address("::1").as_deref(), Ok("[::1]:7777"));
        assert!(address("10.0.0.2:port").is_err());
        assert_eq!(address("[::1]:80").as_deref(), Ok("[::1]:80"));
        // Said at once, without asking the system.
        for nonsense in ["no such place", "no such place:80", ":80", ""] {
            assert!(address(nonsense).unwrap_err().contains("can be found"), "{nonsense:?}");
        }
    }
}
