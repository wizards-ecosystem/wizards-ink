fn erase_overlap_intervals(mut intervals: Vec<Vec<i64>>) -> i64 {
    intervals.sort_unstable_by_key(|interval| interval[1]);
    let (mut kept_end, mut removed) = (intervals[0][1], 0);
    for interval in &intervals[1..] {
        if interval[0] < kept_end {
            removed += 1;
        } else {
            kept_end = interval[1];
        }
    }
    removed
}

fn read_pairs<'a>(values: &'a [i64], cursor: &mut usize) -> &'a [i64] {
    let count =
        usize::try_from(*values.get(*cursor).expect("pair count")).expect("nonnegative pair count");
    *cursor += 1;
    assert!(count <= (values.len() - *cursor) / 2);
    let start = *cursor;
    *cursor += 2 * count;
    &values[start..*cursor]
}

fn build(flat: &[i64]) -> Vec<Vec<i64>> {
    flat.chunks_exact(2).map(<[i64]>::to_vec).collect()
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
        let flat = read_pairs(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let intervals = build(flat);
        let answer = erase_overlap_intervals(intervals);
        println!("R {answer}");
    }
}
