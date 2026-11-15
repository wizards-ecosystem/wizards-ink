use std::cmp::Reverse;
use std::collections::BinaryHeap;

fn find_kth_largest(nums: &[i64], k: usize) -> i64 {
    let mut largest = BinaryHeap::new();
    for &value in nums {
        largest.push(Reverse(value));
        if largest.len() > k {
            largest.pop();
        }
    }
    largest.peek().expect("k is at least 1").0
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
        let k = usize::try_from(parsed[0]).expect("nonnegative k");
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let nums = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = find_kth_largest(nums, k);
        println!("R {answer}");
    }
}
