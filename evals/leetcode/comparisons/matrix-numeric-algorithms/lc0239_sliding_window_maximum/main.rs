// WZAUDIT: numeric/matrix solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn sliding_maximum(numbers: &[i64], width: i64) -> Vec<i64> {
    let width = width as usize;
    let mut queue = std::collections::VecDeque::<usize>::new();
    let mut answer = Vec::new();
    for (index, &value) in numbers.iter().enumerate() {
        if queue.front().is_some_and(|&first| first + width <= index) {
            queue.pop_front();
        }
        while queue.back().is_some_and(|&last| numbers[last] <= value) {
            queue.pop_back();
        }
        queue.push_back(index);
        if index + 1 >= width {
            answer.push(numbers[queue[0]]);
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
        assert_eq!(numbers.len(), 1 + count, "trailing vector values");
        assert!(parameter > 0 && parameter <= count as i64, "window width");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(sliding_maximum(values, parameter));
                let (answer, counts) =
                    allocation_observer::measure(|| sliding_maximum(values, parameter));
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
            sliding_maximum(values, parameter)
        };
        let _ = index;
        let flat = answer;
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
