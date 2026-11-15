fn search(numbers: &[i64], target: i64) -> Option<i64> {
    let (mut low, mut high) = (0_i64, numbers.len() as i64 - 1);
    while low <= high {
        let middle = low + (high - low) / 2;
        let probe = numbers[middle as usize];
        if probe == target {
            return Some(middle);
        }
        if numbers[low as usize] <= probe {
            if numbers[low as usize] <= target && target < probe {
                high = middle - 1;
            } else {
                low = middle + 1;
            }
        } else if probe < target && target <= numbers[high as usize] {
            low = middle + 1;
        } else {
            high = middle - 1;
        }
    }
    None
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
        let answer = search(&numbers, parameter);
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
