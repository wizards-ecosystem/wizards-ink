#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn pacific_atlantic(heights: &[Vec<i64>]) -> Vec<(usize, usize)> {
    let (rows, cols) = (heights.len(), heights[0].len());
    let pacific: Vec<(usize, usize)> = (0..rows)
        .map(|r| (r, 0))
        .chain((0..cols).map(|c| (0, c)))
        .collect();
    let atlantic: Vec<(usize, usize)> = (0..rows)
        .map(|r| (r, cols - 1))
        .chain((0..cols).map(|c| (rows - 1, c)))
        .collect();
    let (to_pacific, to_atlantic) = (
        uphill_reach(heights, &pacific),
        uphill_reach(heights, &atlantic),
    );
    (0..rows)
        .flat_map(|r| (0..cols).map(move |c| (r, c)))
        .filter(|&(r, c)| to_pacific[r][c] && to_atlantic[r][c])
        .collect()
}

fn uphill_reach(heights: &[Vec<i64>], shore: &[(usize, usize)]) -> Vec<Vec<bool>> {
    let (rows, cols) = (heights.len(), heights[0].len());
    let mut reached = vec![vec![false; cols]; rows];
    let mut stack = Vec::new();
    for &(r, c) in shore {
        if !reached[r][c] {
            reached[r][c] = true;
            stack.push((r, c));
        }
    }
    while let Some((r, c)) = stack.pop() {
        for (dr, dc) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
            let (y, x) = (r.wrapping_add_signed(dr), c.wrapping_add_signed(dc));
            if y < rows && x < cols && !reached[y][x] && heights[y][x] >= heights[r][c] {
                reached[y][x] = true;
                stack.push((y, x));
            }
        }
    }
    reached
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
                std::hint::black_box(pacific_atlantic(&grid));
                let (answer, counts) = allocation_observer::measure(|| pacific_atlantic(&grid));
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
            pacific_atlantic(&grid)
        };
        let _ = index;
        let mut parts = vec!["R".to_string(), answer.len().to_string()];
        for (r, c) in answer {
            parts.push(r.to_string());
            parts.push(c.to_string());
        }
        println!("{}", parts.join(" "));
    }
}
