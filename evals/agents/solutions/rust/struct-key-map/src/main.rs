use std::collections::HashMap;
use std::io;

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
struct Position {
    x: i32,
    y: i32,
}

impl Position {
    fn step(self, direction: char) -> Position {
        let Position { x, y } = self;
        match direction {
            'U' => Position { x, y: y + 1 },
            'D' => Position { x, y: y - 1 },
            'L' => Position { x: x - 1, y },
            'R' => Position { x: x + 1, y },
            _ => self,
        }
    }
}

fn main() -> io::Result<()> {
    let mut line = String::new();
    io::stdin().read_line(&mut line)?;
    let mut at = Position::default();
    let mut visits = HashMap::from([(at, 1)]);
    let mut order = vec![at];
    for direction in line.trim().chars() {
        at = at.step(direction);
        let count = visits.entry(at).or_insert(0);
        if *count == 0 {
            order.push(at);
        }
        *count += 1;
    }
    for position in order {
        println!("{},{}: {}", position.x, position.y, visits[&position]);
    }
    Ok(())
}
