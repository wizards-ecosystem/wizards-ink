#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

use std::cmp::Reverse;
use std::collections::BinaryHeap;

fn swim_in_water(grid: &[Vec<i64>]) -> i64 {
    let n = grid.len();
    let mut seen = vec![vec![false; n]; n];
    seen[0][0] = true;
    let mut frontier = BinaryHeap::from([Reverse((grid[0][0], 0usize, 0usize))]);
    let mut level = 0;
    while let Some(Reverse((height, r, c))) = frontier.pop() {
        level = level.max(height);
        if r == n - 1 && c == n - 1 {
            break;
        }
        for (dr, dc) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
            let (y, x) = (r.wrapping_add_signed(dr), c.wrapping_add_signed(dc));
            if y < n && x < n && !seen[y][x] {
                seen[y][x] = true;
                frontier.push(Reverse((grid[y][x], y, x)));
            }
        }
    }
    level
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
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(swim_in_water(&grid));
                let (answer, counts) = allocation_observer::measure(|| swim_in_water(&grid));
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
            swim_in_water(&grid)
        };
        let _ = index;
        println!("R {answer}");
    }
}
