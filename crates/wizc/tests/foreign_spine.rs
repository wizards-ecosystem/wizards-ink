//! The machinery both foreign boundaries stand on: the dirty entry and its non-suspension check.

use wizc::check::Checked;
use wizc::check::types::FnId;
use wizc::execution::{ExecutionOptions, FailureCause};
use wizc::foreign::contract::Reason;
use wizc::foreign::dirty;
use wizc::interp::ModuleUnit;
use wizc::interp::value::{FnValue, Value};
use wizc::project::{self, ModuleData};
use wizc::runtime::SimulationDriver;
use wizc::vm::{self, Program, Vm};

const SOURCE: &str =
    include_str!("fixtures/embedded/programs/foreign_spine/dirty_entry_callables-01.wzi");

struct Built {
    modules: Vec<ModuleData>,
    checked: Checked,
    program: Program,
}

fn built() -> Built {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", SOURCE.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors());
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
    let program = vm::compile(&checked, &units).unwrap();
    Built {
        modules,
        checked,
        program,
    }
}

fn function(built: &Built, name: &str) -> FnId {
    FnId(
        built
            .checked
            .world()
            .fns
            .iter()
            .position(|info| info.name == name)
            .unwrap() as u32,
    )
}

fn value(built: &Built, name: &str) -> Value {
    let info = built.checked.world().fn_info(function(built, name));
    Value::Fn(FnValue {
        module: info.module,
        site: info.site,
    })
}

#[test]
fn a_dirty_entry_runs_a_callable_to_completion() {
    let built = built();
    let mut driver = SimulationDriver::new(7);
    let mut machine = Vm::new(&built.program, &built.checked, &mut driver).unwrap();
    let result = machine
        .enter_dirty(value(&built, "double"), vec![Value::Int(21)])
        .unwrap();
    assert!(matches!(result, Value::Int(42)));
    let again = machine
        .enter_dirty(value(&built, "double"), vec![Value::Int(4)])
        .unwrap();
    assert!(matches!(again, Value::Int(8)));
}

#[test]
fn a_panic_inside_comes_back_as_the_carrier_with_its_stack() {
    let built = built();
    let mut driver = SimulationDriver::new(7);
    let mut machine = Vm::new(&built.program, &built.checked, &mut driver).unwrap();
    let failure = machine
        .enter_dirty(value(&built, "pick"), vec![Value::Int(9)])
        .expect_err("an index past the list panics");
    assert_eq!(failure.cause, FailureCause::Panic);
    assert!(failure.message.contains("out of bounds"), "{failure:?}");
    assert_eq!(failure.stack.last().unwrap().name, "pick");
    let next = machine
        .enter_dirty(value(&built, "double"), vec![Value::Int(1)])
        .unwrap();
    assert!(matches!(next, Value::Int(2)), "the machine is reusable");
}

#[test]
fn a_resource_limit_inside_comes_back_as_the_typed_cause() {
    let built = built();
    let profile = ExecutionOptions { max_call_depth: 6 }.validate().unwrap();
    let mut driver = SimulationDriver::with_profile(7, profile);
    let mut machine =
        Vm::new_with_profile(&built.program, &built.checked, &mut driver, profile).unwrap();
    let failure = machine
        .enter_dirty(value(&built, "deep"), vec![Value::Int(50)])
        .expect_err("fifty frames exceed a depth of six");
    let FailureCause::ResourceLimit(limit) = &failure.cause else {
        panic!("expected a resource limit: {failure:?}");
    };
    assert_eq!((limit.limit, limit.callee.name.as_str()), (6, "deep"));
    let within = machine
        .enter_dirty(value(&built, "deep"), vec![Value::Int(2)])
        .unwrap();
    assert!(matches!(within, Value::Int(2)));
}

