#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn reverse_bits(mut n: u32) -> u32 {
    let mut reversed = 0;
    for _ in 0..32 {
        reversed = reversed << 1 | n & 1;
        n >>= 1;
    }
    reversed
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
                assert_eq!(value.to_string(), token, "noncanonical integer");
                value
            })
            .collect();
        assert!(
            parsed.len() == 2 && parsed[0] == 0,
            "expected a zero parameter and one integer"
        );
        let n = u32::try_from(parsed[1]).expect("input inside u32");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(reverse_bits(n));
                let (answer, counts) = allocation_observer::measure(|| reverse_bits(n));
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
                panic!("observer not built; compile separate instrumented driver");
            }
        } else {
            reverse_bits(n)
        };
        let _ = index;
        println!("R {answer}");
    }
}
