// WZAUDIT: concrete array solver; normal timing builds exclude allocator instrumentation.

use std::collections::HashSet;
#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn longest_consecutive(numbers: &[i64]) -> i64 {
    let mut present = HashSet::new();
    for &value in numbers {
        present.insert(value);
    }
    let mut best = 0;
    for &start in &present {
        if present.contains(&(start - 1)) {
            continue;
        }
        let mut length = 1;
        while present.contains(&(start + length)) {
            length += 1;
        }
        best = best.max(length);
    }
    best
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert!(
        args.len() == 2 || args.len() == 3 && args[2] == "--observe",
        "usage: driver CASES [--observe]"
    );
    let observe = args.len() == 3;
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for (index, line) in text.lines().enumerate() {
        let mut fields = line
            .split_whitespace()
            .map(|x| x.parse::<i64>().expect("integer input"));
        let parameter = fields.next().expect("input parameter");
        let numbers: Vec<i64> = fields.collect();
        assert_eq!(parameter, 0, "unused parameter must be zero");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(longest_consecutive(&numbers));
                let (answer, counts) =
                    allocation_observer::measure(|| longest_consecutive(&numbers));
                eprintln!(
                    "{{\"case\":{},\"allocations\":{},\"deallocations\":{},\"reallocations\":{},\"requested_bytes\":{},\"freed_bytes\":{},\"boundary\":\"solver after input construction; one unmeasured warmup; allocator events, not live bytes\"}}",
                    index,
                    counts.allocations,
                    counts.deallocations,
                    counts.reallocations,
                    counts.requested_bytes,
                    counts.freed_bytes
                );
                answer
            }
            #[cfg(not(allocation_observer))]
            {
                panic!("observer not built; compile the separate instrumented driver");
            }
        } else {
            longest_consecutive(&numbers)
        };
        let _ = index;
        let flat = vec![answer];
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
