fn trap(numbers: &[i64]) -> i64 {
    if numbers.is_empty() {
        return 0;
    }
    let (mut low, mut high) = (0, numbers.len() - 1);
    let (mut left_max, mut right_max, mut water) = (0, 0, 0);
    while low < high {
        if numbers[low] < numbers[high] {
            left_max = left_max.max(numbers[low]);
            water += left_max - numbers[low];
            low += 1;
        } else {
            right_max = right_max.max(numbers[high]);
            water += right_max - numbers[high];
            high -= 1;
        }
    }
    water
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
        let answer = trap(&numbers);
        let flat = vec![answer];
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
