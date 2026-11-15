fn letter_combinations(digits: &str) -> Vec<String> {
    let phone = ["abc", "def", "ghi", "jkl", "mno", "pqrs", "tuv", "wxyz"];
    let mut combinations = vec![String::new()];
    for digit in digits.bytes() {
        let mut extended = Vec::new();
        for prefix in &combinations {
            for character in phone[(digit - b'2') as usize].chars() {
                let mut word = prefix.clone();
                word.push(character);
                extended.push(word);
            }
        }
        combinations = extended;
    }
    combinations
}

fn read_strings(values: &[i64]) -> Vec<String> {
    assert!(
        !values.is_empty() && values[0] >= 0 && values[0] as usize <= values.len() - 1,
        "invalid string count"
    );
    let (mut texts, mut at) = (Vec::new(), 1);
    for _ in 0..values[0] {
        assert!(at < values.len(), "missing scalar count");
        let length = values[at];
        at += 1;
        assert!(
            length >= 0 && length as usize <= values.len() - at,
            "invalid scalar count"
        );
        let text: String = values[at..at + length as usize]
            .iter()
            .map(|&value| {
                u32::try_from(value)
                    .ok()
                    .and_then(char::from_u32)
                    .expect("invalid scalar")
            })
            .collect();
        texts.push(text);
        at += length as usize;
    }
    assert_eq!(at, values.len(), "trailing input values");
    texts
}

fn flatten_strings(texts: &[String]) -> Vec<i64> {
    let mut values = vec![texts.len() as i64];
    for text in texts {
        values.push(text.chars().count() as i64);
        values.extend(text.chars().map(|character| i64::from(character as u32)));
    }
    values
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert!(args.len() == 2, "usage: driver CASES");
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for line in text.lines() {
        let values: Vec<i64> = line
            .split(' ')
            .map(|token| {
                let value = token.parse::<i64>().expect("integer input");
                assert_eq!(value.to_string(), token, "noncanonical integer input");
                value
            })
            .collect();
        let parameter = *values.first().expect("parameter");
        let texts = read_strings(&values[1..]);
        assert_eq!(parameter, 0, "unused parameter");
        assert_eq!(texts.len(), 1, "wrong string count");
        let answer = letter_combinations(&texts[0]);
        let flat = flatten_strings(&answer);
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
