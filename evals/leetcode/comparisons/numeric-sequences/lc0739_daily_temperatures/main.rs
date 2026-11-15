fn daily_temperatures(numbers: &[i64]) -> Vec<i64> {
    let mut answer = vec![0; numbers.len()];
    let mut pending: Vec<usize> = Vec::new();
    for (index, &value) in numbers.iter().enumerate() {
        while pending
            .last()
            .is_some_and(|&earlier| numbers[earlier] < value)
        {
            let earlier = pending.pop().expect("nonempty pending indices");
            answer[earlier] = (index - earlier) as i64;
        }
        pending.push(index);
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
        let answer = daily_temperatures(&numbers);
        let flat = answer;
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
