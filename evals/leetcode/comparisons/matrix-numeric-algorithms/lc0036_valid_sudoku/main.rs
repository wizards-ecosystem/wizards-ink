// WZAUDIT: numeric/matrix solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn valid_sudoku(board: &[Vec<u8>]) -> bool {
    let (mut rows, mut columns, mut boxes) = (
        std::collections::HashSet::new(),
        std::collections::HashSet::new(),
        std::collections::HashSet::new(),
    );
    for (r, row) in board.iter().enumerate() {
        for (c, &cell) in row.iter().enumerate() {
            if cell == b'.' {
                continue;
            }
            if !rows.insert((r, cell))
                || !columns.insert((c, cell))
                || !boxes.insert((r / 3 * 3 + c / 3, cell))
            {
                return false;
            }
        }
    }
    true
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
        let matrix: Vec<Vec<u8>> = numbers[2..]
            .chunks_exact(columns as usize)
            .map(|row| {
                row.iter()
                    .map(|&value| {
                        assert!(value == 46 || (49..=57).contains(&value), "Sudoku cell");
                        value as u8
                    })
                    .collect()
            })
            .collect();
        assert_eq!(parameter, 0, "unused parameter");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(valid_sudoku(&matrix));
                let (answer, counts) = allocation_observer::measure(|| valid_sudoku(&matrix));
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
            valid_sudoku(&matrix)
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
