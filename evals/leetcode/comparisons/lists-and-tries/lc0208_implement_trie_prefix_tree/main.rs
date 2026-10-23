#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

#[derive(Default)]
struct Trie {
    children: [Option<Box<Trie>>; 26],
    terminal: bool,
}

impl Trie {
    fn new() -> Self {
        Self::default()
    }

    fn insert(&mut self, word: &str) {
        let mut node = self;
        for c in word.bytes() {
            node = node.children[usize::from(c - b'a')].get_or_insert_with(Default::default);
        }
        node.terminal = true;
    }

    fn find(&self, prefix: &str) -> Option<&Trie> {
        let mut node = self;
        for c in prefix.bytes() {
            node = node.children[usize::from(c - b'a')].as_deref()?;
        }
        Some(node)
    }

    fn search(&self, word: &str) -> bool {
        self.find(word).is_some_and(|node| node.terminal)
    }

    fn starts_with(&self, prefix: &str) -> bool {
        self.find(prefix).is_some()
    }
}

fn run_trie(commands: &[(i64, String)]) -> Vec<Option<bool>> {
    let mut trie = Trie::new();
    commands
        .iter()
        .map(|(opcode, word)| match opcode {
            0 => {
                trie.insert(word);
                None
            }
            1 => Some(trie.search(word)),
            _ => Some(trie.starts_with(word)),
        })
        .collect()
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
        let count = usize::try_from(*numbers.first().expect("command count"))
            .expect("nonnegative command count");
        let (mut cursor, mut commands) = (1, Vec::new());
        for _ in 0..count {
            let opcode = *numbers.get(cursor).expect("command opcode");
            let size = usize::try_from(*numbers.get(cursor + 1).expect("word count"))
                .expect("nonnegative word count");
            cursor += 2;
            assert!((0..=2).contains(&opcode));
            assert!(size <= numbers.len() - cursor);
            let word: String = numbers[cursor..cursor + size]
                .iter()
                .map(|&code| {
                    char::from_u32(u32::try_from(code).expect("code point")).expect("character")
                })
                .collect();
            cursor += size;
            commands.push((opcode, word));
        }
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(run_trie(&commands));
                let (answer, counts) = allocation_observer::measure(|| run_trie(&commands));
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
            run_trie(&commands)
        };
        let _ = index;
        let mut flat = vec![answer.len() as i64];
        for value in &answer {
            match value {
                None => flat.push(0),
                Some(value) => {
                    flat.extend([1, i64::from(*value)]);
                }
            }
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

fn main() {
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(run)
        .expect("spawn driver thread")
        .join()
        .expect("driver thread");
}
