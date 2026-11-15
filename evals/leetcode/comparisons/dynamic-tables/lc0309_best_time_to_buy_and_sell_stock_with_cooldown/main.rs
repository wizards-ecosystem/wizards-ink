fn max_profit(prices: &[i64]) -> i64 {
    let (mut held, mut sold, mut resting) = (-prices[0], 0, 0);
    for &price in prices {
        (held, sold, resting) = (held.max(resting - price), held + price, resting.max(sold));
    }
    sold.max(resting)
}

fn read_vector<'a>(values: &'a [i64], cursor: &mut usize) -> &'a [i64] {
    let size = usize::try_from(*values.get(*cursor).expect("vector count"))
        .expect("nonnegative vector count");
    *cursor += 1;
    assert!(size <= values.len() - *cursor);
    let start = *cursor;
    *cursor += size;
    &values[start..*cursor]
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
        assert_eq!(parsed[0], 0, "unused parameter must be zero");
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let prices = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = max_profit(prices);
        println!("R {answer}");
    }
}
