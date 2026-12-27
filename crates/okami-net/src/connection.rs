//! [`Connection`]: which end this program is, changed while it runs; and [`Report`], which tells the sim
//! how it goes.

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use okami_block::{Block, In, Io, Out, Outbox, Ports, Tag};
use okami_core::Instant;
use okami_engine::Project;
use okami_sim::{MULTIPLAYER, Multiplayer, MultiplayerMode, MultiplayerRequest};

use crate::socket::LISTEN;
use crate::{Build, NetworkSettings, ToHost, encode, guest::GUEST, guest::GuestState, host::HOSTING};

/// Which end this program is now, and by which socket.
pub const LINK: Tag<Link> = Tag::named("okami_net::link");
/// What the sim asked for since the step before.
pub const ASKED: Tag<Vec<MultiplayerRequest>> = Tag::named("okami_net::asked");
/// The socket to read from now on, to the reader.
pub const SOCKETS: Tag<Option<Arc<UdpSocket>>> = Tag::named("okami_net::sockets");
/// How that goes, for the [`Report`].
pub const PROGRESS: Tag<Progress> = Tag::named("okami_net::progress");

/// A socket can be taken a moment longer than whoever had it: tried again this soon at first.
const AGAIN_SOON: Duration = Duration::from_millis(50);
/// It's really taken (or the address unknown), once it has been this long: said, and tried less often.
const PATIENCE: Duration = Duration::from_secs(1);

/// One stretch of being the same end. Each has another number: a block that sees a new one begins again.
#[derive(Clone, Default)]
pub struct Link {
    pub number: u64,
    pub socket: Option<Arc<UdpSocket>>,
    pub end: End,
}

/// Which end this program is.
#[derive(Clone, Default)]
pub enum End {
    /// Neither: played alone.
    #[default]
    Alone,
    Host { build: Arc<Build>, tick_rate: f64, max_players: u32 },
    Guest { build: Arc<Build>, host: SocketAddr },
}

/// What the [`Connection`] knows of how it goes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub doing: MultiplayerMode,
    pub address: String,
    pub problem: String,
}

/// The socket and host of a game this program is in (or asks to be), for the goodbye when the program ends.
pub type Farewell = Arc<Mutex<Option<(Arc<UdpSocket>, SocketAddr)>>>;

/// Tell the host, if there is one, that we go: it needn't wait to notice.
pub fn say_goodbye(farewell: &Farewell) {
    if let Some((socket, host)) = farewell.lock().unwrap_or_else(PoisonError::into_inner).take()
        && let Err(err) = socket.send_to(&encode(&ToHost::Leave), host)
    {
        log::debug!("network: goodbye to {host}: {err}");
    }
}

/// Opens and closes the socket as the game asks to host, join, or be left alone, and says which end this
/// program is ([`LINK`]).
///
/// - **From one end to the other goes by a step of neither**: the host or guest that was tells the sim that
///   it's alone, before the other says what it is; and the old socket is let go of.
/// - An address that's taken (another game here hosts) or not known is said ([`PROGRESS`]) and tried again, until
///   something else is asked for.
/// - Its first step works out which [`Build`] this is, reading the whole program: here, on the network's
///   thread, it holds nothing else up.
#[derive(Ports)]
pub struct Connection {
    settings: NetworkSettings,
    tick_rate: f64,
    max_players: u32,
    project: Project,
    farewell: Farewell,
    #[input(requests = ASKED)]
    pub asked: In<Vec<MultiplayerRequest>>,
    #[output(provides = LINK)]
    pub link: Out<Link>,
    #[output(provides = PROGRESS)]
    pub progress: Out<Progress>,
    #[outbox(requests = SOCKETS)]
    pub sockets: Outbox<Option<Arc<UdpSocket>>>,
    build: Option<Arc<Build>>,
    wanted: MultiplayerRequest,
    /// Since when, and when it's tried (again).
    since: Instant,
    try_at: Instant,
}

