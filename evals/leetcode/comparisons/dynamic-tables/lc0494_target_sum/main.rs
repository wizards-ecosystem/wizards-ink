fn find_target_sum_ways(nums: &[i64], target: i64) -> i64 {
    let total: i64 = nums.iter().sum();
    if target.abs() > total {
        return 0;
    }
    let mut ways = vec![0i64; 2 * total as usize + 1];
    ways[total as usize] = 1;
    for &num in nums {
        let mut next = vec![0i64; ways.len()];
        for (at, &count) in ways.iter().enumerate() {
            if count != 0 {
                next[at + num as usize] += count;
                next[at - num as usize] += count;
            }
        }
        ways = next;
    }
    ways[(total + target) as usize]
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
        let (target, numbers) = (parsed[0], &parsed[1..]);
        let mut cursor = 0;
        let nums = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = find_target_sum_ways(nums, target);
        println!("R {answer}");
    }
}
