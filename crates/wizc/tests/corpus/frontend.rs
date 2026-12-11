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
                if let Ok((modules, _)) = project::load_project(root) {
                    for module in modules.into_iter().filter(|module| {
                        !module.is_standard()
                            && !module.in_root_package()
                            && module.level() == Level::CURRENT
                    }) {
                        inputs.insert(
                            label_of(Path::new(&module.path)),
                            module.source.replace("\r\n", "\n"),
                        );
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

/// The Wizzy frontend, compiled once for every input: `compiler/`, or the copy `WIZZY_COMPILER` names, so a
/// built test binary compares a changed compiler without a rebuild.
fn frontend() -> &'static Program {
    static FRONTEND: OnceLock<Program> = OnceLock::new();
    FRONTEND.get_or_init(|| {
        let root = std::env::var_os("WIZZY_COMPILER")
            .map_or_else(|| repo().join("compiler"), PathBuf::from);
        let (modules, entry) = project::load_project(&root).expect("the compiler project loads");
        let checked = project::check_modules(&modules, entry).expect("the compiler checks");
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        vm::compile(&checked, &units).expect("the compiler compiles")
    })
}

/// What the Wizzy frontend writes for `source`, or why it did not finish.
fn frontend_dump(source: &str) -> Result<String, String> {
    frontend_run(&[], &Host::default(), source)
}

/// What the simulated host holds, by path from the repository root under `/`: files, symbolic
/// links with their targets, and entries that are neither, such as a pipe.
#[derive(Clone, Default)]
struct Host {
    files: BTreeMap<String, Vec<u8>>,
    links: BTreeMap<String, String>,
    others: BTreeSet<String>,
}

/// The design sketches of `examples/future`, which only have to lex: they are parse errors by
/// design.
fn sketches() -> Vec<(String, String)> {
    wzi_files(&repo().join("examples/future"), false)
        .into_iter()
        .map(|path| (label_of(&path), read(&path)))
        .collect()
}

/// What the Wizzy compiler writes for `source` on standard input, run with `args` over `host`.
fn frontend_run(args: &[&str], host: &Host, source: &str) -> Result<String, String> {
    frontend_output(args, host, source.as_bytes())
        .map(|stdout| String::from_utf8_lossy(&stdout).into_owned())
}

/// The bytes the Wizzy compiler writes for `stdin`, run with `args` over `host`.
fn frontend_output(args: &[&str], host: &Host, stdin: &[u8]) -> Result<Vec<u8>, String> {
    let program = frontend();
    let profile = ExecutionProfile::default();
    let mut driver = SimulationDriver::with_profile(interp::eval::TEST_SEED, profile);
    driver.strategy = ScheduleStrategy::Fifo;
    driver.roots.insert("/".to_string());
    driver.args = std::iter::once("wizc")
        .chain(args.iter().copied())
        .map(ToString::to_string)
        .collect();
    driver.files.clone_from(&host.files);
    driver.links.clone_from(&host.links);
    driver.others.clone_from(&host.others);
    for path in host
        .files
        .keys()
        .chain(host.links.keys())
        .chain(&host.others)
    {
        let mut parent = Path::new(path).parent();
        while let Some(directory) = parent.filter(|directory| !directory.as_os_str().is_empty()) {
            driver
                .directories
                .insert(directory.to_string_lossy().into_owned());
            parent = directory.parent();
        }
    }
    driver.stdin = stdin.iter().copied().collect();
    let outcome = vm::run_compiled_main(
        program,
        &Launch::unflagged_for(program),
        &mut driver,
        profile,
    );
    match outcome.failure.or(outcome.entry_error) {
        Some(failure) => Err(failure),
        None if driver.stderr.is_empty() => Ok(std::mem::take(&mut driver.stdout)),
        None => Err(driver.stderr.clone()),
    }
}

/// What the Wizzy compiler writes for the project at `root` in project `mode`, beside the standard sources in
/// `standard`.
fn project_output(mode: &str, root: &Path, standard: &Host) -> Result<Vec<u8>, String> {
    let mut seeded = standard.clone();
    let project = project_files(root);
    seeded.files.extend(project.files);
    seeded.links.extend(project.links);
    seeded.others.extend(project.others);
    let levels = Level::SUPPORTED
        .iter()
        .map(|level| level.name())
        .collect::<Vec<_>>()
        .join(",");
    let label = label_of(root);
    let args = [mode, &label, "/std", env!("CARGO_PKG_VERSION"), &levels];
    frontend_output(&args, &seeded, b"")
}

/// Every `sample`th input's tokens, syntax tree, syntax diagnostics and canonical format from the Wizzy
/// frontend are stage 0's, byte for byte, and so are every design sketch's tokens; the Wizzy frontend
/// itself fails an input whose tree does not give back its source or whose canonical text formats
/// differently.
fn frontend_agrees(sample: usize) {
    let inputs: Vec<_> = frontend_inputs()
        .into_iter()
        .filter(|(label, _)| selected(label))
        .collect();
    let sketches: Vec<_> = sketches()
        .into_iter()
        .filter(|(label, _)| selected(label))
        .collect();
    require_selection(inputs.len() + sketches.len());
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
        tokens += lexed.tokens.len();
        nodes += parsed.tree.nodes.len();
        compared += 1;
        compare_dumps(label, &expected, frontend_dump(source), &mut failures);
    }
    for (label, source) in &sketches {
        let lexed = syntax::lex(source).expect("stage 0 lexes");
        tokens += lexed.tokens.len();
        compared += 1;
        let actual = frontend_run(&["lex"], &Host::default(), source);
        compare_dumps(label, &syntax::dump::lexed(&lexed), actual, &mut failures);
    }
    let elapsed = started.elapsed();
    eprintln!(
        "frontend: {compared} of {} inputs, {tokens} tokens, {nodes} nodes, {:.1} s, {:.1} us a token",
        inputs.len() + sketches.len(),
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

/// The standard sources written in Wizzy, the prelude, the language source and the instruction table, as the Wizzy
/// compiler reads them: `/std/<name>`.
fn standard_files() -> Host {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut paths = wzi_files(&source.join("standard"), false);
    paths.push(source.join("prelude.wzi"));
    paths.push(repo().join(wizir::language::PATH));
    paths.push(repo().join("crates/wizir/src/instructions.toml"));
    let files = paths
        .into_iter()
        .map(|path| {
            let name = path.file_name().expect("a file name").to_string_lossy();
            (
                format!("/std/{name}"),
                std::fs::read(&path).expect("a standard source"),
            )
        })
        .collect();
    Host {
        files,
        ..Host::default()
    }
}

/// A stage both compilers dump: the outline, the resolved signatures, or the typed bodies.
#[derive(Clone, Copy)]
enum Stage {
    Outline,
    Signatures,
    Bodies,
}

impl Stage {
    fn stage_0(self, modules: &[project::ModuleData], root: &str, entry: usize) -> String {
        match self {
            Self::Outline => syntax::dump::outline(modules, root),
            Self::Signatures => syntax::dump::signatures(modules),
            Self::Bodies => syntax::dump::bodies(modules, entry),
        }
        .expect("stage 0 checks the program")
    }

    fn source_mode(self) -> &'static str {
        match self {
            Self::Outline => "outline",
            Self::Signatures => "signatures",
            Self::Bodies => "bodies",
        }
    }

    fn project_mode(self) -> &'static str {
        match self {
            Self::Outline => "project",
            Self::Signatures => "project-signatures",
            Self::Bodies => "project-bodies",
        }
    }

    /// Why an input is outside the subset this stage compares: stage 0's dump carries every diagnostic
    /// of its whole check, so a program is compared once the Wizzy passes emit each code stage 0
    /// reports for it, and until then it is counted by the first code they do not.
    fn outside(self, expected: &str, emitted: &BTreeSet<&str>) -> Option<String> {
        match self {
            Self::Outline | Self::Signatures => None,
            Self::Bodies => codes(expected)
                .find(|code| !emitted.contains(code))
                .map(|code| format!("stage 0 reports {code}")),
        }
    }
}

