struct MinStack {
    entries: Vec<(i64, i64)>,
}

impl MinStack {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    fn push(&mut self, val: i64) {
        let floor = self
            .entries
            .last()
            .map_or(val, |&(_, floor)| floor.min(val));
        self.entries.push((val, floor));
    }

    fn pop(&mut self) {
        self.entries.pop();
    }

    fn top(&self) -> i64 {
        self.entries.last().expect("nonempty stack").0
    }

    fn get_min(&self) -> i64 {
        self.entries.last().expect("nonempty stack").1
    }
}

fn run_stack(commands: &[Vec<i64>]) -> Vec<Option<i64>> {
    let mut stack = MinStack::new();
    commands
        .iter()
        .map(|command| match command[0] {
            0 => {
                stack.push(command[1]);
                None
            }
            1 => {
                stack.pop();
                None
            }
            2 => Some(stack.top()),
            _ => Some(stack.get_min()),
        })
        .collect()
}

fn main() {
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
        let count = usize::try_from(*numbers.first().expect("command count"))
            .expect("nonnegative command count");
        let (mut cursor, mut commands) = (1, Vec::new());
        for _ in 0..count {
            let opcode = *numbers.get(cursor).expect("command opcode");
            cursor += 1;
            assert!((0..=3).contains(&opcode));
            let width = usize::from(opcode == 0);
            assert!(width <= numbers.len() - cursor);
            let mut command = vec![opcode];
            command.extend_from_slice(&numbers[cursor..cursor + width]);
            cursor += width;
            commands.push(command);
        }
        assert_eq!(cursor, numbers.len());
        let answer = run_stack(&commands);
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
