const STEPS: [(isize, isize); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

fn neighbours(r: usize, c: usize, rows: usize, cols: usize) -> impl Iterator<Item = (usize, usize)> {
    STEPS.iter().filter_map(move |&(dr, dc)| {
        let (nr, nc) = (r.checked_add_signed(dr)?, c.checked_add_signed(dc)?);
        (nr < rows && nc < cols).then_some((nr, nc))
    })
}

fn longest_increasing_path(matrix: &[Vec<i64>]) -> i64 {
    let (rows, cols) = (matrix.len(), matrix[0].len());
    let mut higher = vec![vec![0usize; cols]; rows];
    let mut layer = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            higher[r][c] = neighbours(r, c, rows, cols)
                .filter(|&(nr, nc)| matrix[nr][nc] > matrix[r][c])
                .count();
            if higher[r][c] == 0 {
                layer.push((r, c));
            }
        }
    }
    let mut length = 0;
    while !layer.is_empty() {
        length += 1;
        let mut next = Vec::new();
        for &(r, c) in &layer {
            for (nr, nc) in neighbours(r, c, rows, cols) {
                if matrix[nr][nc] < matrix[r][c] {
                    higher[nr][nc] -= 1;
                    if higher[nr][nc] == 0 {
                        next.push((nr, nc));
                    }
                }
            }
        }
        layer = next;
    }
    length
}

fn read_matrix(values: &[i64]) -> Vec<Vec<i64>> {
    assert!(values.len() >= 2, "missing matrix dimensions");
    let rows = usize::try_from(values[0]).expect("nonnegative rows");
    let cols = usize::try_from(values[1]).expect("nonnegative columns");
    assert!(rows > 0 && cols > 0 && rows * cols == values.len() - 2);
    values[2..].chunks(cols).map(<[i64]>::to_vec).collect()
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
        let matrix = read_matrix(&parsed[1..]);
        let answer = longest_increasing_path(&matrix);
        println!("R {answer}");
    }
}
