#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

struct TreeNode {
    val: i64,
    left: Option<Box<TreeNode>>,
    right: Option<Box<TreeNode>>,
}

fn build_tree(preorder: &[i64], inorder: &[i64]) -> Option<Box<TreeNode>> {
    let position: std::collections::HashMap<i64, usize> = inorder
        .iter()
        .enumerate()
        .map(|(index, &value)| (value, index))
        .collect();
    let mut next = 0;
    build_range(preorder, &position, &mut next, 0, inorder.len())
}

fn build_range(
    preorder: &[i64],
    position: &std::collections::HashMap<i64, usize>,
    next: &mut usize,
    low: usize,
    high: usize,
) -> Option<Box<TreeNode>> {
    if low == high {
        return None;
    }
    let val = preorder[*next];
    *next += 1;
    let middle = position[&val];
    let left = build_range(preorder, position, next, low, middle);
    let right = build_range(preorder, position, next, middle + 1, high);
    Some(Box::new(TreeNode { val, left, right }))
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

fn write_tree(root: &Option<Box<TreeNode>>) -> Vec<i64> {
    let mut queue = std::collections::VecDeque::from([root.as_deref()]);
    let (mut slots, mut seen, mut kept, mut fields) = (Vec::new(), 0, 0, 0);
    while let Some(slot) = queue.pop_front() {
        seen += 1;
        match slot {
            None => slots.push(0),
            Some(node) => {
                slots.extend([1, node.val]);
                queue.push_back(node.left.as_deref());
                queue.push_back(node.right.as_deref());
                kept = seen;
                fields = slots.len();
            }
        }
    }
    slots.truncate(fields);
    slots.insert(0, kept);
    slots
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
        let preorder = read_vector(numbers, &mut cursor);
        let inorder = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(build_tree(preorder, inorder));
                let (answer, counts) =
                    allocation_observer::measure(|| build_tree(preorder, inorder));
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
            build_tree(preorder, inorder)
        };
        let _ = index;
        let parts: Vec<String> = write_tree(&answer)
            .iter()
            .map(ToString::to_string)
            .collect();
        println!("R {}", parts.join(" "));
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
