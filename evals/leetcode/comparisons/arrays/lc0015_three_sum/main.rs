// WZAUDIT: concrete array solver; normal timing builds exclude allocator instrumentation.

#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn three_sum(numbers: &[i64]) -> Vec<[i64; 3]> {
    let mut xs = numbers.to_vec();
    xs.sort_unstable();
    let mut triples = Vec::new();
    for i in 0..xs.len() {
        if xs[i] > 0 {
            break;
        }
        if i > 0 && xs[i] == xs[i - 1] {
            continue;
        }
        let (mut lo, mut hi) = (i + 1, xs.len() - 1);
        while lo < hi {
            let total = xs[i] + xs[lo] + xs[hi];
            if total < 0 {
                lo += 1;
            } else if total > 0 {
                hi -= 1;
            } else {
                triples.push([xs[i], xs[lo], xs[hi]]);
                lo += 1;
                hi -= 1;
                while lo < hi && xs[lo] == xs[lo - 1] {
                    lo += 1;
                }
                while lo < hi && xs[hi] == xs[hi + 1] {
                    hi -= 1;
                }
            }
        }
    }
    triples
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
        let mut fields = line
            .split_whitespace()
            .map(|x| x.parse::<i64>().expect("integer input"));
        let parameter = fields.next().expect("input parameter");
        let numbers: Vec<i64> = fields.collect();
        assert_eq!(parameter, 0, "unused parameter must be zero");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(three_sum(&numbers));
                let (answer, counts) = allocation_observer::measure(|| three_sum(&numbers));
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
                panic!("observer not built; compile the separate instrumented driver");
            }
        } else {
            three_sum(&numbers)
        };
        let _ = index;
        let flat: Vec<i64> = answer.into_iter().flatten().collect();
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
        if parts.is_empty() {
            println!("R");
        } else {
            println!("R {}", parts.join(" "));
        }
    }
}
