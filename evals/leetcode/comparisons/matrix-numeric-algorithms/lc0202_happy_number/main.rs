fn squared_digits(mut number: i64) -> i64 {
    let mut total = 0;
    while number > 0 {
        let digit = number % 10;
        total += digit * digit;
        number /= 10;
    }
    total
}

fn happy(number: i64) -> bool {
    let (mut slow, mut fast) = (number, number);
    loop {
        slow = squared_digits(slow);
        fast = squared_digits(squared_digits(fast));
        if slow == fast {
            return slow == 1;
        }
    }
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
        assert!(numbers.is_empty(), "unexpected scalar payload");
        let answer = happy(parameter);
        let flat = vec![i64::from(answer)];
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