/// The code of every diagnostic a dump shows.
fn codes(dump: &str) -> impl Iterator<Item = &str> {
    dump.lines()
        .filter_map(|line| line.strip_prefix("diagnostic "))
        .filter_map(|line| line.split(' ').nth(1))
}

/// The construct a Wizzy dump says its pass does not handle yet.
fn not_yet(actual: &Result<String, String>) -> Option<String> {
    let text = actual.as_ref().ok()?;
    let what = text.strip_prefix("not-yet ")?;
    Some(format!("not yet: {}", what.trim_end()))
}

/// Every `sample`th input's `stage` dump from the Wizzy compiler is stage 0's, each input read as
/// module `main` of a program of its own with the standard modules it imports, and so is every
/// `sample`th project's; an input outside the stage's subset is counted by why. The codes the Wizzy
/// passes emit are the ones their dumps of these inputs show.
fn declarations_agree(sample: usize, stage: Stage) {
    let inputs: Vec<_> = frontend_inputs()
        .into_iter()
        .filter(|(label, _)| selected(label))
        .collect();
    let files = standard_files();
    let started = std::time::Instant::now();
    let mut runs = Vec::new();
    for (label, source) in inputs.iter().step_by(sample) {
        let module = project::analyze_source("main", "main.wzi", source.clone())
            .expect("stage 0 analyzes the input");
        let modules = project::with_prelude(vec![module]).expect("stage 0 adds the prelude");
        let expected = stage.stage_0(&modules, "", 0);
        let actual = frontend_run(&[stage.source_mode(), "/std"], &files, source);
        let read = modules[0].lexed.tokens.len();
        runs.push((label.clone(), expected, actual, read, false));
    }
    let roots: Vec<_> = package_roots()
        .into_iter()
        .filter(|root| selected(&label_of(root)))
        .collect();
    require_selection(inputs.len() + roots.len());
    for root in roots.iter().step_by(sample) {
        let label = label_of(root);
        let mut read = 0;
        let Some(disk) = materialized(root) else {
            continue;
        };
        let loaded = project::load_project(&disk);
        if disk != *root {
            let _ = std::fs::remove_dir_all(&disk);
        }
        let expected = match loaded {
            Ok((modules, entry)) => {
                read = modules
                    .iter()
                    .filter(|module| !module.is_standard())
                    .map(|module| module.lexed.tokens.len())
                    .sum::<usize>();
                stage.stage_0(&modules, repo().to_str().expect("a UTF-8 path"), entry)
            }
            // Stage 0 names a file by its path on this host; the Wizzy loader by its path from the repository.
            Err(wizc::compiler_control::CompilerError::Load(mut error)) => {
                let label = label_of(Path::new(&error.path));
                error.message = error.message.replace(&error.path, &label);
                error.path = label;
                syntax::dump::load_error(&error)
            }
            Err(error) => panic!("{label}: stage 0 stopped: {error:?}"),
        };
        let actual = project_output(stage.project_mode(), root, &files)
            .map(|stdout| String::from_utf8_lossy(&stdout).into_owned());
        runs.push((label, expected, actual, read, true));
    }
    let emitted: BTreeSet<&str> = runs
        .iter()
        .filter_map(|(_, _, actual, _, _)| actual.as_deref().ok())
        .flat_map(codes)
        .collect();
    let (mut compared, mut projects, mut items, mut tokens) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    let mut outside = BTreeMap::<String, usize>::new();
    for (label, expected, actual, read, project) in &runs {
        if let Some(why) = stage
            .outside(expected, &emitted)
            .or_else(|| not_yet(actual))
        {
            *outside.entry(why).or_default() += 1;
            continue;
        }
        tokens += read;
        items += declared_lines(expected);
        compared += 1;
        projects += usize::from(*project);
        compare_dumps(label, expected, actual.clone(), &mut failures);
    }
    let elapsed = started.elapsed();
    eprintln!(
        "{}: {compared} of {} inputs and projects ({projects} projects), {tokens} tokens, {items} lines, {:.1} s, {:.1} us a token",
        stage.source_mode(),
        inputs.len() + roots.len(),
        elapsed.as_secs_f64(),
        elapsed.as_secs_f64() * 1e6 / tokens.max(1) as f64
    );
    let mut reasons: Vec<_> = outside.into_iter().collect();
    reasons.sort_by(|(one, many), (other, more)| more.cmp(many).then(one.cmp(other)));
    for (why, count) in reasons {
        eprintln!("  outside the subset: {count} {why}");
    }
    assert!(
        failures.is_empty(),
        "{} of {compared} differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// How many lines of a dump state something: an item, an import, a signature or a typed node.
fn declared_lines(dump: &str) -> usize {
    dump.lines()
        .filter(|line| {
            !line.starts_with(' ')
                && !line.starts_with("module ")
                && !line.starts_with("binds ")
                && !line.starts_with("diagnostic ")
                && !line.starts_with("label ")
                && !line.starts_with("fixit ")
                && !line.starts_with("edit ")
        })
        .count()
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

/// What a project's loader may read, keyed by its path from the repository root under `/`:
/// everything under the project, and under each directory its `wzi.toml` names by `path`, each
/// entry as what it is, a link never followed; a manifest stage 0 cannot read names no
/// dependency, since both compilers refuse that package.
fn project_files(root: &Path) -> Host {
    fn walk(dir: &Path, host: &mut Host) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let entry = entry.expect("directory entry");
            let path = entry.path();
            let Ok(relative) = path.strip_prefix(repo()) else {
                continue;
            };
            let key = format!("/{}", relative.to_string_lossy().replace('\\', "/"));
            let kind = entry.file_type().expect("an entry's kind");
            if kind.is_symlink() {
                let target = std::fs::read_link(&path).expect("a link's target");
                host.links
                    .insert(key, target.to_string_lossy().replace('\\', "/"));
            } else if kind.is_dir() {
                walk(&path, host);
            } else if kind.is_file() {
                host.files
                    .insert(key, std::fs::read(&path).expect("a project file"));
            } else {
                host.others.insert(key);
            }
        }
    }
    let mut files = Host::default();
    walk(root, &mut files);
    let label = label_of(root);
    for entry in world_entries(root) {
        match entry {
            WorldEntry::Link(path, target) => {
                files.links.insert(format!("/{label}/{path}"), target);
            }
            WorldEntry::Pipe(path) => {
                files.others.insert(format!("/{label}/{path}"));
            }
            WorldEntry::File(path) => {
                files.files.insert(format!("/{label}/{path}"), Vec::new());
            }
        }
    }
    let manifest =
        std::fs::read_to_string(root.join("wzi.toml")).expect("a package root's manifest");
    let request = CompilerRequest::new(CompilerProfile::default());
    let Ok(doc) = wizc::package::parse_doc(&request, "wzi.toml", &manifest) else {
        return files;
    };
    for relative in dependency_paths(&doc) {
        if let Ok(target) = root.join(relative).canonicalize() {
            walk(&target, &mut files);
        }
    }
    files
}

/// The `path` of every dependency a manifest's `[dependencies]` names, `name = { path = "..." }`.
fn dependency_paths(doc: &wizc::package::Doc) -> Vec<&str> {
    doc.sections
        .iter()
        .filter(|section| section.name == "dependencies" && !section.array)
        .flat_map(|section| &section.entries)
        .filter_map(|entry| match &entry.value {
            wizir::toml::Value::Inline(fields) => {
                fields.iter().find_map(|field| match &field.value {
                    wizir::toml::Value::Str(path) if field.key == "path" => Some(path.as_str()),
                    _ => None,
                })
            }
            _ => None,
        })
        .collect()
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
    declarations_agree(64, Stage::Outline);
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_outlines_alike_in_wizzy_and_stage_0() {
    declarations_agree(1, Stage::Outline);
}

#[test]
fn a_sample_of_inputs_declares_alike_in_wizzy_and_stage_0() {
    declarations_agree(64, Stage::Signatures);
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_declares_alike_in_wizzy_and_stage_0() {
    declarations_agree(1, Stage::Signatures);
}

#[test]
fn a_sample_of_inputs_types_its_bodies_alike_in_wizzy_and_stage_0() {
    declarations_agree(64, Stage::Bodies);
}

#[test]
fn the_wizzy_compiler_checks_generic_call_bounds() {
    let source = r#"
interface Measure {
    fn measure(value: Self) -> Int
}

struct Bundle<T> {
    item: T
}

conform Bundle<T: Measure> to Measure {
    fn measure(value: Bundle<T>) -> Int {
        value.item.measure()
    }
}

fn amount<T: Measure>(value: T) -> Int {
    value.measure()
}

fn copyable<T>(value: T) -> T {
    value
}

fn forward<resource T>(value: T) -> T {
    copyable(value)
}

fn main() uses io {
    print("{amount(Bundle(item: 4))}")
}
"#;
    let dump = frontend_run(&["bodies", "/std"], &standard_files(), source)
        .expect("the body pass reports diagnostics");
    assert!(
        dump.lines()
            .any(|line| line.starts_with("diagnostic error missing-bound ")
                && line.contains("`Bundle<Int>`")),
        "{dump}"
    );
    assert!(
        dump.lines()
            .any(|line| line.starts_with("diagnostic error copyable-type-argument ")),
        "{dump}"
    );
}

#[test]
#[ignore = "every input, run by the nightly soak"]
fn every_input_types_its_bodies_alike_in_wizzy_and_stage_0() {
    declarations_agree(1, Stage::Bodies);
}

/// The image the Wizzy compiler builds by hand for `fn main() {}`, a body of three instructions,
/// decodes and verifies in stage 0.
#[test]
fn the_wirm_self_test_image_decodes_and_verifies() {
    let bytes = frontend_output(
        &["wirm-sample-image", "/std"],
        &standard_files(),
        b"fn main() {}\n",
    )
    .expect("the self-test writes an image");
    if let Err(error) = wizir::image::decode(&bytes) {
        panic!("stage 0 refuses the Wizzy-written image: {error}");
    }
}

/// Run programs the Wizzy compiler's images must run, by label, whether or not the sample reaches them: a sample
/// whose every program is outside the compared subset would otherwise pass comparing nothing.
const RUN_FROM_WIZZY_IMAGES: &[&str] = &[
    "benchmarks/are-we-fast-yet/nbody.wzi",
    "benchmarks/benchmarks-game/fannkuchredux.wzi",
    "benchmarks/benchmarks-game/nbody.wzi",
    "crates/wizc/tests/programs/core/try_converts_when_the_written_error_types_differ.wzi",
    "evals/exercism/house.wzi",
    "examples/site/query_target.wzi",
    "examples/v0.1/errors.wzi",
    "examples/v0.1/hello.wzi",
    "examples/v0.1/structs.wzi",
    "examples/v0.3/root_capability.wzi",
];

/// What the Wizzy compiler answers for a run program or project: its image, or `not-yet` and the construct it does
/// not lower yet.
fn wizzy_image(case: &Case) -> Result<Vec<u8>, String> {
    match &case.project {
        Some(root) => project_output("project-image", root, &standard_files()),
        None => frontend_output(
            &["image", "/std", &case.file],
            &standard_files(),
            case.source.as_bytes(),
        ),
    }
}

/// How a case's run from the Wizzy compiler's image went: compared, with what differed, or outside the subset and why.
enum ImageRun {
    Compared(Vec<String>),
    Outside(String),
}

/// The construct an answer of `not-yet` names, as a case outside the subset.
fn outside_subset(answer: &[u8]) -> Option<ImageRun> {
    let what = answer.strip_prefix(b"not-yet ")?;
    Some(ImageRun::Outside(format!(
        "not yet: {}",
        String::from_utf8_lossy(what).trim_end()
    )))
}

/// A case stage 0 refuses to build has no image to run: the Wizzy compiler refuses it too.
fn refused_alike(case: &Case, refusal: &str) -> ImageRun {
    match wizzy_image(case) {
        Err(_) => ImageRun::Compared(Vec::new()),
        Ok(answer) => outside_subset(&answer).unwrap_or_else(|| {
            ImageRun::Compared(vec![format!(
                "stage 0 refuses it and the Wizzy compiler writes an image: {refusal}"
            )])
        }),
    }
}

/// A case's image from the Wizzy compiler, presented with its checked source and run under the launch computed from
/// that source, runs as the VM runs the source: the same output and exit code, and the counter laws optimisation
/// does not change.
fn runs_alike_from_its_image(case: &Case) -> ImageRun {
    let built = match built_of(case, case.project.as_deref()) {
        Ok(built) => built,
        Err(refusal) => return refused_alike(case, &refusal),
    };
    if built.checked.main_entry().is_none() {
        return ImageRun::Outside("no main".to_string());
    }
    let bytes = match wizzy_image(case) {
        Ok(bytes) => bytes,
        Err(error) => return ImageRun::Compared(vec![error]),
    };
    if let Some(outside) = outside_subset(&bytes) {
        return outside;
    }
    let units: Vec<_> = built.modules.iter().map(|module| module.unit()).collect();
    let program = match vm::decode_for(&bytes, &built.checked, &units) {
        Ok(program) => program,
        Err(error) => return ImageRun::Compared(vec![error.to_string()]),
    };
    let mono = match vm::compile_mono(&built.checked, &units) {
        Ok(program) => program,
        Err(error) => return ImageRun::Compared(vec![format!("stage 0 mono: {error}")]),
    };
    let reference = observe(&built, case, Engine::Compiled(&mono));
    let image = observe(&built, case, Engine::Compiled(&program));
    let alike = image.stdout == reference.stdout
        && image.stderr == reference.stderr
        && image.exit == reference.exit
        && image.counted.allocations == image.counted.logical_frees
        && image.counted.unpaired_releases == reference.counted.unpaired_releases;
    ImageRun::Compared(if alike {
        Vec::new()
    } else {
        vec![format!(
            "the run from its image diverged\n  stage 0 mono: {reference:?}\n  Wizzy image:  {image:?}"
        )]
    })
}

/// Every `sample`th run program and project, and each of `RUN_FROM_WIZZY_IMAGES`, among those `WIZZY_CASES` selects,
/// runs alike from the Wizzy compiler's image; a case outside the subset is counted by why, and a named one never is.
fn images_run_alike(sample: usize) {
    let cases = cases();
    let eligible: Vec<&Case> = cases
        .iter()
        .filter(|case| selected(&case.label) && runs(case))
        .collect();
    require_selection(eligible.len());
    let chosen: BTreeSet<&str> = eligible
        .iter()
        .enumerate()
        .filter(|(at, case)| {
            at % sample == 0 || RUN_FROM_WIZZY_IMAGES.contains(&case.label.as_str())
        })
        .map(|(_, case)| case.label.as_str())
        .collect();
    let compared = AtomicUsize::new(0);
    let outside = Mutex::new(BTreeMap::<String, Vec<String>>::new());
    let mut failures = on_workers_where(
        &cases,
        1,
        |case| chosen.contains(case.label.as_str()),
        |case| match runs_alike_from_its_image(case) {
            ImageRun::Compared(failures) => {
                compared.fetch_add(1, Ordering::Relaxed);
                failures
            }
            ImageRun::Outside(why) => {
                let mut outside = outside.lock().expect("the outside counts");
                outside.entry(why).or_default().push(case.label.clone());
                Vec::new()
            }
        },
    );
    let outside = outside.into_inner().expect("the outside counts");
    eprintln!(
        "images: {} of {} programs and projects compared",
        compared.into_inner(),
        chosen.len()
    );
    let mut reasons: Vec<_> = outside.iter().collect();
    reasons.sort_by(|(one, many), (other, more)| more.len().cmp(&many.len()).then(one.cmp(other)));
    for (why, labels) in reasons {
        eprintln!("  outside the subset: {} {why}", labels.len());
        for label in labels
            .iter()
            .filter(|label| RUN_FROM_WIZZY_IMAGES.contains(&label.as_str()))
        {
            failures.push(format!("{label}: must run from the Wizzy compiler's image, but is outside the subset: {why}"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_programs_runs_alike_from_their_images() {
    images_run_alike(64);
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_runs_alike_from_its_image() {
    images_run_alike(1);
}
