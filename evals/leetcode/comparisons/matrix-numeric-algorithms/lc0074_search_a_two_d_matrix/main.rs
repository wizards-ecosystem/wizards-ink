// WZAUDIT: numeric/matrix solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn search_matrix(matrix: &[Vec<i64>], target: i64) -> bool {
    let columns = matrix[0].len();
    let (mut low, mut high) = (0, matrix.len() * columns);
    while low < high {
        let middle = (low + high) / 2;
        let value = matrix[middle / columns][middle % columns];
        if value == target {
            return true;
        }
        if value < target {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    false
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
                assert_eq!(value.to_string(), token, "noncanonical integer input");
                value
            })
            .collect();
        let parameter = *parsed.first().expect("parameter");
        let numbers = &parsed[1..];
        assert!(numbers.len() >= 2, "matrix dimensions");
        let (rows, columns) = (numbers[0], numbers[1]);
        assert!(
            rows > 0
                && columns > 0
                && rows <= (numbers.len() - 2) as i64
                && columns <= (numbers.len() - 2) as i64
                && rows * columns == (numbers.len() - 2) as i64,
            "invalid matrix dimensions"
        );
        let matrix: Vec<Vec<i64>> = numbers[2..]
            .chunks_exact(columns as usize)
            .map(<[i64]>::to_vec)
            .collect();
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(search_matrix(&matrix, parameter));
                let (answer, counts) =
                    allocation_observer::measure(|| search_matrix(&matrix, parameter));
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
                panic!("observer not built; compile the separate instrumented driver");
            }
        } else {
            search_matrix(&matrix, parameter)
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