impl Connection {
    /// For `project`, ticking `tick_rate` times a second as a host, to begin with as `settings` say.
    pub fn new(settings: NetworkSettings, tick_rate: f64, max_players: u32, project: Project, farewell: Farewell) -> Self {
        let wanted = match (settings.host.is_empty(), settings.join.is_empty()) {
            (false, _) => MultiplayerRequest::Host,
            (true, false) => MultiplayerRequest::Join(settings.join.clone()),
            (true, true) => MultiplayerRequest::Leave,
        };
        let now = Instant::now();
        Self {
            settings,
            tick_rate,
            max_players,
            project,
            farewell,
            asked: In::default(),
            link: Out::default(),
            progress: Out::default(),
            sockets: Outbox::default(),
            build: None,
            wanted,
            since: now,
            try_at: now,
        }
    }

    /// The end that's wanted, its socket, and what the game shows as its address.
    fn open(&self, build: Arc<Build>) -> Result<(End, Arc<UdpSocket>, String), String> {
        let bind = |at: SocketAddr| {
            let socket = UdpSocket::bind(at)?;
            socket.set_read_timeout(Some(LISTEN))?;
            Ok::<_, std::io::Error>(Arc::new(socket))
        };
        match &self.wanted {
            MultiplayerRequest::Leave => Err(String::new()),
            MultiplayerRequest::Host => {
                // Asked for by the game: every network this computer is on.
                let host = if self.settings.host.is_empty() { "0.0.0.0" } else { &self.settings.host };
                let at = self.settings.address(host)?;
                // Windows lets a socket on every address have a port that another has on one of them,
                // which then hears what's sent there: so the one others try here is tried first.
                let free = if at.ip().is_unspecified() { bind((Ipv4Addr::LOCALHOST, at.port()).into()).map(drop) } else { Ok(()) };
                let socket = free.and_then(|()| bind(at)).map_err(|err| match err.kind() {
                    std::io::ErrorKind::AddrInUse => format!("port {} is taken: is another game hosting on this computer?", at.port()),
                    _ => format!("can't host at {at}: {err}"),
                })?;
                log::info!("network: hosting at {at}");
                let address = self.shown(at);
                Ok((End::Host { build, tick_rate: self.tick_rate, max_players: self.max_players }, socket, address))
            }
            MultiplayerRequest::Join(address) => {
                let host = self.settings.address(address)?;
                // Any port. Only this computer's network, if the host is on it.
                let from: IpAddr = match (host.ip(), host.ip().is_loopback()) {
                    (IpAddr::V4(_), true) => Ipv4Addr::LOCALHOST.into(),
                    (IpAddr::V4(_), false) => Ipv4Addr::UNSPECIFIED.into(),
                    (IpAddr::V6(_), true) => Ipv6Addr::LOCALHOST.into(),
                    (IpAddr::V6(_), false) => Ipv6Addr::UNSPECIFIED.into(),
                };
                let socket = bind(SocketAddr::new(from, 0)).map_err(|err| format!("no network: {err}"))?;
                log::info!("network: joining {host}");
                Ok((End::Guest { build, host }, socket, address.clone()))
            }
        }
    }

    /// Where others join a host at `at`: without the port, if it's the one they'd try.
    fn shown(&self, at: SocketAddr) -> String {
        let ip = if at.ip().is_unspecified() { own_address().unwrap_or(at.ip()) } else { at.ip() };
        if at.port() == self.settings.port { ip.to_string() } else { SocketAddr::new(ip, at.port()).to_string() }
    }
}

/// This computer's address on the network it reaches others by. Connecting a UDP socket sends nothing: it
/// only has the system choose the way there. (192.0.2.1 is nobody's: it's for documentation.)
fn own_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    socket.local_addr().ok().map(|at| at.ip()).filter(|ip| !ip.is_unspecified())
}

