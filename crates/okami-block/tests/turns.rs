//! Workstreams that take turns on one thread: waits that never wait.

use std::time::{Duration, Instant};

use okami_block::{Block, Inbox, Io, Out, Ports, Waited, Workstream};

/// Waits every way there is, for mail that never comes.
#[derive(Ports, Default)]
struct Waits {
    #[inbox]
    mail: Inbox<u32>,
    #[output]
    found: Out<Vec<Waited>>,
    #[output]
    interrupted: Out<bool>,
}

#[okami_block::block]
impl Block for Waits {
    fn process(&mut self, io: &Io) {
        let long = Duration::from_secs(60);
        *io.write(self.found) = vec![
            io.wait(self.mail, None),
            io.wait(self.mail, Some(long)),
            io.wait_any(&[self.mail.into()], None),
            io.wait_any(&[self.mail.into()], Some(long)),
            io.sleep(long),
        ];
        *io.write(self.interrupted) = io.is_interrupted();
    }
}

#[test]
fn nothing_waits_in_a_workstream_that_takes_turns() {
    let mut workstream = Workstream::build(Waits::default()).unwrap();
    workstream.take_turns();
    let start = Instant::now();
    workstream.step();
    assert!(start.elapsed() < Duration::from_secs(5), "it waited: {:?}", start.elapsed());
    let (found, interrupted) = {
        let waits = workstream.root::<Waits>().unwrap();
        (waits.found, waits.interrupted)
    };
    use Waited::{Interrupted, TimedOut};
    assert_eq!(*workstream.read(found).unwrap(), [Interrupted, TimedOut, Interrupted, TimedOut, Interrupted]);
    assert!(!*workstream.read(interrupted).unwrap(), "it isn't shutting down");
}
