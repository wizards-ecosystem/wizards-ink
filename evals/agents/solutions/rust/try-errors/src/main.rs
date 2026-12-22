use std::fmt;
use std::io;
use std::process::ExitCode;

struct BadDuration {
    line: usize,
    text: String,
}

impl fmt::Display for BadDuration {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "line {}: bad duration: {}", self.line, self.text)
    }
}

fn seconds(text: &str) -> Option<u32> {
    let (minutes, seconds) = text.split_once(':')?;
    let minutes: u32 = minutes.parse().ok()?;
    let seconds: u32 = seconds.parse().ok().filter(|_| seconds.len() == 2)?;
    (seconds < 60).then_some(minutes * 60 + seconds)
}

fn parse_line(line: usize, text: &str) -> Result<u32, BadDuration> {
    seconds(text).ok_or_else(|| BadDuration {
        line,
        text: text.to_string(),
    })
}

fn total(input: &str) -> Result<u32, BadDuration> {
    input
        .lines()
        .enumerate()
        .map(|(index, text)| parse_line(index + 1, text))
        .sum()
}

fn main() -> io::Result<ExitCode> {
    match total(&io::read_to_string(io::stdin())?) {
        Ok(sum) => {
            println!("total: {sum} seconds");
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => {
            println!("{error}");
            Ok(ExitCode::FAILURE)
        }
    }
}
