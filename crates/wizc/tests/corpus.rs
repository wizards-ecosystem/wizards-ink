//! Every Wizzy program the repository ships, run as data.
//!
//! A program's first line may be a mode header: `// run` (the default), `// check` (must check clean, is not run)
//! or `// check-fail`. A `run` program passes every `test` block it declares on the VM and, when it has a `main`,
//! runs it on the VM, from its monomorphized image on the VM, and as its executable's code loaded in process, which must agree; that run's stdout, stderr and exit code are compared
//! with `<name>.stdout`, `.stderr` and `.exit` beside it (an absent file means empty output and exit 0).
//! A `check-fail` program names its diagnostics inline, `//~ ERROR <code>` on the offending line or
//! `//~^ ERROR <code>` on the line below it; only severity, code and line are compared.
//! A `fix` program is in an old form: it names its diagnostics as `check-fail` does, and what `wzi fix` makes of it
//! is compared with `<name>.fixed` beside it, which must then check clean, or a refusal with `<name>.stderr`.
//! A directory with a `wzi.toml` is a project: every module must check clean and be canonical, and the project runs
//! as a `run` program does, with its expected output beside the manifest. A fix project's fixed modules must check
//! clean, and its dependencies may show only the diagnostics whose fixes were withheld.
//! The comment lines that open a program may seed its run, `// args: <argument>, ...` after its name,
//! `// file: <path> <contents>`, `// directories: <path>, ...` and `// stdin: <bytes>` (each line's bytes in order,
//! with `\n`, `\r`, `\t`, `\\` and `\xNN` escapes), and claim the Core rules it exercises, `// rules: <id>, ...`.
//! `// allow: <grant>, ...` narrows every launch of the program as `wzi run --allow` does, and `// world: <json>` gives its simulated host
//! the `processes`, `network`, `links` and `readOnly` of a `wzi test --simulation` world. Standard output is compared as bytes.
//! A program under `programs/levels/<level>/` is read at that language level, and a project there at the level
//! its manifest names; a fix project whose `src/main.wzi` opens with `// to: <level>` is migrated to that level
//! instead of fixed, its moved modules compared with `.fixed`, a refusal with `migration.stderr`, and the moved
//! project then run against the same expected output at its new level. A project that does not load is compared
//! as a run whose stderr is the refusal and whose exit is 1.
//! Every program and project checked here is checked again through an inference archive, as `wzi check` and the
//! editor check it, and must find the same diagnostics.
//! `WIZZY_BLESS=1` rewrites the expected output files.
//! Every program reaches the VM through its WIR-M image. A sample of the run programs, and every one in the soak, must
//! compile to the same image twice, a project's second time from another checkout. Likewise a sample's `main` must run
//! alike with frame reuse off and as unoptimized native code, and a sample of the concurrent programs must hold
//! under FIFO and PCT schedules: no internal error, no deadlock its recorded run lacks, nothing left open or live, and
//! an exact replay.
//! The ignored executable mode, given a toolchain in `WIZZY_TOOLCHAIN`, links every run program the object backend
//! accepts as `wzi build` does, runs it with only its recorded inputs and no environment, and requires what `wzi run`
//! reports of it on the VM; it lists each refused program with its instruction classes. `WIZZY_FRONTEND`, naming a
//! toolchain staged with `--frontend wizzy`, links the images its compiler writes in place of stage 0's.
//!
//! Core (`docs/formal/core.md`) is held three ways. An exhaustive match names, for every variant of every AST enum,
//! the rules that give it meaning, and each rule it names must be written in a passing program. Every id of
//! `wizcore::Rule` must be claimed by a passing program, a static `S-` rule in any mode and every other only by a
//! `run` program or project. Native-only rules are covered by the production callback case on Linux.
//! Other platforms cannot run that case. And the reference
//! oracle (`crates/wizcore`) runs every program that claims a rule and a third of the rest from the rules alone:
//! a program inside its coverage must agree with the VM, each dynamic rule it claims that the oracle implements
//! must have fired, and each rule the oracle implements must fire somewhere.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;
use wizc::api::{FixError, Session};
use wizc::ast::ForeignKind::{Binding, Component};
use wizc::ast::{
    self, ExprKind, ForeignDef, Item, LoopKind, MatchSource, MemberKind, PatKind, StmtKind,
    StrPart, TypeRefKind, UnOp,
};
use wizc::check::Checked;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::diagnostics::{Diagnostic, Severity};
use wizc::interp;
use wizc::level::Level;
use wizc::project::{self, ModuleData};
use wizc::syntax;
use wizc::vm;
use wizcore::{IMPLEMENTED, Rule};
use wizexec::authority::Allowance;
use wizexec::authority::Launch;
use wizexec::authority::record::{ExecutableDriver, LaunchRecord, SimulatedWorld};
use wizexec::execution::ExecutionProfile;
use wizexec::interp::heap::RuntimeCounters;
use wizexec::runtime::{HostOccurrence, ScheduleStrategy, SimulationDriver};
use wizhost::fault_matrix::SimulationWorld;
use wizir::code::Program;
use wizir::expr::{Align, BinOp, FmtKind};
use wizir::image;

#[cfg(not(target_family = "wasm"))]
#[path = "support/binding.rs"]
mod binding;
#[path = "corpus/emi.rs"]
mod emi;
#[path = "corpus/frontend.rs"]
mod frontend;
#[path = "support/generated.rs"]
mod generated;
#[path = "corpus/images.rs"]
mod images;
#[path = "corpus/mutants.rs"]
mod mutants;
#[path = "corpus/oracle.rs"]
mod oracle;
#[path = "corpus/peaks.rs"]
mod peaks;
#[path = "corpus/rules.rs"]
mod rules;
#[path = "corpus/schedules.rs"]
mod schedules;
#[path = "corpus/settings.rs"]
mod settings;
#[path = "shrink/mod.rs"]
mod shrink;

use generated::image_source;
use oracle::{
    Judgement, WORKER_STACK, oracle_check, oracle_replays, oracle_sampled, oracle_summary,
};
use peaks::{GuestPeaks, measured};
use rules::{UNSUPPORTED_NATIVE, match_named, rules_written};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Run,
    Check,
    CheckFail,
    Fix,
}

enum Golden {
    Beside(PathBuf),
    Recorded(String),
}

struct Case {
    label: String,
    name: String,
    file: String,
    source: String,
    mode: Mode,
    golden: Golden,
    args: Vec<String>,
    files: BTreeMap<String, Vec<u8>>,
    directories: BTreeSet<String>,
    /// What the program reads from standard input, from its `// stdin:` lines.
    stdin: Vec<u8>,
    claims: Vec<String>,
    allow: Vec<String>,
    world: SimulationWorld,
    project: Option<PathBuf>,
    level: Level,
    to: Option<Level>,
}

type Found = (usize, &'static str, &'static str);

type Outcome = (Vec<String>, BTreeSet<Rule>);

struct Analysis {
    lossless: bool,
    modules: Vec<ModuleData>,
    checked: Option<Checked>,
    found: Vec<Found>,
    rules: BTreeSet<Rule>,
}

struct Built {
    modules: Vec<ModuleData>,
    checked: Checked,
    program: Program,
    launch: Launch,
    /// The case's grants, under which a program compiled elsewhere derives its own launch.
    allowance: Allowance,
}

impl Built {
    fn with_program(self, program: Program) -> Self {
        Self {
            launch: derived(&self, &program),
            program,
            ..self
        }
    }
}

#[derive(PartialEq, Eq, Debug)]
struct Observed {
    stdout: Vec<u8>,
    stderr: String,
    exit: u8,
    counted: Counted,
}

#[derive(PartialEq, Eq, Default, Debug)]
struct Counted {
    allocations: u64,
    logical_frees: u64,
    unpaired_releases: i64,
    cow_clones: u64,
    crossing_moves: u64,
    crossing_copies: u64,
    domains_retired: u64,
    domain_slots_reclaimed: u64,
}

fn repo() -> &'static Path {
    static REPO: OnceLock<PathBuf> = OnceLock::new();
    REPO.get_or_init(|| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("repository root")
    })
}

fn normalized(text: &str) -> String {
    normalized_root(
        &text
            .replace("\r\n", "\n")
            .replace(
                &format!("toolchain {}", env!("CARGO_PKG_VERSION")),
                "toolchain <toolchain>",
            )
            .replace(&format!("reads {}", Level::listed()), "reads <levels>"),
    )
}

fn normalized_root(text: &str) -> String {
    let root = repo().display().to_string();
    let ordinary = root.strip_prefix(r"\\?\").unwrap_or(&root);
    let replaced = text
        .replace(&root, "<repo>")
        .replace(&root.replace('\\', "/"), "<repo>");
    if ordinary == root {
        replaced
    } else {
        replaced
            .replace(ordinary, "<repo>")
            .replace(&ordinary.replace('\\', "/"), "<repo>")
    }
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()))
        .replace("\r\n", "\n")
}

fn wzi_files(dir: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if recursive && !path.join("wzi.toml").is_file() {
                found.extend(wzi_files(&path, true));
            }
        } else if path.extension().is_some_and(|extension| extension == "wzi") {
            found.push(path);
        }
    }
    found
}

fn mode_header(source: &str) -> Option<Mode> {
    match source.lines().next()?.trim() {
        "// run" => Some(Mode::Run),
        "// check" => Some(Mode::Check),
        "// check-fail" => Some(Mode::CheckFail),
        "// fix" => Some(Mode::Fix),
        _ => None,
    }
}

#[derive(Default)]
struct Header {
    args: Vec<String>,
    files: BTreeMap<String, Vec<u8>>,
    directories: BTreeSet<String>,
    stdin: Vec<u8>,
    claims: Vec<String>,
    allow: Vec<String>,
    world: SimulationWorld,
    to: Option<Level>,
}

/// A `// world:` line: a simulation world that holds nothing the other header lines and the case's arguments hold.
fn simulated(json: &str, files: &BTreeMap<String, Vec<u8>>) -> SimulationWorld {
    let mut world: SimulationWorld =
        serde_json::from_str(json).unwrap_or_else(|error| panic!("`// world:` {error}"));
    let rest = SimulationWorld {
        processes: Vec::new(),
        network: wizexec::runtime::ScriptedNetwork::default(),
        links: BTreeMap::new(),
        read_only: BTreeSet::new(),
        ..world.clone()
    };
    assert_eq!(
        rest,
        SimulationWorld::default(),
        "`// world:` holds `processes`, `network`, `links` and `readOnly` only"
    );
    world.files = files
        .keys()
        .map(|path| (path.clone(), String::new()))
        .collect();
    let mut world = world
        .validate()
        .unwrap_or_else(|error| panic!("`// world:` {error}"));
    world.files.clear();
    world
}

/// A `// stdin:` line's bytes: the text after one space, with `\n`, `\r`, `\t`, `\\` and `\xNN` escapes.
fn unescaped(text: &str) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        let (&escape, tail) = rest.split_first().expect("an escape after `\\`");
        rest = tail;
        bytes.push(match escape {
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'\\' => b'\\',
            b'x' => {
                let (digits, tail) = rest.split_at(2);
                rest = tail;
                u8::from_str_radix(std::str::from_utf8(digits).expect("hex digits"), 16)
                    .expect("`\\xNN` names a byte")
            }
            _ => panic!("unknown escape `\\{}`", escape as char),
        });
    }
    bytes
}

