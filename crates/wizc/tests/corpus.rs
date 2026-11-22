//! Every Wizzy program the repository ships, run as data.
//!
//! A program's first line may be a mode header: `// run` (the default), `// check` (must check clean, is not run)
//! or `// check-fail`. A `run` program passes every `test` block it declares on the VM and, when it has a `main`,
//! runs it on the VM and on the native tier, which must agree; that run's stdout, stderr and exit code are compared
//! with `<name>.stdout`, `.stderr` and `.exit` beside it (an absent file means empty output and exit 0).
//! A `check-fail` program names its diagnostics inline, `//~ ERROR <code>` on the offending line or
//! `//~^ ERROR <code>` on the line below it; only severity, code and line are compared.
//! A `fix` program is in an old form: it names its diagnostics as `check-fail` does, and what `wzi fix` makes of it
//! is compared with `<name>.fixed` beside it, which must then check clean, or a refusal with `<name>.stderr`.
//! A directory with a `wzi.toml` is a project: every module must check clean and be canonical, and the project runs
//! as a `run` program does, with its expected output beside the manifest. A fix project's fixed modules must check
//! clean, and its dependencies may show only the diagnostics whose fixes were withheld.
//! The comment lines that open a program may seed its run, `// file: <path> <contents>`,
//! `// directories: <path>, ...` and `// stdin: <bytes>` (each line's bytes in order, with `\n`, `\r`, `\t`, `\\`
//! and `\xNN` escapes), and claim the Core rules it exercises, `// rules: <id>, ...`. Standard output is compared
//! as bytes.
//! A program under `programs/levels/<level>/` is read at that language level, and a project there at the level
//! its manifest names; a fix project whose `src/main.wzi` opens with `// to: <level>` is migrated to that level
//! instead of fixed, its moved modules compared with `.fixed`, a refusal with `migration.stderr`, and the moved
//! project then run against the same expected output at its new level. A project that does not load is compared
//! as a run whose stderr is the refusal and whose exit is 1.
//! `WIZZY_BLESS=1` rewrites the expected output files.
//! Every program reaches the VM through its WIR-M image. A sample of the run programs, and every one in the soak, must
//! compile to the same image twice, a project's second time from another checkout. Likewise a sample's `main` must run
//! alike with frame reuse off and as unoptimized native code, and a sample of the concurrent programs must hold
//! under PCT schedules: no host panic, nothing left open or live that the FIFO run does not leave, and an exact replay.
//!
//! Core (`docs/formal/core.md`) is held two ways. An exhaustive match names, for every variant of every AST enum,
//! the rules that give it meaning, and each rule it names must be written in a passing program. `CORE_RULES` lists
//! every rule id, and each must be claimed by a passing program, a static `S-` rule in any mode and every other
//! only by a `run` program or project, unless `RUST_TESTED` names the Rust test that reaches it instead. That a
//! claiming program shows its rule's behaviour is reviewed, not tested.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;
use wizc::api::{FixError, Session};
use wizc::ast::ForeignKind::{Binding, Component};
use wizc::ast::{
    self, Align, BinOp, ExprKind, FmtKind, ForeignDef, Item, LoopKind, MatchSource, MemberKind,
    PatKind, StmtKind, StrPart, TypeRefKind, UnOp,
};
use wizc::authority::Launch;
use wizc::check::Checked;
use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::diagnostics::{Diagnostic, Severity};
use wizc::execution::ExecutionProfile;
use wizc::interp;
use wizc::level::Level;
use wizc::native::NativeProgram;
use wizc::project::{self, ModuleData};
use wizc::runtime::{ScheduleStrategy, SimulationDriver};
use wizc::syntax;
use wizc::vm::{self, NativeTier, Program, image};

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
    project: Option<PathBuf>,
    level: Level,
    to: Option<Level>,
}

type Found = (usize, &'static str, &'static str);

