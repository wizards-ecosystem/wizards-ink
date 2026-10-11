#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

struct MedianFinder {
    low: std::collections::BinaryHeap<i64>,
    high: std::collections::BinaryHeap<std::cmp::Reverse<i64>>,
}
impl MedianFinder {
    fn new() -> Self {
        Self {
            low: std::collections::BinaryHeap::new(),
            high: std::collections::BinaryHeap::new(),
        }
    }
    fn add_num(&mut self, value: i64) {
        self.low.push(value);
        self.high.push(std::cmp::Reverse(self.low.pop().unwrap()));
        if self.high.len() > self.low.len() {
            self.low.push(self.high.pop().unwrap().0);
        }
    }
    fn find_median(&self) -> f64 {
        if self.low.len() > self.high.len() {
            *self.low.peek().unwrap() as f64
        } else {
            (*self.low.peek().unwrap() + self.high.peek().unwrap().0) as f64 / 2.0
        }
    }
}
fn run_stream(commands: &[Vec<i64>]) -> Vec<Option<f64>> {
    let mut finder = MedianFinder::new();
    commands
        .iter()
        .map(|command| {
            if command[0] == 0 {
                finder.add_num(command[1]);
                None
            } else {
                Some(finder.find_median())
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
            let width = if opcode == 0 { 1 } else { 0 };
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
                std::hint::black_box(run_stream(&commands));
                let (answer, counts) = allocation_observer::measure(|| run_stream(&commands));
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
            run_stream(&commands)
        };
        let _ = index;
        let mut flat = vec![answer.len() as i64];
        for value in &answer {
            match value {
                None => flat.push(0),
                Some(value) => {
                    let doubled = 2.0 * value;
                    assert!(
                        doubled.is_finite() && doubled.fract() == 0.0,
                        "inexact median Float"
                    );
                    flat.extend([1, doubled as i64]);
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
