//! The `network` engine module: hosts or joins, if it's told to.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs, UdpSocket},
    sync::Arc,
    time::Duration,
};

use okami_block::{Block, Io, Phase, Phased, Ports, Registrar, Repeat, Workstream};
use okami_engine::{Configure, Module, ModuleError, Schedule};
use okami_sim::SimSettings;
use serde::Deserialize;

use crate::{AwaitPackets, Build, Guest, Host, Pretend, PretendNetwork, ReadSocket, TELL_EVERY, ToHost, WriteSocket, encode};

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
    /// The address to host at ([`HOST_VAR`]); empty: it doesn't.
    pub host: String,
    /// The address of the host to join ([`JOIN_VAR`]); empty: none.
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
    fn address(&self, text: &str) -> Result<SocketAddr, String> {
        if let Ok(ip) = text.parse::<IpAddr>() {
            return Ok(SocketAddr::new(ip, self.port));
        }
        let found = if text.contains(':') { text.to_socket_addrs() } else { (text, self.port).to_socket_addrs() };
        found.map_err(|err| format!("{text:?}: {err}"))?.next().ok_or_else(|| format!("{text:?} is no address"))
    }
}

/// Which end this program is.
enum End {
    Host { tick_rate: f64 },
    Guest { host: SocketAddr },
}

/// The network's work each step: the end this program is ([`Host`] or [`Guest`])
/// hears what came and says what's to be said; then that's sent, by way of the
/// [`PretendNetwork`].
#[derive(okami_block::BlockDoc)]
pub struct Session {
    end: Option<Box<dyn Block>>,
    label: &'static str,
    type_name: &'static str,
    pretend: Pretend,
    socket: Arc<UdpSocket>,
}

impl Session {
    pub fn host(host: Host, pretend: Pretend, socket: Arc<UdpSocket>) -> Self {
        Self { end: Some(Box::new(host)), label: "host", type_name: std::any::type_name::<Host>(), pretend, socket }
    }

    pub fn guest(guest: Guest, pretend: Pretend, socket: Arc<UdpSocket>) -> Self {
        Self { end: Some(Box::new(guest)), label: "guest", type_name: std::any::type_name::<Guest>(), pretend, socket }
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
        if let Some(end) = self.end.take() {
            r.child_boxed(self.label, end, self.type_name);
        }
        r.child("pretend network", PretendNetwork::new(self.pretend));
        r.child("write socket", WriteSocket::new(self.socket.clone()));
    }
}

type Root = Phased<AwaitPackets, Session, Repeat>;

/// Says goodbye to the host, so it needn't wait to notice: in the shutdown
/// workstream, once the network's has stopped.
#[derive(Ports)]
struct SayGoodbye {
    socket: Arc<UdpSocket>,
    host: SocketAddr,
}

#[okami_block::block]
impl Block for SayGoodbye {
    fn process(&mut self, _io: &Io) {
        let bytes = encode(&ToHost::Leave);
        if let Err(err) = self.socket.send_to(&bytes, self.host) {
            log::debug!("network: goodbye to {}: {err}", self.host);
        }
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
        let (at, end) = if !settings.host.is_empty() {
            let tick_rate = match cx.project().engine().modules.iter().find(|m| m.kind == "sim") {
                Some(sim) => sim.settings.parse::<SimSettings>()?.server_tick_rate,
                None => return Err("there's no sim to host".into()),
            };
            (settings.address(&settings.host)?, End::Host { tick_rate })
        } else if !settings.join.is_empty() {
            let host = settings.address(&settings.join)?;
            // Any port. Only this computer's network, if the host is on it.
            let from: IpAddr = match (host.ip(), host.ip().is_loopback()) {
                (IpAddr::V4(_), true) => Ipv4Addr::LOCALHOST.into(),
                (IpAddr::V4(_), false) => Ipv4Addr::UNSPECIFIED.into(),
                (IpAddr::V6(_), true) => Ipv6Addr::LOCALHOST.into(),
                (IpAddr::V6(_), false) => Ipv6Addr::UNSPECIFIED.into(),
            };
            (SocketAddr::new(from, 0), End::Guest { host })
        } else {
            return Ok(()); // played alone
        };
        let socket = Arc::new(UdpSocket::bind(at).map_err(|err| format!("listening at {at}: {err}"))?);
        let build = Build::of(cx.project()).map_err(|err| format!("telling which build this is: {err}"))?;
        let session = match end {
            End::Host { tick_rate } => {
                log::info!("network: hosting at {}", socket.local_addr()?);
                Session::host(Host::new(build, tick_rate), settings.pretend, socket.clone())
            }
            End::Guest { host } => {
                log::info!("network: joining {host}");
                cx.add_shutdown(SayGoodbye { socket: socket.clone(), host });
                Session::guest(Guest::new(build, host), settings.pretend, socket.clone())
            }
        };
        if !settings.pretend.is_off() {
            let Pretend { delay, jitter, loss } = settings.pretend;
            log::info!("network: pretending what's sent takes {delay} to {} ms and {loss}% is lost", delay + jitter);
        }
        let longest = if settings.pretend.is_off() { TELL_EVERY / 4 } else { PRETENDING };
        let root: Root = Phased::new(AwaitPackets::new(longest), session, Repeat::default())
            .named(Phase::Begin, "await packets")
            .named(Phase::Parallel, "session");
        let network = cx.add_workstream(WORKSTREAM, Workstream::build(root)?, Schedule::Thread)?;
        let reader = cx.add_workstream(READER, Workstream::build(ReadSocket::new(socket))?, Schedule::Thread)?;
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
    }
}
