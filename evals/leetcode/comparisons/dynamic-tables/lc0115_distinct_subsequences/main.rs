#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn num_distinct(s: &str, t: &str) -> i64 {
    let target = t.as_bytes();
    let mut ways = vec![0i64; target.len() + 1];
    ways[0] = 1;
    for &letter in s.as_bytes() {
        for j in (1..=target.len()).rev() {
            if target[j - 1] == letter {
                ways[j] = ways[j].wrapping_add(ways[j - 1]);
            }
        }
    }
    ways[target.len()]
}

fn read_string(values: &[i64], cursor: &mut usize) -> String {
    let size = usize::try_from(*values.get(*cursor).expect("string count"))
        .expect("nonnegative string count");
    *cursor += 1;
    assert!(size <= values.len() - *cursor);
    let start = *cursor;
    *cursor += size;
    values[start..*cursor]
        .iter()
        .map(|&value| {
            u32::try_from(value)
                .ok()
                .and_then(char::from_u32)
                .expect("invalid scalar")
        })
        .collect()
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
        assert_eq!(parsed[0], 0, "unused parameter must be zero");
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let s = read_string(numbers, &mut cursor);
        let t = read_string(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(num_distinct(&s, &t));
                let (answer, counts) = allocation_observer::measure(|| num_distinct(&s, &t));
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
            num_distinct(&s, &t)
        };
        let _ = index;
        println!("R {answer}");
    }
}
