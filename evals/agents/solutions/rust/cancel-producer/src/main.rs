use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;

struct Probe {
    next: u32,
}

impl Drop for Probe {
    fn drop(&mut self) {
        println!("probe released");
    }
}

fn read_forever(out: SyncSender<u32>) {
    let mut probe = Probe { next: 12 };
    while out.send(probe.next).is_ok() {
        probe.next += 3;
    }
}

fn first_above(limit: u32) -> Option<u32> {
    let (sender, readings) = sync_channel(2);
    thread::scope(|scope| {
        let probe = scope.spawn(move || read_forever(sender));
        let found = readings.iter().find(|&reading| reading > limit);
        drop(readings);
        probe.join().expect("the probe panicked");
        found
    })
}

fn main() {
    if let Some(reading) = first_above(40) {
        println!("first above 40: {reading}");
    }
}
