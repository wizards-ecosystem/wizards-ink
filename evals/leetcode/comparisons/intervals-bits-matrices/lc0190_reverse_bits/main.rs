fn reverse_bits(mut n: u32) -> u32 {
    let mut reversed = 0;
    for _ in 0..32 {
        reversed = reversed << 1 | n & 1;
        n >>= 1;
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
        let n = u32::try_from(parsed[1]).expect("input inside u32");
        let answer = reverse_bits(n);
        println!("R {answer}");
    }
}
