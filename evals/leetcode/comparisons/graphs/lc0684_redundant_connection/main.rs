#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn find_redundant_connection(edges: &[Vec<i64>]) -> Vec<i64> {
    let mut parent: Vec<usize> = (0..=edges.len()).collect();
    let mut rank = vec![0; edges.len() + 1];
    for edge in edges {
        let root_a = find_root(&mut parent, edge[0] as usize);
        let root_b = find_root(&mut parent, edge[1] as usize);
        if root_a == root_b {
            return edge.clone();
        }
        let (high, low) = if rank[root_a] < rank[root_b] {
            (root_b, root_a)
        } else {
            (root_a, root_b)
        };
        parent[low] = high;
        if rank[high] == rank[low] {
            rank[high] += 1;
        }
    }
    Vec::new()
}

fn find_root(parent: &mut [usize], mut node: usize) -> usize {
    while parent[node] != node {
        parent[node] = parent[parent[node]];
        node = parent[node];
    }
    node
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
        assert_eq!(parsed[0], 0, "unused parameter must be zero");
        let edges = read_edges(&parsed[1..], 2);
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(find_redundant_connection(&edges));
                let (answer, counts) =
                    allocation_observer::measure(|| find_redundant_connection(&edges));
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
            find_redundant_connection(&edges)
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
