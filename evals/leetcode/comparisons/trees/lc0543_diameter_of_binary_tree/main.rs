#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

struct TreeNode {
    _val: i64,
    left: Option<Box<TreeNode>>,
    right: Option<Box<TreeNode>>,
}

fn diameter_of_binary_tree(root: &Option<Box<TreeNode>>) -> i64 {
    let mut best = 0;
    height(root, &mut best);
    best
}

fn height(node: &Option<Box<TreeNode>>, best: &mut i64) -> i64 {
    let Some(node) = node else {
        return 0;
    };
    let (left, right) = (height(&node.left, best), height(&node.right, best));
    *best = (*best).max(left + right);
    1 + left.max(right)
}

fn read_tree(values: &[i64], cursor: &mut usize) -> Option<Box<TreeNode>> {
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
    let mut nodes: Vec<Option<Box<TreeNode>>> = (0..labels.len()).map(|_| None).collect();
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
        nodes[index] = Some(Box::new(TreeNode {
            _val: labels[index],
            left,
            right,
        }));
    }
    nodes.first_mut().and_then(Option::take)
}

fn run() {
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
        let root = read_tree(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(diameter_of_binary_tree(&root));
                let (answer, counts) =
                    allocation_observer::measure(|| diameter_of_binary_tree(&root));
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
            diameter_of_binary_tree(&root)
        };
        let _ = index;
        println!("R {answer}");
    }
}

fn main() {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(run)
        .expect("spawn driver thread")
        .join()
        .expect("driver thread");
}
