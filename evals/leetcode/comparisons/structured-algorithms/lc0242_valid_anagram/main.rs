fn is_anagram(first: &str, second: &str) -> bool {
    if first.len() != second.len() {
        return false;
    }
    let mut counts = [0_i64; 26];
    for value in first.bytes() {
        counts[(value - b'a') as usize] += 1;
    }
    for value in second.bytes() {
        counts[(value - b'a') as usize] -= 1;
    }
    counts.iter().all(|&count| count == 0)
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
        let other = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let first: String = values
            .iter()
            .map(|&value| char::from_u32(u32::try_from(value).unwrap()).expect("scalar"))
            .collect();
        let second: String = other
            .iter()
            .map(|&value| char::from_u32(u32::try_from(value).unwrap()).expect("scalar"))
            .collect();
        let answer = is_anagram(&first, &second);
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
