#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

struct TreeNode {
    val: i64,
    left: Option<Box<TreeNode>>,
    right: Option<Box<TreeNode>>,
}

struct Codec;

impl Codec {
    fn new() -> Self {
        Codec
    }

    fn serialize(&self, root: &Option<Box<TreeNode>>) -> String {
        let mut tokens = Vec::new();
        write_preorder(root, &mut tokens);
        tokens.join(",")
    }

    fn deserialize(&self, data: String) -> Option<Box<TreeNode>> {
        let mut tokens = data.split(',');
        read_preorder(&mut tokens)
    }
}

fn write_preorder(node: &Option<Box<TreeNode>>, tokens: &mut Vec<String>) {
    match node {
        None => tokens.push("#".to_string()),
        Some(node) => {
            tokens.push(node.val.to_string());
            write_preorder(&node.left, tokens);
            write_preorder(&node.right, tokens);
        }
    }
}

fn read_preorder<'a>(tokens: &mut impl Iterator<Item = &'a str>) -> Option<Box<TreeNode>> {
    let token = tokens
        .next()
        .expect("a token per node and per absent child");
    if token == "#" {
        return None;
    }
    let val = token.parse().expect("integer token");
    let left = read_preorder(tokens);
    let right = read_preorder(tokens);
    Some(Box::new(TreeNode { val, left, right }))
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
            val: labels[index],
            left,
            right,
        }));
    }
    nodes.first_mut().and_then(Option::take)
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
        let root = read_tree(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(Codec::new().deserialize(Codec::new().serialize(&root)));
                let (answer, counts) = allocation_observer::measure(|| {
                    Codec::new().deserialize(Codec::new().serialize(&root))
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
            Codec::new().deserialize(Codec::new().serialize(&root))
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
