fn min_cost_connect_points(points: &[Vec<i64>]) -> i64 {
    let n = points.len();
    let mut joined = vec![false; n];
    let mut distance: Vec<i64> = points
        .iter()
        .map(|point| manhattan(&points[0], point))
        .collect();
    joined[0] = true;
    let mut total = 0;
    for _ in 1..n {
        let next = (0..n)
            .filter(|&i| !joined[i])
            .min_by_key(|&i| distance[i])
            .expect("an unjoined point");
        joined[next] = true;
        total += distance[next];
        for i in 0..n {
            if !joined[i] {
                distance[i] = distance[i].min(manhattan(&points[next], &points[i]));
            }
        }
    }
    total
}

fn manhattan(a: &[i64], b: &[i64]) -> i64 {
    (a[0] - b[0]).abs() + (a[1] - b[1]).abs()
}

fn read_tuples(numbers: &[i64], width: usize) -> Vec<Vec<i64>> {
    let count = usize::try_from(*numbers.first().expect("tuple count")).expect("tuple count");
    assert!(
        count <= numbers.len() && count * width == numbers.len() - 1,
        "invalid tuple framing"
    );
    numbers[1..]
        .chunks_exact(width)
        .map(<[i64]>::to_vec)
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
        let points = read_tuples(&parsed[1..], 2);
        let answer = min_cost_connect_points(&points);
        println!("R {answer}");
    }
}
