fn reverse(mut x: i32) -> i32 {
    let mut reversed: i32 = 0;
    while x != 0 {
        match reversed
            .checked_mul(10)
            .and_then(|shifted| shifted.checked_add(x % 10))
        {
            Some(next) => reversed = next,
            None => return 0,
        }
        x /= 10;
    }
    reversed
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
                assert_eq!(value.to_string(), token, "noncanonical integer");
                value
            })
            .collect();
        assert!(
            parsed.len() == 2 && parsed[0] == 0,
            "expected a zero parameter and one integer"
        );
        let n = i32::try_from(parsed[1]).expect("input inside i32");
        let answer = reverse(n);
        println!("R {answer}");
    }
}
