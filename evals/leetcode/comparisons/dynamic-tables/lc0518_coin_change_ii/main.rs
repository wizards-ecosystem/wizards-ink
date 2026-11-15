fn change(amount: i64, coins: &[i64]) -> i64 {
    let amount = amount as usize;
    let mut ways = vec![0i64; amount + 1];
    ways[0] = 1;
    for &coin in coins {
        for total in coin as usize..=amount {
            ways[total] = ways[total].wrapping_add(ways[total - coin as usize]);
        }
    }
    ways[amount]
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
        let (amount, numbers) = (parsed[0], &parsed[1..]);
        let mut cursor = 0;
        let coins = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = change(amount, coins);
        println!("R {answer}");
    }
}