type Outcome = (Vec<String>, BTreeSet<&'static str>);

const CORE_RULES: &[&str] = &[
    "G-PROGRAM",
    "G-TYPE",
    "G-SUMMARY",
    "G-EVIDENCE",
    "G-PLACE",
    "G-VALUE",
    "G-PATTERN",
    "G-TERM",
    "G-SIGNAL",
    "G-MACHINE",
    "S-TRAITS",
    "S-JUDGMENT",
    "S-VALUE",
    "S-BIND",
    "S-CLOSE",
    "S-CONTROL",
    "S-CLOSURE",
    "S-CALL",
    "S-PRIMITIVE",
    "S-SPAWN",
    "S-SCOPE",
    "S-SUPERVISE",
    "S-MARK",
    "S-CONFORM",
    "S-ENTAIL",
    "S-DERIVE",
    "S-BINDING",
    "S-COMPONENT",
    "S-USES",
    "S-AMBIENT",
    "S-FREE",
    "S-READS",
    "S-OVERLAP",
    "S-CLEANUP-PLAN",
    "P-PURE",
    "P-BYTES",
    "P-DRIVER",
    "P-HOST",
    "P-NATIVE",
    "P-CAP",
    "P-COMPONENT",
    "P-NET",
    "P-PROCESS",
    "P-SECRET",
    "E-ROOT",
    "E-PROGRAM",
    "E-REQUIRE",
    "E-DERIVE",
    "E-TYPE",
    "E-PATTERN",
    "E-PLACE",
    "E-EXPR",
    "E-STMT",
    "E-SUGAR",
    "R-CONTEXT",
    "R-LOCAL",
    "R-MAP",
    "R-CONTROL",
    "R-CALL",
    "R-CONST",
    "R-CLEAN",
    "R-UNWIND",
    "R-DROP",
    "R-SCHEDULE",
    "R-SPAWN",
    "R-JOIN",
    "R-SCOPE",
    "R-CHILD-FAIL",
    "R-CANCEL",
    "R-DEADLOCK",
    "R-SUPERVISE",
    "R-DOMAIN-FAIL",
    "R-RESTART",
    "R-DIRTY",
    "R-CHANNEL",
    "R-SEND",
    "R-RECEIVE",
    "R-CLOSE-CHANNEL",
    "R-TERMINATE",
    "R-MAIN",
];

// A native library's callbacks run only in production, which no corpus program reaches.
const RUST_TESTED: &[(&str, &str)] = &[
    ("G-EVIDENCE", "crates/wizc/tests/native_binding.rs"),
    ("R-DIRTY", "crates/wizc/tests/native_binding.rs"),
];

macro_rules! core_rules {
    ($rules:ident, $named:ident, $ty:ty, { $($pattern:pat => [$($rule:literal),+]),+ $(,)? }) => {
        fn $rules(value: &$ty) -> &'static [&'static str] {
            match value {
                $($pattern => &[$($rule),+]),+
            }
        }

        const $named: &[&str] = &[$($($rule),+),+];
    };
}

core_rules!(item_rules, ITEM_RULES, Item, {
    Item::Import(..) => ["E-PROGRAM"],
    Item::Struct(..) | Item::Enum(..) => ["E-PROGRAM", "S-TRAITS"],
    Item::Fn(..) => ["E-PROGRAM", "S-USES", "R-CALL"],
    Item::Const(..) => ["E-PROGRAM", "R-CONST"],
    Item::Test(..) => ["E-PROGRAM", "E-ROOT"],
    Item::Effect(..) => ["E-PROGRAM", "G-SUMMARY"],
    Item::Interface(..) => ["E-PROGRAM", "S-CONFORM"],
    Item::Conform(..) => ["S-CONFORM", "S-ENTAIL", "E-REQUIRE"],
    Item::Foreign(ForeignDef { kind: Binding, .. }) => ["S-BINDING", "P-NATIVE"],
    Item::Foreign(ForeignDef { kind: Component, .. }) => ["S-COMPONENT", "P-COMPONENT"],
});

core_rules!(member_rules, MEMBER_RULES, MemberKind, {
    MemberKind::Fn => ["G-EVIDENCE"],
    MemberKind::Import => ["S-COMPONENT", "P-COMPONENT"],
    MemberKind::Resource => ["S-COMPONENT"],
});

core_rules!(expr_rules, EXPR_RULES, ExprKind, {
    ExprKind::Missing(..) | ExprKind::Hole => ["E-EXPR", "S-MARK"],
    ExprKind::Break | ExprKind::Continue | ExprKind::Return(..) => ["E-EXPR", "R-CONTROL"],
    ExprKind::Int(..) | ExprKind::Float(..) | ExprKind::Bool(..) => ["E-EXPR", "S-VALUE"],
    ExprKind::Str(..) => ["E-EXPR", "E-SUGAR", "P-PURE"],
    ExprKind::Name(..) | ExprKind::Field { .. } => ["E-EXPR", "E-PLACE"],
    ExprKind::MethodCall { .. } => ["E-EXPR", "E-SUGAR", "S-CALL", "R-CALL"],
    ExprKind::Call { .. } => ["E-EXPR", "S-CALL", "R-CALL"],
    ExprKind::Index { .. } => ["E-EXPR", "E-PLACE", "P-PURE"],
    ExprKind::Range { .. } | ExprKind::Chain { .. } => ["E-EXPR"],
    ExprKind::Unary { .. } | ExprKind::Binary { .. } => ["E-EXPR"],
    ExprKind::If { .. } => ["E-EXPR", "S-CONTROL", "R-CONTROL"],
    ExprKind::Match { .. } => ["E-EXPR"],
    ExprKind::Block(..) => ["E-EXPR", "R-CLEAN"],
    ExprKind::Closure { .. } => ["E-EXPR", "S-CLOSURE"],
    ExprKind::Try(..) => ["E-EXPR", "S-ENTAIL"],
    ExprKind::Spawn(..) => ["E-EXPR", "S-SPAWN", "R-SPAWN"],
    ExprKind::Scope { .. } => ["E-EXPR", "S-SCOPE", "R-SCOPE"],
    ExprKind::Supervise { .. } => ["E-EXPR", "S-SUPERVISE", "R-SUPERVISE"],
    ExprKind::List(..) | ExprKind::Tuple(..) => ["E-EXPR", "E-SUGAR"],
    ExprKind::MapLit(..) => ["E-EXPR", "R-MAP"],
});