fn listed(text: &str) -> impl Iterator<Item = String> {
    text.split(',').map(|entry| entry.trim().to_string())
}

fn header(source: &str) -> Header {
    let mut header = Header::default();
    let mut simulation = None;
    for line in source.lines() {
        let Some(comment) = line.strip_prefix("//") else {
            break;
        };
        let comment = comment.trim();
        if let Some(rules) = comment.strip_prefix("rules:") {
            header.claims.extend(listed(rules));
        } else if let Some(grants) = comment.strip_prefix("allow:") {
            header.allow.extend(listed(grants));
        } else if let Some(world) = comment.strip_prefix("world:") {
            assert!(
                simulation.replace(world.trim()).is_none(),
                "one `// world:` line"
            );
        } else if let Some(level) = comment.strip_prefix("to:") {
            header.to = Some(
                Level::parse(level.trim())
                    .unwrap_or_else(|| panic!("`// to: {}` names no level", level.trim())),
            );
        } else if let Some(stdin) = line.strip_prefix("// stdin: ") {
            header.stdin.extend(unescaped(stdin));
        } else if let Some(arguments) = comment.strip_prefix("args:") {
            header.args.extend(listed(arguments));
        } else if let Some(directories) = comment.strip_prefix("directories:") {
            header.directories.extend(listed(directories));
        } else if let Some(file) = comment.strip_prefix("file:") {
            let (path, contents) = file
                .trim()
                .split_once(' ')
                .expect("`// file: <path> <contents>`");
            header
                .files
                .insert(path.to_string(), contents.as_bytes().to_vec());
        }
    }
    if let Some(json) = simulation {
        header.world = simulated(json, &header.files);
    }
    header
}

fn relative_label(path: &Path, base: &Path) -> Option<String> {
    let path = path.to_string_lossy();
    let base = base.to_string_lossy();
    let path = Path::new(path.strip_prefix(r"\\?\").unwrap_or(&path));
    let base = Path::new(base.strip_prefix(r"\\?\").unwrap_or(&base));
    path.strip_prefix(base)
        .ok()
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
}

fn label_of(path: &Path) -> String {
    relative_label(path, repo()).unwrap_or_else(|| path.to_string_lossy().replace('\\', "/"))
}

fn program_case(path: &Path, mode: Option<Mode>, golden: Golden, mut args: Vec<String>) -> Case {
    let stem = path.file_stem().unwrap().to_string_lossy().to_string();
    let source = read(path);
    let Header {
        args: arguments,
        files,
        directories,
        stdin,
        claims,
        allow,
        world,
        to,
    } = header(&source);
    args.extend(arguments);
    Case {
        label: label_of(path),
        name: stem.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_"),
        file: format!("{stem}.wzi"),
        mode: mode_header(&source).or(mode).unwrap_or_else(|| {
            panic!(
                "{} needs a `// run`, `// check` or `// check-fail` first line",
                path.display()
            )
        }),
        source,
        golden,
        args,
        files,
        directories,
        stdin,
        claims,
        allow,
        world,
        project: None,
        level: Level::CURRENT,
        to,
    }
}

fn project_roots(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", dir.display()))
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.is_dir())
        .collect();
    entries.sort();
    let mut roots = Vec::new();
    for path in entries {
        if path.join("wzi.toml").is_file() {
            roots.push(path);
        } else {
            roots.extend(project_roots(&path));
        }
    }
    roots
}

fn project_cases(dir: &Path) -> Vec<Case> {
    cases_of_projects(project_roots(dir))
}

fn cases_of_projects(roots: Vec<PathBuf>) -> Vec<Case> {
    roots
        .into_iter()
        .map(|root| {
            let main = std::fs::read_to_string(root.join("src/main.wzi")).unwrap_or_default();
            let Header {
                args,
                files,
                directories,
                stdin,
                claims,
                allow,
                world,
                to,
            } = header(&main);
            assert!(args.is_empty(), "a project takes no `// args:`");
            Case {
                label: label_of(&root),
                name: "main".to_string(),
                file: String::new(),
                source: String::new(),
                mode: mode_header(&main).unwrap_or(Mode::Run),
                golden: Golden::Beside(root.join("main")),
                args: Vec::new(),
                files,
                directories,
                stdin,
                claims,
                allow,
                world,
                project: Some(root),
                level: Level::CURRENT,
                to,
            }
        })
        .collect()
}

fn text(value: &Value, key: &str) -> String {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("`{key}` must be a string in {value}"))
        .to_string()
}

/// The programs directly in `dir`, each run with only its `// args:` against the output beside it.
fn run_cases(dir: &str) -> Vec<Case> {
    wzi_files(&repo().join(dir), false)
        .iter()
        .map(|path| {
            program_case(
                path,
                Some(Mode::Run),
                Golden::Beside(path.with_extension("")),
                vec![path.file_name().unwrap().to_string_lossy().to_string()],
            )
        })
        .collect()
}

/// Whether a run holds the case or project `label`: every one, or with `WIZZY_CASES` set, those
/// whose label contains it, for a change that exercises only them; the whole-corpus checks then
/// stay unrun.
fn selected(label: &str) -> bool {
    std::env::var("WIZZY_CASES").map_or(true, |wanted| label.contains(&wanted))
}

/// A `WIZZY_CASES` that selects nothing is a mistaken filter, never a pass.
fn require_selection(count: usize) {
    if let Ok(wanted) = std::env::var("WIZZY_CASES") {
        assert!(count > 0, "WIZZY_CASES={wanted} selects no case");
    }
}

fn cases() -> Vec<Case> {
    let mut cases = Vec::new();
    for dir in ["v0.1", "v0.2", "v0.3", "site"] {
        for path in wzi_files(&repo().join("examples").join(dir), false) {
            let stem = path.file_stem().unwrap().to_string_lossy().to_string();
            let base = if dir == "site" {
                repo().join("examples/site/expected").join(&stem)
            } else {
                path.with_extension("")
            };
            let args = vec![format!("{stem}.wzi")];
            cases.push(program_case(
                &path,
                Some(Mode::Run),
                Golden::Beside(base),
                args,
            ));
        }
    }
    let programs = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs");
    let levels = programs.join("levels");
    for path in wzi_files(&programs, true) {
        if path.starts_with(&levels) {
            continue;
        }
        let args = vec![path.file_name().unwrap().to_string_lossy().to_string()];
        cases.push(program_case(
            &path,
            None,
            Golden::Beside(path.with_extension("")),
            args,
        ));
    }
    cases.extend(run_cases("generated/problems"));
    cases.extend(run_cases("benchmarks/are-we-fast-yet"));
    cases.extend(run_cases("benchmarks/benchmarks-game"));
    cases.extend(run_cases("benchmarks/memory"));
    cases.extend(run_cases("benchmarks/runtime"));
    cases.extend(run_cases("evals/exercism"));
    for level in Level::SUPPORTED {
        let dir = levels.join(level.name());
        for path in wzi_files(&dir, false) {
            let args = vec![path.file_name().unwrap().to_string_lossy().to_string()];
            let mut case = program_case(&path, None, Golden::Beside(path.with_extension("")), args);
            case.level = *level;
            cases.push(case);
        }
        cases.extend(project_cases(&dir));
    }
    cases.extend(cases_of_projects(vec![repo().join("compiler")]));
    cases.extend(cases_of_projects(
        project_roots(&programs)
            .into_iter()
            .filter(|root| !root.starts_with(&levels))
            .collect(),
    ));
    let backend = repo().join("evals/backend-artifact-store/main.wzi");
    cases.push(program_case(
        &backend,
        Some(Mode::Run),
        Golden::Beside(backend.with_extension("")),
        Vec::new(),
    ));
    let leetcode = repo().join("evals/leetcode");
    let suite = read(&leetcode.join("suite.json"));
    let suite: Value = serde_json::from_str(&suite).expect("suite is JSON");
    for entry in suite.as_array().expect("suite entries") {
        let name = text(entry, "name");
        let problem = leetcode.join("problems").join(format!("{name}.wzi"));
        cases.push(program_case(
            &problem,
            Some(Mode::Check),
            Golden::Beside(problem.with_extension("")),
            Vec::new(),
        ));
        let driver = leetcode
            .join("comparisons")
            .join(text(entry, "family"))
            .join(&name)
            .join("main.wzi");
        let mut case = program_case(
            &driver,
            Some(Mode::Run),
            Golden::Recorded(format!("{}\n", text(entry, "output"))),
            vec![label_of(&driver), "input.txt".to_string()],
        );
        case.name = "main".to_string();
        case.files.insert(
            "input.txt".to_string(),
            format!("{}\n", text(entry, "input")).into_bytes(),
        );
        cases.push(case);
    }
    cases
}

fn line_of(source: &str, offset: u32) -> usize {
    1 + source[..offset as usize].matches('\n').count()
}

fn found_of(source: &str, diagnostics: &[Diagnostic]) -> Vec<Found> {
    let mut found: Vec<Found> = diagnostics
        .iter()
        .map(|diagnostic| {
            let level = match diagnostic.severity {
                Severity::Error => "ERROR",
                Severity::Warning => "WARNING",
            };
            (
                line_of(source, diagnostic.span.start),
                level,
                diagnostic.code,
            )
        })
        .collect();
    found.sort_unstable();
    found
}

/// `wzi check` and the editor check through an inference archive, which must find what a plain check finds.
fn archive_disagreement(modules: &[ModuleData], entry: usize, checked: &Checked) -> Option<String> {
    let session = match Session::from_modules(modules.to_vec(), entry) {
        Ok(session) => session,
        Err(error) => {
            return Some(format!(
                "does not check through an inference archive: {error}"
            ));
        }
    };
    for ((module, plain), archived) in modules
        .iter()
        .zip(checked.module_tables())
        .zip(session.checked.module_tables())
    {
        let found = found_of(&module.source, &plain.diagnostics);
        let through = found_of(&module.source, &archived.diagnostics);
        if !module.is_standard() && found != through {
            let shown = label_of(Path::new(&module.path));
            return Some(format!(
                "{shown}: through an inference archive found {through:?}, not {found:?}"
            ));
        }
    }
    None
}

fn analyzed_at(name: &str, file: &str, source: String, level: Level) -> ModuleData {
    let request = CompilerRequest::new(CompilerProfile::default());
    let module = project::analyze_source_with_request(
        &request,
        &wizc::RootDatabase::default(),
        name,
        file,
        source,
        level,
    )
    .expect("the program analyzes");
    request.try_publish().expect("the analysis publishes");
    module
}

fn lossless(module: &ModuleData) -> bool {
    module
        .parsed
        .tree
        .reconstruct(&module.lexed, &module.source)
        == module.source
}

fn analyze(case: &Case) -> Analysis {
    let module = analyzed_at(&case.name, &case.file, case.source.clone(), case.level);
    let lossless = lossless(&module);
    let rules = rules_written(module.ast());
    let syntax = module.syntax_diagnostics();
    if !syntax.is_empty() {
        return Analysis {
            lossless,
            modules: Vec::new(),
            checked: None,
            found: found_of(&case.source, &syntax),
            rules,
        };
    }
    let modules = project::with_prelude(vec![module]).expect("the prelude loads");
    let checked = project::check_modules(&modules, 0).expect("the program checks");
    let mut found = Vec::new();
    for (module, tables) in modules.iter().zip(checked.module_tables()) {
        if !module.is_prelude() {
            found.extend(found_of(&case.source, &tables.diagnostics));
        }
    }
    found.sort_unstable();
    Analysis {
        lossless,
        modules,
        checked: Some(checked),
        found,
        rules,
    }
}

fn annotated(source: &str) -> Vec<(usize, String, String)> {
    let mut annotations = Vec::new();
    for (index, line) in source.lines().enumerate() {
        let Some(at) = line.find("//~") else {
            continue;
        };
        let rest = &line[at + 3..];
        let carets = rest
            .chars()
            .take_while(|character| *character == '^')
            .count();
        let words: Vec<&str> = rest[carets..].split_whitespace().collect();
        assert!(
            !words.is_empty() && words.len().is_multiple_of(2),
            "line {}: expected `//~ ERROR <code>`",
            index + 1
        );
        for pair in words.chunks(2) {
            annotations.push((index + 1 - carets, pair[0].to_string(), pair[1].to_string()));
        }
    }
    annotations.sort();
    annotations
}

fn excerpt(text: &[u8]) -> String {
    String::from_utf8_lossy(text).chars().take(1500).collect()
}

/// Standard output as compared: exact bytes, with the repository root shown as `<repo>` in text.
fn normalized_bytes(bytes: &[u8]) -> Vec<u8> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return bytes.to_vec();
    };
    normalized_root(text).into_bytes()
}

