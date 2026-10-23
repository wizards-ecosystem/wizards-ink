#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn get_sum(mut a: i32, mut b: i32) -> i32 {
    while b != 0 {
        (a, b) = (a ^ b, (a & b) << 1);
    }
    a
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
            parsed.len() == 3 && parsed[0] == 0,
            "expected a zero parameter and two integers"
        );
        let a = i32::try_from(parsed[1]).expect("input inside i32");
        let b = i32::try_from(parsed[2]).expect("input inside i32");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(get_sum(a, b));
                let (answer, counts) = allocation_observer::measure(|| get_sum(a, b));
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
            get_sum(a, b)
        };
        let _ = index;
        println!("R {answer}");
    }
}
