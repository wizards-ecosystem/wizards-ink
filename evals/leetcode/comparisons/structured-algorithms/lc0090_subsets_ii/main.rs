#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn subsets_with_duplicates(input: &[i64]) -> Vec<Vec<i64>> {
    let mut values = input.to_vec();
    values.sort_unstable();
    let (mut answers, mut previous_start) = (vec![Vec::new()], 0);
    for (index, &value) in values.iter().enumerate() {
        let start = if index > 0 && value == values[index - 1] {
            previous_start
        } else {
            0
        };
        previous_start = answers.len();
        for i in start..previous_start {
            let mut row = answers[i].clone();
            row.push(value);
            answers.push(row);
        }
    }
    answers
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
        let parameter = *parsed.first().expect("parameter");
        let _ = parameter;
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let values = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(subsets_with_duplicates(values));
                let (answer, counts) =
                    allocation_observer::measure(|| subsets_with_duplicates(values));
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
            subsets_with_duplicates(values)
        };
        let _ = index;
        let mut flat = vec![answer.len() as i64];
        for row in &answer {
            flat.push(row.len() as i64);
            flat.extend(row.iter().copied());
        }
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
