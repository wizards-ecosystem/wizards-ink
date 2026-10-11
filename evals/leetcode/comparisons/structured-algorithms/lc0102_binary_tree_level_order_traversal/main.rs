#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn level_order(root: &Option<Box<Tree>>) -> Vec<Vec<i64>> {
    let mut answers = Vec::new();
    let Some(root) = root.as_deref() else {
        return answers;
    };
    let mut queue = std::collections::VecDeque::from([root]);
    while !queue.is_empty() {
        let mut row = Vec::new();
        for _ in 0..queue.len() {
            let node = queue.pop_front().unwrap();
            row.push(node.value);
            if let Some(left) = node.left.as_deref() {
                queue.push_back(left);
            }
            if let Some(right) = node.right.as_deref() {
                queue.push_back(right);
            }
        }
        answers.push(row);
    }
    answers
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
        let first = read_tree(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(level_order(&first));
                let (answer, counts) = allocation_observer::measure(|| level_order(&first));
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
            level_order(&first)
        };
        let _ = index;
        let mut flat = vec![answer.len() as i64];
        for row in &answer {
            flat.push(row.len() as i64);
            flat.extend(row.iter().copied());
        }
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