core_rules!(str_part_rules, STR_PART_RULES, StrPart, {
    StrPart::Text(..) => ["S-VALUE"],
    StrPart::Hole { format: None, .. } => ["P-PURE", "S-TRAITS"],
    StrPart::Hole { format: Some(..), .. } => ["E-SUGAR", "P-PURE"],
});

core_rules!(align_rules, ALIGN_RULES, Align, {
    Align::Left | Align::Right | Align::Center => ["E-SUGAR", "P-PURE"],
});

core_rules!(fmt_kind_rules, FMT_KIND_RULES, FmtKind, {
    FmtKind::HexLower
    | FmtKind::HexUpper
    | FmtKind::Binary
    | FmtKind::Scientific
    | FmtKind::Percent => ["E-SUGAR", "P-PURE"],
});

core_rules!(match_source_rules, MATCH_SOURCE_RULES, MatchSource, {
    MatchSource::Match | MatchSource::IfLet { .. } => ["G-PATTERN", "S-CONTROL", "R-CONTROL"],
    MatchSource::WhileLet => ["E-STMT", "G-PATTERN", "R-CONTROL"],
});

core_rules!(unop_rules, UNOP_RULES, UnOp, {
    UnOp::Neg | UnOp::Not | UnOp::BitNot => ["E-EXPR", "P-PURE"],
});

core_rules!(binop_rules, BINOP_RULES, BinOp, {
    BinOp::Add
    | BinOp::Sub
    | BinOp::Mul
    | BinOp::Div
    | BinOp::Rem
    | BinOp::BitAnd
    | BinOp::BitOr
    | BinOp::BitXor
    | BinOp::Shl
    | BinOp::Shr
    | BinOp::Eq
    | BinOp::Ne
    | BinOp::Lt
    | BinOp::Le
    | BinOp::Gt
    | BinOp::Ge => ["E-EXPR", "P-PURE"],
    BinOp::And | BinOp::Or => ["E-EXPR", "S-CONTROL", "R-CONTROL"],
    BinOp::OrElse => ["E-EXPR", "G-PATTERN", "S-CONTROL", "R-CONTROL"],
});

core_rules!(stmt_rules, STMT_RULES, StmtKind, {
    StmtKind::RejectedFunction(..) => ["E-STMT", "S-MARK"],
    StmtKind::Let { .. } | StmtKind::Assign { .. } => ["E-STMT", "S-BIND"],
    StmtKind::Expr(..) | StmtKind::Assert { .. } => ["E-STMT"],
    StmtKind::Loop(LoopKind::Iter { .. }) => ["E-STMT", "S-CONTROL", "R-CONTROL"],
    StmtKind::Loop(LoopKind::While { .. } | LoopKind::Infinite { .. }) => ["E-STMT", "R-CONTROL"],
});

core_rules!(pat_rules, PAT_RULES, PatKind, {
    PatKind::Missing(..) => ["E-PATTERN", "S-MARK"],
    PatKind::Wildcard(..)
    | PatKind::Path { .. }
    | PatKind::Tuple(..)
    | PatKind::LitInt(..)
    | PatKind::LitBool(..)
    | PatKind::LitStr(..)
    | PatKind::Range { .. }
    | PatKind::Or(..) => ["E-PATTERN", "G-PATTERN"],
});

core_rules!(type_rules, TYPE_RULES, TypeRefKind, {
    TypeRefKind::Missing => ["E-TYPE", "S-MARK"],
    TypeRefKind::Path { .. }
    | TypeRefKind::Tuple(..)
    | TypeRefKind::Optional(..) => ["E-TYPE", "G-TYPE"],
    TypeRefKind::Fn { .. } => ["E-TYPE", "G-TYPE", "S-CLOSURE"],
});

