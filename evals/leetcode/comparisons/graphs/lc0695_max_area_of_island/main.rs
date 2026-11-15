fn max_area_of_island(grid: &[Vec<i64>]) -> i64 {
    let (rows, cols) = (grid.len(), grid[0].len());
    let mut land = grid.to_vec();
    let mut best = 0;
    for r in 0..rows {
        for c in 0..cols {
            if land[r][c] != 1 {
                continue;
            }
            land[r][c] = 0;
            let (mut stack, mut area) = (vec![(r, c)], 0);
            while let Some((y, x)) = stack.pop() {
                area += 1;
                for (dy, dx) in [(-1isize, 0isize), (1, 0), (0, -1), (0, 1)] {
                    let (ny, nx) = (y.wrapping_add_signed(dy), x.wrapping_add_signed(dx));
                    if ny < rows && nx < cols && land[ny][nx] == 1 {
                        land[ny][nx] = 0;
                        stack.push((ny, nx));
                    }
                }
            }
            best = best.max(area);
        }
    }
    best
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
    assert!(args.len() == 2, "usage: driver CASES");
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for line in text.lines() {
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
        let answer = max_area_of_island(&grid);
        println!("R {answer}");
    }
}
