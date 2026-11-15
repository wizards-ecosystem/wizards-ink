fn min_jumps(numbers: &[i64]) -> i64 {
    let (mut jumps, mut edge, mut farthest) = (0, 0, 0);
    for index in 0..numbers.len() - 1 {
        farthest = farthest.max(index as i64 + numbers[index]);
        if index as i64 == edge {
            jumps += 1;
            edge = farthest;
        }
    }
    jumps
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
        let answer = min_jumps(&numbers);
        let flat = vec![answer];
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
