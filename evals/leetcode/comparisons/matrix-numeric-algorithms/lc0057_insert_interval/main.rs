// WZAUDIT: numeric/matrix solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn insert_interval(intervals: &[[i64; 2]], added: [i64; 2]) -> Vec<[i64; 2]> {
    let [mut left, mut right] = added;
    let mut index = 0;
    let mut answer = Vec::new();
    while index < intervals.len() && intervals[index][1] < left {
        answer.push(intervals[index]);
        index += 1;
    }
    while index < intervals.len() && intervals[index][0] <= right {
        left = left.min(intervals[index][0]);
        right = right.max(intervals[index][1]);
        index += 1;
    }
    answer.push([left, right]);
    answer.extend_from_slice(&intervals[index..]);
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
        let parsed: Vec<i64> = line
            .split(' ')
            .map(|token| {
                let value = token.parse::<i64>().expect("integer input");
                assert_eq!(value.to_string(), token, "noncanonical integer input");
                value
            })
            .collect();
        let parameter = *parsed.first().expect("parameter");
        let numbers = &parsed[1..];
        assert!(numbers.len() >= 3, "pair count");
        let count = numbers[2];
        assert!(
            count >= 0
                && count <= ((numbers.len() - 3) / 2) as i64
                && 2 * count == (numbers.len() - 3) as i64,
            "invalid pair count"
        );
        let count = count as usize;
        let pairs: Vec<[i64; 2]> = (0..count)
            .map(|j| [numbers[3 + j], numbers[3 + count + j]])
            .collect();
        assert_eq!(parameter, 0, "unused parameter");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(insert_interval(&pairs, [numbers[0], numbers[1]]));
                let (answer, counts) = allocation_observer::measure(|| {
                    insert_interval(&pairs, [numbers[0], numbers[1]])
                });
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
            insert_interval(&pairs, [numbers[0], numbers[1]])
        };
        let _ = index;
        let mut flat = vec![answer.len() as i64];
        for pair in &answer {
            flat.extend_from_slice(pair);
        }
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        println!(
            "R{}",
            if parts.is_empty() {
                String::new()
            } else {
                format!(" {}", parts.join(" "))
            }
        );
    }
}
