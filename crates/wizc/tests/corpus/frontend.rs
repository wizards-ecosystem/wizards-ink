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
    frontend_run(&[], &BTreeMap::new(), source)
}

/// What the Wizzy compiler writes for `source` on standard input, run with `args` over `files`.
fn frontend_run(
    args: &[&str],
    files: &BTreeMap<String, Vec<u8>>,
    source: &str,
) -> Result<String, String> {
    let program = frontend();
    let profile = ExecutionProfile::default();
    let mut driver = SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
    driver.strategy = ScheduleStrategy::Fifo;
    driver.roots.insert("/".to_string());
    driver.args = args.iter().map(ToString::to_string).collect();
    driver.files.clone_from(files);
    for path in files.keys() {
        let mut parent = Path::new(path).parent();
        while let Some(directory) = parent.filter(|directory| !directory.as_os_str().is_empty()) {
            driver
                .directories
                .insert(directory.to_string_lossy().into_owned());
            parent = directory.parent();
        }
    }
    driver.stdin = source.bytes().collect();
    let outcome = vm::run_compiled_main(
        program,
        &Launch::unflagged_for(program),
        &mut driver,
        profile,
    );
    match outcome.failure.or(outcome.entry_error) {
        Some(failure) => Err(failure),
        None if driver.stderr.is_empty() => Ok(driver.stdout_text()),
        None => Err(driver.stderr.clone()),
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
        compare_dumps(label, &expected, frontend_dump(source), &mut failures);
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

/// The standard sources written in Wizzy, as the Wizzy compiler reads them: `/std/<name>.wzi`.
fn standard_files() -> BTreeMap<String, Vec<u8>> {
    let standard = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/standard");
    wzi_files(&standard, false)
        .into_iter()
        .map(|path| {
            let name = path.file_name().expect("a file name").to_string_lossy();
            (
                format!("/std/{name}"),
                std::fs::read(&path).expect("a standard source"),
            )
        })
        .collect()
}

/// Every `sample`th input's outline from the Wizzy compiler is stage 0's, each input read as module
/// `main` of a program of its own with the standard modules it imports.
fn outlines_agree(sample: usize) {
    let inputs = frontend_inputs();
    let files = standard_files();
    let started = std::time::Instant::now();
    let (mut compared, mut items, mut tokens) = (0, 0, 0);
    let mut failures = Vec::new();
    for (label, source) in inputs.iter().step_by(sample) {
        let module = project::analyze_source("main", "main.wzi", source.clone())
            .expect("stage 0 analyzes the input");
        let modules = project::with_prelude(vec![module]).expect("stage 0 adds the prelude");
        let expected = syntax::dump::outline(&modules, "").expect("stage 0 outlines the input");
        tokens += modules[0].lexed.tokens.len();
        items += expected
            .lines()
            .filter(|line| line.starts_with("item ") || line.starts_with("import "))
            .count();
        compared += 1;
        compare_dumps(
            label,
            &expected,
            frontend_run(&["outline", "/std"], &files, source),
            &mut failures,
        );
    }
    let roots = package_roots();
    let mut projects = 0;
    for root in roots.iter().step_by(sample) {
        let label = label_of(root);
        let expected = match project::load_project(root) {
            Ok((modules, _)) => {
                tokens += modules
                    .iter()
                    .filter(|module| !module.is_standard())
                    .map(|module| module.lexed.tokens.len())
                    .sum::<usize>();
                syntax::dump::outline(&modules, repo().to_str().expect("a UTF-8 path"))
                    .expect("stage 0 outlines the project")
            }
            Err(wizc::compiler_control::CompilerError::Load(error)) => {
                syntax::dump::load_error(&error)
            }
            Err(error) => panic!("{label}: stage 0 stopped: {error:?}"),
        };
        items += expected
            .lines()
            .filter(|line| line.starts_with("item ") || line.starts_with("import "))
            .count();
        projects += 1;
        let mut seeded = files.clone();
        seeded.extend(project_files(root));
        let actual = frontend_run(&["project", &label, "/std"], &seeded, "");
        compare_dumps(&label, &expected, actual, &mut failures);
    }
    compared += projects;
    let elapsed = started.elapsed();
    eprintln!(
        "outline: {compared} of {} inputs and projects ({projects} projects), {tokens} tokens, {items} items, {:.1} s, {:.1} us a token",
        inputs.len() + roots.len(),
        elapsed.as_secs_f64(),
        elapsed.as_secs_f64() * 1e6 / tokens.max(1) as f64
    );
    assert!(
        failures.is_empty(),
        "{} of {compared} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Every directory of the repository with a `wzi.toml`, nested ones too, outside hidden and build
/// directories.
fn package_roots() -> Vec<PathBuf> {
    fn walk(dir: &Path, found: &mut Vec<PathBuf>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
            .map(|entry| entry.expect("directory entry").path())
            .filter(|path| path.is_dir())
            .collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().expect("a name").to_string_lossy();
            if name.starts_with('.') || name == "target" || name == "node_modules" {
                continue;
            }
            if path.join("wzi.toml").is_file() {
                found.push(path.clone());
            }
            walk(&path, found);
        }
    }
    let mut found = Vec::new();
    walk(repo(), &mut found);
    found
}

/// The files a project's loader may read, keyed by their path from the repository root under `/`:
/// everything under the project, and under each directory its `wzi.toml` names by `path`.
fn project_files(root: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, files: &mut BTreeMap<String, Vec<u8>>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                walk(&path, files);
            } else if let Ok(relative) = path.strip_prefix(repo()) {
                let key = format!("/{}", relative.to_string_lossy().replace('\\', "/"));
                files.insert(key, std::fs::read(&path).expect("a project file"));
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(root, &mut files);
    let manifest = std::fs::read_to_string(root.join("wzi.toml")).unwrap_or_default();
    for line in manifest.lines() {
        if let Some((_, rest)) = line.split_once("path = \"")
            && let Some((relative, _)) = rest.split_once('"')
            && let Ok(target) = root.join(relative).canonicalize()
        {
            walk(&target, &mut files);
        }
    }
    files
}

fn compare_dumps(
    label: &str,
    expected: &str,
    actual: Result<String, String>,
    failures: &mut Vec<String>,
) {
    match actual {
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

#[test]
fn a_sample_of_inputs_outlines_alike_in_wizzy_and_stage_0() {
    outlines_agree(64);
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_outlines_alike_in_wizzy_and_stage_0() {
    outlines_agree(1);
}
