fn is_match(s: &str, p: &str) -> bool {
    let (s, p) = (s.as_bytes(), p.as_bytes());
    let mut matches = vec![vec![false; p.len() + 1]; s.len() + 1];
    matches[s.len()][p.len()] = true;
    for i in (0..=s.len()).rev() {
        for j in (0..p.len()).rev() {
            let first = i < s.len() && (p[j] == s[i] || p[j] == b'.');
            matches[i][j] = if j + 1 < p.len() && p[j + 1] == b'*' {
                matches[i][j + 2] || first && matches[i + 1][j]
            } else {
                first && matches[i + 1][j + 1]
            };
        }
    }
    matches[0][0]
}

fn read_string(values: &[i64], cursor: &mut usize) -> String {
    let size = usize::try_from(*values.get(*cursor).expect("string count"))
        .expect("nonnegative string count");
    *cursor += 1;
    assert!(size <= values.len() - *cursor);
    let start = *cursor;
    *cursor += size;
    values[start..*cursor]
        .iter()
        .map(|&value| {
            u32::try_from(value)
                .ok()
                .and_then(char::from_u32)
                .expect("invalid scalar")
        })
        .collect()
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
        let s = read_string(numbers, &mut cursor);
        let p = read_string(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = is_match(&s, &p);
        println!("R {}", u8::from(answer));
    }
}
