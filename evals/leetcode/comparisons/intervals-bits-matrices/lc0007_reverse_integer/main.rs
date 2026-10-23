#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn reverse(mut x: i32) -> i32 {
    let mut reversed: i32 = 0;
    while x != 0 {
        match reversed
            .checked_mul(10)
            .and_then(|shifted| shifted.checked_add(x % 10))
        {
            Some(next) => reversed = next,
            None => return 0,
        }
        x /= 10;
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
        let n = i32::try_from(parsed[1]).expect("input inside i32");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(reverse(n));
                let (answer, counts) = allocation_observer::measure(|| reverse(n));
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
            reverse(n)
        };
        let _ = index;
        println!("R {answer}");
    }
}
