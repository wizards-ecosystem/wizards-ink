use std::fmt;
use std::io;
use std::process::ExitCode;

struct NotANumber {
    line: usize,
    text: String,
}

impl fmt::Display for NotANumber {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "line {}: not a number: {}", self.line, self.text)
    }
}

fn parse_line(line: usize, text: &str) -> Result<i64, NotANumber> {
    text.trim().parse().map_err(|_| NotANumber {
        line,
        text: text.to_string(),
    })
}

fn sum_lines(input: &str) -> Result<i64, NotANumber> {
    input
        .lines()
        .enumerate()
        .map(|(index, text)| parse_line(index + 1, text))
        .sum()
}

fn main() -> io::Result<ExitCode> {
    match sum_lines(&io::read_to_string(io::stdin())?) {
        Ok(total) => {
            println!("sum: {total}");
            Ok(ExitCode::SUCCESS)
        }
        Err(error) => {
            println!("{error}");
            Ok(ExitCode::FAILURE)
        }
    }
}
