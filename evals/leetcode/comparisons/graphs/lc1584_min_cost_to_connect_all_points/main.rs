#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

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
    assert!(
        args.len() == 2 || args.len() == 3 && args[2] == "--observe",
        "usage: driver CASES [--observe]"
    );
    let observe = args.len() == 3;
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for (index, line) in text.lines().enumerate() {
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
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(min_cost_connect_points(&points));
                let (answer, counts) =
                    allocation_observer::measure(|| min_cost_connect_points(&points));
                eprintln!(
                    "{{\"case\":{},\"allocations\":{},\"deallocations\":{},\"reallocations\":{},\"requested_bytes\":{},\"freed_bytes\":{},\"boundary\":\"solver after input construction; one unmeasured warmup; allocator events, not live bytes\"}}",
                    index,
                    counts.allocations,
                    counts.deallocations,
                    counts.reallocations,
                    counts.requested_bytes,
                    counts.freed_bytes
                );
                answer
            }
            #[cfg(not(allocation_observer))]
            {
                panic!("observer not built; compile separate instrumented driver");
            }
        } else {
            min_cost_connect_points(&points)
        };
        let _ = index;
        println!("R {answer}");
    }
}
