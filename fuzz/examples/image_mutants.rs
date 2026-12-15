//! Holds one-field mutants of valid images to the `wirm_image` invariant for a time budget, in
//! process, and reports each panic: with `--features type-oracle`, an accepted mutant whose run puts
//! a value of another type in a register is a verifier defect.
//! `cargo run --manifest-path fuzz/Cargo.toml --features type-oracle --example image_mutants -- SECONDS [SOURCE...]`

use std::collections::BTreeMap;
use std::panic::catch_unwind;
use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args
        .next()
        .and_then(|seconds| seconds.parse().ok())
        .ok_or_else(|| std::io::Error::other("usage: image_mutants SECONDS [SOURCE...]"))?;
    let mut bases: Vec<(String, Vec<u8>)> = wizards_ink_fuzz::image_seeds();
    for path in args {
        let source = std::fs::read_to_string(&path)?;
        if let Some(image) = wizards_ink_fuzz::image_of(source) {
            bases.push((path, image));
        }
    }
    let fielded: Vec<(String, Vec<u8>, Vec<wizir::image::Field>)> = bases
        .into_iter()
        .map(|(name, image)| {
            let program = wizir::image::decode(&image).map_err(std::io::Error::other)?;
            let (bytes, fields) =
                wizir::image::encode_fields(&program).map_err(std::io::Error::other)?;
            Ok((name, bytes, fields))
        })
        .collect::<std::io::Result<_>>()?;
    if fielded.is_empty() || fielded.iter().any(|(_, _, fields)| fields.is_empty()) {
        return Err(std::io::Error::other("expected images with mutable fields"));
    }
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let (mut executions, mut accepted) = (0_u64, 0_u64);
    let mut findings: BTreeMap<String, (u64, String)> = BTreeMap::new();
    while Instant::now() < deadline {
        let (name, bytes, fields) = &fielded[(random() % fielded.len() as u64) as usize];
        let field = fields[(random() % fields.len() as u64) as usize];
        let mut mutant = bytes.clone();
        let other = fields[(random() % fields.len() as u64) as usize];
        let value: u64 = match random() % 5 {
            0 => 0,
            1 => 1,
            2 => u64::MAX,
            3 => read(&mutant, other).wrapping_add(random() % 3),
            _ => read(&mutant, field).wrapping_add(1),
        };
        write(&mut mutant, field, value);
        executions += 1;
        match catch_unwind(|| wizards_ink_fuzz::check_image(&mutant)) {
            Ok(valid) => accepted += u64::from(valid),
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_string()))
                    .unwrap_or_default();
                let key = message.lines().next().unwrap_or_default().to_string();
                let entry = findings.entry(key).or_insert((
                    0,
                    format!("{name} at byte {} ({:?})", field.offset, field.site),
                ));
                entry.0 += 1;
            }
        }
    }
    std::panic::set_hook(hook);
    println!(
        "{executions} executions, {accepted} accepted, {} findings",
        findings.len()
    );
    for (message, (count, first)) in &findings {
        println!("{count} x {message}\n    first: {first}");
    }
    if findings.is_empty() {
        Ok(())
    } else {
        Err(std::io::Error::other("image verification failed"))
    }
}

fn read(bytes: &[u8], field: wizir::image::Field) -> u64 {
    let mut word = [0; 8];
    let width = usize::from(field.width).min(8);
    word[..width].copy_from_slice(&bytes[field.offset..field.offset + width]);
    u64::from_le_bytes(word)
}

fn write(bytes: &mut [u8], field: wizir::image::Field, value: u64) {
    let width = usize::from(field.width).min(8);
    bytes[field.offset..field.offset + width].copy_from_slice(&value.to_le_bytes()[..width]);
}
