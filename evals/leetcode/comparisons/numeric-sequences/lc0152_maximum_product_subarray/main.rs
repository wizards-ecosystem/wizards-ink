fn maximum_product(numbers: &[i64]) -> i64 {
    let (mut smallest, mut largest, mut best) = (numbers[0], numbers[0], numbers[0]);
    for &value in &numbers[1..] {
        let (extend_smallest, extend_largest) = (smallest * value, largest * value);
        smallest = value.min(extend_smallest.min(extend_largest));
        largest = value.max(extend_smallest.max(extend_largest));
        best = best.max(largest);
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
        let answer = maximum_product(&numbers);
        let flat = vec![answer];
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
