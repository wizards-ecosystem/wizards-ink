// WZAUDIT: text solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn min_window(source: &str, target: &str) -> String {
    let mut need = std::collections::HashMap::<u8, i64>::new();
    for character in target.bytes() {
        *need.entry(character).or_default() += 1;
    }
    let (mut missing, mut left, mut best_start, mut best_length) =
        (target.len(), 0, 0, source.len() + 1);
    for (right, character) in source.bytes().enumerate() {
        let count = need.entry(character).or_default();
        if *count > 0 {
            missing -= 1;
        }
        *count -= 1;
        while missing == 0 {
            if right - left + 1 < best_length {
                best_start = left;
                best_length = right - left + 1;
            }
            let count = need
                .get_mut(&source.as_bytes()[left])
                .expect("admitted character");
            *count += 1;
            if *count > 0 {
                missing += 1;
            }
            left += 1;
        }
    }
    if best_length > source.len() {
        String::new()
    } else {
        source[best_start..best_start + best_length].to_owned()
    }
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
                std::hint::black_box(min_window(&texts[0], &texts[1]));
                let (answer, counts) =
                    allocation_observer::measure(|| min_window(&texts[0], &texts[1]));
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
            min_window(&texts[0], &texts[1])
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
