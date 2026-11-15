fn get_sum(mut a: i32, mut b: i32) -> i32 {
    while b != 0 {
        (a, b) = (a ^ b, (a & b) << 1);
    }
    a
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
        assert!(
            parsed.len() == 3 && parsed[0] == 0,
            "expected a zero parameter and two integers"
        );
        let a = i32::try_from(parsed[1]).expect("input inside i32");
        let b = i32::try_from(parsed[2]).expect("input inside i32");
        let answer = get_sum(a, b);
        println!("R {answer}");
    }
}
