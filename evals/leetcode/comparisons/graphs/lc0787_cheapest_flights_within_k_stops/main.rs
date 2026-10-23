#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn find_cheapest_price(n: usize, flights: &[Vec<i64>], src: usize, dst: usize, k: usize) -> i64 {
    let mut cost = vec![i64::MAX; n];
    cost[src] = 0;
    for _ in 0..=k {
        let before = cost.clone();
        for flight in flights {
            let (from, to) = (flight[0] as usize, flight[1] as usize);
            if before[from] != i64::MAX && before[from] + flight[2] < cost[to] {
                cost[to] = before[from] + flight[2];
            }
        }
    }
    if cost[dst] == i64::MAX { -1 } else { cost[dst] }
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
        let k = usize::try_from(parsed[0]).expect("stop limit");
        let numbers = &parsed[1..];
        assert!(numbers.len() >= 4, "flight header");
        let [n, src, dst] = [0, 1, 2].map(|i| usize::try_from(numbers[i]).expect("city"));
        let count = usize::try_from(numbers[3]).expect("flight count");
        assert!(
            count <= numbers.len() && numbers.len() == 4 + 3 * count,
            "flight framing"
        );
        let flights: Vec<Vec<i64>> = numbers[4..].chunks_exact(3).map(<[i64]>::to_vec).collect();
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(find_cheapest_price(n, &flights, src, dst, k));
                let (answer, counts) =
                    allocation_observer::measure(|| find_cheapest_price(n, &flights, src, dst, k));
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
            find_cheapest_price(n, &flights, src, dst, k)
        };
        let _ = index;
        println!("R {answer}");
    }
}
