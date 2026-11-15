fn hours_needed(numbers: &[i64], speed: i64) -> i64 {
    numbers
        .iter()
        .map(|&value| (value + speed - 1) / speed)
        .sum()
}

fn min_eating_speed(numbers: &[i64], hours: i64) -> Option<i64> {
    if hours < numbers.len() as i64 {
        return None;
    }
    let (mut low, mut high) = (1, numbers.iter().copied().max().unwrap_or(1));
    while low < high {
        let middle = low + (high - low) / 2;
        if hours_needed(numbers, middle) <= hours {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    Some(low)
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
        let answer = min_eating_speed(&numbers, parameter);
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