#[test]
fn a_callable_that_parks_is_refused_at_check_naming_the_parking_call() {
    let built = built();
    let units: Vec<ModuleUnit<'_>> = built.modules.iter().map(|module| module.unit()).collect();
    for name in ["double", "pick", "deep"] {
        assert!(dirty::admit(&built.checked, &units, function(&built, name)).is_ok());
    }

    let (module, joined) =
        dirty::admit(&built.checked, &units, function(&built, "waits")).unwrap_err();
    assert_eq!(joined.code, "callback-suspends");
    assert_eq!(joined.span.text(SOURCE), "task.join()");
    assert!(joined.message.contains("`join`"), "{}", joined.message);
    assert_eq!(
        module,
        built
            .checked
            .world()
            .fn_info(function(&built, "waits"))
            .module
    );

    let (_, relayed) =
        dirty::admit(&built.checked, &units, function(&built, "relays")).unwrap_err();
    assert_eq!(relayed.span.text(SOURCE), "waits(task)");
    assert!(
        relayed.message.contains("`waits` -> `join`"),
        "{}",
        relayed.message
    );

    let (_, nested) = dirty::admit(&built.checked, &units, function(&built, "mixed")).unwrap_err();
    assert_eq!(
        nested.span.text(SOURCE),
        "second.join()",
        "a closure that is never called is not where the function parks"
    );

    let (_, forked) = dirty::admit(&built.checked, &units, function(&built, "forks")).unwrap_err();
    assert!(forked.message.contains("`spawn`"), "{}", forked.message);
}

const ZSTD: &str = "binding zstd from \"libzstd\" {
    abi c
    trust trusted-native
    affinity any
    twin zstd_twin
    error ZstdError

    fn compress(dst: inout Bytes, src: read Bytes, level: Int32) -> Result<Int, ZstdError>
        symbol \"ZSTD_compress\"
        returns size-or-error
        blocking bounded
        callbacks none
        reentrancy none
        cleanup none
}

fn main() {}
";

const SQLITE: &str = "pub binding sqlite from \"libsqlite3\" {
    abi c
    trust opaque-native
    affinity loader
    twin none
    error SqliteError
    resource Db cleanup \"sqlite3_close_v2\" transfer yes

    fn open() -> Db
        symbol \"open_default\"
        returns handle
        blocking bounded
        callbacks none
        reentrancy none
        cleanup none
        uses fs.read

    fn exec(db: read Db, sql: read String, row: fn(Int) -> Int) -> Result<(), SqliteError>
        symbol \"sqlite3_exec\"
        returns status
        blocking unbounded
        callbacks row via 3 abort -1
        reentrancy none
        cleanup none
}

fn main() {}
";

const FORMATTER: &str = "component formatter from \"formatter.wasm\" {
    world \"wizzy:plugin/formatter\"
    import log(line: String) uses io
    resource Session {
        fn feed(s: read Session, text: String) -> Result<String, String>
    }
    fn open(width: Int32) -> Session
}

fn main() {}
";

fn diagnostics(source: &str) -> Vec<(&'static str, String)> {
    let errors = |name: &str, error: &str| {
        format!(
            "pub enum {error} {{
    Failed
}}

pub fn from_code(code: Int64) -> {error} {{
    Failed
}}

// {name}
"
        )
    };
    let twin = "import zstd_errors
import zstd_errors.ZstdError

pub fn compress(dst: inout Bytes, src: read Bytes, level: Int32) -> Result<Int, ZstdError> {
    Ok(0)
}
";
    let mut imports = String::new();
    if source.contains("ZstdError") {
        imports.push_str(
            "import zstd_errors
import zstd_errors.ZstdError
import zstd_twin
",
        );
    }
    if source.contains("SqliteError") {
        imports.push_str(
            "import sqlite_errors
import sqlite_errors.SqliteError
",
        );
    }
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", format!("{imports}{source}")).unwrap(),
        project::analyze_source(
            "zstd_errors",
            "zstd_errors.wzi",
            errors("zstd", "ZstdError"),
        )
        .unwrap(),
        project::analyze_source("zstd_twin", "zstd_twin.wzi", twin.to_string()).unwrap(),
        project::analyze_source(
            "sqlite_errors",
            "sqlite_errors.wzi",
            errors("sqlite", "SqliteError"),
        )
        .unwrap(),
    ])
    .unwrap();
    let mut found: Vec<_> = modules[0]
        .syntax_diagnostics()
        .iter()
        .map(|diagnostic| (diagnostic.code, diagnostic.message.clone()))
        .collect();
    let checked = project::check_modules(&modules, 0).unwrap();
    found.extend(
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| tables.diagnostics.iter())
            .map(|diagnostic| (diagnostic.code, diagnostic.message.clone())),
    );
    found
}

