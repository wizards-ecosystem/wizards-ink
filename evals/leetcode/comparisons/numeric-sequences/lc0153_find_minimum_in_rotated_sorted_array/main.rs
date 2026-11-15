fn find_min(numbers: &[i64]) -> Option<i64> {
    if numbers.is_empty() {
        return None;
    }
    let (mut low, mut high) = (0, numbers.len() - 1);
    while low < high {
        let middle = low + (high - low) / 2;
        if numbers[middle] > numbers[high] {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    Some(numbers[low])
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
        let answer = find_min(&numbers);
        let flat = match answer {
            Some(value) => vec![value],
            None => {
                println!("R none");
                continue;
            }
        };
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
