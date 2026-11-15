use std::collections::HashMap;

fn two_sum(numbers: &[i64], target: i64) -> Option<(usize, usize)> {
    let mut seen = HashMap::new();
    for (i, &value) in numbers.iter().enumerate() {
        if let Some(&j) = seen.get(&(target - value)) {
            return Some((j, i));
        }
        seen.insert(value, i);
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
        let answer = two_sum(&numbers, parameter);
        let flat = match answer {
            Some((a, b)) => vec![a as i64, b as i64],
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
