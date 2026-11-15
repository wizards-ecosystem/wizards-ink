fn rotate(matrix: &mut [Vec<i64>]) {
    let n = matrix.len();
    for i in 0..n {
        for j in 0..i {
            let above = matrix[j][i];
            matrix[j][i] = matrix[i][j];
            matrix[i][j] = above;
        }
    }
    for row in matrix.iter_mut() {
        row.reverse();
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
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let mut matrix = read_matrix(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        rotate(&mut matrix);
        let mut parts = vec![matrix.len().to_string()];
        for row in &matrix {
            parts.push(row.len().to_string());
            parts.extend(row.iter().map(ToString::to_string));
        }
        println!("R {}", parts.join(" "));
    }
}
