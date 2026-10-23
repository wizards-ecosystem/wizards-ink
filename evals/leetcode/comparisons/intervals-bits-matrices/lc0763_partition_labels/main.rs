#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn partition_labels(s: &str) -> Vec<i64> {
    let bytes = s.as_bytes();
    let mut last = [0; 26];
    for (i, &letter) in bytes.iter().enumerate() {
        last[usize::from(letter - b'a')] = i;
    }
    let (mut sizes, mut start, mut end) = (Vec::new(), 0, 0);
    for (i, &letter) in bytes.iter().enumerate() {
        end = end.max(last[usize::from(letter - b'a')]);
        if i == end {
            sizes.push((end - start + 1) as i64);
            start = i + 1;
        }
    }
    sizes
}

fn read_vector<'a>(values: &'a [i64], cursor: &mut usize) -> &'a [i64] {
    let size = usize::try_from(*values.get(*cursor).expect("vector count"))
        .expect("nonnegative vector count");
    *cursor += 1;
    assert!(size <= values.len() - *cursor);
    let start = *cursor;
    *cursor += size;
    &values[start..*cursor]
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
        let codes = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let s: String = codes
            .iter()
            .map(|&code| char::from_u32(u32::try_from(code).expect("code point")).expect("scalar"))
            .collect();
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(partition_labels(&s));
                let (answer, counts) = allocation_observer::measure(|| partition_labels(&s));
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
            partition_labels(&s)
        };
        let _ = index;
        let parts: Vec<String> = answer.iter().map(ToString::to_string).collect();
        println!("R {}", parts.join(" "));
    }
}
