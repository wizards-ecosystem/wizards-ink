#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn solve(board: &mut [Vec<char>]) {
    let (rows, cols) = (board.len(), board[0].len());
    let mut safe = vec![vec![false; cols]; rows];
    let mut stack = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            if (r == 0 || r == rows - 1 || c == 0 || c == cols - 1) && board[r][c] == 'O' {
                safe[r][c] = true;
                stack.push((r, c));
            }
        }
    }
    while let Some((r, c)) = stack.pop() {
        for (dr, dc) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
            let (y, x) = (r.wrapping_add_signed(dr), c.wrapping_add_signed(dc));
            if y < rows && x < cols && !safe[y][x] && board[y][x] == 'O' {
                safe[y][x] = true;
                stack.push((y, x));
            }
        }
    }
    for (row, safe_row) in board.iter_mut().zip(&safe) {
        for (cell, &kept) in row.iter_mut().zip(safe_row) {
            if !kept {
                *cell = 'X';
            }
        }
    }
}

fn board_of(grid: &[Vec<i64>]) -> Vec<Vec<char>> {
    grid.iter()
        .map(|row| {
            row.iter()
                .map(|&cell| char::from_u32(cell as u32).expect("character"))
                .collect()
        })
        .collect()
}

fn read_grid(numbers: &[i64]) -> Vec<Vec<i64>> {
    assert!(numbers.len() >= 2, "missing grid dimensions");
    let (rows, cols) = (numbers[0], numbers[1]);
    assert!(
        rows > 0
            && cols > 0
            && rows <= numbers.len() as i64
            && cols <= numbers.len() as i64
            && rows * cols == (numbers.len() - 2) as i64,
        "invalid grid dimensions"
    );
    numbers[2..]
        .chunks_exact(cols as usize)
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
        let grid = read_grid(&parsed[1..]);
        let mut board = board_of(&grid);
        if observe {
            #[cfg(allocation_observer)]
            {
                let mut warmup = board_of(&grid);
                solve(&mut warmup);
                std::hint::black_box(warmup);
                let ((), counts) = allocation_observer::measure(|| solve(&mut board));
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
            solve(&mut board);
        }
        let _ = index;
        let mut parts = vec![
            "R".to_string(),
            board.len().to_string(),
            board[0].len().to_string(),
        ];
        parts.extend(
            board
                .iter()
                .flatten()
                .map(|&cell| u32::from(cell).to_string()),
        );
        println!("{}", parts.join(" "));
    }
}
