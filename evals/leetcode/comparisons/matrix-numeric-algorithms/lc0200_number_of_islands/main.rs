// WZAUDIT: numeric/matrix solver; allocator instrumentation is a separate build.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn num_islands(grid: &[Vec<u8>]) -> i64 {
    let (rows, columns) = (grid.len(), grid[0].len());
    let mut sea = grid.to_vec();
    let mut count = 0;
    for r in 0..rows {
        for c in 0..columns {
            if sea[r][c] != b'1' {
                continue;
            }
            count += 1;
            sea[r][c] = b'0';
            let mut stack = vec![(r, c)];
            while let Some((y, x)) = stack.pop() {
                for (dy, dx) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let (next_y, next_x) = (y as isize + dy, x as isize + dx);
                    if next_y >= 0
                        && next_y < rows as isize
                        && next_x >= 0
                        && next_x < columns as isize
                    {
                        let (a, b) = (next_y as usize, next_x as usize);
                        if sea[a][b] == b'1' {
                            sea[a][b] = b'0';
                            stack.push((a, b));
                        }
                    }
                }
            }
        }
    }
    count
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
                        assert!(value == 0 || value == 1, "binary cell");
                        value as u8 + 48
                    })
                    .collect()
            })
            .collect();
        assert_eq!(parameter, 0, "unused parameter");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(num_islands(&matrix));
                let (answer, counts) = allocation_observer::measure(|| num_islands(&matrix));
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
            num_islands(&matrix)
        };
        let _ = index;
        let flat = vec![answer];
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
