//! Writes the `wirm_image` seeds this toolchain makes into the directory given, where a fuzz
//! campaign stages its inputs: `cargo run --manifest-path fuzz/Cargo.toml --example image_seeds -- DIR`.

fn main() -> std::io::Result<()> {
    let directory = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .ok_or_else(|| std::io::Error::other("usage: image_seeds DIR"))?;
    std::fs::create_dir_all(&directory)?;
    for (name, image) in wizards_ink_fuzz::image_seeds() {
        std::fs::write(directory.join(name), image)?;
    }
    Ok(())
}
