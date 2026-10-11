#[cfg(allocation_observer)]
#[path = "../../../harness/rust_allocation.rs"]
mod allocation_observer;

fn place(
    size: usize,
    columns: &mut [bool],
    rising: &mut [bool],
    falling: &mut [bool],
    path: &mut Vec<usize>,
    answers: &mut Vec<Vec<String>>,
) {
    let row = path.len();
    if row == size {
        answers.push(
            path.iter()
                .map(|&col| format!("{}Q{}", ".".repeat(col), ".".repeat(size - col - 1)))
                .collect(),
        );
        return;
    }
    for col in 0..size {
        let (up, down) = (row + col, row + size - col);
        if columns[col] || rising[up] || falling[down] {
            continue;
        }
        columns[col] = true;
        rising[up] = true;
        falling[down] = true;
        path.push(col);
        place(size, columns, rising, falling, path, answers);
        path.pop();
        columns[col] = false;
        rising[up] = false;
        falling[down] = false;
    }
}
fn solve_n_queens(size: usize) -> Vec<Vec<String>> {
    let (mut columns, mut rising, mut falling) = (
        vec![false; size],
        vec![false; 2 * size],
        vec![false; 2 * size],
    );
    let (mut path, mut answers) = (Vec::new(), Vec::new());
    place(
        size,
        &mut columns,
        &mut rising,
        &mut falling,
        &mut path,
        &mut answers,
    );
    answers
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
        assert!(numbers.is_empty());
        let answer = if observe {
            #[cfg(allocation_observer)]
            {
                std::hint::black_box(solve_n_queens(usize::try_from(parameter).unwrap()));
                let (answer, counts) = allocation_observer::measure(|| {
                    solve_n_queens(usize::try_from(parameter).unwrap())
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
            solve_n_queens(usize::try_from(parameter).unwrap())
        };
        let _ = index;
        let mut flat = vec![answer.len() as i64];
        for board in &answer {
            flat.push(board.len() as i64);
            for row in board {
                flat.push(row.chars().count() as i64);
                flat.extend(row.chars().map(|c| c as i64));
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
