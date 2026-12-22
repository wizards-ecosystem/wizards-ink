use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread;

fn produce(out: SyncSender<u64>, last: u64) {
    for n in 1..=last {
        out.send(n).expect("the consumer stopped early");
    }
}

fn consume(numbers: Receiver<u64>) -> u64 {
    numbers.iter().sum()
}

fn sum_to(last: u64) -> u64 {
    let (sender, receiver) = sync_channel(4);
    thread::scope(|scope| {
        scope.spawn(move || produce(sender, last));
        let consumer = scope.spawn(move || consume(receiver));
        consumer.join().expect("the consumer panicked")
    })
}

fn main() {
    println!("sum of first 10: {}", sum_to(10));
}
