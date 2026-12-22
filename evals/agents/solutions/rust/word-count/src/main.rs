use std::cmp::Reverse;
use std::collections::HashMap;
use std::io;

fn main() -> io::Result<()> {
    let text = io::read_to_string(io::stdin())?.to_lowercase();
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for word in text.split_whitespace() {
        *counts.entry(word).or_default() += 1;
    }
    let mut ranked: Vec<_> = counts.into_iter().collect();
    ranked.sort_by_key(|&(word, count)| (Reverse(count), word));
    for (word, count) in ranked {
        println!("{word} {count}");
    }
    Ok(())
}
