fn max_coins(nums: &[i64]) -> i64 {
    let values: Vec<i64> = [1].iter().chain(nums).chain(&[1]).copied().collect();
    let size = values.len();
    let mut best = vec![vec![0i64; size]; size];
    for width in 2..size {
        for left in 0..size - width {
            let right = left + width;
            let ends = values[left] * values[right];
            best[left][right] = (left + 1..right)
                .map(|last| best[left][last] + best[last][right] + ends * values[last])
                .max()
                .unwrap_or(0);
        }
    }
    best[0][size - 1]
}

fn read_vector<'a>(values: &'a [i64], cursor: &mut usize) -> &'a [i64] {
    let size = usize::try_from(*values.get(*cursor).expect("vector count"))
        .expect("nonnegative vector count");
    *cursor += 1;
    assert!(size <= values.len() - *cursor);
    let start = *cursor;
    *cursor += size;
    &values[start..*cursor]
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
        let nums = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = max_coins(nums);
        println!("R {answer}");
    }
}
