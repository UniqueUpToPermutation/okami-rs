//! The UDP socket as blocks: [`ReadSocket`], [`WriteSocket`], and
//! [`AwaitPackets`], which waits for what's read.

use std::{
    io::ErrorKind,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    sync::Arc,
    time::Duration,
};

use okami_block::{Block, In, Inbox, Io, Out, Outbox, Ports, SHOULD_LOOP, Tag, Waited};
use okami_sim::{CLIENTS_INPUT, MULTIPLAYER_REQUESTS, MultiplayerRequest, SHARED_STATE, STATE_HELD, SharedScene, StateHeld, StepInput};

use crate::connection::{ASKED, LINK, Link, SOCKETS};

/// One message on the network, and who it's from (heard) or for (sent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Datagram {
    pub peer: SocketAddr,
    pub bytes: Vec<u8>,
}

/// What came since the step before.
pub const HEARD: Tag<Vec<Datagram>> = Tag::named("okami_net::heard");
/// The states the sim shared since the step before (a host's).
pub const STATES: Tag<Vec<SharedScene>> = Tag::named("okami_net::states");
/// What the sim's player did since the step before (a guest's).
pub const INPUTS: Tag<Vec<StepInput>> = Tag::named("okami_net::inputs");
/// The host's state the sim has (a guest's).
pub const HELD: Tag<Option<StateHeld>> = Tag::named("okami_net::held");
/// What this step says, as a host.
pub const HOSTS_OUTGOING: Tag<Vec<Datagram>> = Tag::named("okami_net::hosts_outgoing");
/// What this step says, as a guest.
pub const GUESTS_OUTGOING: Tag<Vec<Datagram>> = Tag::named("okami_net::guests_outgoing");
/// What goes out now: what was said, once the pretend network is done with it.
pub const ON_THE_WIRE: Tag<Vec<Datagram>> = Tag::named("okami_net::on_the_wire");

/// The longest the reader waits for a datagram at a time. What wakes it is a datagram too, which can be
/// lost: then it's this late, not stuck.
pub(crate) const LISTEN: Duration = Duration::from_millis(250);

/// Bigger than any datagram can be: none is cut short.
const BUFFER: usize = 1 << 16;

/// Hears the network: waits for a datagram and mails it on.
///
/// A workstream of its own (`network-reader`) because waiting on a socket blocks the
/// thread, and mail can't wake it. One step, one datagram. An empty datagram the socket gets
/// from itself ends the wait: when shutting down, and when there's another socket to read
/// ([`SOCKETS`]). With none it waits for one. Should that datagram be lost, it looks again after [`LISTEN`].
#[derive(Ports)]
pub struct ReadSocket {
    #[inbox(provides = SOCKETS)]
    pub sockets: Inbox<Option<Arc<UdpSocket>>>,
    socket: Option<Arc<UdpSocket>>,
    buffer: Vec<u8>,
    #[outbox]
    pub heard: Outbox<Datagram>,
    #[output(provides = SHOULD_LOOP)]
    pub again: Out<bool>,
}

impl Default for ReadSocket {
    fn default() -> Self {
        Self { sockets: Inbox::default(), socket: None, buffer: vec![0; BUFFER], heard: Outbox::default(), again: Out::default() }
    }
}

#[okami_block::block]
impl Block for ReadSocket {
    fn process(&mut self, io: &Io) {
        if let Some(socket) = io.receive(self.sockets).last() {
            self.socket = socket;
        }
        let Some(socket) = self.socket.clone() else {
            *io.write(self.again) = io.wait_any(&[self.sockets.into()], None) != Waited::Interrupted;
            return;
        };
        let (waking, buffer) = (socket.clone(), &mut self.buffer);
        match io.blocking(move || wake(&waking), || socket.recv_from(buffer)) {
            None | Some(Ok((0, _))) => {}
            Some(Ok((length, peer))) => io.send(self.heard, Datagram { peer, bytes: self.buffer[..length].to_vec() }),
            // Nothing came for a while ([`LISTEN`]; Windows and the others name it differently).
            Some(Err(err)) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            // Windows says so when something sent earlier reached nobody:
            // silence tells us that anyway.
            Some(Err(err)) if matches!(err.kind(), ErrorKind::ConnectionReset | ErrorKind::Interrupted) => {}
            Some(Err(err)) => {
                log::warn!("network: reading: {err}");
                // Not again and again, as fast as it fails.
                let _ = io.sleep(Duration::from_millis(500));
            }
        }
        *io.write(self.again) = !io.is_interrupted();
    }
}

