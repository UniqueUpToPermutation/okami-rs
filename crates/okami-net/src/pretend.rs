//! [`PretendNetwork`]: a bad network on one computer, to test with.

use std::time::Duration;

use okami_block::{Block, In, Io, Out, Ports};
use okami_core::Instant;
use serde::Deserialize;

use crate::{Datagram, GUESTS_OUTGOING, HOSTS_OUTGOING, ON_THE_WIRE, connection::{LINK, Link}};

/// What happens to each message sent (`[modules.network.pretend]`). At both ends, a
/// round trip has it twice.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Pretend {
    /// How long it takes to arrive, in milliseconds.
    pub delay: f32,
    /// Up to this much longer, each its own: so some overtake others.
    pub jitter: f32,
    /// How many of a hundred never arrive.
    pub loss: f32,
}

impl Pretend {
    pub fn is_off(&self) -> bool {
        *self == Self::default()
    }

    /// `delay,jitter,loss`, those left out 0.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut numbers = [0.0; 3];
        let parts: Vec<&str> = text.split(',').collect();
        if parts.len() > numbers.len() {
            return Err(format!("{text:?}: at most delay,jitter,loss"));
        }
        for (number, part) in numbers.iter_mut().zip(parts) {
            *number = part.trim().parse().map_err(|_| format!("{part:?} isn't a number (delay,jitter,loss)"))?;
        }
        let [delay, jitter, loss] = numbers;
        Self { delay, jitter, loss }.checked()
    }

    pub fn checked(self) -> Result<Self, String> {
        let time = |t: f32| (0.0..=10_000.0).contains(&t);
        if time(self.delay) && time(self.jitter) && (0.0..=100.0).contains(&self.loss) {
            Ok(self)
        } else {
            Err(format!("{self:?}: delay and jitter are milliseconds up to 10000, loss a percentage"))
        }
    }
}

/// Holds back what's sent, and loses some of it, as a real network would
/// ([`Pretend`]). Set to nothing, it passes everything on at once.
#[derive(Ports)]
pub struct PretendNetwork {
    pretend: Pretend,
    #[input(requests = LINK)]
    pub link: In<Link>,
    /// Of the link it last saw.
    number: u64,
    /// What the host says, and the guest: only one of them says anything.
    #[input(requests = HOSTS_OUTGOING)]
    pub hosts: In<Vec<Datagram>>,
    #[input(requests = GUESTS_OUTGOING)]
    pub guests: In<Vec<Datagram>>,
    #[output(provides = ON_THE_WIRE)]
    pub sent: Out<Vec<Datagram>>,
    /// On their way, each with when it goes out.
    on_the_way: Vec<(Instant, Datagram)>,
    random: Random,
}

impl PretendNetwork {
    pub fn new(pretend: Pretend) -> Self {
        Self { pretend, link: In::default(), number: 0, hosts: In::default(), guests: In::default(), sent: Out::default(), on_the_way: Vec::new(), random: Random(0x9e37_79b9) }
    }
}

#[okami_block::block]
impl Block for PretendNetwork {
    fn process(&mut self, io: &Io) {
        let (hosts, guests, mut sent) = (io.read(self.hosts), io.read(self.guests), io.write(self.sent));
        let outgoing = || hosts.iter().chain(guests.iter());
        sent.clear();
        let link = io.read(self.link);
        if self.number != link.number {
            self.number = link.number;
            self.on_the_way.clear(); // the socket they'd have gone by is another
        }
        if self.pretend.is_off() {
            sent.extend(outgoing().cloned());
            return;
        }
        let now = Instant::now();
        for datagram in outgoing() {
            if self.random.next() * 100.0 < self.pretend.loss {
                continue;
            }
            let delay = self.pretend.delay + self.pretend.jitter * self.random.next();
            self.on_the_way.push((now + Duration::from_secs_f32(delay / 1000.0), datagram.clone()));
        }
        let (mut due, waiting): (Vec<_>, Vec<_>) = self.on_the_way.drain(..).partition(|(at, _)| *at <= now);
        self.on_the_way = waiting;
        due.sort_by_key(|(at, _)| *at);
        sent.extend(due.into_iter().map(|(_, datagram)| datagram));
    }
}

/// Numbers that look random (xorshift): the same each run, so a test's luck is too.
struct Random(u32);

impl Random {
    /// From 0 up to 1.
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pretend_network_is_read_from_text() {
        assert_eq!(Pretend::parse("100, 20,5"), Ok(Pretend { delay: 100.0, jitter: 20.0, loss: 5.0 }));
        assert_eq!(Pretend::parse("80"), Ok(Pretend { delay: 80.0, ..Pretend::default() }));
        for wrong in ["", "fast", "1,2,3,4", "-5", "10,0,101", "NaN", "inf"] {
            assert!(Pretend::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn as_many_are_lost_as_it_says() {
        let mut random = Random(0x9e37_79b9);
        let lost = (0..10_000).filter(|_| random.next() * 100.0 < 20.0).count();
        assert!((1800..2200).contains(&lost), "{lost}");
    }
}
