fn check_valid_string(s: &str) -> bool {
    let (mut low, mut high) = (0i32, 0i32);
    for c in s.bytes() {
        low = if c == b'(' { low + 1 } else { (low - 1).max(0) };
        high += if c == b')' { -1 } else { 1 };
        if high < 0 {
            return false;
        }
    }
    low == 0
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
        let codes = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let s: String = codes
            .iter()
            .map(|&code| char::from_u32(u32::try_from(code).expect("code point")).expect("scalar"))
            .collect();
        let answer = check_valid_string(&s);
        println!("R {}", i64::from(answer));
    }
}
