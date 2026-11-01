//! The audit suite's qualification record (`evals/leetcode/qualification.json`) pinned to the files it claims.
//! Solver and driver check clean, and the driver answers its recorded example on the tree walker and the VM.

use std::path::{Path, PathBuf};

use serde_json::Value;
use wizc::authority::Launch;
use wizc::interp;
use wizc::project;
use wizc::runtime::ProductionDriver;
use wizc::vm;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn record() -> Value {
    let path = repo().join("evals/leetcode/qualification.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
    serde_json::from_str(&text).expect("qualification record is JSON")
}

fn text(value: &Value, key: &str) -> String {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` must be a string in {value}"))
        .to_string()
}

fn sha256(bytes: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut message = bytes.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((bytes.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut w = [0u32; 64];
        for (index, word) in block.chunks(4).enumerate() {
            w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for index in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(K[index])
                .wrapping_add(w[index]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
        }
        for (slot, value) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(value);
        }
    }
    state.iter().map(|word| format!("{word:08x}")).collect()
}

fn file_sha256(path: &Path) -> String {
    sha256(&std::fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display())))
}

/// A top-level declaration from its keyword to its closing brace.
fn region(source: &str, kind: &str, name: &str) -> String {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let names = |line: &str| {
        line.strip_prefix(&format!("{kind} {name}"))
            .and_then(|rest| rest.chars().next())
            .is_some_and(|next| matches!(next, '(' | '<' | ' ' | '{'))
    };
    let starts: Vec<usize> = (0..lines.len())
        .filter(|&index| names(lines[index]))
        .collect();
    assert_eq!(
        starts.len(),
        1,
        "`{kind} {name}` must be declared exactly once"
    );
    let end = (starts[0]..lines.len())
        .find(|&index| lines[index].starts_with('}'))
        .unwrap_or_else(|| panic!("`{kind} {name}` has no closing brace"));
    lines[starts[0]..=end].concat()
}

fn clean(path: &Path) -> Result<(), String> {
    let source = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
    let formatted = wizc::fmt::format(&source).map_err(|error| format!("{error:?}"))?;
    if formatted != source {
        return Err("not in canonical format".to_string());
    }
    let modules = project::with_prelude(vec![
        project::analyze_source("main", &path.display().to_string(), source)
            .map_err(|error| error.to_string())?,
    ])
    .map_err(|error| error.to_string())?;
    let mut diagnostics = Vec::new();
    for module in &modules {
        diagnostics.extend(
            module
                .syntax_diagnostics()
                .iter()
                .map(|diagnostic| format!("[{}] {}", diagnostic.code, diagnostic.message)),
        );
    }
    let checked = project::check_modules(&modules, 0).map_err(|error| error.to_string())?;
    for tables in checked.module_tables() {
        diagnostics.extend(
            tables
                .diagnostics
                .iter()
                .map(|diagnostic| format!("[{}] {}", diagnostic.code, diagnostic.message)),
        );
    }
    if diagnostics.is_empty() {
        Ok(())
    } else {
        Err(diagnostics.join("\n"))
    }
}

/// What the driver prints for one input line, on the tree walker then the VM.
fn answers(driver: &Path, input: &Path) -> Vec<Result<String, String>> {
    let source = std::fs::read_to_string(driver).expect("readable driver");
    let modules = project::with_prelude(vec![
        project::analyze_source("main", &driver.display().to_string(), source)
            .expect("driver analyzes"),
    ])
    .expect("driver loads");
    let checked = project::check_modules(&modules, 0).expect("driver checks");
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let launch = Launch::unflagged(&checked);
    [true, false]
        .into_iter()
        .map(|tree| {
            let args = vec![driver.display().to_string(), input.display().to_string()];
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let mut production = ProductionDriver::new(args, 0, &mut stdout, &mut stderr);
            let outcome = if tree {
                interp::run_main_with_driver(&checked, &units, &launch, &mut production)
            } else {
                vm::run_main_with_driver(&checked, &units, &launch, &mut production)
            };
            drop(production);
            if outcome.code == 0 && outcome.failure.is_none() {
                Ok(String::from_utf8_lossy(&stdout).into_owned())
            } else {
                Err(format!(
                    "exit {}: {:?} {}",
                    outcome.code,
                    outcome.failure,
                    String::from_utf8_lossy(&stderr)
                ))
            }
        })
        .collect()
}

#[test]
fn the_digest_is_sha256() {
    assert_eq!(
        sha256(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        sha256(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        sha256(&[b'a'; 1000]),
        "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
    );
}

#[test]
fn every_qualified_solution_is_present_at_its_recorded_bytes() {
    let record = record();
    let entries = record["selectedEntries"]
        .as_array()
        .expect("selected entries");
    assert_eq!(
        entries.len() as u64,
        record["counts"]["qualified"]
            .as_u64()
            .expect("qualified count"),
        "the qualified count must describe the entries"
    );
    let mut ids: Vec<u64> = entries
        .iter()
        .map(|entry| entry["id"].as_u64().expect("id"))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), entries.len(), "a problem is qualified twice");
    for entry in entries {
        let id = &entry["id"];
        let source = &entry["source"];
        let path = repo().join(text(source, "path"));
        assert_eq!(
            file_sha256(&path),
            text(source, "sha256"),
            "LC{id}: problem file changed"
        );
        let problem = std::fs::read_to_string(&path).expect("problem file");
        let driver_path = repo().join(text(&entry["drivers"]["wzi"], "path"));
        let driver = std::fs::read_to_string(&driver_path).expect("Wizzy driver");
        for item in source["regions"].as_array().expect("regions") {
            let (kind, name) = (text(item, "kind"), text(item, "name"));
            assert_eq!(
                region(&driver, &kind, &name),
                region(&problem, &kind, &name),
                "LC{id}: the driver changed `{kind} {name}`"
            );
        }
        for language in ["wzi", "py", "go", "rs"] {
            let driver = &entry["drivers"][language];
            assert_eq!(
                file_sha256(&repo().join(text(driver, "path"))),
                text(driver, "sha256"),
                "LC{id}: {language} driver changed"
            );
        }
    }
}

#[test]
fn every_qualified_solution_checks_clean_and_answers_its_recorded_example() {
    let record = record();
    let scratch = std::env::temp_dir().join(format!("wizzy-leetcode-pins-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).expect("scratch directory");
    let mut failures = Vec::new();
    for entry in record["selectedEntries"]
        .as_array()
        .expect("selected entries")
    {
        let id = &entry["id"];
        let problem = repo().join(text(&entry["source"], "path"));
        let driver = repo().join(text(&entry["drivers"]["wzi"], "path"));
        for path in [&problem, &driver] {
            if let Err(error) = clean(path) {
                failures.push(format!("LC{id} {}: {error}", path.display()));
            }
        }
        let pin = &entry["pin"];
        let input = scratch.join(format!("lc{id}.txt"));
        std::fs::write(&input, format!("{}\n", text(pin, "input"))).expect("pin input");
        let expected = format!("{}\n", text(pin, "output"));
        let driver_for_thread = driver.clone();
        let answered = std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || answers(&driver_for_thread, &input))
            .expect("spawn")
            .join();
        match answered {
            Ok(outcomes) => {
                for (backend, outcome) in ["tree walker", "vm"].iter().zip(outcomes) {
                    match outcome {
                        Ok(output) if output == expected => {}
                        Ok(output) => failures.push(format!(
                            "LC{id} {backend}: answered {output:?}, recorded {expected:?}"
                        )),
                        Err(error) => failures.push(format!("LC{id} {backend}: {error}")),
                    }
                }
            }
            Err(_) => failures.push(format!("LC{id}: the compiler or a backend panicked")),
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
