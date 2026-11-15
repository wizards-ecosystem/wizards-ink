use std::collections::HashMap;

fn top_k_frequent(numbers: &[i64], k: usize) -> Vec<i64> {
    let mut counts = HashMap::new();
    let mut order = Vec::new();
    for &value in numbers {
        let count = counts.entry(value).or_insert_with(|| {
            order.push(value);
            0
        });
        *count += 1;
    }
    let mut buckets = vec![Vec::new(); numbers.len() + 1];
    for value in order {
        buckets[counts[&value]].push(value);
    }
    let mut answer = Vec::new();
    for count in (1..=numbers.len()).rev() {
        for &value in &buckets[count] {
            if answer.len() == k {
                return answer;
            }
            answer.push(value);
        }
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
        assert!(parameter >= 0, "negative k outside extension");
        let answer = top_k_frequent(&numbers, parameter as usize);
        let flat = answer;
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