fn blessed(path: &Path, actual: &[u8], default: &[u8], bless: bool) -> Option<String> {
    let recorded = std::fs::read(path)
        .map_or_else(|_| default.to_vec(), |recorded| normalized_bytes(&recorded));
    let numeric = default == b"0";
    if (numeric && recorded.trim_ascii() == actual) || (!numeric && recorded == actual) {
        return None;
    }
    if bless {
        if actual == default {
            let _ = std::fs::remove_file(path);
        } else if numeric {
            std::fs::write(path, [actual, b"\n"].concat()).expect("write expected output");
        } else {
            std::fs::write(path, actual).expect("write expected output");
        }
        return None;
    }
    Some(format!(
        "{}: --- expected\n{}\n--- actual\n{}",
        path.display(),
        excerpt(&recorded),
        excerpt(actual)
    ))
}

fn compare(case: &Case, observed: &Observed, bless: bool) -> Vec<String> {
    match &case.golden {
        Golden::Beside(base) => [
            ("stdout", normalized_bytes(&observed.stdout), &b""[..]),
            ("stderr", normalized(&observed.stderr).into_bytes(), b""),
            ("exit", observed.exit.to_string().into_bytes(), b"0"),
        ]
        .into_iter()
        .filter_map(|(extension, actual, default)| {
            blessed(&base.with_extension(extension), &actual, default, bless)
        })
        .chain(clones_recorded(base, observed.counted.cow_clones, bless))
        .collect(),
        Golden::Recorded(stdout) => {
            let mut failures = Vec::new();
            if normalized_bytes(&observed.stdout) != stdout.as_bytes() {
                failures.push(format!(
                    "stdout --- recorded\n{}\n--- actual\n{}",
                    excerpt(stdout.as_bytes()),
                    excerpt(&observed.stdout)
                ));
            }
            if !observed.stderr.is_empty() || observed.exit != 0 {
                failures.push(format!(
                    "exit {}: {}",
                    observed.exit,
                    excerpt(observed.stderr.as_bytes())
                ));
            }
            failures
        }
    }
}

/// A program with a `.clones` file beside it makes exactly that many copy-on-write clones.
fn clones_recorded(base: &Path, clones: u64, bless: bool) -> Option<String> {
    let path = base.with_extension("clones");
    let recorded = std::fs::read_to_string(&path).ok()?;
    let actual = clones.to_string();
    if recorded.trim() == actual {
        return None;
    }
    if bless {
        std::fs::write(&path, format!("{actual}\n")).expect("write the recorded clones");
        return None;
    }
    Some(format!(
        "{}: recorded {} copy-on-write clones, the run made {actual}",
        path.display(),
        recorded.trim()
    ))
}

/// The program compiled, with the launch every run of it makes: what `wzi run` would authorize under the case's
/// `// allow:` grants, open when it has none.
fn build(case: &Case, analysis: Analysis) -> Result<Built, String> {
    let checked = analysis.checked.expect("a program that checks");
    let units: Vec<_> = analysis
        .modules
        .iter()
        .map(|module| module.unit())
        .collect();
    let program = vm::compile(&checked, &units).map_err(|error| error.to_string())?;
    drop(units);
    let allowance =
        Allowance::parse(&case.allow, false).map_err(|error| format!("`// allow:` {error}"))?;
    let launch = Launch::derive(&program, &allowance).map_err(|refusal| {
        format!(
            "the launch is refused: {}",
            refusal.withheld.explain("this program", "uses")
        )
    })?;
    Ok(Built {
        modules: analysis.modules,
        checked,
        program,
        launch,
        allowance,
    })
}

#[derive(Clone, Copy)]
enum Engine<'program> {
    Vm,
    /// The VM on a program compiled already, which a sweep may have altered.
    Compiled(&'program Program),
    /// The program's executable code, loaded in process.
    Native(&'program wizgen::Loaded<'program>),
}

/// A simulated host with the case's arguments, files, input, processes and network.
fn host(case: &Case, mut driver: SimulationDriver) -> SimulationDriver {
    driver.roots.insert("/".to_string());
    driver.args.clone_from(&case.args);
    driver.files = case
        .files
        .iter()
        .map(|(path, bytes)| (SimulationDriver::rooted(path), bytes.clone()))
        .collect();
    driver.directories = case
        .directories
        .iter()
        .map(|path| SimulationDriver::rooted(path))
        .collect();
    driver.stdin = case.stdin.iter().copied().collect();
    driver.scripts.clone_from(&case.world.processes);
    driver.network.clone_from(&case.world.network);
    driver.links = case
        .world
        .links
        .iter()
        .map(|(path, target)| (SimulationDriver::rooted(path), target.clone()))
        .collect();
    driver.read_only = case
        .world
        .read_only
        .iter()
        .map(|path| SimulationDriver::rooted(path))
        .collect();
    driver
}

fn scheduled_by(strategy: ScheduleStrategy) -> SimulationDriver {
    let mut driver = SimulationDriver::with_profile(interp::TEST_SEED, ExecutionProfile::default());
    driver.strategy = strategy;
    driver
}

fn observe(built: &Built, case: &Case, engine: Engine<'_>) -> Observed {
    observe_counted(built, case, engine).0
}

fn observe_counted(built: &Built, case: &Case, engine: Engine<'_>) -> (Observed, RuntimeCounters) {
    run_on(
        built,
        engine,
        &mut host(case, scheduled_by(ScheduleStrategy::Fifo)),
    )
}

/// The image of `case` with `source` that native code is made from, by the compiler under test.
fn mono_of(case: &Case, source: &str, built: &Built) -> Result<Program, String> {
    let image = match &case.project {
        Some(root) => {
            let disk = materialized(root).expect("a loaded project is on disk");
            let image = image_source::of_project(&disk);
            if disk != *root {
                std::fs::remove_dir_all(&disk).map_err(|error| error.to_string())?;
            }
            image
        }
        None => image_source::of_source(&case.file, source),
    };
    let units: Vec<_> = built.modules.iter().map(ModuleData::unit).collect();
    image_source::program(image, || vm::compile_mono(&built.checked, &units))
}

/// The launch a program compiled elsewhere derives from its own code under the case's grants.
fn derived(built: &Built, program: &Program) -> Launch {
    Launch::derive(program, &built.allowance).unwrap_or_else(|refusal| {
        panic!(
            "the launch is refused: {}",
            refusal.withheld.explain("this program", "uses")
        )
    })
}

fn run_on(
    built: &Built,
    engine: Engine<'_>,
    driver: &mut SimulationDriver,
) -> (Observed, RuntimeCounters) {
    let units: Vec<_> = built.modules.iter().map(|module| module.unit()).collect();
    let launch = &built.launch;
    let profile = ExecutionProfile::default();
    let (outcome, counters) = measured(|| {
        catch_unwind(AssertUnwindSafe(|| match engine {
            Engine::Vm => {
                vm::run_main_with_profile(&built.checked, &units, launch, driver, profile)
            }
            Engine::Compiled(program) => {
                vm::run_compiled_main(program, &derived(built, program), driver, profile)
            }
            Engine::Native(loaded) => loaded.run_with::<wizcomp::compiled::Runtime>(driver),
        }))
    });
    let mut stderr = driver.stderr.clone();
    let exit = if let Ok(outcome) = outcome {
        if let Some(message) = outcome.failure.or(outcome.entry_error) {
            stderr.push_str(&message);
            stderr.push('\n');
        }
        outcome.code
    } else {
        stderr.push_str("host panic\n");
        101
    };
    let observed = Observed {
        stdout: driver.stdout.clone(),
        stderr,
        exit,
        counted: Counted {
            allocations: counters.allocations,
            logical_frees: counters.logical_frees,
            unpaired_releases: counters.releases as i64 - counters.retains as i64,
            cow_clones: counters.cow_clones,
            crossing_moves: counters.crossing_moves,
            crossing_copies: counters.crossing_copies,
            domains_retired: counters.domains_retired,
            domain_slots_reclaimed: counters.domain_slots_reclaimed,
        },
    };
    (observed, counters)
}

fn vm_counters_balance(counters: &RuntimeCounters) -> bool {
    counters.allocations == counters.logical_frees
        && counters.retains.checked_add(counters.logical_frees) == Some(counters.releases)
}

static NATIVE_COMPARED: AtomicUsize = AtomicUsize::new(0);

/// `program`, a mono image of the case, run as its executable's code loaded in process on the case's host.
fn observe_loaded(
    built: &Built,
    case: &Case,
    program: &Program,
    optimized: bool,
) -> Result<Observed, String> {
    let loaded = load_native(built, program, optimized)?;
    Ok(observe(built, case, Engine::Native(&loaded)))
}

fn load_native<'program>(
    built: &Built,
    program: &'program Program,
    optimized: bool,
) -> Result<wizgen::Loaded<'program>, String> {
    let record = LaunchRecord {
        launch: derived(built, program),
        profile: ExecutionProfile::default(),
    };
    let loaded = if optimized {
        wizgen::load(program, &record)
    } else {
        wizgen::load_unoptimized(program, &record)
    }?;
    NATIVE_COMPARED.fetch_add(1, Ordering::Relaxed);
    Ok(loaded)
}

