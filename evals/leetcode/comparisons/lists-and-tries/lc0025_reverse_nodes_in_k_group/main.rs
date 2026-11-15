struct ListNode {
    val: i64,
    next: Option<Box<ListNode>>,
}

fn reverse_k_group(head: Option<Box<ListNode>>, k: usize) -> Option<Box<ListNode>> {
    let mut dummy = Box::new(ListNode { val: 0, next: head });
    let mut tail = &mut dummy;
    loop {
        let mut probe = tail.next.as_deref();
        for _ in 0..k {
            match probe {
                Some(node) => probe = node.next.as_deref(),
                None => return dummy.next,
            }
        }
        let mut rest = tail.next.take();
        let mut reversed = None;
        for _ in 0..k {
            let mut node = rest.expect("node of a complete group");
            rest = node.next.take();
            node.next = reversed;
            reversed = Some(node);
        }
        tail.next = reversed;
        for _ in 0..k {
            tail = tail.next.as_mut().expect("reversed group node");
        }
        tail.next = rest;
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
        let k = usize::try_from(parsed[0]).expect("nonnegative k");
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let values = read_vector(numbers, &mut cursor);
        assert_eq!(cursor, numbers.len());
        let head = build(values);
        let answer = reverse_k_group(head, k);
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

fn main() {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(run)
        .expect("spawn driver thread")
        .join()
        .expect("driver thread");
}
