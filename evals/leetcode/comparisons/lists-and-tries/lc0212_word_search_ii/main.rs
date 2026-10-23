#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

#[derive(Default)]
struct TrieNode {
    children: [Option<Box<TrieNode>>; 26],
    word: Option<usize>,
}

fn find_words(mut board: Vec<Vec<u8>>, words: &[String]) -> Vec<String> {
    let mut root = TrieNode::default();
    for (index, word) in words.iter().enumerate() {
        let mut node = &mut root;
        for c in word.bytes() {
            node = node.children[usize::from(c - b'a')].get_or_insert_with(Default::default);
        }
        node.word = Some(index);
    }
    let mut found = Vec::new();
    for row in 0..board.len() {
        for col in 0..board[row].len() {
            explore(&mut board, row, col, &mut root, words, &mut found);
        }
    }
    found
}

fn explore(
    board: &mut [Vec<u8>],
    row: usize,
    col: usize,
    parent: &mut TrieNode,
    words: &[String],
    found: &mut Vec<String>,
) {
    let letter = board[row][col];
    if letter == b'#' {
        return;
    }
    let slot = usize::from(letter - b'a');
    let Some(node) = parent.children[slot].as_deref_mut() else {
        return;
    };
    if let Some(index) = node.word.take() {
        found.push(words[index].clone());
    }
    board[row][col] = b'#';
    if row > 0 {
        explore(board, row - 1, col, node, words, found);
    }
    if row + 1 < board.len() {
        explore(board, row + 1, col, node, words, found);
    }
    if col > 0 {
        explore(board, row, col - 1, node, words, found);
    }
    if col + 1 < board[row].len() {
        explore(board, row, col + 1, node, words, found);
    }
    board[row][col] = letter;
    if node.word.is_none() && node.children.iter().all(Option::is_none) {
        parent.children[slot] = None;
    }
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
                assert_eq!(value.to_string(), token, "noncanonical integer input");
                value
            })
            .collect();
        let parameter = *parsed.first().expect("parameter");
        let numbers = &parsed[1..];
        assert_eq!(parameter, 0, "unused parameter");
        let rows = usize::try_from(numbers[0]).expect("row count");
        let cols = usize::try_from(numbers[1]).expect("column count");
        assert!(2 + rows * cols < numbers.len(), "board cells");
        let board: Vec<Vec<u8>> = numbers[2..2 + rows * cols]
            .chunks(cols.max(1))
            .take(rows)
            .map(|row| {
                row.iter()
                    .map(|&v| u8::try_from(v).expect("letter"))
                    .collect()
            })
            .collect();
        let mut cursor = 2 + rows * cols;
        let count = usize::try_from(numbers[cursor]).expect("word count");
        cursor += 1;
        let mut words = Vec::with_capacity(count);
        for _ in 0..count {
            let size = usize::try_from(*numbers.get(cursor).expect("word length"))
                .expect("nonnegative word length");
            cursor += 1;
            assert!(size <= numbers.len() - cursor);
            words.push(
                numbers[cursor..cursor + size]
                    .iter()
                    .map(|&v| char::from(u8::try_from(v).expect("letter")))
                    .collect::<String>(),
            );
            cursor += size;
        }
        assert_eq!(cursor, numbers.len(), "trailing values");
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(find_words(board.clone(), &words));
                let (answer, counts) = allocation_observer::measure(|| find_words(board, &words));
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
            find_words(board, &words)
        };
        let _ = index;
        let mut flat = vec![answer.len() as i64];
        for word in &answer {
            flat.push(word.len() as i64);
            flat.extend(word.bytes().map(i64::from));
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