/// How a loaded run's output or exit differs from the VM's, or the run did not free what it allocated. Native code
/// keeps its own counts, so the VM's are not its measure.
fn loaded_divergence(engine: &str, vm: &Observed, native: &Observed) -> Option<String> {
    ((&native.stdout, &native.stderr, native.exit) != (&vm.stdout, &vm.stderr, vm.exit)
        || native.counted.allocations != native.counted.logical_frees)
        .then(|| format!("{engine} diverged\n  vm:     {vm:?}\n  native: {native:?}"))
}

fn tests_declared(root: Option<&Path>, modules: &[ModuleData]) -> usize {
    if let Some(root) = root {
        let level = modules
            .iter()
            .find(|module| module.in_root_package())
            .map_or(Level::CURRENT, ModuleData::level);
        return project_tests_declared(root, level);
    }
    modules
        .iter()
        .filter(|module| module.in_root_package())
        .flat_map(|module| module.ast().written_items())
        .filter(|item| matches!(item, Item::Test(..)))
        .count()
}

fn check_case(case: &Case, bless: bool, peaks: &GuestPeaks) -> Outcome {
    if let Some(root) = &case.project {
        return match (case.mode, case.to) {
            (Mode::Fix, Some(to)) => check_project_migration(case, root, to, bless, peaks),
            (Mode::Fix, None) => check_project_fix(root, bless),
            _ => match materialized(root) {
                Some(copy) if copy == *root => check_project(case, root, bless, peaks),
                Some(copy) => {
                    let outcome = check_project(case, &copy, bless, peaks);
                    let _ = std::fs::remove_dir_all(&copy);
                    outcome
                }
                None => (Vec::new(), BTreeSet::new()),
            },
        };
    }
    let analysis = analyze(case);
    if !analysis.lossless {
        return (
            vec!["syntax tree is not lossless".to_string()],
            BTreeSet::new(),
        );
    }
    if case.mode == Mode::Fix {
        return check_fix(case, bless, peaks);
    }
    if let Some(checked) = &analysis.checked
        && let Some(failure) = archive_disagreement(&analysis.modules, 0, checked)
    {
        return (vec![failure], BTreeSet::new());
    }
    let written = analysis
        .rules
        .iter()
        .copied()
        .filter(|rule| case.mode == Mode::Run || rule.is_static())
        .collect();
    let expected = match case.mode {
        Mode::Check => Vec::new(),
        _ => annotated(&case.source),
    };
    let actual: Vec<_> = analysis
        .found
        .iter()
        .map(|(line, level, code)| (*line, (*level).to_string(), (*code).to_string()))
        .collect();
    if case.mode == Mode::CheckFail {
        let failures = if expected.is_empty() || expected != actual {
            vec![format!("expected {expected:?}, found {actual:?}")]
        } else {
            Vec::new()
        };
        return (failures, written);
    }
    if expected != actual {
        return (
            vec![format!("expected {expected:?}, found {actual:?}")],
            written,
        );
    }
    if let Some(failure) = canonical_failure(&case.source, case.level) {
        return (vec![failure], written);
    }
    if case.mode == Mode::Check {
        return (Vec::new(), written);
    }
    let declared = tests_declared(None, &analysis.modules);
    let failures = match build(case, analysis) {
        Ok(built) => execute(case, &built, declared, bless, peaks),
        Err(error) => vec![format!("does not compile: {error}")],
    };
    (failures, written)
}

fn execute(
    case: &Case,
    built: &Built,
    declared: usize,
    bless: bool,
    peaks: &GuestPeaks,
) -> Vec<String> {
    let units: Vec<_> = built.modules.iter().map(|module| module.unit()).collect();
    let (tests, counters) =
        measured(|| vm::run_tests(&built.checked, &units, interp::TEST_SEED, None));
    let tests = tests.expect("program is executable");
    if !tests.tests.is_empty() {
        peaks.record("vm-tests", &case.label, &counters);
    }
    let mut failures: Vec<String> = tests
        .tests
        .iter()
        .filter_map(|test| {
            test.failure
                .as_ref()
                .map(|failure| format!("test {:?} failed: {failure}", test.name))
        })
        .collect();
    if tests.tests.len() != declared {
        failures.push(format!(
            "ran {} test blocks of the {declared} its sources declare",
            tests.tests.len()
        ));
    }
    drop(units);
    if built.checked.main_entry().is_none() {
        return failures;
    }
    let resources = built
        .checked
        .world()
        .structs
        .iter()
        .any(|info| info.resource);
    let mut driver = host(case, scheduled_by(ScheduleStrategy::Fifo));
    let (vm, counters) = run_on(built, Engine::Vm, &mut driver);
    peaks.record("vm", &case.label, &counters);
    failures.extend(looked_inside("VM", resources, &counters));
    failures.extend(compare(case, &vm, bless));
    if !vm_counters_balance(&counters) {
        failures.push(format!("counters do not balance: {:?}", vm.counted));
    }
    if oracle_sampled(case) {
        failures.extend(oracle_check(case, built, &vm, &driver));
    }
    let mono = mono_of(case, &case.source, built);
    match &mono {
        Ok(mono) => {
            let (observed, counters) = observe_counted(built, case, Engine::Compiled(mono));
            peaks.record("vm-mono", &case.label, &counters);
            failures.extend(looked_inside("mono image", resources, &counters));
            // The erased run builds dictionaries that instances do without, so the mono run never
            // allocates more; it shows what the VM run shows and its counters balance.
            if (&observed.stdout, &observed.stderr, observed.exit)
                != (&vm.stdout, &vm.stderr, vm.exit)
                || observed.counted.allocations > vm.counted.allocations
            {
                failures.push(format!(
                    "mono image diverged\n  vm:   {vm:?}\n  mono: {observed:?}"
                ));
            }
            if !vm_counters_balance(&counters) {
                failures.push(format!(
                    "the mono image's counters do not balance: {:?}",
                    observed.counted
                ));
            }
        }
        Err(error) => failures.push(format!("mono image does not compile: {error}")),
    }
    if let Ok(mono) = &mono {
        match load_native(built, mono, true) {
            Ok(loaded) => {
                let (native, counters) = observe_counted(built, case, Engine::Native(&loaded));
                peaks.record("native", &case.label, &counters);
                failures.extend(looked_inside("native code", resources, &counters));
                failures.extend(loaded_divergence("native code", &vm, &native));
            }
            Err(error) => failures.push(format!("the executable's lowering failed: {error}")),
        }
    }
    failures
}

/// The last run's cleanup searched no value when the program declares no resource to find.
fn looked_inside(engine: &str, resources: bool, counters: &RuntimeCounters) -> Option<String> {
    let visits = counters.cleanup_visits;
    (visits != 0 && !resources).then(|| {
        format!("cleanup on the {engine} looked inside {visits} values of a program that has no resource")
    })
}

/// An entry a project's `world` file declares, which a checkout cannot hold: a symbolic link to a
/// target, a pipe, or an empty file whose name a supported host refuses. Paths are from the project
/// root, one entry a line: `link <path> <target>`, `pipe <path>` or `file <path>`.
enum WorldEntry {
    Link(String, String),
    Pipe(String),
    File(String),
}

fn world_entries(root: &Path) -> Vec<WorldEntry> {
    let Ok(text) = std::fs::read_to_string(root.join("world")) else {
        return Vec::new();
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(
            |line| match line.split(' ').collect::<Vec<_>>().as_slice() {
                ["link", path, target] => {
                    WorldEntry::Link((*path).to_string(), (*target).to_string())
                }
                ["pipe", path] => WorldEntry::Pipe((*path).to_string()),
                ["file", path] => WorldEntry::File((*path).to_string()),
                _ => panic!("{}: `{line}` is no world entry", root.display()),
            },
        )
        .collect()
}

/// The project at `root` as stage 0 reads it from the disk: itself, or where its `world` file
/// declares entries, a fresh copy holding them, which only a Unix host can make.
fn materialized(root: &Path) -> Option<PathBuf> {
    static COPIES: AtomicUsize = AtomicUsize::new(0);
    let entries = world_entries(root);
    if entries.is_empty() {
        return Some(root.to_path_buf());
    }
    if !cfg!(unix) {
        return None;
    }
    let copy = std::env::temp_dir().join(format!(
        "wizc-world-{}-{}",
        std::process::id(),
        COPIES.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&copy);
    copy_tree(root, &copy);
    for entry in entries {
        match entry {
            WorldEntry::Link(path, target) => {
                #[cfg(unix)]
                std::os::unix::fs::symlink(target, copy.join(path)).expect("make a link");
                #[cfg(not(unix))]
                let _ = (path, target);
            }
            WorldEntry::Pipe(path) => {
                let made = std::process::Command::new("mkfifo")
                    .arg(copy.join(path))
                    .status()
                    .expect("run mkfifo");
                assert!(made.success(), "mkfifo failed");
            }
            WorldEntry::File(path) => {
                std::fs::write(copy.join(path), b"").expect("make a file");
            }
        }
    }
    Some(copy)
}

/// The project at `root` loaded by stage 0 as `materialized` holds it; `None` where this host cannot.
fn load_materialized(
    root: &Path,
) -> Option<Result<(Vec<ModuleData>, usize), wizc::compiler_control::CompilerError>> {
    let disk = materialized(root)?;
    let loaded = project::load_project(&disk);
    if disk.as_path() != root {
        let _ = std::fs::remove_dir_all(&disk);
    }
    Some(loaded)
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("create the second checkout");
    for entry in std::fs::read_dir(from).expect("read the project") {
        let entry = entry.expect("directory entry");
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), &target).expect("copy a project file");
        }
    }
}

fn canonical_failure(source: &str, level: Level) -> Option<String> {
    match wizc::fmt::format_at(source, level) {
        Ok(formatted) if formatted == source => None,
        Ok(formatted) => {
            let line = source
                .lines()
                .zip(formatted.lines())
                .position(|(written, canonical)| written != canonical)
                .map_or(0, |index| index + 1);
            Some(format!(
                "not in canonical format, first difference at line {line}"
            ))
        }
        Err(error) => Some(format!("cannot be formatted: {error:?}")),
    }
}

// Counted from the files themselves, so a loader that drops a module or a directory cannot pass with fewer.
fn project_tests_declared(root: &Path, level: Level) -> usize {
    ["src", "tests"]
        .into_iter()
        .map(|dir| root.join(dir))
        .filter(|dir| dir.is_dir())
        .flat_map(|dir| wzi_files(&dir, true))
        .map(|path| {
            let shown = label_of(&path);
            analyzed_at("counted", &shown, read(&path), level)
                .ast()
                .written_items()
                .iter()
                .filter(|item| matches!(item, Item::Test(..)))
                .count()
        })
        .sum()
}

