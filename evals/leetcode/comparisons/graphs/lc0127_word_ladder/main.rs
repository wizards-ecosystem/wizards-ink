#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

use std::collections::{HashMap, HashSet};

fn ladder_length(begin_word: &str, end_word: &str, word_list: &[String]) -> i64 {
    if !word_list.iter().any(|word| word == end_word) {
        return 0;
    }
    let pattern = |word: &str, i: usize| format!("{}*{}", &word[..i], &word[i + 1..]);
    let mut buckets: HashMap<String, Vec<&str>> = HashMap::new();
    for word in word_list {
        for i in 0..word.len() {
            buckets.entry(pattern(word, i)).or_default().push(word);
        }
    }
    let mut seen = HashSet::from([begin_word]);
    let (mut frontier, mut length) = (vec![begin_word], 1);
    while !frontier.is_empty() {
        length += 1;
        let mut next = Vec::new();
        for word in frontier {
            for i in 0..word.len() {
                for neighbour in buckets.remove(&pattern(word, i)).unwrap_or_default() {
                    if neighbour == end_word {
                        return length;
                    }
                    if seen.insert(neighbour) {
                        next.push(neighbour);
                    }
                }
            }
        }
        frontier = next;
    }
    0
}

fn read_strings(numbers: &[i64], cursor: &mut usize, count: usize) -> Vec<String> {
    (0..count)
        .map(|_| {
            let length =
                usize::try_from(*numbers.get(*cursor).expect("string length")).expect("length");
            *cursor += 1;
            assert!(length <= numbers.len() - *cursor, "string length");
            let text = numbers[*cursor..*cursor + length]
                .iter()
                .map(|&point| char::from_u32(point as u32).expect("code point"))
                .collect();
            *cursor += length;
            text
        })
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
        let numbers = &parsed[1..];
        let mut cursor = 0;
        let ends = read_strings(numbers, &mut cursor, 2);
        let count = usize::try_from(*numbers.get(cursor).expect("word count")).expect("word count");
        cursor += 1;
        let word_list = read_strings(numbers, &mut cursor, count);
        assert_eq!(cursor, numbers.len(), "trailing payload");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(ladder_length(&ends[0], &ends[1], &word_list));
                let (answer, counts) =
                    allocation_observer::measure(|| ladder_length(&ends[0], &ends[1], &word_list));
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
            ladder_length(&ends[0], &ends[1], &word_list)
        };
        let _ = index;
        println!("R {answer}");
    }
}
