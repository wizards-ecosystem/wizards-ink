fn car_fleet(positions: &[i64], speeds: &[i64], target: i64) -> i64 {
    let mut cars: Vec<_> = positions
        .iter()
        .copied()
        .zip(speeds.iter().copied())
        .collect();
    cars.sort_unstable_by(|first, second| second.0.cmp(&first.0));
    let (mut fleets, mut last_arrival) = (0, 0.0);
    for (position, speed) in cars {
        let arrival = (target - position) as f64 / speed as f64;
        if arrival > last_arrival {
            fleets += 1;
            last_arrival = arrival;
        }
    }
    fleets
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
        let parameter = *parsed.first().expect("parameter");
        let _ = parameter;
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let values = read_vector(numbers, &mut cursor);
        assert_eq!(numbers.len() - cursor, values.len());
        let speeds = &numbers[cursor..];
        let answer = car_fleet(values, speeds, parameter);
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
