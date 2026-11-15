use std::collections::HashSet;

fn longest_consecutive(numbers: &[i64]) -> i64 {
    let mut present = HashSet::new();
    for &value in numbers {
        present.insert(value);
    }
    let mut best = 0;
    for &start in &present {
        if present.contains(&(start - 1)) {
            continue;
        }
        let mut length = 1;
        while present.contains(&(start + length)) {
            length += 1;
        }
        best = best.max(length);
    }
    best
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert!(args.len() == 2, "usage: driver CASES");
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for line in text.lines() {
        let mut fields = line
            .split_whitespace()
            .map(|x| x.parse::<i64>().expect("integer input"));
        let parameter = fields.next().expect("input parameter");
        let numbers: Vec<i64> = fields.collect();
        assert_eq!(parameter, 0, "unused parameter must be zero");
        let answer = longest_consecutive(&numbers);
        let flat = vec![answer];
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
