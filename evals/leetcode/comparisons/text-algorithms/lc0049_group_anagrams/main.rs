fn group_anagrams(words: &[String]) -> Vec<Vec<String>> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut slots = std::collections::HashMap::new();
    for word in words {
        let mut key = [0usize; 26];
        for character in word.bytes() {
            key[(character - b'a') as usize] += 1;
        }
        let index = match slots.get(&key) {
            Some(&index) => index,
            None => {
                let index = groups.len();
                slots.insert(key, index);
                groups.push(Vec::new());
                index
            }
        };
        groups[index].push(word.clone());
    }
    groups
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
        let answer = group_anagrams(&texts);
        let mut flat = vec![answer.len() as i64];
        for group in &answer {
            flat.extend(flatten_strings(group));
        }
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
