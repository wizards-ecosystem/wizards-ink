use std::{fs, io, path::Path};

fn main() -> io::Result<()> {
    let pages = Path::new("pages");
    for name in fs::read_to_string(pages.join("index.txt"))?.lines() {
        match fs::read_to_string(pages.join(name)) {
            Ok(text) => println!("{name}: {} words", text.trim().split(' ').count()),
            Err(_) => println!("{name}: refused"),
        }
    }
    Ok(())
}
