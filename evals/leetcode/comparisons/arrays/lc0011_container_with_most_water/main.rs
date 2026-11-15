fn max_area(height: &[i64]) -> i64 {
    let (mut lo, mut hi, mut best) = (0, height.len().saturating_sub(1), 0);
    while lo < hi {
        best = best.max((hi - lo) as i64 * height[lo].min(height[hi]));
        if height[lo] < height[hi] {
            lo += 1;
        } else {
            hi -= 1;
        }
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
        let answer = max_area(&numbers);
        let flat = vec![answer];
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
