#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn set_zeroes(matrix: &mut [Vec<i64>]) {
    let (rows, cols) = (matrix.len(), matrix[0].len());
    let first_row_zero = matrix[0].contains(&0);
    let first_col_zero = matrix.iter().any(|row| row[0] == 0);
    for r in 1..rows {
        for c in 1..cols {
            if matrix[r][c] == 0 {
                matrix[r][0] = 0;
                matrix[0][c] = 0;
            }
        }
    }
    for r in 1..rows {
        for c in 1..cols {
            if matrix[r][0] == 0 || matrix[0][c] == 0 {
                matrix[r][c] = 0;
            }
        }
    }
    if first_row_zero {
        matrix[0].fill(0);
    }
    if first_col_zero {
        for row in matrix.iter_mut() {
            row[0] = 0;
        }
    }
}

fn read_matrix(values: &[i64], cursor: &mut usize) -> Vec<Vec<i64>> {
    assert!(*cursor + 2 <= values.len(), "matrix dimensions");
    let rows = usize::try_from(values[*cursor]).expect("nonnegative rows");
    let cols = usize::try_from(values[*cursor + 1]).expect("nonnegative columns");
    *cursor += 2;
    assert!(
        rows > 0
            && cols > 0
            && rows <= values.len() - *cursor
            && cols <= values.len() - *cursor
            && rows * cols <= values.len() - *cursor,
        "invalid matrix dimensions"
    );
    let start = *cursor;
    *cursor += rows * cols;
    values[start..*cursor]
        .chunks_exact(cols)
        .map(<[i64]>::to_vec)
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
        let mut matrix = read_matrix(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        if observe {
            #[cfg(allocation_observer)]
            {
                let mut warm = matrix.clone();
                set_zeroes(&mut warm);
                std::hint::black_box(warm);
                let ((), counts) = allocation_observer::measure(|| set_zeroes(&mut matrix));
                eprintln!(
                    "{{\"case\":{},\"allocations\":{},\"deallocations\":{},\"reallocations\":{},\"requested_bytes\":{},\"freed_bytes\":{},\"boundary\":\"solver after input construction; one unmeasured warmup; allocator events, not live bytes\"}}",
                    index,
                    counts.allocations,
                    counts.deallocations,
                    counts.reallocations,
                    counts.requested_bytes,
                    counts.freed_bytes
                );
            }
            #[cfg(not(allocation_observer))]
            {
                panic!("observer not built; compile separate instrumented driver");
            }
        } else {
            set_zeroes(&mut matrix);
        }
        let _ = index;
        let mut parts = vec![matrix.len().to_string()];
        for row in &matrix {
            parts.push(row.len().to_string());
            parts.extend(row.iter().map(ToString::to_string));
        }
        println!("R {}", parts.join(" "));
    }
}
