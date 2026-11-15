fn rob_interval(numbers: &[i64], start: usize, end: usize) -> i64 {
    let (mut before, mut best) = (0, 0);
    for &money in &numbers[start..end] {
        (before, best) = (best, best.max(before + money));
    }
    best
}

fn rob_circle(numbers: &[i64]) -> i64 {
    if numbers.len() == 1 {
        return numbers[0];
    }
    rob_interval(numbers, 0, numbers.len() - 1).max(rob_interval(numbers, 1, numbers.len()))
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
        let answer = rob_circle(&numbers);
        let flat = vec![answer];
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
