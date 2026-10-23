#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

struct ListNode {
    val: i64,
    next: Option<Box<ListNode>>,
}

fn add_two_numbers(
    l1: &Option<Box<ListNode>>,
    l2: &Option<Box<ListNode>>,
) -> Option<Box<ListNode>> {
    let (mut left, mut right) = (l1.as_deref(), l2.as_deref());
    let mut digits = Vec::new();
    let mut carry = 0;
    while left.is_some() || right.is_some() || carry != 0 {
        let mut total = carry;
        if let Some(node) = left {
            total += node.val;
            left = node.next.as_deref();
        }
        if let Some(node) = right {
            total += node.val;
            right = node.next.as_deref();
        }
        digits.push(total % 10);
        carry = total / 10;
    }
    digits
        .into_iter()
        .rev()
        .fold(None, |next, val| Some(Box::new(ListNode { val, next })))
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

fn build(values: &[i64]) -> Option<Box<ListNode>> {
    values
        .iter()
        .rev()
        .fold(None, |next, &val| Some(Box::new(ListNode { val, next })))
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
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let first = read_vector(numbers, &mut cursor);
        let second = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let (l1, l2) = (build(first), build(second));
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(add_two_numbers(&l1, &l2));
                let (answer, counts) = allocation_observer::measure(|| add_two_numbers(&l1, &l2));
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
            add_two_numbers(&l1, &l2)
        };
        let _ = index;
        let mut parts = Vec::new();
        let mut node = answer.as_deref();
        while let Some(current) = node {
            parts.push(current.val.to_string());
            node = current.next.as_deref();
        }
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
