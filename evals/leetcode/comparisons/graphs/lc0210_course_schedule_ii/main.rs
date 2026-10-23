#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn find_order(num_courses: usize, prerequisites: &[Vec<i64>]) -> Vec<usize> {
    let mut followers = vec![Vec::new(); num_courses];
    let mut incoming = vec![0; num_courses];
    for pair in prerequisites {
        followers[pair[1] as usize].push(pair[0] as usize);
        incoming[pair[0] as usize] += 1;
    }
    let mut order: Vec<usize> = (0..num_courses)
        .filter(|&course| incoming[course] == 0)
        .collect();
    let mut head = 0;
    while head < order.len() {
        let course = order[head];
        head += 1;
        for &later in &followers[course] {
            incoming[later] -= 1;
            if incoming[later] == 0 {
                order.push(later);
            }
        }
    }
    if order.len() == num_courses {
        order
    } else {
        Vec::new()
    }
}

fn read_edges(numbers: &[i64], width: usize) -> Vec<Vec<i64>> {
    let count = usize::try_from(*numbers.first().expect("edge count")).expect("edge count");
    assert!(
        count <= numbers.len() && count * width == numbers.len() - 1,
        "invalid edge framing"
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
        let course_count = usize::try_from(parsed[0]).expect("course count");
        let edges = read_edges(&parsed[1..], 2);
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(find_order(course_count, &edges));
                let (answer, counts) =
                    allocation_observer::measure(|| find_order(course_count, &edges));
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
            find_order(course_count, &edges)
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