fn check_project(case: &Case, root: &Path, bless: bool, peaks: &GuestPeaks) -> Outcome {
    let (modules, entry) = match project::load_project(root) {
        Ok(loaded) => loaded,
        Err(error) => {
            let mut stderr = format!("{error}\n");
            if let CompilerError::Load(load) = &error
                && !load.path.is_empty()
            {
                stderr = stderr.replace(&load.path, &load.path.replace('\\', "/"));
            }
            let refused = Observed {
                stdout: Vec::new(),
                stderr,
                exit: 1,
                counted: Counted::default(),
            };
            return (compare(case, &refused, bless), BTreeSet::new());
        }
    };
    let mut failures = Vec::new();
    for module in modules.iter().filter(|module| !module.is_standard()) {
        let shown = label_of(Path::new(&module.path));
        if !lossless(module) {
            failures.push(format!("{shown}: syntax tree is not lossless"));
        }
        failures.extend(
            canonical_failure(&module.source, module.level())
                .map(|failure| format!("{shown}: {failure}")),
        );
        let found = found_of(&module.source, &module.syntax_diagnostics());
        if !found.is_empty() {
            failures.push(format!("{shown}: unexpected diagnostics {found:?}"));
        }
    }
    if !failures.is_empty() {
        return (failures, BTreeSet::new());
    }
    let checked = project::check_modules(&modules, entry).expect("the project checks");
    for (module, tables) in modules.iter().zip(checked.module_tables()) {
        let found = found_of(&module.source, &tables.diagnostics);
        if !module.is_standard() && !found.is_empty() {
            let shown = label_of(Path::new(&module.path));
            failures.push(format!("{shown}: unexpected diagnostics {found:?}"));
        }
    }
    failures.extend(archive_disagreement(&modules, entry, &checked));
    if !failures.is_empty() {
        return (failures, BTreeSet::new());
    }
    let rules = modules
        .iter()
        .filter(|module| !module.is_standard())
        .flat_map(|module| rules_written(module.ast()))
        .collect();
    let declared = tests_declared(Some(root), &modules);
    let analysis = Analysis {
        lossless: true,
        modules,
        checked: Some(checked),
        found: Vec::new(),
        rules: BTreeSet::new(),
    };
    let failures = match build(case, analysis) {
        Ok(built) => execute(case, &built, declared, bless, peaks),
        Err(error) => vec![format!("does not compile: {error}")],
    };
    (failures, rules)
}

fn check_fix(case: &Case, bless: bool, peaks: &GuestPeaks) -> Outcome {
    let expected = annotated(&case.source);
    let actual: Vec<_> = analyze(case)
        .found
        .iter()
        .map(|(line, level, code)| (*line, (*level).to_string(), (*code).to_string()))
        .collect();
    let mut failures = Vec::new();
    if expected.is_empty() || expected != actual {
        failures.push(format!("expected {expected:?}, found {actual:?}"));
    }
    let module = analyzed_at(&case.name, &case.file, case.source.clone(), case.level);
    let modules = project::with_prelude(vec![module]).expect("the prelude loads");
    let session = Session::from_modules(modules, 0).expect("the program opens");
    let request = CompilerRequest::new(CompilerProfile::default());
    let (fixed, refused) = match session.fix_all_with_request(&request) {
        Ok(fixes) => {
            let fixed = fixes
                .changed
                .into_iter()
                .next()
                .map_or_else(|| case.source.clone(), |module| module.source);
            (fixed, String::new())
        }
        Err(FixError::Refused { code, message }) => (String::new(), format!("{code}: {message}\n")),
        Err(FixError::Compiler(error)) => {
            return (vec![format!("fix failed: {error}")], BTreeSet::new());
        }
    };
    let Golden::Beside(base) = &case.golden else {
        panic!("a fix program keeps its expectations beside it");
    };
    failures.extend(blessed(
        &base.with_extension("fixed"),
        fixed.as_bytes(),
        b"",
        bless,
    ));
    failures.extend(blessed(
        &base.with_extension("stderr"),
        refused.as_bytes(),
        b"",
        bless,
    ));
    let mut written = BTreeSet::new();
    if !fixed.is_empty() {
        let after = Case {
            label: case.label.clone(),
            name: case.name.clone(),
            file: case.file.clone(),
            source: fixed,
            mode: Mode::Check,
            golden: Golden::Recorded(String::new()),
            args: Vec::new(),
            files: BTreeMap::new(),
            directories: BTreeSet::new(),
            stdin: Vec::new(),
            claims: Vec::new(),
            allow: Vec::new(),
            world: SimulationWorld::default(),
            project: None,
            level: case.level,
            to: None,
        };
        let (after_failures, after_written) = check_case(&after, false, peaks);
        failures.extend(
            after_failures
                .into_iter()
                .map(|failure| format!("after the fix: {failure}")),
        );
        written = after_written;
    }
    (failures, written)
}

// A project in an old form: its fixes land in the root package and nowhere else.
fn check_project_fix(root: &Path, bless: bool) -> Outcome {
    let (modules, entry) = project::load_project(root).expect("the project loads");
    let mut expected = Vec::new();
    let mut actual = Vec::new();
    let syntax: Vec<_> = modules
        .iter()
        .map(|module| found_of(&module.source, &module.syntax_diagnostics()))
        .collect();
    let checked = syntax
        .iter()
        .all(Vec::is_empty)
        .then(|| project::check_modules(&modules, entry).expect("the project checks"));
    for (index, module) in modules.iter().enumerate() {
        if module.is_standard() {
            continue;
        }
        let shown = label_of(Path::new(&module.path));
        for (line, level, code) in annotated(&module.source) {
            expected.push((shown.clone(), line, level, code));
        }
        let found = match &checked {
            Some(checked) => found_of(&module.source, &checked.module_tables()[index].diagnostics),
            None => syntax[index].clone(),
        };
        for (line, level, code) in found {
            actual.push((shown.clone(), line, level.to_string(), code.to_string()));
        }
    }
    expected.sort();
    actual.sort();
    let mut failures = Vec::new();
    if expected.is_empty() || expected != actual {
        failures.push(format!("expected {expected:?}, found {actual:?}"));
    }
    let session = Session::open_project(root).expect("the project opens");
    let request = CompilerRequest::new(CompilerProfile::default());
    let fixes = match session.fix_all_with_request(&request) {
        Ok(fixes) => fixes,
        Err(FixError::Refused { code, message }) => {
            return (vec![format!("refused {code}: {message}")], BTreeSet::new());
        }
        Err(FixError::Compiler(error)) => {
            return (vec![format!("fix failed: {error}")], BTreeSet::new());
        }
    };
    for module in modules.iter().filter(|module| module.in_root_package()) {
        let path = Path::new(&module.path);
        let fixed = fixes
            .changed
            .iter()
            .find(|changed| project::same_file(&changed.old_path.to_string_lossy(), &module.path))
            .map_or_else(String::new, |changed| changed.source.clone());
        failures.extend(blessed(
            &path.with_extension("fixed"),
            fixed.as_bytes(),
            b"",
            bless,
        ));
    }
    for changed in &fixes.changed {
        let owned = modules.iter().any(|module| {
            module.in_root_package()
                && project::same_file(&changed.old_path.to_string_lossy(), &module.path)
        });
        if !owned {
            failures.push(format!(
                "fix wrote {}, outside the root package",
                changed.shown
            ));
        }
    }
    let mut withheld: Vec<String> = fixes
        .withheld
        .iter()
        .flat_map(|held| {
            held.diagnostics.iter().map(|diagnostic| {
                format!(
                    "{} in {}: package `{}`\n",
                    diagnostic.code,
                    label_of(Path::new(&held.path)),
                    held.package
                )
            })
        })
        .collect();
    withheld.sort();
    failures.extend(blessed(
        &root.join("withheld.stderr"),
        withheld.concat().as_bytes(),
        b"",
        bless,
    ));
    let mut fixed = Session::open_project(root).expect("the project opens");
    for changed in &fixes.changed {
        let edited = fixed
            .edit(&changed.old_path.to_string_lossy(), &changed.source)
            .expect("the fixed source opens");
        assert!(edited, "{} is not a module of the project", changed.shown);
    }
    let mut held: Vec<(&str, &str)> = fixes
        .withheld
        .iter()
        .flat_map(|held| {
            held.diagnostics
                .iter()
                .map(|diagnostic| (held.path.as_str(), diagnostic.code))
        })
        .collect();
    for shown in fixed.diagnostics().expect("the fixed project checks") {
        let in_dependency = modules.iter().any(|module| {
            !module.in_root_package() && project::same_file(&shown.file, &module.path)
        });
        let withheld_here = held.iter().position(|(path, code)| {
            in_dependency && project::same_file(&shown.file, path) && *code == shown.diagnostic.code
        });
        match withheld_here {
            Some(at) => {
                held.swap_remove(at);
            }
            None => failures.push(format!(
                "after the fix: {}:{}: {}",
                label_of(Path::new(&shown.file)),
                shown.start.line,
                shown.diagnostic.code
            )),
        }
    }
    (failures, BTreeSet::new())
}

// A project at an old level: its root package moves to `to` in one change and then runs as it ran before.
fn check_project_migration(
    case: &Case,
    root: &Path,
    to: Level,
    bless: bool,
    peaks: &GuestPeaks,
) -> Outcome {
    let (mut failures, rules) = check_project(case, root, bless, peaks);
    let (modules, _) = project::load_project(root).expect("the project loads");
    let session = Session::open_project(root).expect("the project opens");
    let request = CompilerRequest::new(CompilerProfile::default());
    let migrated = session.migrate_with_request(&request, to);
    let refusal = match &migrated {
        Ok(_) => String::new(),
        Err(FixError::Refused { code, message }) => normalized(&format!("{code}: {message}\n")),
        Err(FixError::Compiler(error)) => {
            return (vec![format!("migration failed: {error}")], BTreeSet::new());
        }
    };
    failures.extend(blessed(
        &root.join("migration.stderr"),
        refusal.as_bytes(),
        b"",
        bless,
    ));
    let Ok(fixes) = migrated else {
        return (failures, rules);
    };
    for module in modules.iter().filter(|module| module.in_root_package()) {
        let fixed = fixes
            .changed
            .iter()
            .find(|changed| project::same_file(&changed.old_path.to_string_lossy(), &module.path))
            .map_or_else(String::new, |changed| changed.source.clone());
        failures.extend(blessed(
            &Path::new(&module.path).with_extension("fixed"),
            fixed.as_bytes(),
            b"",
            bless,
        ));
    }
    let copy = std::env::temp_dir().join(format!(
        "wizzy-moved-{}-{}",
        std::process::id(),
        case.label.replace(['/', '\\'], "-")
    ));
    let _ = std::fs::remove_dir_all(&copy);
    copy_tree(root, &copy);
    for changed in &fixes.changed {
        let relative = |path: &Path| copy.join(path.strip_prefix(root).expect("a root module"));
        std::fs::remove_file(relative(&changed.old_path)).expect("remove the moved module");
        std::fs::write(relative(&changed.new_path), &changed.source)
            .expect("write the moved module");
    }
    let manifest = read(&root.join("wzi.toml"));
    let moved_manifest =
        wizc::package::with_level(&request, &manifest, to).expect("the manifest names the level");
    std::fs::write(copy.join("wzi.toml"), moved_manifest).expect("write the manifest");
    let moved = Case {
        label: case.label.clone(),
        name: case.name.clone(),
        file: String::new(),
        source: String::new(),
        mode: Mode::Run,
        golden: Golden::Beside(root.join("main")),
        args: Vec::new(),
        files: case.files.clone(),
        directories: case.directories.clone(),
        stdin: case.stdin.clone(),
        claims: Vec::new(),
        allow: case.allow.clone(),
        world: case.world.clone(),
        project: Some(copy.clone()),
        level: to,
        to: None,
    };
    let (after, _) = check_project(&moved, &copy, false, peaks);
    failures.extend(
        after
            .into_iter()
            .map(|failure| format!("after the move: {failure}")),
    );
    let _ = std::fs::remove_dir_all(&copy);
    (failures, rules)
}