fn codes(source: &str) -> Vec<&'static str> {
    diagnostics(source)
        .into_iter()
        .map(|(code, _)| code)
        .collect()
}

#[test]
fn the_decided_declarations_parse_check_and_format_canonically() {
    for source in [ZSTD, SQLITE, FORMATTER] {
        assert_eq!(diagnostics(source), [], "{source}");
        let formatted = wizc::fmt::format(source).unwrap();
        assert_eq!(
            formatted, source,
            "a canonical declaration formats to itself"
        );
        assert_eq!(wizc::fmt::format(&formatted).unwrap(), formatted);
    }
    let ragged = ZSTD
        .replace("abi c", "abi   c")
        .replace("        symbol", "   symbol")
        .replace("returns size-or-error", "returns   size-or-error");
    assert_eq!(wizc::fmt::format(&ragged).unwrap(), ZSTD);
}

#[test]
fn binding_remains_an_ordinary_name_outside_the_item_head() {
    let source = include_str!(
        "fixtures/embedded/programs/foreign_spine/binding_remains_an_ordinary_name-01.wzi"
    );
    assert_eq!(diagnostics(source), []);
}

#[test]
fn every_closed_vocabulary_refuses_what_it_does_not_name() {
    let cases: [(&str, &str, &str); 14] = [
        ("abi c", "abi rust", "foreign-vocabulary"),
        ("trust trusted-native", "trust proved", "foreign-vocabulary"),
        ("affinity any", "affinity main", "foreign-vocabulary"),
        (
            "returns size-or-error",
            "returns number",
            "foreign-vocabulary",
        ),
        (
            "blocking bounded",
            "blocking sometimes",
            "foreign-vocabulary",
        ),
        (
            "reentrancy none",
            "reentrancy allowed",
            "foreign-vocabulary",
        ),
        ("callbacks none", "callbacks maybe", "foreign-clause-shape"),
        (
            "symbol \"ZSTD_compress\"",
            "symbol \"9lives\"",
            "foreign-symbol",
        ),
        (
            "symbol \"ZSTD_compress\"",
            "symbol ZSTD",
            "foreign-clause-shape",
        ),
        ("cleanup none", "cleanup ZSTD_free", "foreign-clause-shape"),
        (
            "    abi c\n",
            "    abi c\n    abi c\n",
            "foreign-duplicate-clause",
        ),
        (
            "    twin zstd_twin\n",
            "    twin zstd_twin\n    colour red\n",
            "foreign-unknown-clause",
        ),
        ("        blocking bounded\n", "", "foreign-missing-clause"),
        ("    abi c\n", "", "foreign-missing-clause"),
    ];
    for (from, to, code) in cases {
        let source = ZSTD.replace(from, to);
        assert_eq!(codes(&source), [code], "{from} -> {to}");
    }
}

