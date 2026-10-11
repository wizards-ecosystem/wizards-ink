// WZAUDIT: text solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn check_inclusion(pattern: &str, text: &str) -> bool {
    let (pattern, text) = (pattern.as_bytes(), text.as_bytes());
    let width = pattern.len();
    if width > text.len() {
        return false;
    }
    let mut balance = [0i64; 26];
    for i in 0..width {
        balance[(pattern[i] - b'a') as usize] -= 1;
        balance[(text[i] - b'a') as usize] += 1;
    }
    let mut unbalanced = balance.iter().filter(|&&value| value != 0).count() as i64;
    for right in width..text.len() {
        if unbalanced == 0 {
            return true;
        }
        for (index, delta) in [
            ((text[right] - b'a') as usize, 1),
            ((text[right - width] - b'a') as usize, -1),
        ] {
            let before = balance[index];
            balance[index] += delta;
            unbalanced += i64::from(balance[index] != 0) - i64::from(before != 0);
        }
    }
    unbalanced == 0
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
                std::hint::black_box(check_inclusion(&texts[0], &texts[1]));
                let (answer, counts) =
                    allocation_observer::measure(|| check_inclusion(&texts[0], &texts[1]));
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
            check_inclusion(&texts[0], &texts[1])
        };
        let _ = index;
        let flat = vec![i64::from(answer)];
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
