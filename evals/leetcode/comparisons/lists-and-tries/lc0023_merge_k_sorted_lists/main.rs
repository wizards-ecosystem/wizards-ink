use std::cmp::Reverse;
use std::collections::BinaryHeap;

struct ListNode {
    val: i64,
    next: Option<Box<ListNode>>,
}

fn merge_k_lists(mut lists: Vec<Option<Box<ListNode>>>) -> Option<Box<ListNode>> {
    let mut pending: BinaryHeap<Reverse<(i64, usize)>> = lists
        .iter()
        .enumerate()
        .filter_map(|(i, list)| list.as_ref().map(|node| Reverse((node.val, i))))
        .collect();
    let mut head = None;
    let mut tail = &mut head;
    while let Some(Reverse((_, i))) = pending.pop() {
        let mut node = lists[i].take().expect("queued list is nonempty");
        lists[i] = node.next.take();
        if let Some(next) = &lists[i] {
            pending.push(Reverse((next.val, i)));
        }
        tail = &mut tail.insert(node).next;
    }
    head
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

fn build_all(rows: &[&[i64]]) -> Vec<Option<Box<ListNode>>> {
    rows.iter().map(|row| build(row)).collect()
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
        let count =
            usize::try_from(*numbers.first().expect("list count")).expect("nonnegative list count");
        let mut cursor = 1;
        let rows: Vec<&[i64]> = (0..count)
            .map(|_| read_vector(numbers, &mut cursor))
            .collect();
        assert_eq!(cursor, numbers.len());
        let lists = build_all(&rows);
        let answer = merge_k_lists(lists);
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