#[okami_block::block]
impl Block for Connection {
    fn process(&mut self, io: &Io) {
        let build = match &self.build {
            Some(build) => build.clone(),
            None => {
                let build = Build::of(&self.project).unwrap_or_else(|err| {
                    log::error!("network: telling which build this is: {err}");
                    Build::default()
                });
                self.build.insert(Arc::new(build)).clone()
            }
        };
        let now = Instant::now();
        let (mut link, mut progress) = (io.write(self.link), io.write(self.progress));
        let alone = matches!(link.end, End::Alone);
        if let Some(asked) = io.read(self.asked).last().filter(|asked| **asked != self.wanted) {
            (self.wanted, self.since, self.try_at) = (asked.clone(), now, now);
            let (doing, address) = match asked {
                MultiplayerRequest::Leave => (MultiplayerMode::Alone, String::new()),
                MultiplayerRequest::Host => (MultiplayerMode::Hosting, String::new()),
                MultiplayerRequest::Join(address) => (MultiplayerMode::Joining, address.clone()),
            };
            *progress = Progress { doing, address, problem: String::new() };
            if !alone {
                say_goodbye(&self.farewell);
                // The reader's mail first, then what wakes it.
                io.send(self.sockets, None);
                if let Some(socket) = &link.socket {
                    crate::socket::wake(socket);
                }
                *link = Link { number: link.number + 1, ..Link::default() };
                return;
            }
        }
        if !alone || self.wanted == MultiplayerRequest::Leave || now < self.try_at {
            return;
        }
        progress.doing = match self.wanted {
            MultiplayerRequest::Join(_) => MultiplayerMode::Joining,
            _ => MultiplayerMode::Hosting,
        };
        match self.open(build) {
            Ok((end, socket, address)) => {
                if let End::Guest { host, .. } = end {
                    *self.farewell.lock().unwrap_or_else(PoisonError::into_inner) = Some((socket.clone(), host));
                }
                io.send(self.sockets, Some(socket.clone()));
                *link = Link { number: link.number + 1, socket: Some(socket), end };
                (progress.address, progress.problem) = (address, String::new());
            }
            Err(problem) if now.saturating_duration_since(self.since) < PATIENCE => {
                log::debug!("network: {problem}");
                self.try_at = now + AGAIN_SOON;
            }
            Err(problem) => {
                if progress.problem != problem {
                    log::warn!("network: {problem}");
                    progress.problem = problem;
                }
                self.try_at = now + PATIENCE;
            }
        }
    }
}

/// Tells the sim how playing with others goes ([`MULTIPLAYER`]), each time it changes.
#[derive(Ports, Default)]
pub struct Report {
    #[input(requests = PROGRESS)]
    pub progress: In<Progress>,
    /// How many play in the game hosted here.
    #[input(requests = HOSTING)]
    pub hosting: In<u32>,
    /// How being a guest goes.
    #[input(requests = GUEST)]
    pub guest: In<GuestState>,
    #[outbox(requests = MULTIPLAYER)]
    pub state: Outbox<Multiplayer>,
    /// How many can play.
    limit: u32,
    #[state]
    said: Option<Multiplayer>,
}

impl Report {
    pub fn new(limit: u32) -> Self {
        Self { limit, ..Self::default() }
    }
}

#[okami_block::block]
impl Block for Report {
    fn process(&mut self, io: &Io) {
        let Progress { doing, address, problem } = io.read(self.progress).clone();
        let guest = io.read(self.guest);
        let (players, trouble) = match doing {
            MultiplayerMode::Alone => (1, ""),
            MultiplayerMode::Hosting => (*io.read(self.hosting), ""),
            MultiplayerMode::Joining => (guest.players, guest.problem.as_str()),
        };
        let problem = if problem.is_empty() { trouble.to_owned() } else { problem };
        let now = Multiplayer { available: true, doing, address, players: players.max(1), limit: self.limit, problem };
        if self.said.as_ref() != Some(&now) {
            io.send(self.state, now.clone());
            self.said = Some(now);
        }
    }
}
