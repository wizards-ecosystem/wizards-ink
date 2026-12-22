use std::collections::HashMap;
use std::error::Error;
use std::io;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Date {
    month: u8,
    day: u8,
}

fn parse(line: &str) -> Result<(&str, Date), Box<dyn Error>> {
    let (name, birthday) = line.split_once(' ').ok_or("no birthday")?;
    let (month, day) = birthday.split_once('-').ok_or("no day")?;
    Ok((
        name,
        Date {
            month: month.parse()?,
            day: day.parse()?,
        },
    ))
}

fn main() -> Result<(), Box<dyn Error>> {
    let text = io::read_to_string(io::stdin())?;
    let mut people: HashMap<Date, Vec<&str>> = HashMap::new();
    let mut order = Vec::new();
    for line in text.lines() {
        let (name, date) = parse(line)?;
        let names = people.entry(date).or_default();
        if names.is_empty() {
            order.push(date);
        }
        names.push(name);
    }
    for date in order {
        println!("{}-{}: {}", date.month, date.day, people[&date].join(", "));
    }
    Ok(())
}
