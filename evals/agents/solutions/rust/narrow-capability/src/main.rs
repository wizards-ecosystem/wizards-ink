use std::{fs, io, path::Path};

fn main() -> io::Result<()> {
    let data = Path::new("data");
    let notes = fs::read_to_string(data.join("notes.txt"))?;
    println!("notes.txt has {} words", notes.trim().split(' ').count());
    match fs::read_to_string(data.join("../outside.txt")) {
        Ok(_) => println!("escaped the directory"),
        Err(_) => println!("outside.txt is out of reach"),
    }
    Ok(())
}