#[test]
fn a_shape_outside_the_table_is_an_unsupported_boundary_with_its_reason() {
    let reason = |source: &str| {
        let found = diagnostics(source);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, "unsupported-boundary");
        let message = &found[0].1;
        Reason::ALL
            .into_iter()
            .find(|reason| message.contains(&format!("reason `{}`", reason.name())))
            .unwrap_or_else(|| panic!("no closed reason in {message}"))
    };
    let nine = ZSTD.replace(
        "level: Int32)",
        "a: Int, b: Int, c: Int, d: Int, e: Int, f: Int, g: Int)",
    );
    assert_eq!(reason(&nine), Reason::Shape);
    let floats = ZSTD.replace("level: Int32)", "a: Float, b: Float, c: Float)");
    assert_eq!(reason(&floats), Reason::Shape);
    let wide = ZSTD.replace("level: Int32", "level: Int128");
    assert_eq!(reason(&wide), Reason::Shape);
    let aggregate = ZSTD.replace("level: Int32", "level: List<Int>");
    assert_eq!(reason(&aggregate), Reason::AggregateByValue);
    let pair = ZSTD.replace("level: Int32", "level: (Int, Int)");
    assert_eq!(reason(&pair), Reason::AggregateByValue);
    let context = SQLITE.replace("via 3", "via 4");
    assert_eq!(reason(&context), Reason::CallbackContext);
    let thunk = SQLITE.replace("via 3", "via 2");
    assert_eq!(reason(&thunk), Reason::CallbackContext);
    let uncovered = SQLITE.replace("callbacks row via 3 abort -1", "callbacks none");
    assert_eq!(reason(&uncovered), Reason::CallbackContext);
    let absent = SQLITE.replace("callbacks row", "callbacks sql");
    assert_eq!(codes(&absent), ["unsupported-boundary"; 2]);
    let second = SQLITE.replace(
        "row: fn(Int) -> Int)",
        "row: fn(Int) -> Int, other: fn(Int) -> Int)",
    );
    assert_eq!(reason(&second), Reason::CallbackContext);
    let text = SQLITE.replace("row: fn(Int) -> Int", "row: fn(String) -> Int");
    assert_eq!(reason(&text), Reason::Shape);
    let aggregate_result = SQLITE.replace("row: fn(Int) -> Int", "row: fn(Int) -> List<Int>");
    assert_eq!(reason(&aggregate_result), Reason::AggregateByValue);
    let scalar_inout = ZSTD.replace("level: Int32", "level: inout Int32");
    assert_eq!(reason(&scalar_inout), Reason::Shape);
    let component = FORMATTER.replace("width: Int32", "width: Dictionary<Int, Int>");
    assert_eq!(reason(&component), Reason::Shape);
    let callback = FORMATTER.replace("width: Int32", "width: fn(Int) -> Int");
    assert_eq!(reason(&callback), Reason::ImportKind);
}

#[test]
fn contract_clauses_must_agree_with_the_signature() {
    let mismatch = ZSTD.replace("returns size-or-error", "returns status");
    assert_eq!(codes(&mismatch), ["foreign-return-mismatch"]);
    let wrong_error = ZSTD.replace("Result<Int, ZstdError>", "Result<Int, Other>");
    assert_eq!(codes(&wrong_error), ["foreign-return-mismatch"]);
    let handle = SQLITE.replace("returns handle", "returns nullable-handle");
    assert_eq!(codes(&handle), ["foreign-return-mismatch"]);
    let world = FORMATTER.replace("wizzy:plugin/formatter", "formatter");
    assert_eq!(codes(&world), ["component-world-form"]);
    let no_world = FORMATTER.replace("    world \"wizzy:plugin/formatter\"\n", "");
    assert_eq!(codes(&no_world), ["foreign-missing-clause"]);
    let import = "    import log(line: String)";
    let twice = FORMATTER.replace(import, &[import, import].join("\n"));
    assert_eq!(codes(&twice), ["duplicate-foreign-name"]);
}

#[test]
fn the_header_is_whole_its_resources_are_distinct_and_its_effect_rows_resolve() {
    let silent = ZSTD.replace("    error ZstdError\n", "");
    assert!(codes(&silent).contains(&"foreign-missing-clause"));
    let resource = "    resource Db cleanup \"sqlite3_close_v2\" transfer yes\n";
    let twice = SQLITE.replace(
        resource,
        &format!("{resource}    resource Db cleanup \"other\"\n"),
    );
    assert_eq!(codes(&twice), ["duplicate-foreign-name"]);
    let typo = SQLITE.replace("uses fs.read", "uses fs.reed");
    let mut found = codes(&typo);
    found.dedup();
    assert_eq!(found, ["unknown-effect"]);
    let import = FORMATTER.replace("uses io", "uses oi");
    let mut found = codes(&import);
    found.dedup();
    assert_eq!(found, ["unknown-effect"]);
}

#[test]
fn the_closed_reasons_are_the_decided_seven() {
    let names: Vec<_> = Reason::ALL.iter().map(|reason| reason.name()).collect();
    assert_eq!(
        names,
        [
            "shape",
            "variadic",
            "aggregate-by-value",
            "callback-context",
            "callback-duration",
            "async-canonical-abi",
            "import-kind"
        ]
    );
}

#[test]
fn extern_and_unsafe_name_both_records() {
    for word in ["extern", "unsafe"] {
        let found = diagnostics(&format!("{word} fn compress()\n"));
        let message = &found.first().expect("a refusal").1;
        assert!(
            message.contains("ADR-0128") && message.contains("ADR-0195"),
            "{message}"
        );
    }
}
