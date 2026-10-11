// WZAUDIT: numeric/matrix solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn median(first: &[i64], second: &[i64]) -> f64 {
    let (first, second) = if first.len() > second.len() {
        (second, first)
    } else {
        (first, second)
    };
    let (mut low, mut high) = (0isize, first.len() as isize);
    let half = (first.len() + second.len() + 1) / 2;
    while low <= high {
        let a = ((low + high) / 2) as usize;
        let b = half - a;
        let left_a = if a == 0 {
            f64::NEG_INFINITY
        } else {
            first[a - 1] as f64
        };
        let left_b = if b == 0 {
            f64::NEG_INFINITY
        } else {
            second[b - 1] as f64
        };
        let right_a = if a == first.len() {
            f64::INFINITY
        } else {
            first[a] as f64
        };
        let right_b = if b == second.len() {
            f64::INFINITY
        } else {
            second[b] as f64
        };
        if left_a <= right_b && left_b <= right_a {
            let left = left_a.max(left_b);
            return if (first.len() + second.len()) % 2 == 1 {
                left
            } else {
                (left + right_a.min(right_b)) / 2.0
            };
        }
        if left_a > right_b {
            high = a as isize - 1;
        } else {
            low = a as isize + 1;
        }
    }
    panic!("unordered median input");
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
        assert!(
            !numbers.is_empty() && numbers[0] >= 0 && numbers[0] <= (numbers.len() - 1) as i64,
            "vector count"
        );
        let count = numbers[0] as usize;
        let values = &numbers[1..1 + count];
        let cursor = 1 + count;
        assert!(
            cursor < numbers.len()
                && numbers[cursor] >= 0
                && numbers[cursor] == (numbers.len() - cursor - 1) as i64,
            "second vector count"
        );
        let second = &numbers[cursor + 1..];
        assert_eq!(parameter, 0, "unused parameter");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(median(values, second));
                let (answer, counts) = allocation_observer::measure(|| median(values, second));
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
            median(values, second)
        };
        let _ = index;
        let flat = vec![(answer * 2.0) as i64];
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
