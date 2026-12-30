//! Holds one-field mutants of valid images to the `wirm_image` invariant for a time budget, in process, and
//! runs each accepted mutant whose `main` ended on the VM as native code, which must show the same. It reports
//! each panic: with `--features type-oracle`, an accepted mutant whose run puts a value of another type in a
//! register is a verifier defect. The images are stage 0's, or those of the compiler `WIZZY_FRONTEND` selects.
//! SEED is up to 16 hexadecimal digits; `verify.py` takes them from the revision, so each one tries other mutants.
//! `cargo run --manifest-path fuzz/Cargo.toml --features type-oracle --example image_mutants -- SECONDS SEED [SOURCE...]`

use std::cell::RefCell;
use std::collections::{BTreeMap, btree_map::Entry};
use std::panic::catch_unwind;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use wizards_ink_fuzz::Shown;
use wizexec::authority::Launch;
use wizexec::authority::record::LaunchRecord;
use wizexec::execution::ExecutionProfile;
use wizir::code::Program;

/// A run compared 41 mutants a second on a desktop; far fewer on any host means that most were refused or never ran.
const COMPARED_PER_SECOND: u64 = 2;

thread_local! {
    static PANIC_LOCATION: RefCell<Option<String>> = const { RefCell::new(None) };
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let seconds: u64 = args
        .next()
        .and_then(|seconds| seconds.parse().ok())
        .ok_or_else(usage)?;
    let seed = args
        .next()
        .and_then(|seed| u64::from_str_radix(&seed, 16).ok())
        .filter(|seed| *seed != 0)
        .ok_or_else(usage)?;
    let mut bases: Vec<(String, Vec<u8>)> = wizards_ink_fuzz::image_seeds();
    for path in args {
        let source = std::fs::read_to_string(&path)?;
        let image = wizards_ink_fuzz::image_of(source)
            .map_err(|error| std::io::Error::other(format!("{path}: {error}")))?;
        bases.push((path, image));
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
    let directory = match std::env::var_os("WIZZY_MUTANT_FINDINGS") {
        Some(path) => {
            let path = PathBuf::from(path);
            if !path.is_absolute() || path.file_name().is_none() {
                return Err(std::io::Error::other(
                    "WIZZY_MUTANT_FINDINGS must name a new absolute directory",
                ));
            }
            path
        }
        None => std::env::temp_dir().join(format!("wizzy-image-mutants-{}", std::process::id())),
    };
    std::fs::create_dir(&directory)?;
    let running = directory.join("running.wzm");
    let running_details = directory.join("running.txt");
    println!(
        "seed {seed:x}; the mutant being checked: {}",
        running.display()
    );
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|info| {
        PANIC_LOCATION.with_borrow_mut(|location| {
            *location = info.location().map(ToString::to_string);
        });
    }));
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let mut state = seed;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let (mut executions, mut accepted, mut compared) = (0_u64, 0_u64, 0_u64);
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
        // A mutant that ends the process is still here afterwards.
        std::fs::write(&running, &mutant)?;
        let details = format!(
            "seed {seed:x}\nexecution {executions}\nsource {name:?}\nbyte {}\nfield {:?}\nvalue {value}\n",
            field.offset, field.site,
        );
        std::fs::write(&running_details, &details)?;
        PANIC_LOCATION.with_borrow_mut(|location| *location = None);
        let held = catch_unwind(|| {
            let (program, vm) = wizards_ink_fuzz::check_image(&mutant)?;
            if let Some(vm) = &vm {
                native_shows(&program, vm);
            }
            Some(vm.is_some())
        });
        match held {
            Ok(held) => {
                accepted += u64::from(held.is_some());
                compared += u64::from(held == Some(true));
            }
            Err(panic) => {
                let message = panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|text| (*text).to_string()))
                    .unwrap_or_default();
                let location = PANIC_LOCATION
                    .with_borrow_mut(Option::take)
                    .unwrap_or_default();
                let key = format!("{location}: {}", message.lines().next().unwrap_or_default());
                let kept = directory.join(format!("{}.wzm", findings.len()));
                let entry = match findings.entry(key) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        std::fs::write(&kept, &mutant)?;
                        std::fs::write(
                            kept.with_extension("txt"),
                            format!("{details}panic {location}\n{message}\n"),
                        )?;
                        let at = format!("{name} at byte {} ({:?})", field.offset, field.site);
                        entry.insert((
                            0,
                            format!("{at}, kept as {}\n{location}: {message}", kept.display()),
                        ))
                    }
                };
                entry.0 += 1;
            }
        }
    }
    std::panic::set_hook(hook);
    println!(
        "{executions} executions, {accepted} accepted, {compared} run on both engines, {} findings",
        findings.len()
    );
    for (message, (count, first)) in &findings {
        println!("{count} x {message}\n    first: {first}");
    }
    if !findings.is_empty() {
        return Err(std::io::Error::other("an accepted mutant broke an engine"));
    }
    if compared < seconds * COMPARED_PER_SECOND {
        return Err(std::io::Error::other(format!(
            "only {compared} mutants ran on both engines in {seconds} seconds"
        )));
    }
    std::fs::remove_dir_all(&directory)?;
    Ok(())
}

fn usage() -> std::io::Error {
    std::io::Error::other("usage: image_mutants SECONDS SEED [SOURCE...]")
}

fn native_shows(program: &Program, vm: &Shown) {
    let record = LaunchRecord {
        launch: Launch::unflagged_for(program),
        profile: ExecutionProfile::default(),
    };
    let loaded = wizgen::load(program, &record)
        .unwrap_or_else(|error| panic!("an accepted image does not lower: {error}"));
    let native = wizards_ink_fuzz::shown(|driver, _| loaded.run(driver));
    assert!(
        native == *vm,
        "the VM ended with {:?} and native code with {:?}\n  vm:     {vm:?}\n  native: {native:?}",
        vm.2,
        native.2,
    );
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
