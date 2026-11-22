use super::*;

/// Every source the Wizzy frontend is compared on, by label: the corpus programs and project modules, the
/// standard sources, and the lexer and parser fuzz seeds read as those targets read them.
fn frontend_inputs() -> Vec<(String, String)> {
    let mut inputs = BTreeMap::new();
    // Both front ends read the current level, so a program pinned to another level is not an input.
    let current = format!("tests/programs/levels/{}/", Level::CURRENT);
    for case in cases().into_iter().filter(|case| {
        !case.label.contains("tests/programs/levels/") || case.label.contains(&current)
    }) {
        match &case.project {
            Some(root) => {
                for dir in ["src", "tests"] {
                    let dir = root.join(dir);
                    if dir.is_dir() {
                        for path in wzi_files(&dir, true) {
                            inputs.insert(label_of(&path), read(&path));
                        }
                    }
                }
            }
            None => {
                inputs.insert(case.label.clone(), case.source.clone());
            }
        }
    }
    let standard = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    inputs.insert(
        label_of(&standard.join("prelude.wzi")),
        read(&standard.join("prelude.wzi")),
    );
    for path in wzi_files(&standard.join("standard"), false) {
        inputs.insert(label_of(&path), read(&path));
    }
    for target in ["lexer", "parser"] {
        let dir = repo().join("fuzz/corpus").join(target);
        let mut seeds: Vec<_> = std::fs::read_dir(&dir)
            .expect("the fuzz seeds")
            .map(|entry| entry.expect("a seed").path())
            .collect();
        seeds.sort();
        for path in seeds {
            let bytes = std::fs::read(&path).expect("a seed's bytes");
            let source = String::from_utf8_lossy(&bytes[..bytes.len().min(64 * 1024)]).into_owned();
            inputs.insert(label_of(&path), source);
        }
    }
    inputs.into_iter().collect()
}

/// The Wizzy frontend in `compiler/`, compiled once for every input.
fn frontend() -> &'static Program {
    static FRONTEND: OnceLock<Program> = OnceLock::new();
    FRONTEND.get_or_init(|| {
        let (modules, entry) =
            project::load_project(&repo().join("compiler")).expect("the compiler project loads");
        let checked = project::check_modules(&modules, entry).expect("the compiler checks");
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        vm::compile(&checked, &units).expect("the compiler compiles")
    })
}

/// What the Wizzy frontend writes for `source`, or why it did not finish.
fn frontend_dump(source: &str) -> Result<String, String> {
    let program = frontend();
    let profile = ExecutionProfile::default();
    let mut driver = SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
    driver.strategy = ScheduleStrategy::Fifo;
    driver.stdin = source.bytes().collect();
    let outcome = vm::run_compiled_main(
        program,
        &Launch::unflagged_for(program),
        &mut driver,
        profile,
    );
    match outcome.failure.or(outcome.entry_error) {
        Some(failure) => Err(failure),
        None => Ok(driver.stdout_text()),
    }
}

/// Every `sample`th input's tokens, syntax tree, syntax diagnostics and canonical format from the Wizzy
/// frontend are stage 0's, byte for byte; the Wizzy frontend itself fails an input whose tree does not
/// give back its source or whose canonical text formats differently, and the Wizzy compiler's own sources
/// are canonical, so the Wizzy formatter leaves them as they are.
fn frontend_agrees(sample: usize) {
    let inputs = frontend_inputs();
    let started = std::time::Instant::now();
    let mut tokens = 0;
    let mut nodes = 0;
    let mut compared = 0;
    let mut failures = Vec::new();
    for (label, source) in inputs.iter().step_by(sample) {
        let lexed = syntax::lex(source).expect("stage 0 lexes");
        let parsed = syntax::parse(source).expect("stage 0 parses");
        let mut expected = syntax::dump::lexed(&lexed);
        expected.push_str(&syntax::dump::parsed(
            &parsed.tree,
            &syntax::diagnostics(&lexed, &parsed),
        ));
        let canonical = wizc::fmt::format(source).ok();
        expected.push_str(&syntax::dump::formatted(canonical.as_deref()));
        if label.starts_with("compiler/") && canonical.as_deref() != Some(source.as_str()) {
            failures.push(format!(
                "{label}: the Wizzy compiler's source is not canonical"
            ));
        }
        tokens += lexed.tokens.len();
        nodes += parsed.tree.nodes.len();
        compared += 1;
        match frontend_dump(source) {
            Ok(actual) if actual == expected => {}
            Ok(actual) => {
                let line = expected
                    .lines()
                    .zip(actual.lines())
                    .position(|(want, got)| want != got)
                    .unwrap_or_else(|| expected.lines().count().min(actual.lines().count()));
                failures.push(format!(
                    "{label}: line {}\n  stage 0: {:?}\n  wizzy:   {:?}",
                    line + 1,
                    expected.lines().nth(line),
                    actual.lines().nth(line)
                ));
            }
            Err(failure) => failures.push(format!("{label}: {failure}")),
        }
    }
    let elapsed = started.elapsed();
    eprintln!(
        "frontend: {compared} of {} inputs, {tokens} tokens, {nodes} nodes, {:.1} s, {:.1} us a token",
        inputs.len(),
        elapsed.as_secs_f64(),
        elapsed.as_secs_f64() * 1e6 / tokens.max(1) as f64
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_inputs_lexes_parses_and_formats_alike_in_wizzy_and_stage_0() {
    frontend_agrees(64);
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_lexes_parses_and_formats_alike_in_wizzy_and_stage_0() {
    frontend_agrees(1);
}
