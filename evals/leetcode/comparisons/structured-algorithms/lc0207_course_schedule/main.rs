#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn can_finish(edges: &[Vec<i64>], count: usize) -> bool {
    let (mut followers, mut incoming) = (vec![Vec::new(); count], vec![0; count]);
    for edge in edges {
        followers[edge[1] as usize].push(edge[0] as usize);
        incoming[edge[0] as usize] += 1;
    }
    let mut queue: std::collections::VecDeque<usize> = incoming
        .iter()
        .enumerate()
        .filter_map(|(index, &degree)| (degree == 0).then_some(index))
        .collect();
    let mut completed = 0;
    while let Some(course) = queue.pop_front() {
        completed += 1;
        for &following in &followers[course] {
            incoming[following] -= 1;
            if incoming[following] == 0 {
                queue.push_back(following);
            }
        }
    }
    completed == count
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
        let mut cursor = 0;
        let size = usize::try_from(*numbers.get(cursor).expect("edge count")).unwrap();
        cursor += 1;
        assert!(size <= (numbers.len() - cursor) / 2);
        assert_eq!(size * 2, numbers.len() - cursor);
        let edges: Vec<Vec<i64>> = numbers[cursor..]
            .chunks_exact(2)
            .map(<[i64]>::to_vec)
            .collect();
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(can_finish(&edges, usize::try_from(parameter).unwrap()));
                let (answer, counts) = allocation_observer::measure(|| {
                    can_finish(&edges, usize::try_from(parameter).unwrap())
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
            can_finish(&edges, usize::try_from(parameter).unwrap())
        };
        let _ = index;
        let flat = vec![i64::from(answer)];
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
