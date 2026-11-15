fn unique_paths(rows: i64, columns: i64) -> i64 {
    let (width, height) = (rows.min(columns) as usize, rows.max(columns) as usize);
    let mut ways = vec![1i64; width];
    for _ in 1..height {
        for c in 1..width {
            ways[c] += ways[c - 1];
        }
    }
    ways[width - 1]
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
            numbers.len() == 1 && parameter > 0 && numbers[0] > 0,
            "path dimensions"
        );
        let answer = unique_paths(parameter, numbers[0]);
        let flat = vec![answer];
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
