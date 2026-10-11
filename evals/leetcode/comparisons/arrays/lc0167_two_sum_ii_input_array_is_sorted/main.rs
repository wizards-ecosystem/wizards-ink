// WZAUDIT: concrete array solver; normal timing builds exclude allocator instrumentation.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn two_sum_sorted(numbers: &[i64], target: i64) -> Option<(usize, usize)> {
    let (mut lo, mut hi) = (0, numbers.len().saturating_sub(1));
    while lo < hi {
        let total = numbers[lo] + numbers[hi];
        if total == target {
            return Some((lo + 1, hi + 1));
        }
        if total < target {
            lo += 1;
        } else {
            hi -= 1;
        }
    }
    None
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
                std::hint::black_box(two_sum_sorted(&numbers, parameter));
                let (answer, counts) =
                    allocation_observer::measure(|| two_sum_sorted(&numbers, parameter));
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
            two_sum_sorted(&numbers, parameter)
        };
        let _ = index;
        let flat = match answer {
            Some((a, b)) => vec![a as i64, b as i64],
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
