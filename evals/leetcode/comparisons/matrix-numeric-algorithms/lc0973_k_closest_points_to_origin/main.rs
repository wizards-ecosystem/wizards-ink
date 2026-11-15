fn closest(points: &[[i64; 2]], count: i64) -> Vec<[i64; 2]> {
    let mut farthest = std::collections::BinaryHeap::new();
    for &[x, y] in points {
        farthest.push((x * x + y * y, x, y));
        if farthest.len() > count as usize {
            farthest.pop();
        }
    }
    let mut answer = Vec::with_capacity(farthest.len());
    while let Some((_, x, y)) = farthest.pop() {
        answer.push([x, y]);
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
        assert!(numbers.len() >= 1, "pair count");
        let count = numbers[0];
        assert!(
            count >= 0
                && count <= ((numbers.len() - 1) / 2) as i64
                && 2 * count == (numbers.len() - 1) as i64,
            "invalid pair count"
        );
        let count = count as usize;
        let pairs: Vec<[i64; 2]> = (0..count)
            .map(|j| [numbers[1 + j], numbers[1 + count + j]])
            .collect();
        let answer = closest(&pairs, parameter);
        let mut flat = vec![answer.len() as i64];
        for pair in &answer {
            flat.extend_from_slice(pair);
        }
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
