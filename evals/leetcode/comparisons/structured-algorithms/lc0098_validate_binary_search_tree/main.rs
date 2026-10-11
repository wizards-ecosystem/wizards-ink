#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn within(node: Option<&Tree>, low: i64, high: i64) -> bool {
    match node {
        None => true,
        Some(node) => {
            low < node.value
                && node.value < high
                && within(node.left.as_deref(), low, node.value)
                && within(node.right.as_deref(), node.value, high)
        }
    }
}
fn is_valid_bst(root: &Option<Box<Tree>>) -> bool {
    within(root.as_deref(), -2147483649, 2147483648)
}

struct Tree {
    value: i64,
    left: Option<Box<Tree>>,
    right: Option<Box<Tree>>,
}
fn read_tree(values: &[i64], cursor: &mut usize) -> Option<Box<Tree>> {
    let size = usize::try_from(*values.get(*cursor).expect("tree slot count"))
        .expect("nonnegative slot count");
    *cursor += 1;
    assert!(size <= values.len() - *cursor);
    let (mut slots, mut labels, mut available) = (Vec::new(), Vec::new(), 1);
    for _ in 0..size {
        assert!(available > 0);
        let tag = *values.get(*cursor).expect("tree tag");
        *cursor += 1;
        available -= 1;
        match tag {
            0 => slots.push(None),
            1 => {
                slots.push(Some(labels.len()));
                labels.push(*values.get(*cursor).expect("tree label"));
                *cursor += 1;
                available += 2;
            }
            _ => panic!("unknown tree tag"),
        }
    }
    assert!(size == 0 || slots[0].is_some() && slots[size - 1].is_some());
    let mut nodes: Vec<Option<Box<Tree>>> = (0..labels.len()).map(|_| None).collect();
    for index in (0..labels.len()).rev() {
        let left = slots
            .get(2 * index + 1)
            .copied()
            .flatten()
            .and_then(|child| nodes[child].take());
        let right = slots
            .get(2 * index + 2)
            .copied()
            .flatten()
            .and_then(|child| nodes[child].take());
        nodes[index] = Some(Box::new(Tree {
            value: labels[index],
            left,
            right,
        }));
    }
    nodes.first_mut().and_then(Option::take)
}

fn run_driver() {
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
        let first = read_tree(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(is_valid_bst(&first));
                let (answer, counts) = allocation_observer::measure(|| is_valid_bst(&first));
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
            is_valid_bst(&first)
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

fn main() {
    std::thread::Builder::new()
        .name("recursive-reference".into())
        .stack_size(32 * 1024 * 1024)
        .spawn(run_driver)
        .expect("owned reference thread")
        .join()
        .expect("reference worker");
}
