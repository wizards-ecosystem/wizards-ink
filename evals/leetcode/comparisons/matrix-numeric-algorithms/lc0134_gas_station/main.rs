fn gas_station(gas: &[i64], cost: &[i64]) -> i64 {
    let (mut total, mut tank, mut start) = (0, 0, 0);
    for (index, (&available, &required)) in gas.iter().zip(cost).enumerate() {
        let change = available - required;
        total += change;
        tank += change;
        if tank < 0 {
            start = index as i64 + 1;
            tank = 0;
        }
    }
    if total < 0 { -1 } else { start }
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
        assert_eq!(numbers.len(), 1 + 2 * count, "gas/cost lengths");
        let costs = &numbers[1 + count..];
        assert_eq!(parameter, 0, "unused parameter");
        let answer = gas_station(values, costs);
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