fn rules_written(module: &ast::Module) -> BTreeSet<&'static str> {
    let written = |span| !module.is_derived_span(span) && !module.is_wrapped_span(span);
    let mut rules = BTreeSet::new();
    for item in module.written_items() {
        rules.extend(item_rules(item));
        if let Item::Foreign(foreign) = item {
            for member in &foreign.members {
                rules.extend(member_rules(&member.kind));
                for method in &member.methods {
                    rules.extend(member_rules(&method.kind));
                }
            }
        }
    }
    for expr in module.exprs.iter().filter(|expr| written(expr.span)) {
        rules.extend(expr_rules(&expr.kind));
        match &expr.kind {
            ExprKind::Block(block) => {
                for statement in &block.statements {
                    rules.extend(stmt_rules(&statement.kind));
                    if let StmtKind::Assign { op: Some(op), .. } = &statement.kind {
                        rules.extend(binop_rules(op));
                    }
                }
            }
            ExprKind::Str(parts) => {
                for part in parts {
                    rules.extend(str_part_rules(part));
                    if let StrPart::Hole {
                        format: Some(spec), ..
                    } = part
                    {
                        rules.extend(spec.align.iter().flat_map(align_rules));
                        rules.extend(spec.kind.iter().flat_map(fmt_kind_rules));
                    }
                }
            }
            ExprKind::Unary { op, .. } => rules.extend(unop_rules(op)),
            ExprKind::Binary { op, .. } => rules.extend(binop_rules(op)),
            ExprKind::Chain { ops, .. } => rules.extend(ops.iter().flat_map(binop_rules)),
            ExprKind::Match { source, .. } => rules.extend(match_source_rules(source)),
            _ => {}
        }
    }
    for pat in module.pats.iter().filter(|pat| written(pat.span)) {
        rules.extend(pat_rules(&pat.kind));
    }
    for ty in module.types.iter().filter(|ty| written(ty.span)) {
        rules.extend(type_rules(&ty.kind));
    }
    rules
}

fn match_named() -> Vec<&'static str> {
    [
        ITEM_RULES,
        MEMBER_RULES,
        EXPR_RULES,
        STR_PART_RULES,
        ALIGN_RULES,
        FMT_KIND_RULES,
        MATCH_SOURCE_RULES,
        UNOP_RULES,
        BINOP_RULES,
        STMT_RULES,
        PAT_RULES,
        TYPE_RULES,
    ]
    .concat()
}

struct Analysis {
    lossless: bool,
    modules: Vec<ModuleData>,
    checked: Option<Checked>,
    found: Vec<Found>,
    rules: BTreeSet<&'static str>,
}

struct Built {
    modules: Vec<ModuleData>,
    checked: Checked,
    program: Program,
}

