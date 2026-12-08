//! Writes every `wirm_image` fuzz seed from this toolchain: run it after the image format or the
//! built-in catalogue changes (`cargo run -p wizc --example image_seeds`).

use std::path::Path;

const PROGRAMS: [&str; 4] = ["hello", "structs", "enums", "collections"];

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let seeds = repo.join("fuzz/corpus/wirm_image");
    for name in PROGRAMS {
        let source = std::fs::read_to_string(repo.join(format!("examples/v0.1/{name}.wzi")))?;
        let image = wizc::vm::image::encode(&wizc::vm::compile_source(&source))?;
        std::fs::write(seeds.join(format!("{name}.wzm")), image)?;
    }
    for (name, image, _) in wizc::vm::malformed_image_seeds() {
        std::fs::write(seeds.join(format!("{name}.wzm")), image)?;
    }
    Ok(())
}
