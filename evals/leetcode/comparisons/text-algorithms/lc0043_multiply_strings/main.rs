// WZAUDIT: text solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn multiply_strings(left: &str, right: &str) -> String {
    let (a, b) = (left.as_bytes(), right.as_bytes());
    let mut digits = vec![0usize; a.len() + b.len()];
    for i in (0..a.len()).rev() {
        for j in (0..b.len()).rev() {
            let value = usize::from(a[i] - b'0') * usize::from(b[j] - b'0') + digits[i + j + 1];
            digits[i + j + 1] = value % 10;
            digits[i + j] += value / 10;
        }
    }
    let mut start = 0;
    while start + 1 < digits.len() && digits[start] == 0 {
        start += 1;
    }
    digits[start..]
        .iter()
        .map(|&digit| char::from(b'0' + digit as u8))
        .collect()
}

fn read_strings(values: &[i64]) -> Vec<String> {
    assert!(
        !values.is_empty() && values[0] >= 0 && values[0] as usize <= values.len() - 1,
        "invalid string count"
    );
    let (mut texts, mut at) = (Vec::new(), 1);
    for _ in 0..values[0] {
        assert!(at < values.len(), "missing scalar count");
        let length = values[at];
        at += 1;
        assert!(
            length >= 0 && length as usize <= values.len() - at,
            "invalid scalar count"
        );
        let text: String = values[at..at + length as usize]
            .iter()
            .map(|&value| {
                u32::try_from(value)
                    .ok()
                    .and_then(char::from_u32)
                    .expect("invalid scalar")
            })
            .collect();
        texts.push(text);
        at += length as usize;
    }
    assert_eq!(at, values.len(), "trailing input values");
    texts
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
        let values: Vec<i64> = line
            .split(' ')
            .map(|token| {
                let value = token.parse::<i64>().expect("integer input");
                assert_eq!(value.to_string(), token, "noncanonical integer input");
                value
            })
            .collect();
        let parameter = *values.first().expect("parameter");
        let texts = read_strings(&values[1..]);
        assert_eq!(parameter, 0, "unused parameter");
        assert_eq!(texts.len(), 2, "wrong string count");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(multiply_strings(&texts[0], &texts[1]));
                let (answer, counts) =
                    allocation_observer::measure(|| multiply_strings(&texts[0], &texts[1]));
                eprintln!(
                    "{{\"case\":{},\"allocations\":{},\"deallocations\":{},\"reallocations\":{},\"requested_bytes\":{},\"freed_bytes\":{},\"boundary\":\"solver after input construction (counted scalars); one unmeasured warmup; allocator events, not live bytes\"}}",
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
            multiply_strings(&texts[0], &texts[1])
        };
        let _ = index;
        let mut flat = vec![answer.chars().count() as i64];
        flat.extend(answer.chars().map(|c| i64::from(c as u32)));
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
