#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

struct CacheNode {
    key: i64,
    value: i64,
    previous: Option<usize>,
    next: Option<usize>,
}
struct LruCache {
    capacity: usize,
    nodes: Vec<CacheNode>,
    lookup: std::collections::HashMap<i64, usize>,
    front: Option<usize>,
    back: Option<usize>,
}
impl LruCache {
    fn new(capacity: usize) -> Self {
        Self {
            capacity,
            nodes: Vec::with_capacity(capacity),
            lookup: std::collections::HashMap::with_capacity(capacity),
            front: None,
            back: None,
        }
    }
    fn unlink(&mut self, index: usize) {
        let (previous, next) = (self.nodes[index].previous, self.nodes[index].next);
        if let Some(previous) = previous {
            self.nodes[previous].next = next;
        } else {
            self.front = next;
        }
        if let Some(next) = next {
            self.nodes[next].previous = previous;
        } else {
            self.back = previous;
        }
    }
    fn link_front(&mut self, index: usize) {
        self.nodes[index].previous = None;
        self.nodes[index].next = self.front;
        if let Some(front) = self.front {
            self.nodes[front].previous = Some(index);
        } else {
            self.back = Some(index);
        }
        self.front = Some(index);
    }
    fn get(&mut self, key: i64) -> i64 {
        let Some(&index) = self.lookup.get(&key) else {
            return -1;
        };
        self.unlink(index);
        self.link_front(index);
        self.nodes[index].value
    }
    fn put(&mut self, key: i64, value: i64) {
        let index;
        if let Some(&existing) = self.lookup.get(&key) {
            index = existing;
            self.unlink(index);
            self.nodes[index].value = value;
        } else if self.nodes.len() == self.capacity {
            index = self.back.unwrap();
            self.unlink(index);
            self.lookup.remove(&self.nodes[index].key);
            self.nodes[index].key = key;
            self.nodes[index].value = value;
            self.lookup.insert(key, index);
        } else {
            index = self.nodes.len();
            self.nodes.push(CacheNode {
                key,
                value,
                previous: None,
                next: None,
            });
            self.lookup.insert(key, index);
        }
        self.link_front(index);
    }
}
fn run_cache(commands: &[Vec<i64>], capacity: usize) -> Vec<Option<i64>> {
    let mut cache = LruCache::new(capacity);
    commands
        .iter()
        .map(|command| {
            if command[0] == 0 {
                cache.put(command[1], command[2]);
                None
            } else {
                Some(cache.get(command[1]))
            }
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
        let parameter = *parsed.first().expect("parameter");
        let _ = parameter;
        let numbers = &parsed[1..];
        let count = usize::try_from(*numbers.first().expect("command count"))
            .expect("nonnegative command count");
        let (mut cursor, mut commands) = (1, Vec::new());
        for _ in 0..count {
            let opcode = *numbers.get(cursor).expect("command opcode");
            cursor += 1;
            assert!(opcode == 0 || opcode == 1);
            let width = if opcode == 0 { 2 } else { 1 };
            assert!(width <= numbers.len() - cursor);
            let mut command = vec![opcode];
            command.extend_from_slice(&numbers[cursor..cursor + width]);
            cursor += width;
            commands.push(command);
        }
        assert_eq!(cursor, numbers.len());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(run_cache(&commands, usize::try_from(parameter).unwrap()));
                let (answer, counts) = allocation_observer::measure(|| {
                    run_cache(&commands, usize::try_from(parameter).unwrap())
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
            run_cache(&commands, usize::try_from(parameter).unwrap())
        };
        let _ = index;
        let mut flat = vec![answer.len() as i64];
        for value in &answer {
            match value {
                None => flat.push(0),
                Some(value) => {
                    flat.extend([1, *value]);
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
