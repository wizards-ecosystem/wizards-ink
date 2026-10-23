#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

use std::cmp::Reverse;
use std::collections::BinaryHeap;

fn min_interval(mut intervals: Vec<Vec<i64>>, queries: Vec<i64>) -> Vec<i64> {
    intervals.sort_unstable();
    let mut order: Vec<usize> = (0..queries.len()).collect();
    order.sort_unstable_by_key(|&i| queries[i]);
    let mut answer = vec![-1; queries.len()];
    let mut open = BinaryHeap::new();
    let mut taken = 0;
    for i in order {
        let point = queries[i];
        while taken < intervals.len() && intervals[taken][0] <= point {
            let (left, right) = (intervals[taken][0], intervals[taken][1]);
            open.push(Reverse((right - left + 1, right)));
            taken += 1;
        }
        while let Some(&Reverse((_, right))) = open.peek() {
            if right >= point {
                break;
            }
            open.pop();
        }
        if let Some(&Reverse((size, _))) = open.peek() {
            answer[i] = size;
        }
    }
    answer
}

fn read_pairs<'a>(values: &'a [i64], cursor: &mut usize) -> &'a [i64] {
    let count =
        usize::try_from(*values.get(*cursor).expect("pair count")).expect("nonnegative pair count");
    *cursor += 1;
    assert!(count <= (values.len() - *cursor) / 2);
    let start = *cursor;
    *cursor += 2 * count;
    &values[start..*cursor]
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

fn build(flat: &[i64]) -> Vec<Vec<i64>> {
    flat.chunks_exact(2).map(<[i64]>::to_vec).collect()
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
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let flat = read_pairs(numbers, &mut cursor);
        let queries = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let (intervals, points) = (build(flat), queries.to_vec());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(min_interval(build(flat), queries.to_vec()));
                let (answer, counts) =
                    allocation_observer::measure(|| min_interval(intervals, points));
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
                drop((intervals, points));
                panic!("observer not built; compile separate instrumented driver");
            }
        } else {
            min_interval(intervals, points)
        };
        let _ = index;
        let parts: Vec<String> = answer.iter().map(ToString::to_string).collect();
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