#[derive(PartialEq, Eq, Debug)]
struct Observed {
    stdout: Vec<u8>,
    stderr: String,
    exit: u8,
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
    let root = repo().display().to_string();
    text.replace("\r\n", "\n")
        .replace(
            &format!("toolchain {}", env!("CARGO_PKG_VERSION")),
            "toolchain <toolchain>",
        )
        .replace(&format!("reads {}", Level::listed()), "reads <levels>")
        .replace(&root, "<repo>")
        .replace(&root.replace('\\', "/"), "<repo>")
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
    files: BTreeMap<String, Vec<u8>>,
    directories: BTreeSet<String>,
    stdin: Vec<u8>,
    claims: Vec<String>,
    to: Option<Level>,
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
    for line in source.lines() {
        let Some(comment) = line.strip_prefix("//") else {
            break;
        };
        let comment = comment.trim();
        if let Some(rules) = comment.strip_prefix("rules:") {
            header.claims.extend(listed(rules));
        } else if let Some(level) = comment.strip_prefix("to:") {
            header.to = Some(
                Level::parse(level.trim())
                    .unwrap_or_else(|| panic!("`// to: {}` names no level", level.trim())),
            );
        } else if let Some(stdin) = line.strip_prefix("// stdin: ") {
            header.stdin.extend(unescaped(stdin));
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
    header
}

fn label_of(path: &Path) -> String {
    path.strip_prefix(repo())
        .unwrap_or(path)
        .display()
        .to_string()
        .replace('\\', "/")
}

fn program_case(path: &Path, mode: Option<Mode>, golden: Golden, args: Vec<String>) -> Case {
    let stem = path.file_stem().unwrap().to_string_lossy().to_string();
    let source = read(path);
    let Header {
        files,
        directories,
        stdin,
        claims,
        to,
    } = header(&source);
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
                files,
                directories,
                stdin,
                claims,
                to,
            } = header(&main);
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
    for path in wzi_files(&repo().join("generated/problems"), false) {
        cases.push(program_case(
            &path,
            Some(Mode::Run),
            Golden::Beside(path.with_extension("")),
            Vec::new(),
        ));
    }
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
    let root = repo().display().to_string();
    text.replace(&root, "<repo>")
        .replace(&root.replace('\\', "/"), "<repo>")
        .into_bytes()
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

fn build(analysis: Analysis) -> Result<Built, String> {
    let checked = analysis.checked.expect("a program that checks");
    let units: Vec<_> = analysis
        .modules
        .iter()
        .map(|module| module.unit())
        .collect();
    let program = vm::compile(&checked, &units).map_err(|error| error.to_string())?;
    drop(units);
    Ok(Built {
        modules: analysis.modules,
        checked,
        program,
    })
}

#[derive(Clone, Copy)]
enum Engine<'program> {
    Vm,
    /// The VM on a program compiled already, which a sweep may have altered.
    Compiled(&'program Program),
    Native(&'program Program, &'program NativeProgram),
}

/// A simulated host with the case's arguments, files and input.
fn host(case: &Case, mut driver: SimulationDriver) -> SimulationDriver {
    driver.roots.insert("/".to_string());
    driver.args.clone_from(&case.args);
    driver.files.clone_from(&case.files);
    driver.directories.clone_from(&case.directories);
    driver.stdin = case.stdin.iter().copied().collect();
    driver
}

fn scheduled_by(strategy: ScheduleStrategy) -> SimulationDriver {
    let mut driver =
        SimulationDriver::with_profile(interp::eval::TEST_SEED, ExecutionProfile::default());
    driver.strategy = strategy;
    driver
}

fn observe(built: &Built, case: &Case, engine: Engine<'_>) -> Observed {
    run_on(
        built,
        engine,
        &mut host(case, scheduled_by(ScheduleStrategy::Fifo)),
    )
}

fn run_on(built: &Built, engine: Engine<'_>, driver: &mut SimulationDriver) -> Observed {
    let units: Vec<_> = built.modules.iter().map(|module| module.unit()).collect();
    let launch = Launch::unflagged_for(&built.program);
    let profile = ExecutionProfile::default();
    let outcome = catch_unwind(AssertUnwindSafe(|| match engine {
        Engine::Vm => vm::run_main_on(&built.checked, &units, &launch, driver, profile, None),
        Engine::Compiled(program) => vm::run_compiled_main(program, &launch, driver, profile),
        Engine::Native(program, native) => vm::run_main_on(
            &built.checked,
            &units,
            &launch,
            driver,
            profile,
            Some(NativeTier { program, native }),
        ),
    }));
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
    Observed {
        stdout: driver.stdout.clone(),
        stderr,
        exit,
    }
}

static NATIVE_COMPARED: AtomicUsize = AtomicUsize::new(0);

fn tests_declared(modules: &[ModuleData]) -> usize {
    modules
        .iter()
        .filter(|module| module.in_root_package())
        .flat_map(|module| module.ast().written_items())
        .filter(|item| matches!(item, Item::Test(..)))
        .count()
}

fn check_case(case: &Case, bless: bool) -> Outcome {
    if let Some(root) = &case.project {
        return match (case.mode, case.to) {
            (Mode::Fix, Some(to)) => check_project_migration(case, root, to, bless),
            (Mode::Fix, None) => check_project_fix(root, bless),
            _ => check_project(case, root, bless),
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
        return check_fix(case, bless);
    }
    let written = analysis
        .rules
        .iter()
        .copied()
        .filter(|rule| case.mode == Mode::Run || rule.starts_with("S-"))
        .collect();
    if case.mode == Mode::CheckFail {
        let expected = annotated(&case.source);
        let actual: Vec<_> = analysis
            .found
            .iter()
            .map(|(line, level, code)| (*line, (*level).to_string(), (*code).to_string()))
            .collect();
        let failures = if expected.is_empty() || expected != actual {
            vec![format!("expected {expected:?}, found {actual:?}")]
        } else {
            Vec::new()
        };
        return (failures, written);
    }
    if !analysis.found.is_empty() {
        return (
            vec![format!("unexpected diagnostics {:?}", analysis.found)],
            written,
        );
    }
    if let Some(failure) = canonical_failure(&case.source, case.level) {
        return (vec![failure], written);
    }
    if case.mode == Mode::Check {
        return (Vec::new(), written);
    }
    let declared = tests_declared(&analysis.modules);
    let failures = match build(analysis) {
        Ok(built) => execute(case, &built, declared, bless),
        Err(error) => vec![format!("does not compile: {error}")],
    };
    (failures, written)
}

fn execute(case: &Case, built: &Built, declared: usize, bless: bool) -> Vec<String> {
    let units: Vec<_> = built.modules.iter().map(|module| module.unit()).collect();
    let tests = vm::run_tests(&built.checked, &units, interp::eval::TEST_SEED, None)
        .expect("program is executable");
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
    let vm = observe(built, case, Engine::Vm);
    failures.extend(compare(case, &vm, bless));
    match NativeProgram::compile(&built.program) {
        Ok(native) => {
            NATIVE_COMPARED.fetch_add(1, Ordering::Relaxed);
            let native = observe(built, case, Engine::Native(&built.program, &native));
            if native != vm {
                failures.push(format!(
                    "native run diverged\n  vm:     {vm:?}\n  native: {native:?}"
                ));
            }
        }
        Err(error) => failures.push(format!("native lowering failed: {error}")),
    }
    failures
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

fn check_project(case: &Case, root: &Path, bless: bool) -> Outcome {
    let (modules, entry) = match project::load_project(root) {
        Ok(loaded) => loaded,
        Err(error) => {
            let refused = Observed {
                stdout: Vec::new(),
                stderr: format!("{error}\n"),
                exit: 1,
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
    if !failures.is_empty() {
        return (failures, BTreeSet::new());
    }
    let rules = modules
        .iter()
        .filter(|module| !module.is_standard())
        .flat_map(|module| rules_written(module.ast()))
        .collect();
    let level = modules
        .iter()
        .find(|module| module.in_root_package())
        .map_or(Level::CURRENT, ModuleData::level);
    let analysis = Analysis {
        lossless: true,
        modules,
        checked: Some(checked),
        found: Vec::new(),
        rules: BTreeSet::new(),
    };
    let declared = project_tests_declared(root, level);
    let failures = match build(analysis) {
        Ok(built) => execute(case, &built, declared, bless),
        Err(error) => vec![format!("does not compile: {error}")],
    };
    (failures, rules)
}

fn check_fix(case: &Case, bless: bool) -> Outcome {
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
            project: None,
            level: case.level,
            to: None,
        };
        let (after_failures, after_written) = check_case(&after, false);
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
fn check_project_migration(case: &Case, root: &Path, to: Level, bless: bool) -> Outcome {
    let (mut failures, rules) = check_project(case, root, bless);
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
        project: Some(copy.clone()),
        level: to,
        to: None,
    };
    let (after, _) = check_project(&moved, &copy, false);
    failures.extend(
        after
            .into_iter()
            .map(|failure| format!("after the move: {failure}")),
    );
    let _ = std::fs::remove_dir_all(&copy);
    (failures, rules)
}

fn counts(rule: &str, mode: Mode) -> bool {
    rule.starts_with("S-") || mode == Mode::Run
}

#[test]
fn every_program_behaves_as_recorded() {
    let bless = std::env::var_os("WIZZY_BLESS").is_some();
    let cases = cases();
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let exercised = Mutex::new(BTreeSet::new());
    let claimed = Mutex::new(BTreeSet::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .spawn_scoped(scope, || {
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(case) = cases.get(index) else {
                            break;
                        };
                        let (mut found, written) =
                            catch_unwind(AssertUnwindSafe(|| check_case(case, bless)))
                                .unwrap_or_else(|_| {
                                    (
                                        vec!["the compiler or a backend panicked".into()],
                                        BTreeSet::new(),
                                    )
                                });
                        for rule in &case.claims {
                            if !CORE_RULES.contains(&rule.as_str()) {
                                found.push(format!("claims `{rule}`, which is no Core rule"));
                            } else if !counts(rule, case.mode) {
                                found.push(format!(
                                    "claims `{rule}`, which only a `run` program can exercise"
                                ));
                            }
                        }
                        if found.is_empty() {
                            exercised.lock().unwrap().extend(written);
                            claimed.lock().unwrap().extend(case.claims.iter().cloned());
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
    let named = match_named();
    let unlisted: BTreeSet<_> = named
        .iter()
        .chain(RUST_TESTED.iter().map(|(rule, _)| rule))
        .filter(|rule| !CORE_RULES.contains(*rule))
        .collect();
    if !unlisted.is_empty() {
        failures.push(format!("`CORE_RULES` does not list {unlisted:?}"));
    }
    let exercised = exercised.into_inner().unwrap();
    let unexercised: BTreeSet<_> = named
        .into_iter()
        .filter(|rule| !exercised.contains(rule))
        .collect();
    if !unexercised.is_empty() {
        failures.push(format!(
            "no passing corpus program writes what gives meaning to the Core rules {unexercised:?}"
        ));
    }
    let claimed = claimed.into_inner().unwrap();
    let unclaimed: BTreeSet<_> = CORE_RULES
        .iter()
        .filter(|rule| {
            !claimed.contains(**rule) && !RUST_TESTED.iter().any(|(tested, _)| tested == *rule)
        })
        .collect();
    if !unclaimed.is_empty() {
        failures.push(format!(
            "no passing corpus program claims the Core rules {unclaimed:?}"
        ));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// One run program compiled, or a project loaded from `root`.
fn built_of(case: &Case, root: Option<&Path>) -> Result<Built, String> {
    let (modules, entry) = if let Some(root) = root {
        project::load_project(root).map_err(|error| error.to_string())?
    } else {
        let module = analyzed_at(&case.name, &case.file, case.source.clone(), case.level);
        (
            project::with_prelude(vec![module]).map_err(|error| error.to_string())?,
            0,
        )
    };
    let checked = project::check_modules(&modules, entry).map_err(|error| error.to_string())?;
    build(Analysis {
        lossless: true,
        modules,
        checked: Some(checked),
        found: Vec::new(),
        rules: BTreeSet::new(),
    })
}

/// The image of one run program, or of a project loaded from `root`.
fn image_of(case: &Case, root: Option<&Path>) -> Result<Vec<u8>, String> {
    image::encode(&built_of(case, root)?.program).map_err(|error| error.to_string())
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

/// Two compilations of a program, the second of a project from another checkout, give one image.
fn one_image(case: &Case) -> Option<String> {
    // A project that is refused before it loads holds its refusal in the run test and has no image.
    if case
        .project
        .as_deref()
        .is_some_and(|root| project::load_project(root).is_err())
    {
        return None;
    }
    let first = image_of(case, case.project.as_deref());
    let second = match &case.project {
        Some(root) => {
            let checkout = std::env::temp_dir()
                .join(format!("wizzy-checkout-{}", std::process::id()))
                .join(case.label.replace('/', "-"));
            let _ = std::fs::remove_dir_all(&checkout);
            copy_tree(root, &checkout);
            let image = image_of(case, Some(&checkout));
            let _ = std::fs::remove_dir_all(&checkout);
            image
        }
        None => image_of(case, None),
    };
    match (first, second) {
        (Ok(first), Ok(second)) if first == second => None,
        (Ok(_), Ok(_)) => Some(format!(
            "{}: two compilations give different images",
            case.label
        )),
        (Err(error), _) | (_, Err(error)) => Some(format!("{}: {error}", case.label)),
    }
}

fn images_are_deterministic(sample: usize) {
    let failures: Vec<String> = cases()
        .iter()
        .filter(|case| case.mode == Mode::Run)
        .enumerate()
        .filter(|(index, case)| index % sample == 0 || case.project.is_some())
        .filter_map(|(_, case)| one_image(case))
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_programs_compiles_to_one_image() {
    images_are_deterministic(32);
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_compiles_to_one_image() {
    images_are_deterministic(1);
}

/// Every `sample`th run program and project, and `check` of each across the worker threads.
fn on_workers(
    cases: &[Case],
    sample: usize,
    check: impl Fn(&Case) -> Vec<String> + Sync,
) -> Vec<String> {
    let sampled: Vec<&Case> = cases
        .iter()
        .filter(|case| case.mode == Mode::Run)
        .step_by(sample)
        .collect();
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, usize::from);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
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

/// `main` gives what it gives on the VM with no frame reuse, on native code without it, and on unoptimized native
/// code: settings that must not change a program, compared as Csmith compares optimization levels (Yang et al.,
/// PLDI 2011) and wasmtime's differential fuzzing compares configurations.
fn settings_agree(case: &Case) -> Vec<String> {
    let built = match built_of(case, case.project.as_deref()) {
        Ok(built) => built,
        Err(error) => return vec![error],
    };
    if built.checked.main_entry().is_none() {
        return Vec::new();
    }
    let units: Vec<_> = built.modules.iter().map(|module| module.unit()).collect();
    let mut unpooled = match vm::compile(&built.checked, &units) {
        Ok(program) => program,
        Err(error) => return vec![format!("does not compile: {error}")],
    };
    drop(units);
    unpooled.without_frame_reuse();
    let vm = observe(&built, case, Engine::Vm);
    let mut runs = vec![(
        "the VM without frame reuse",
        Ok(observe(&built, case, Engine::Compiled(&unpooled))),
    )];
    for (setting, program, native) in [
        (
            "unoptimized native code",
            &built.program,
            NativeProgram::compile_unoptimized(&built.program),
        ),
        (
            "native code without frame reuse",
            &unpooled,
            NativeProgram::compile(&unpooled),
        ),
    ] {
        runs.push((
            setting,
            native.map(|native| observe(&built, case, Engine::Native(program, &native))),
        ));
    }
    runs.into_iter()
        .filter_map(|(setting, run)| match run {
            Ok(observed) if observed == vm => None,
            Ok(observed) => Some(format!(
                "{setting} diverged\n  vm: {vm:?}\n  {setting}: {observed:?}"
            )),
            Err(error) => Some(format!("{setting}: native lowering failed: {error}")),
        })
        .collect()
}

#[test]
fn a_sample_of_programs_behaves_alike_under_every_engine_setting() {
    let failures = on_workers(&cases(), 16, settings_agree);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
#[ignore = "every program, run by the nightly soak"]
fn every_program_behaves_alike_under_every_engine_setting() {
    let failures = on_workers(&cases(), 1, settings_agree);
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

const PCT_DEPTH: u32 = 3;

/// What a run leaves that no schedule may change: open simulated files, unfinished host operations, and heap nodes
/// still live.
#[derive(PartialEq, Eq, Debug)]
struct Residue {
    files: usize,
    operations: usize,
    live: i64,
}

fn scheduled(
    built: &Built,
    case: &Case,
    driver: SimulationDriver,
) -> (Observed, Residue, SimulationDriver) {
    let mut driver = host(case, driver);
    wizc::memory::reset_runtime_counters();
    let before = wizc::memory::runtime_counters().live;
    let observed = run_on(built, Engine::Compiled(&built.program), &mut driver);
    let live = wizc::memory::runtime_counters().live as i64 - before as i64;
    wizc::memory::stop_runtime_counters();
    let residue = Residue {
        files: driver.open_files(),
        operations: driver.outstanding_operations(),
        live,
    };
    (observed, residue, driver)
}

fn spawns(case: &Case) -> bool {
    let sources = match &case.project {
        Some(root) => wzi_files(&root.join("src"), true)
            .iter()
            .map(|path| read(path))
            .collect(),
        None => vec![case.source.clone()],
    };
    sources
        .iter()
        .any(|source| source.contains("spawn") || source.contains("supervise"))
}

/// A concurrent program under `seeds` PCT schedules (Burckhardt et al., ASPLOS 2010) on the simulated host: no
/// schedule panics the host, leaves a residue the FIFO run does not, or fails to replay from its recording. The
/// language promises no output under another schedule, so a program whose output varies is listed in `varied`.
fn schedules_hold(
    case: &Case,
    seeds: u64,
    explored: &AtomicUsize,
    varied: &Mutex<Vec<String>>,
) -> Vec<String> {
    if !spawns(case) {
        return Vec::new();
    }
    let built = match built_of(case, case.project.as_deref()) {
        Ok(built) => built,
        Err(error) => return vec![error],
    };
    if built.checked.main_entry().is_none() {
        return Vec::new();
    }
    let (fifo, residue, driver) = scheduled(&built, case, scheduled_by(ScheduleStrategy::Fifo));
    let decisions = driver.decisions();
    if decisions.iter().collect::<BTreeSet<_>>().len() < 2 {
        return Vec::new();
    }
    explored.fetch_add(1, Ordering::Relaxed);
    let steps = decisions.len().saturating_sub(1) as u64;
    let mut failures = Vec::new();
    let mut differing = Vec::new();
    for seed in 0..seeds {
        let strategy = ScheduleStrategy::Pct {
            seed,
            depth: PCT_DEPTH,
            steps,
        };
        let (observed, left, driver) = scheduled(&built, case, scheduled_by(strategy));
        let decisions = driver.decisions();
        let schedule = format!(
            "PCT seed {seed}, {} decisions, first {:?}",
            decisions.len(),
            &decisions[..decisions.len().min(64)]
        );
        if observed.stderr.ends_with("host panic\n") && !fifo.stderr.ends_with("host panic\n") {
            failures.push(format!("{schedule}: the host panicked"));
        }
        if left != residue {
            failures.push(format!(
                "{schedule}: left {left:?} where FIFO left {residue:?}"
            ));
        }
        let (replayed, _, replay) =
            scheduled(&built, case, SimulationDriver::replay(driver.recording()));
        if let Some(divergence) = replay.divergence() {
            failures.push(format!("{schedule}: its replay diverged: {divergence}"));
        } else if replayed != observed {
            failures.push(format!(
                "{schedule}: its replay gave {replayed:?}, not {observed:?}"
            ));
        }
        if observed != fifo {
            differing.push((seed, observed));
        }
    }
    if let Some((seed, observed)) = differing.first() {
        varied.lock().unwrap().push(format!(
            "{}: {} of {seeds} schedules differ from FIFO; PCT seed {seed} gives exit {}, stdout {:?}, stderr {:?}",
            case.label,
            differing.len(),
            observed.exit,
            excerpt(&observed.stdout),
            observed.stderr
        ));
    }
    failures
}

fn schedules_explored(sample: usize, seeds: u64) {
    let explored = AtomicUsize::new(0);
    let varied = Mutex::new(Vec::new());
    let failures = on_workers(&cases(), sample, |case| {
        schedules_hold(case, seeds, &explored, &varied)
    });
    let mut varied = varied.into_inner().unwrap();
    varied.sort();
    eprintln!(
        "schedules: {} concurrent programs under {seeds} PCT schedules each; output varies in {}\n{}",
        explored.load(Ordering::Relaxed),
        varied.len(),
        varied.join("\n")
    );
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_sample_of_concurrent_programs_holds_under_pct_schedules() {
    schedules_explored(2, 4);
}

#[test]
#[ignore = "every concurrent program, run by the nightly soak"]
fn every_concurrent_program_holds_under_pct_schedules() {
    schedules_explored(1, 256);
}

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
