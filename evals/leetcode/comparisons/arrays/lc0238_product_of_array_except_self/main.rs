fn product_except_self(numbers: &[i64]) -> Vec<i64> {
    let mut answer = vec![1; numbers.len()];
    let mut prefix = 1;
    for (i, &value) in numbers.iter().enumerate() {
        answer[i] = prefix;
        prefix *= value;
    }
    let mut suffix = 1;
    for i in (0..numbers.len()).rev() {
        answer[i] *= suffix;
        suffix *= numbers[i];
    }
    answer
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
        let answer = product_except_self(&numbers);
        let flat = answer;
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