fn counts(rule: Rule, mode: Mode) -> bool {
    rule.is_static() || mode == Mode::Run
}

#[test]
fn every_program_behaves_as_recorded() {
    let peaks = GuestPeaks::default();
    let bless = std::env::var_os("WIZZY_BLESS").is_some();
    let cases: Vec<Case> = cases()
        .into_iter()
        .filter(|case| selected(&case.label))
        .collect();
    require_selection(cases.len());
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let exercised = Mutex::new(BTreeSet::new());
    let claimed = Mutex::new(BTreeSet::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(WORKER_STACK)
                .spawn_scoped(scope, || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(case) = cases.get(index) else {
                            break;
                        };
                        let (mut found, written) =
                            catch_unwind(AssertUnwindSafe(|| check_case(case, bless, &peaks)))
                                .unwrap_or_else(|_| {
                                    (
                                        vec!["the compiler or a backend panicked".into()],
                                        BTreeSet::new(),
                                    )
                                });
                        let claims: Vec<_> = case
                            .claims
                            .iter()
                            .map(|rule| (rule, Rule::named(rule)))
                            .collect();
                        for (rule, named) in &claims {
                            match named {
                                None => {
                                    found.push(format!("claims `{rule}`, which is no Core rule"));
                                }
                                Some(named) if !counts(*named, case.mode) => found.push(format!(
                                    "claims `{rule}`, which only a `run` program can exercise"
                                )),
                                Some(_) => {}
                            }
                        }
                        if found.is_empty() {
                            exercised.lock().unwrap().extend(written);
                            claimed
                                .lock()
                                .unwrap()
                                .extend(claims.iter().filter_map(|(_, named)| *named));
                        } else {
                            failures.lock().unwrap().push(format!(
                                "{}:\n  {}",
                                case.label,
                                found.join("\n  ")
                            ));
                        }
                    }
                })
                .expect("corpus worker");
        }
    });
    peaks.report();
    let count = |mode| cases.iter().filter(|case| case.mode == mode).count();
    println!(
        "{} programs: {} run, {} check, {} check-fail, {} fix; {} compared native against the VM",
        cases.len(),
        count(Mode::Run),
        count(Mode::Check),
        count(Mode::CheckFail),
        count(Mode::Fix),
        NATIVE_COMPARED.load(Ordering::Relaxed)
    );
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    if std::env::var_os("WIZZY_CASES").is_some() {
        assert!(
            failures.is_empty(),
            "{}",
            failures.join(
                "
"
            )
        );
        return;
    }
    let named = match_named();
    let exercised = exercised.into_inner().unwrap();
    let unexercised: BTreeSet<_> = named
        .into_iter()
        .filter(|rule| !exercised.contains(rule))
        .map(Rule::id)
        .collect();
    if !unexercised.is_empty() {
        failures.push(format!(
            "no passing corpus program writes what gives meaning to the Core rules {unexercised:?}"
        ));
    }
    let mut claimed = claimed.into_inner().unwrap();
    claimed.extend(oracle::component_core_coverage());
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    claimed.extend(frontend::native_core_coverage());
    let unclaimed: BTreeSet<_> = Rule::ALL
        .iter()
        .filter(|rule| !claimed.contains(*rule) && !UNSUPPORTED_NATIVE.contains(*rule))
        .map(|rule| rule.id())
        .collect();
    if !unclaimed.is_empty() {
        failures.push(format!(
            "no passing corpus program claims the Core rules {unclaimed:?}"
        ));
    }
    failures.extend(oracle_summary());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "benchmarks too slow for a debug run, run by the nightly soak"]
fn every_slow_benchmark_behaves_as_recorded() {
    let peaks = GuestPeaks::default();
    let slow: Vec<Case> = [
        "benchmarks/are-we-fast-yet/soak",
        "benchmarks/benchmarks-game/soak",
    ]
    .into_iter()
    .flat_map(run_cases)
    .collect();
    let failures: Vec<String> = slow
        .iter()
        .flat_map(|case| {
            let (found, _) = check_case(case, false, &peaks);
            found
                .into_iter()
                .map(|failure| format!("{}: {failure}", case.label))
        })
        .collect();
    peaks.report();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "links executables with a toolchain staged by `python3 scripts/toolchain.py <root>` and named by WIZZY_TOOLCHAIN"]
fn every_executable_behaves_as_the_vm() {
    let root = std::env::var_os("WIZZY_TOOLCHAIN").expect(
        "WIZZY_TOOLCHAIN names a toolchain staged by `python3 scripts/toolchain.py <root>`",
    );
    let toolchain = wizgen::Target::host()
        .and_then(|target| wizgen::Toolchain::at(Path::new(&root), target))
        .unwrap_or_else(|error| panic!("{error}"));
    let cases: Vec<Case> = cases()
        .into_iter()
        .filter(|case| selected(&case.label))
        .collect();
    let mut ran = 0;
    let mut refused = Vec::new();
    let mut unlocked = Vec::new();
    let mut failures = Vec::new();
    // A concurrent fork can inherit another worker's writable executable until exec.
    // Keep the link, copy and launch sequence in one process lane.
    for case in cases.iter().filter(|case| runs(case)) {
        match catch_unwind(AssertUnwindSafe(|| executable_against_vm(case, &toolchain))) {
            Ok(Ok(())) => ran += 1,
            Ok(Err(ExecutableError::NoMain)) => {}
            Ok(Err(ExecutableError::Unlocked)) => unlocked.push(case.label.as_str()),
            Ok(Err(ExecutableError::Refused(why))) => {
                refused.push(format!("{}: {why}", case.label));
            }
            Ok(Err(ExecutableError::Failed(why))) => {
                failures.push(format!("{}: {why}", case.label));
            }
            Err(_) => failures.push(format!(
                "{}: the compiler or a backend panicked",
                case.label
            )),
        }
    }
    require_selection(ran + refused.len() + unlocked.len() + failures.len());
    refused.sort();
    println!(
        "{ran} built twice and run as executables; {} refused by the object backend; {} open a library no lock holds",
        refused.len(),
        unlocked.len(),
    );
    for refusal in &refused {
        println!("  refused {refusal}");
    }
    for case in &unlocked {
        println!("  unlocked {case}");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        refused.is_empty(),
        "{} programs failed to build",
        refused.len()
    );
    assert!(ran > 0, "no executable ran");
}

#[derive(Debug)]
enum ExecutableError {
    Refused(String),
    NoMain,
    /// The launch opens a native library the case does not lock, which no executable can link.
    Unlocked,
    Failed(String),
}

