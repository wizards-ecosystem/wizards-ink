use std::sync::mpsc::sync_channel;
use std::thread;

fn sum_first(count: usize) -> u64 {
    let (sender, numbers) = sync_channel(4);
    thread::scope(|scope| {
        let producer = scope.spawn(move || {
            let mut n = 1;
            while sender.send(n).is_ok() {
                n += 1;
            }
        });
        let total = numbers.iter().take(count).sum();
        drop(numbers);
        producer.join().expect("the producer panicked");
        total
    })
}

fn main() {
    println!("sum of first 10: {}", sum_first(10));
}
