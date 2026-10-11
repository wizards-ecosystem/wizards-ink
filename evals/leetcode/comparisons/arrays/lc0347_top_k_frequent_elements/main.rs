// WZAUDIT: concrete array solver; normal timing builds exclude allocator instrumentation.

use std::collections::HashMap;
#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn top_k_frequent(numbers: &[i64], k: usize) -> Vec<i64> {
    let mut counts = HashMap::new();
    let mut order = Vec::new();
    for &value in numbers {
        let count = counts.entry(value).or_insert_with(|| {
            order.push(value);
            0
        });
        *count += 1;
    }
    let mut buckets = vec![Vec::new(); numbers.len() + 1];
    for value in order {
        buckets[counts[&value]].push(value);
    }
    let mut answer = Vec::new();
    for count in (1..=numbers.len()).rev() {
        for &value in &buckets[count] {
            if answer.len() == k {
                return answer;
            }
            answer.push(value);
        }
    }
    answer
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
        assert!(parameter >= 0, "negative k outside extension");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(top_k_frequent(&numbers, parameter as usize));
                let (answer, counts) =
                    allocation_observer::measure(|| top_k_frequent(&numbers, parameter as usize));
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
            top_k_frequent(&numbers, parameter as usize)
        };
        let _ = index;
        let flat = answer;
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