impl From<std::io::Error> for ExecutableError {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

fn executable_against_vm(
    case: &Case,
    toolchain: &wizgen::Toolchain,
) -> Result<(), ExecutableError> {
    let world = standalone_world(case, toolchain)?;
    let simulated = ExecutableDriver::Simulation {
        world: Box::new(
            SimulatedWorld::from_driver(
                &host(case, scheduled_by(ScheduleStrategy::Fifo)),
                interp::TEST_SEED,
                ExecutionProfile::default(),
            )
            .map_err(|error| ExecutableError::Failed(error.to_string()))?,
        ),
        seed: interp::TEST_SEED,
    };
    let build = |round| {
        let started = std::time::Instant::now();
        eprintln!("building standalone {} ({round}/2)", case.label);
        let built = built_of(case, case.project.as_deref()).map_err(ExecutableError::Failed)?;
        if built.checked.main_entry().is_none() {
            return Err(ExecutableError::NoMain);
        }
        let mono = mono_of(case, &case.source, &built)
            .map_err(|error| ExecutableError::Failed(format!("no mono image: {error}")))?;
        let launch = derived(&built, &mono);
        if launch.components().is_none()
            && mono
                .bindings
                .iter()
                .any(|site| launch.opens(site.module.0, site.item))
        {
            return Err(ExecutableError::Unlocked);
        }
        eprintln!("linking standalone {} ({round}/2)", case.label);
        let simulated = link_program_with_driver(toolchain, &launch, &mono, &simulated)?;
        let production = match &world {
            None => false,
            Some(StandaloneWorld::Plain) => !launch
                .root()
                .effects()
                .iter()
                .any(|effect| effect.starts_with("net.")),
            Some(StandaloneWorld::Process(..) | StandaloneWorld::Network { .. }) => true,
        };
        let production_launch = if let Some(StandaloneWorld::Network { listeners, .. }) = &world {
            let mut grants = vec!["io".into(), "time".into()];
            for listener in listeners {
                grants.push(format!(
                    "net.connect:127.0.0.1:{}",
                    listener.local_addr()?.port()
                ));
            }
            let allowance = Allowance::parse(&grants, false)
                .map_err(|error| ExecutableError::Failed(error.to_string()))?;
            Launch::derive(&mono, &allowance)
                .map_err(|error| ExecutableError::Failed(format!("loopback launch: {error:?}")))?
        } else {
            launch
        };
        let production = production
            .then(|| link_program(toolchain, &production_launch, &mono))
            .transpose()?;
        eprintln!(
            "built standalone {} ({round}/2) in {:.2}s",
            case.label,
            started.elapsed().as_secs_f64()
        );
        Ok((built, (simulated, production)))
    };
    let (_, first) = build(1)?;
    let (built, second) =
        build(2).map_err(|error| ExecutableError::Failed(format!("second build: {error:?}")))?;
    if first != second {
        return Err(ExecutableError::Failed(format!(
            "two standalone builds differ for {}",
            case.label
        )));
    }
    eprintln!("comparing standalone simulation {}", case.label);
    compare_executable(case, toolchain, &built, &second.0, StandaloneWorld::Plain)?;
    if let Some((production, world)) = second.1.zip(world) {
        eprintln!("comparing standalone production {}", case.label);
        compare_executable(case, toolchain, &built, &production, world)?;
    }
    Ok(())
}

fn link_program(
    toolchain: &wizgen::Toolchain,
    launch: &Launch,
    mono: &Program,
) -> Result<Vec<u8>, ExecutableError> {
    link_program_with_driver(toolchain, launch, mono, &ExecutableDriver::Production)
}

fn link_program_with_driver(
    toolchain: &wizgen::Toolchain,
    launch: &Launch,
    mono: &Program,
    driver: &ExecutableDriver,
) -> Result<Vec<u8>, ExecutableError> {
    let record = wizexec::authority::record::LaunchRecord {
        launch: launch.clone(),
        profile: ExecutionProfile::default(),
    };
    let object = wizgen::object_with_driver(mono, &record, toolchain.target(), driver)
        .map_err(|why| ExecutableError::Refused(refused_classes(&why)))?;
    wizgen::link(toolchain, &object).map_err(ExecutableError::Failed)
}

fn compare_executable(
    case: &Case,
    toolchain: &wizgen::Toolchain,
    built: &Built,
    executable: &[u8],
    world: StandaloneWorld<'_>,
) -> Result<Reported, ExecutableError> {
    let started = std::time::Instant::now();
    eprintln!("running standalone {}", case.label);
    let (program, ran) = run_alone(executable, toolchain.target(), case, world)?;
    eprintln!(
        "ran standalone {} in {:.2}s; comparing with the stage 0 erased VM",
        case.label,
        started.elapsed().as_secs_f64()
    );
    let started = std::time::Instant::now();
    let vm = reported_by_wzi_run(built, case, program);
    eprintln!(
        "ran stage 0 erased VM {} in {:.2}s",
        case.label,
        started.elapsed().as_secs_f64()
    );
    if ran != vm {
        return Err(ExecutableError::Failed(format!(
            "the executable diverged from the VM\n  vm:         {vm:?}\n  executable: {ran:?}"
        )));
    }
    Ok(ran)
}

/// The distinct instruction classes an object refusal lists, or the whole refusal when it lists none.
fn refused_classes(refusal: &str) -> String {
    let classes: BTreeSet<&str> = refusal
        .lines()
        .skip(1)
        .filter_map(|line| line.rsplit_once(": ").map(|(_, class)| class))
        .collect();
    if classes.is_empty() {
        refusal.to_string()
    } else {
        classes.into_iter().collect::<Vec<_>>().join(", ")
    }
}

#[derive(PartialEq, Eq, Debug)]
struct Reported {
    stdout: Vec<u8>,
    stderr: String,
    exit: i32,
}

/// Materialize only the case's relative inputs, never a path outside its fresh working directory.
fn seed_working_directory(directory: &Path, case: &Case) {
    let input = |name: &str| {
        let path = Path::new(name);
        assert!(
            !name.is_empty()
                && path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_))),
            "expected a relative fixture path, got {name:?}"
        );
        directory.join(path)
    };
    std::fs::create_dir(directory).expect("create the working directory");
    for name in &case.directories {
        std::fs::create_dir_all(input(name)).expect("seed a fixture directory");
    }
    for (name, contents) in &case.files {
        let path = input(name);
        std::fs::create_dir_all(path.parent().expect("an input under the working directory"))
            .expect("create the fixture's parents");
        std::fs::write(path, contents).expect("seed a fixture file");
    }
    for name in &case.world.read_only {
        let path = input(name.trim_start_matches('/'));
        let mut permissions = std::fs::metadata(&path)
            .expect("fixture file")
            .permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(path, permissions).expect("make fixture file read-only");
    }
    // A link sits in a real directory and its target climbs only from there before naming its way down, so by
    // induction over the links every one resolves inside the working directory. Names compare without case,
    // as a host whose names ignore case finds them.
    let links: BTreeSet<String> = case
        .world
        .links
        .keys()
        .map(|name| name.trim_start_matches('/').to_lowercase())
        .collect();
    for (name, target) in &case.world.links {
        let name = name.trim_start_matches('/');
        let path = input(name);
        let placed = Path::new(name).ancestors().skip(1).all(|above| {
            !links.contains(&above.to_str().expect("a text fixture path").to_lowercase())
        });
        let mut room = Path::new(name).components().count() - 1;
        let mut descending = false;
        let climbs = Path::new(target).components().all(|part| match part {
            std::path::Component::Normal(_) => {
                descending = true;
                true
            }
            std::path::Component::ParentDir if !descending && room > 0 => {
                room -= 1;
                true
            }
            _ => false,
        });
        assert!(
            placed && climbs,
            "a fixture link could lead outside the working directory: {name:?} -> {target:?}"
        );
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, path).expect("seed a fixture link");
        #[cfg(windows)]
        std::os::windows::fs::symlink_file(target, path).expect("seed a fixture link");
    }
}

/// The case stores the complete simulated argv. A real launch supplies its own argv[0].
fn user_arguments(case: &Case) -> &[String] {
    case.args.get(1..).unwrap_or_default()
}

enum StandaloneWorld<'case> {
    Plain,
    Process(String, Vec<u8>),
    Network {
        listeners: Vec<std::net::TcpListener>,
        action: NetworkAction<'case>,
    },
}

enum NetworkAction<'case> {
    Reply(&'case [u8]),
    Replies(Vec<&'case [String]>),
    AwaitEof,
}

const PARKED_READ_CASE: &str = concat!(
    "crates/wizc/tests/programs/capabilities/",
    "a_read_parked_before_a_revocation_completes_and_the_next_is_denied.wzi",
);
const CANCELLED_READ_CASE: &str = concat!(
    "crates/wizc/tests/programs/capabilities/",
    "a_cancelled_projected_read_closes_its_socket.wzi",
);
const HTTP_HEADERS_CASE: &str = concat!(
    "crates/wizc/tests/programs/http/",
    "a_head_two_parsers_could_read_differently_is_refused.wzi",
);
const REVOCATION_MARKER: &[u8] = b"revoked\n";
const CANCELLATION_MARKER: &[u8] = b"connection closed\nsupervised: cancel the reader\n";
const CANCELLATION_ACK: &str = "finish\n";

fn standalone_world<'case>(
    case: &'case Case,
    toolchain: &wizgen::Toolchain,
) -> Result<Option<StandaloneWorld<'case>>, ExecutableError> {
    let world = &case.world;
    if world.processes.is_empty() && world.network == wizexec::runtime::ScriptedNetwork::default() {
        return Ok(Some(StandaloneWorld::Plain));
    }
    if let [child] = world.processes.as_slice()
        && world.network == wizexec::runtime::ScriptedNetwork::default()
    {
        let Some(name) = child.exe.strip_prefix("./").filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        }) else {
            return Ok(None);
        };
        let [stdout] = child.stdout.as_slice() else {
            return Ok(None);
        };
        if child.code != 0
            || child.pid != 0
            || child.delay_ms != 0
            || child.signal.is_some()
            || !child.stderr.is_empty()
            || !stdout
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b' ')
        {
            return Ok(None);
        }
        let file = format!("{name}{}", toolchain.target().executable_suffix());
        let source =
            format!("import std.io\n\nfn main() uses io {{\n    io.write(\"{stdout}\")\n}}\n");
        let modules = project::with_prelude(vec![analyzed_at(
            name,
            &format!("{name}.wzi"),
            source,
            Level::CURRENT,
        )])
        .map_err(|error| ExecutableError::Failed(error.to_string()))?;
        let checked = project::check_modules(&modules, 0)
            .map_err(|error| ExecutableError::Failed(error.to_string()))?;
        let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
        let mono = vm::compile_mono(&checked, &units)
            .map_err(|error| ExecutableError::Failed(error.to_string()))?;
        let bytes = link_program(toolchain, &Launch::unflagged_for(&mono), &mono)?;
        return Ok(Some(StandaloneWorld::Process(file, bytes)));
    }
    if let [server] = world.network.servers.as_slice()
        && let [response] = server.response.as_slice()
        && world.processes.is_empty()
        && world.network.names.is_empty()
        && world.network.clients.is_empty()
        && case.allow.is_empty()
        && !server.refuse
        && server.delay_ms != 0
        && (1..=16).contains(&response.len())
    {
        let (action, tail) = match case.label.as_str() {
            PARKED_READ_CASE => (NetworkAction::Reply(response.as_bytes()), ""),
            CANCELLED_READ_CASE => (NetworkAction::AwaitEof, CANCELLATION_ACK),
            _ => return Ok(None),
        };
        if case.stdin != format!("{}\n{}\n{tail}", server.address, server.port).as_bytes() {
            return Err(ExecutableError::Failed(
                "the network fixture does not match its recorded input".to_string(),
            ));
        }
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        return Ok(Some(StandaloneWorld::Network {
            listeners: vec![listener],
            action,
        }));
    }
    if case.label == HTTP_HEADERS_CASE
        && world.processes.is_empty()
        && world.network.names.is_empty()
        && world.network.clients.is_empty()
        && case.allow.is_empty()
        && let Some(first) = world.network.servers.first()
    {
        let mut input = format!("{}\n", first.address);
        let mut ports = std::collections::HashSet::new();
        let mut listeners = Vec::new();
        let mut responses = Vec::new();
        for server in &world.network.servers {
            if server.address != first.address
                || !ports.insert(server.port)
                || server.refuse
                || server.delay_ms != 0
            {
                return Err(ExecutableError::Failed(
                    "the network fixture needs distinct, immediate loopback peers".to_string(),
                ));
            }
            input.push_str(&server.port.to_string());
            input.push('\n');
            let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
            listener.set_nonblocking(true)?;
            listeners.push(listener);
            responses.push(server.response.as_slice());
        }
        if case.stdin != input.as_bytes() {
            return Err(ExecutableError::Failed(
                "the network fixture does not match its recorded input".to_string(),
            ));
        }
        return Ok(Some(StandaloneWorld::Network {
            listeners,
            action: NetworkAction::Replies(responses),
        }));
    }
    Ok(None)
}

fn write_executable(path: &Path, bytes: &[u8]) {
    use std::io::Write;

    let mut executable = std::fs::File::create_new(path).expect("a new executable");
    executable.write_all(bytes).expect("write the executable");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .expect("make the executable runnable");
    }
}

