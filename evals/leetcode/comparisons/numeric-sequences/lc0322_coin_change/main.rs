fn coin_change(numbers: &[i64], amount: i64) -> Option<i64> {
    if amount < 0 {
        return None;
    }
    let mut fewest = vec![None; amount as usize + 1];
    fewest[0] = Some(0);
    for total in 1..=amount {
        let mut best: Option<i64> = None;
        for &coin in numbers {
            if coin <= total
                && let Some(count) = fewest[(total - coin) as usize]
            {
                let candidate = count + 1;
                best = Some(best.map_or(candidate, |old| old.min(candidate)));
            }
        }
        fewest[total as usize] = best;
    }
    fewest[amount as usize]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    assert!(args.len() == 2, "usage: driver CASES");
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for line in text.lines() {
        let mut fields = line
            .split_whitespace()
            .map(|x| x.parse::<i64>().expect("integer input"));
        let parameter = fields.next().expect("input parameter");
        let numbers: Vec<i64> = fields.collect();
        let answer = coin_change(&numbers, parameter);
        let flat = match answer {
            Some(value) => vec![value],
            None => {
                println!("R none");
                continue;
            }
        };
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
