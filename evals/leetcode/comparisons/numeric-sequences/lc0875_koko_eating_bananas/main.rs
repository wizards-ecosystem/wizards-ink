// WZAUDIT: numeric solver; normal timing excludes allocator instrumentation.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn hours_needed(numbers: &[i64], speed: i64) -> i64 {
    numbers
        .iter()
        .map(|&value| (value + speed - 1) / speed)
        .sum()
}

fn min_eating_speed(numbers: &[i64], hours: i64) -> Option<i64> {
    if hours < numbers.len() as i64 {
        return None;
    }
    let (mut low, mut high) = (1, numbers.iter().copied().max().unwrap_or(1));
    while low < high {
        let middle = low + (high - low) / 2;
        if hours_needed(numbers, middle) <= hours {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    Some(low)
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
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(min_eating_speed(&numbers, parameter));
                let (answer, counts) =
                    allocation_observer::measure(|| min_eating_speed(&numbers, parameter));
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
            min_eating_speed(&numbers, parameter)
        };
        let _ = index;
        let flat = match answer {
            Some(value) => vec![value],
            None => {
                println!("R none");
                continue;
            }
        };
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