/// Run a standalone executable with its recorded inputs, no environment and no `PATH`.
/// Return its path so the VM sees the same argv[0].
fn run_alone(
    executable: &[u8],
    target: wizgen::Target,
    case: &Case,
    world: StandaloneWorld<'_>,
) -> Result<(String, Reported), ExecutableError> {
    use std::io::Write;
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    let directory = std::env::temp_dir().join(format!(
        "wizc-executable-{}-{}",
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&directory).expect("a new directory for the executable");
    let program = directory.join(format!("program{}", target.executable_suffix()));
    write_executable(&program, executable);
    let inputs = directory.join("inputs");
    seed_working_directory(&inputs, case);
    let input = match &world {
        StandaloneWorld::Network { listeners, .. } => {
            let mut input = b"127.0.0.1\n".to_vec();
            for listener in listeners {
                input.extend_from_slice(format!("{}\n", listener.local_addr()?.port()).as_bytes());
            }
            input
        }
        StandaloneWorld::Process(name, bytes) => {
            write_executable(&inputs.join(name), bytes);
            case.stdin.clone()
        }
        StandaloneWorld::Plain => case.stdin.clone(),
    };
    let mut child = std::process::Command::new(&program)
        .args(user_arguments(case))
        .env_clear()
        .current_dir(inputs)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("start the executable");
    let output = match world {
        world @ StandaloneWorld::Network {
            action: NetworkAction::AwaitEof,
            ..
        } => run_scripted(child, world, &input),
        world => {
            let mut stdin = child.stdin.take().expect("the executable's input");
            let feeder = std::thread::spawn(move || {
                let _ = stdin.write_all(&input);
            });
            let output = match world {
                StandaloneWorld::Plain => child.wait_with_output(),
                world => run_scripted(child, world, &[]),
            };
            feeder.join().expect("the input is fed");
            output
        }
    };
    std::fs::remove_dir_all(&directory).expect("remove the executable's directory");
    let output = output?;
    Ok((
        program.display().to_string(),
        Reported {
            stdout: output.stdout,
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            exit: exit_status(output.status),
        },
    ))
}

fn run_scripted(
    mut child: std::process::Child,
    world: StandaloneWorld<'_>,
    input: &[u8],
) -> std::io::Result<std::process::Output> {
    use std::io::{Read, Write};
    use std::time::{Duration, Instant};

    let limit = Duration::from_secs(10);
    let deadline = Instant::now() + limit;
    let mut stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let network = match world {
        StandaloneWorld::Network { listeners, action } => Some((listeners, action)),
        _ => None,
    };
    let marker = match &network {
        Some((_, NetworkAction::Reply(_))) => REVOCATION_MARKER,
        Some((_, NetworkAction::AwaitEof)) => CANCELLATION_MARKER,
        Some((_, NetworkAction::Replies(_))) | None => &[],
    };
    let (seen, wait) = std::sync::mpsc::sync_channel(1);
    std::thread::scope(|threads| {
        let out = threads.spawn(move || {
            let mut bytes = vec![0; marker.len()];
            let read = stdout.read_exact(&mut bytes);
            let _ = seen.send(read.is_ok() && bytes == marker);
            read?;
            stdout.read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        });
        let err = threads.spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes)?;
            Ok::<_, std::io::Error>(bytes)
        });
        let status = (|| {
            if let Some((listeners, action)) = &network {
                if matches!(action, NetworkAction::AwaitEof) {
                    child
                        .stdin
                        .as_mut()
                        .expect("parked executable input")
                        .write_all(input)?;
                }
                if wait.recv_timeout(limit) != Ok(true) {
                    return Err(std::io::Error::other(
                        "the executable did not announce the network reply",
                    ));
                }
                match action {
                    NetworkAction::Reply(response) => {
                        let mut stream = accept_loopback(&listeners[0], deadline)?;
                        stream.set_write_timeout(Some(limit))?;
                        stream.write_all(response)?;
                    }
                    NetworkAction::Replies(responses) => {
                        for (listener, &response) in listeners.iter().zip(responses) {
                            let mut stream = accept_loopback(listener, deadline)?;
                            stream.set_read_timeout(Some(limit))?;
                            stream.set_write_timeout(Some(limit))?;
                            let mut request = Vec::new();
                            while !request.ends_with(b"\r\n\r\n") {
                                if request.len() == 8192 {
                                    return Err(std::io::Error::other(
                                        "the HTTP request is too long",
                                    ));
                                }
                                let mut byte = [0];
                                stream.read_exact(&mut byte)?;
                                request.push(byte[0]);
                            }
                            for chunk in response {
                                stream.write_all(chunk.as_bytes())?;
                            }
                            stream.shutdown(std::net::Shutdown::Write)?;
                        }
                    }
                    NetworkAction::AwaitEof => {
                        let mut stream = accept_loopback(&listeners[0], deadline)?;
                        stream.set_read_timeout(Some(limit))?;
                        if stream.read(&mut [0])? != 0 || child.try_wait()?.is_some() {
                            return Err(std::io::Error::other(
                                "cancellation must close the socket before the executable exits",
                            ));
                        }
                        child
                            .stdin
                            .take()
                            .expect("parked executable input")
                            .write_all(CANCELLATION_ACK.as_bytes())?;
                    }
                }
            }
            loop {
                if let Some(status) = child.try_wait()? {
                    return Ok(status);
                }
                if Instant::now() >= deadline {
                    return Err(std::io::Error::other(
                        "the scripted executable did not finish",
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })();
        if status.is_err() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let stdout = out.join().expect("read stdout");
        let stderr = err.join().expect("read stderr");
        Ok(std::process::Output {
            status: status?,
            stdout: stdout?,
            stderr: stderr?,
        })
    })
}

fn accept_loopback(
    listener: &std::net::TcpListener,
    deadline: std::time::Instant,
) -> std::io::Result<std::net::TcpStream> {
    loop {
        match listener.accept() {
            Ok((stream, peer)) if peer.ip() == std::net::Ipv4Addr::LOCALHOST => return Ok(stream),
            Ok(_) => {
                return Err(std::io::Error::other(
                    "unexpected connection to the fixture",
                ));
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(unix)]
fn exit_status(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status.code().unwrap_or_else(|| {
        128 + status
            .signal()
            .expect("a status without a code has a signal")
    })
}

#[cfg(not(unix))]
fn exit_status(status: std::process::ExitStatus) -> i32 {
    status.code().expect("a Windows process has an exit code")
}

/// What `wzi run` prints of `case` on the VM under FIFO, with `program` as its first argument: the guest's output,
/// then the entry's error and the failure.
fn reported_by_wzi_run(built: &Built, case: &Case, program: String) -> Reported {
    let mut driver = host(case, scheduled_by(ScheduleStrategy::Fifo));
    driver.args = std::iter::once(program)
        .chain(user_arguments(case).iter().cloned())
        .collect();
    let outcome = vm::run_compiled_main(
        &built.program,
        &built.launch,
        &mut driver,
        ExecutionProfile::default(),
    );
    let mut stderr = driver.stderr.clone();
    if let Some(error) = outcome.entry_error {
        stderr.push_str(&error);
        stderr.push('\n');
    }
    if let Some(failure) = outcome.failure {
        stderr.push_str(&failure);
    }
    Reported {
        stdout: driver.stdout.clone(),
        stderr,
        exit: i32::from(outcome.code),
    }
}

/// One run program compiled, or a project loaded from `root`.
fn built_of(case: &Case, root: Option<&Path>) -> Result<Built, String> {
    let (modules, entry) = if let Some(root) = root {
        load_materialized(root)
            .ok_or("its `world` needs a Unix host")?
            .map_err(|error| error.to_string())?
    } else {
        let module = analyzed_at(&case.name, &case.file, case.source.clone(), case.level);
        (
            project::with_prelude(vec![module]).map_err(|error| error.to_string())?,
            0,
        )
    };
    build_modules(case, modules, entry)
}

fn build_modules(case: &Case, modules: Vec<ModuleData>, entry: usize) -> Result<Built, String> {
    let checked = project::check_modules(&modules, entry).map_err(|error| error.to_string())?;
    build(
        case,
        Analysis {
            lossless: true,
            modules,
            checked: Some(checked),
            found: Vec::new(),
            rules: BTreeSet::new(),
        },
    )
}

/// Every `sample`th run program and project, and `check` of each across the worker threads.
fn on_workers(
    cases: &[Case],
    sample: usize,
    check: impl Fn(&Case) -> Vec<String> + Sync,
) -> Vec<String> {
    on_workers_where(cases, sample, runs, check)
}

/// Whether the recorded comparison runs `case`'s `main`: a run program, or a run project that loads; a project
/// refused before it loads is compared as its refusal and has no run for another mode to vary.
fn runs(case: &Case) -> bool {
    case.mode == Mode::Run
        && case
            .project
            .as_deref()
            .is_none_or(|root| matches!(load_materialized(root), Some(Ok(_))))
}

/// `on_workers` over the cases `keep` keeps.
fn on_workers_where(
    cases: &[Case],
    sample: usize,
    keep: impl Fn(&Case) -> bool,
    check: impl Fn(&Case) -> Vec<String> + Sync,
) -> Vec<String> {
    let sampled: Vec<&Case> = cases
        .iter()
        .filter(|case| keep(case))
        .step_by(sample)
        .collect();
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(WORKER_STACK)
                .spawn_scoped(scope, || {
                    while let Some(case) = sampled.get(next.fetch_add(1, Ordering::Relaxed)) {
                        let found = catch_unwind(AssertUnwindSafe(|| check(case)))
                            .unwrap_or_else(|_| vec!["the compiler or a backend panicked".into()]);
                        failures.lock().unwrap().extend(
                            found
                                .into_iter()
                                .map(|failure| format!("{}: {failure}", case.label)),
                        );
                    }
                })
                .expect("corpus worker");
        }
    });
    let mut failures = failures.into_inner().unwrap();
    failures.sort();
    failures
}

#[test]
fn the_prelude_holds_itself_to_the_corpus_standard() {
    let mut modules = project::with_prelude(Vec::new()).unwrap();
    let module = modules.pop().expect("the compiler supplies its prelude");
    assert!(module.is_prelude());
    let source = module.source.clone();
    let syntax = module.syntax_diagnostics();
    assert!(syntax.is_empty(), "{syntax:?}");
    let session = wizc::api::Session::from_modules(vec![module], 0).unwrap();
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(
        wizc::fmt::format(&source).as_deref(),
        Ok(source.as_str()),
        "the prelude is not in canonical format"
    );
}

// More fixes than any alignment window holds, around an error the file already had and keeps.
#[test]
fn a_fix_of_any_size_keeps_the_error_the_file_already_had() {
    use std::fmt::Write as _;
    let mut source = String::from("pub effect ledger\n\n");
    for index in 0..300 {
        write!(
            source,
            "pub fn say{index}() {{\n    print(\"{index}\")\n}}\n\n"
        )
        .unwrap();
        if index == 150 {
            source.push_str("fn booked() uses io, ledger {\n    say0()\n}\n\n");
        }
    }
    source.push_str("fn main() uses io {\n    say0()\n}\n");
    let module = analyzed_at("main", "main.wzi", source, Level::CURRENT);
    let modules = project::with_prelude(vec![module]).expect("the prelude loads");
    let session = Session::from_modules(modules, 0).expect("the program opens");
    let request = CompilerRequest::new(CompilerProfile::default());
    let fixes = session
        .fix_all_with_request(&request)
        .expect("every fix applies");
    let fixed = &fixes.changed.first().expect("the module is fixed").source;
    assert!(
        fixed.contains("pub fn say0() uses io {") && fixed.contains("pub fn say299() uses io {")
    );
}

// Rename at a binding's name and at a member's label edits what the program wrote, not the wrappers.
#[test]
fn a_rename_over_a_binding_edits_what_was_written() {
    let root = repo().join("crates/wizc/tests/programs/projects/wrapper_names");
    let session = Session::open_project(&root).expect("the project opens");
    let main = session
        .modules
        .iter()
        .find(|module| module.path.ends_with("main.wzi"))
        .expect("a main module");
    for (at, new_name, count) in [("meter from", "gauge", 3), ("calc: 40", "amount", 2)] {
        let offset = main.source.find(at).expect("the anchor") as u32;
        let change = session
            .rename(&main.path, offset, new_name)
            .expect("the rename applies");
        let edits: Vec<_> = change
            .edits
            .iter()
            .flat_map(|file| &file.edits)
            .map(|edit| edit.replacement.as_str())
            .collect();
        assert_eq!(edits, vec![new_name; count]);
    }
}
