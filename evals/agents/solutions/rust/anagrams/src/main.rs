use std::cmp::Reverse;
use std::collections::HashMap;
use std::io;

fn letters(word: &str) -> Vec<char> {
    let mut letters: Vec<char> = word.to_lowercase().chars().collect();
    letters.sort_unstable();
    letters
}

fn main() -> io::Result<()> {
    let text = io::read_to_string(io::stdin())?;
    let mut groups: HashMap<Vec<char>, Vec<&str>> = HashMap::new();
    for word in text.lines() {
        groups.entry(letters(word)).or_default().push(word);
    }
    let mut found: Vec<_> = groups
        .into_values()
        .filter(|group| group.len() > 1)
        .collect();
    found.sort_by_key(|group| (Reverse(group.len()), group[0]));
    for group in found {
        println!("{}", group.join(" "));
    }
    Ok(())
}
