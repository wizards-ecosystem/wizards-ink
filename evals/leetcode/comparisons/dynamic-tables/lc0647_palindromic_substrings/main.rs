fn count_substrings(s: &str) -> i64 {
    let letters = s.as_bytes();
    let n = letters.len();
    let mut count = 0;
    for centre in 0..2 * n - 1 {
        let (mut left, mut right) = (centre / 2, centre / 2 + centre % 2);
        while right < n && letters[left] == letters[right] {
            count += 1;
            if left == 0 {
                break;
            }
            left -= 1;
            right += 1;
        }
    }
    count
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
        assert_eq!(cursor, numbers.len());
        let answer = count_substrings(&s);
        println!("R {answer}");
    }
}
