struct ListNode {
    val: i64,
    next: Option<Box<ListNode>>,
}

fn reorder_list(head: &mut Option<Box<ListNode>>) {
    let mut length: usize = 0;
    let mut probe = head.as_deref();
    while let Some(node) = probe {
        length += 1;
        probe = node.next.as_deref();
    }
    let mut cursor = head.as_mut().expect("nonempty list");
    for _ in 1..length.div_ceil(2) {
        cursor = cursor.next.as_mut().expect("first-half node");
    }
    let mut second = None;
    let mut rest = cursor.next.take();
    while let Some(mut node) = rest {
        rest = node.next.take();
        node.next = second;
        second = Some(node);
    }
    let mut first = head.as_mut();
    while let Some(node) = first {
        if let Some(mut back) = second {
            second = back.next.take();
            back.next = node.next.take();
            node.next = Some(back);
            first = node.next.as_mut().expect("inserted node").next.as_mut();
        } else {
            break;
        }
    }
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

fn run() {
    let args: Vec<String> = std::env::args().collect();
    assert!(args.len() == 2, "usage: driver CASES");
    let text = std::fs::read_to_string(&args[1]).expect("read cases");
    for line in text.lines() {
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
        let values = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let mut head = build(values);
        reorder_list(&mut head);
        let mut parts = Vec::new();
        let mut node = head.as_deref();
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

fn main() {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(run)
        .expect("spawn driver thread")
        .join()
        .expect("driver thread");
}
