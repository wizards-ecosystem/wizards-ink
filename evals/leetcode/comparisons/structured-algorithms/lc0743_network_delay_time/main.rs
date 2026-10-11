#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn network_delay_time(edges: &[Vec<i64>], count: usize, source: usize) -> i64 {
    let (mut followers, mut distance) = (vec![Vec::new(); count], vec![i64::MAX; count]);
    for edge in edges {
        followers[edge[0] as usize - 1].push((edge[1] as usize - 1, edge[2]));
    }
    distance[source - 1] = 0;
    let mut queue = std::collections::BinaryHeap::from([std::cmp::Reverse((0, source - 1))]);
    while let Some(std::cmp::Reverse((elapsed, node))) = queue.pop() {
        if elapsed != distance[node] {
            continue;
        }
        for &(following, weight) in &followers[node] {
            let candidate = elapsed + weight;
            if candidate < distance[following] {
                distance[following] = candidate;
                queue.push(std::cmp::Reverse((candidate, following)));
            }
        }
    }
    let answer = *distance.iter().max().unwrap();
    if answer == i64::MAX { -1 } else { answer }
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
        let parameter = *parsed.first().expect("parameter");
        let _ = parameter;
        let numbers = &parsed[1..];
        let count = usize::try_from(*numbers.first().expect("node count")).unwrap();
        let mut cursor = 1;
        let size = usize::try_from(*numbers.get(cursor).expect("edge count")).unwrap();
        cursor += 1;
        assert!(size <= (numbers.len() - cursor) / 3);
        assert_eq!(size * 3, numbers.len() - cursor);
        let edges: Vec<Vec<i64>> = numbers[cursor..]
            .chunks_exact(3)
            .map(<[i64]>::to_vec)
            .collect();
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(network_delay_time(
                    &edges,
                    count,
                    usize::try_from(parameter).unwrap(),
                ));
                let (answer, counts) = allocation_observer::measure(|| {
                    network_delay_time(&edges, count, usize::try_from(parameter).unwrap())
                });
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
            network_delay_time(&edges, count, usize::try_from(parameter).unwrap())
        };
        let _ = index;
        let flat = vec![answer];
        let parts: Vec<String> = flat.iter().map(ToString::to_string).collect();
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