/// End a wait on `socket` in another thread. (A UDP socket can't be shut
/// down as a TCP one can.)
pub(crate) fn wake(socket: &UdpSocket) {
    let Ok(mut to) = socket.local_addr() else { return };
    if to.ip().is_unspecified() {
        to.set_ip(match to.ip() {
            IpAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
            IpAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
        });
    }
    if let Err(err) = socket.send_to(&[], to) {
        log::warn!("network: can't wake the reader: {err}");
    }
}

/// Keeps the `network` workstream asleep until a datagram comes, the sim has something to
/// send, or it's time to say something: the network's Begin phase. Hands on what
/// came ([`HEARD`], [`STATES`], [`INPUTS`], [`HELD`], [`ASKED`]).
#[derive(Ports)]
pub struct AwaitPackets {
    /// The longest it sleeps.
    longest: Duration,
    #[inbox]
    pub arrived: Inbox<Datagram>,
    #[inbox(requests = SHARED_STATE)]
    pub shared: Inbox<SharedScene>,
    #[inbox(requests = CLIENTS_INPUT)]
    pub input: Inbox<StepInput>,
    /// (Not waited for: it goes with the tick's input.)
    #[inbox(requests = STATE_HELD)]
    pub has: Inbox<Option<StateHeld>>,
    /// Who the game wants to play with.
    #[inbox(requests = MULTIPLAYER_REQUESTS)]
    pub requests: Inbox<MultiplayerRequest>,
    #[output(provides = ASKED)]
    pub asked: Out<Vec<MultiplayerRequest>>,
    #[output(provides = HEARD)]
    pub heard: Out<Vec<Datagram>>,
    #[output(provides = STATES)]
    pub states: Out<Vec<SharedScene>>,
    #[output(provides = INPUTS)]
    pub inputs: Out<Vec<StepInput>>,
    #[output(provides = HELD)]
    pub held: Out<Option<StateHeld>>,
}

impl AwaitPackets {
    pub fn new(longest: Duration) -> Self {
        Self {
            longest,
            arrived: Inbox::default(),
            shared: Inbox::default(),
            input: Inbox::default(),
            has: Inbox::default(),
            requests: Inbox::default(),
            asked: Out::default(),
            heard: Out::default(),
            states: Out::default(),
            inputs: Out::default(),
            held: Out::default(),
        }
    }
}

#[okami_block::block]
impl Block for AwaitPackets {
    fn process(&mut self, io: &Io) {
        let (mut heard, mut states) = (io.write(self.heard), io.write(self.states));
        heard.clear();
        states.clear();
        let mut inputs = io.write(self.inputs);
        inputs.clear();
        let mut asked = io.write(self.asked);
        asked.clear();
        if io.wait_any(&[self.arrived.into(), self.shared.into(), self.input.into(), self.requests.into()], Some(self.longest)) != Waited::Interrupted {
            asked.extend(io.receive(self.requests));
            heard.extend(io.receive(self.arrived));
            states.extend(io.receive(self.shared));
            inputs.extend(io.receive(self.input));
            if let Some(held) = io.receive(self.has).last() {
                *io.write(self.held) = held;
            }
        }
    }
}

/// Sends what goes out ([`ON_THE_WIRE`]). Handing a datagram to the system
/// doesn't wait for the other end, so this needs no thread of its own. One that can't be
/// sent is as good as lost, which can always happen.
#[derive(Ports, Default)]
pub struct WriteSocket {
    #[input(requests = LINK)]
    pub link: In<Link>,
    #[input(requests = ON_THE_WIRE)]
    pub datagrams: In<Vec<Datagram>>,
}

#[okami_block::block]
impl Block for WriteSocket {
    fn process(&mut self, io: &Io) {
        let link = io.read(self.link);
        let Some(socket) = &link.socket else { return };
        for datagram in io.read(self.datagrams).iter() {
            if let Err(err) = socket.send_to(&datagram.bytes, datagram.peer) {
                log::debug!("network: to {}: {err}", datagram.peer);
            }
        }
    }
}
