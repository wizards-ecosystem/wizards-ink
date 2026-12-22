use std::collections::HashMap;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread;

struct Group {
    gate: &'static str,
    size: u32,
}

#[derive(Default)]
struct Count {
    visitors: u32,
    groups: u32,
}

fn admit(gate: &'static str, sizes: &[u32], out: SyncSender<Group>) {
    for &size in sizes {
        out.send(Group { gate, size }).expect("the counter stopped");
    }
}

fn count(arrivals: Receiver<Group>) -> HashMap<&'static str, Count> {
    let mut counts: HashMap<_, Count> = HashMap::new();
    for group in arrivals {
        let count = counts.entry(group.gate).or_default();
        count.visitors += group.size;
        count.groups += 1;
    }
    counts
}

fn main() {
    let (north, arrivals) = sync_channel(2);
    let south = north.clone();
    let counts = thread::scope(|scope| {
        scope.spawn(move || admit("north", &[3, 5, 2], north));
        scope.spawn(move || admit("south", &[4, 1, 6, 7], south));
        let counter = scope.spawn(move || count(arrivals));
        counter.join().expect("the counter panicked")
    });
    let (north, south) = (&counts["north"], &counts["south"]);
    println!(
        "north {} in {} groups, south {} in {} groups",
        north.visitors, north.groups, south.visitors, south.groups
    );
}
