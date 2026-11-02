//! The audit suite's qualification record (`evals/leetcode/qualification.json`) pinned to the files it claims.
//! Solver and driver check clean, and the driver answers its recorded example on the tree walker and the VM.

use std::fmt::Write as _;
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
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let mut message = bytes.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((bytes.len() as u64) * 8).to_be_bytes());
    for block in message.chunks(64) {
        let mut schedule = [0u32; 64];
        for (index, word) in block.chunks(4).enumerate() {
            schedule[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..64 {
            let s0 = schedule[index - 15].rotate_right(7)
                ^ schedule[index - 15].rotate_right(18)
                ^ (schedule[index - 15] >> 3);
            let s1 = schedule[index - 2].rotate_right(17)
                ^ schedule[index - 2].rotate_right(19)
                ^ (schedule[index - 2] >> 10);
            schedule[index] = schedule[index - 16]
                .wrapping_add(s0)
                .wrapping_add(schedule[index - 7])
                .wrapping_add(s1);
        }
        let [
            mut word_a,
            mut word_b,
            mut word_c,
            mut word_d,
            mut word_e,
            mut word_f,
            mut word_g,
            mut word_h,
        ] = state;
        for index in 0..64 {
            let s1 = word_e.rotate_right(6) ^ word_e.rotate_right(11) ^ word_e.rotate_right(25);
            let choice = (word_e & word_f) ^ (!word_e & word_g);
            let t1 = word_h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(K[index])
                .wrapping_add(schedule[index]);
            let s0 = word_a.rotate_right(2) ^ word_a.rotate_right(13) ^ word_a.rotate_right(22);
            let majority = (word_a & word_b) ^ (word_a & word_c) ^ (word_b & word_c);
            let t2 = s0.wrapping_add(majority);
            (
                word_h, word_g, word_f, word_e, word_d, word_c, word_b, word_a,
            ) = (
                word_g,
                word_f,
                word_e,
                word_d.wrapping_add(t1),
                word_c,
                word_b,
                word_a,
                t1.wrapping_add(t2),
            );
        }
        for (slot, value) in state.iter_mut().zip([
            word_a, word_b, word_c, word_d, word_e, word_f, word_g, word_h,
        ]) {
            *slot = slot.wrapping_add(value);
        }
    }
    state.iter().fold(String::new(), |mut digest, word| {
        write!(digest, "{word:08x}").unwrap();
        digest
    })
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
