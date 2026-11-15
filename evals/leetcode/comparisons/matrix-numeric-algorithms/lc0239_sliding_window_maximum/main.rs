fn sliding_maximum(numbers: &[i64], width: i64) -> Vec<i64> {
    let width = width as usize;
    let mut queue = std::collections::VecDeque::<usize>::new();
    let mut answer = Vec::new();
    for (index, &value) in numbers.iter().enumerate() {
        if queue.front().is_some_and(|&first| first + width <= index) {
            queue.pop_front();
        }
        while queue.back().is_some_and(|&last| numbers[last] <= value) {
            queue.pop_back();
        }
        queue.push_back(index);
        if index + 1 >= width {
            answer.push(numbers[queue[0]]);
        }
    }
    answer
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert!(args.len() == 2, "usage: driver CASES");
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for line in text.lines() {
        let parsed: Vec<i64> = line
            .split(' ')
            .map(|token| {
                let value = token.parse::<i64>().expect("integer input");
                assert_eq!(value.to_string(), token, "noncanonical integer input");
                value
            })
            .collect();
        let parameter = *parsed.first().expect("parameter");
        let numbers = &parsed[1..];
        assert!(
            !numbers.is_empty() && numbers[0] >= 0 && numbers[0] <= (numbers.len() - 1) as i64,
            "vector count"
        );
        let count = numbers[0] as usize;
        let values = &numbers[1..1 + count];
        assert_eq!(numbers.len(), 1 + count, "trailing vector values");
        assert!(parameter > 0 && parameter <= count as i64, "window width");
        let answer = sliding_maximum(values, parameter);
        let flat = answer;
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        println!(
            "R{}",
            if parts.is_empty() {
                String::new()
            } else {
                format!(" {}", parts.join(" "))
            }
        );
    }
}
