mod driver;

use super::*;

use crate::execution::{ExecutionOptions, ResourceLimit};
use crate::project::{self, ModuleData};
use crate::runtime::RuntimeDriver;

const ENTRY: &str =
    include_str!("../../../tests/fixtures/embedded/programs/guest_depth_tree/entry-01.wzi");
const CHAIN: &str =
    include_str!("../../../tests/fixtures/embedded/programs/guest_depth_tree/chain-01.wzi");
const VALUES: &str =
    include_str!("../../../tests/fixtures/embedded/programs/guest_depth_tree/values-01.wzi");
const SEQUENTIAL: &str =
    include_str!("../../../tests/fixtures/embedded/programs/guest_depth_tree/sequential-01.wzi");
const CLEANUP: &str =
    include_str!("../../../tests/fixtures/embedded/programs/guest_depth_tree/cleanup-01.wzi");
const TRANSFERRED: &str =
    include_str!("../../../tests/fixtures/embedded/programs/guest_depth_tree/transferred-01.wzi");
const TERMINATION_CLEANUP: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/guest_depth_tree/termination-cleanup-01.wzi"
);
const NESTED_TERMINATION_CLEANUP: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/guest_depth_tree/nested-termination-cleanup-01.wzi"
);

pub(super) fn profile(max_call_depth: u32) -> ExecutionProfile {
    ExecutionOptions { max_call_depth }
        .validate()
        .expect("supported limit")
}

pub(super) fn load(source: &str) -> (Vec<ModuleData>, Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    for module in &modules {
        assert!(
            module.syntax_diagnostics().is_empty(),
            "{:?}",
            module.syntax_diagnostics()
        );
    }
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        !checked.has_errors(),
        "{:?}",
        checked.module_tables()[0].diagnostics
    );
    (modules, checked)
}

pub(super) fn named(checked: &Checked, name: &str) -> FnId {
    let index = checked
        .world
        .fns
        .iter()
        .position(|function| function.module == checked.entry && function.name == name)
        .expect("fixture entry exists");
    FnId(index as u32)
}

fn run(source: &str, limit: u32, name: &str) -> (String, Flow<Value>) {
    let (modules, checked) = load(source);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut err = Vec::new();
    let result = {
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut err);
        let mut interp = Interp::with_profile(&checked, &units, &mut driver, profile(limit))
            .expect("matching driver profile");
        let result = interp.call_named_fn(named(&checked, name));
        assert_eq!(
            interp.depth.active(),
            0,
            "entry cleanup retires all guest permits"
        );
        assert!(interp.stack.is_empty());
        result
    };
    assert!(err.is_empty());
    (String::from_utf8(output).expect("text output"), result)
}

pub(super) fn failure(result: Flow<Value>) -> Panic {
    match result {
        Err(signal) => match *signal {
            Signal::Panic(panic) => panic,
            _ => panic!("only abnormal failure escapes the entry"),
        },
        Ok(_) => panic!("expected a refused call"),
    }
}

fn resource_limit<'panic>(
    panic: &'panic Panic,
    limit: u32,
    attempted: u64,
    callee: &str,
) -> &'panic ResourceLimit {
    let FailureCause::ResourceLimit(detail) = &panic.cause else {
        panic!("expected a resource limit: {panic:?}");
    };
    assert_eq!(detail.limit, limit);
    assert_eq!(detail.attempted, attempted);
    assert_eq!(detail.task, TaskKey::ROOT);
    assert_eq!(detail.callee.name, callee);
    assert_eq!(
        panic.message,
        format!("resource limit reached: guest-call-depth (limit {limit}, attempted {attempted})")
    );
    detail
}

fn replacement_read(checked: &Checked, body: ExprId, module: ModuleId) -> (ExprId, u32) {
    let reads = checked
        .tables(module)
        .name_resolutions
        .iter()
        .filter_map(|(expr, resolution)| match resolution {
            NameRes::Local(slot) if checked.replacement_read(module, body, *expr, *slot) => {
                Some((*expr, *slot))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(reads.len(), 1);
    reads[0]
}

fn concat_builder_counters(
    n: u32,
    element: &str,
    alias: bool,
) -> crate::interp::heap::RuntimeCounters {
    let snapshot = if alias {
        "let seen = out\n        "
    } else {
        ""
    };
    let source = format!(
        "fn main() uses io {{\n    var out = List<{element}>()\n    for i in 0..{n} {{\n        {snapshot}out = out.concat([{}])\n    }}\n    print(\"{{out.len()}}\")\n}}\n",
        if element == "Int" { "i" } else { "[i]" }
    );
    crate::interp::heap::reset_counters();
    let (output, result) = run(&source, 8, "main");
    let counters = crate::interp::heap::counters();
    crate::interp::heap::stop_counters();
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(output, format!("{n}\n"));
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees, "{counters:?}");
    counters
}

#[test]
fn consuming_cursor_is_disposed_before_its_frame_retires() {
    for (items, body, expected, panics) in [
        ("[]", "close(token)", "", false),
        (
            "[Token(n: 1), Token(n: 2)]",
            "close(token)",
            "closed 1\nclosed 2\n",
            false,
        ),
        (
            "[Token(n: 1), Token(n: 2)]",
            "continue",
            "closed 1\nclosed 2\n",
            false,
        ),
        (
            "[Token(n: 1), Token(n: 2)]",
            "break",
            "closed 1\nclosed 2\n",
            false,
        ),
        (
            "[Token(n: 1), Token(n: 2)]",
            "return",
            "closed 1\nclosed 2\n",
            false,
        ),
        (
            "[Token(n: 1), Token(n: 2)]",
            "panic(\"stop\")",
            "closed 1\nclosed 2\n",
            true,
        ),
    ] {
        let source = format!(
            "resource Token {{ n: Int }}\n\
             fn close(token: Token) uses io {{ match token {{ Token(n: n) => print(\"closed {{n}}\") }} }}\n\
             fn main() uses io {{\nlet items: List<Token> = {items}\nfor token in items {{ {body} }}\n}}\n"
        );
        let (modules, checked) = load(&source);
        let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
        let info = checked.world.fn_info(named(&checked, "main"));
        let cursor = *checked.module_tables()[0]
            .iter_slots
            .values()
            .next()
            .unwrap();
        let mut output = Vec::new();
        let mut err = Vec::new();
        {
            let mut driver =
                crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut err);
            let mut interp =
                Interp::with_profile(&checked, &units, &mut driver, profile(32)).unwrap();
            let mut frame = interp.new_frame(info.module, info.body);
            let result = interp.eval_expr(&mut frame, info.body);
            assert_eq!(
                matches!(result, Err(ref signal) if matches!(**signal, Signal::Panic(_))),
                panics
            );
            assert!(
                matches!(frame.slots[cursor as usize], Slot::Uninit),
                "{items}: {body}"
            );
        }
        assert_eq!(
            String::from_utf8(output).unwrap(),
            expected,
            "{items}: {body}"
        );
        assert!(err.is_empty());
    }
}

#[test]
fn mutating_loop_try_return_commits_the_current_element() {
    let source = r#"
resource Row { xs: List<Int> }
fn close(row: Row) uses io {
    match row { Row(xs: xs) => print("remaining {xs}") }
}
fn fail() -> Result<(), String> { Err("stopped") }
fn attempt() -> Result<(), String> uses io {
    var row = Row(xs: [1, 2])
    for inout item in &row.xs {
        item += 10
        try fail()
    }
    Ok(())
}
"#;
    let (output, result) = run(source, 32, "attempt");
    assert_eq!(output, "remaining [11, 2]\n");
    assert!(result.is_ok());
}

#[test]
fn exact_vacancy_removal_uses_direct_cell_and_capture_roots_without_copying() {
    let (modules, checked) = load("fn main() {}");
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let mut output = Vec::new();
    let mut err = Vec::new();
    let mut driver =
        crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut err);
    let mut interp = Interp::with_profile(&checked, &units, &mut driver, profile(32)).unwrap();
    for (root_kind, windowed) in (0..3).flat_map(|root| [false, true].map(|window| (root, window)))
    {
        let mut frame = interp.const_frame(ModuleId(0));
        let value = Value::List(WzList::new(vec![Value::List(WzList::new(vec![
            Value::unit(),
            Value::unit(),
            Value::Int(2),
        ]))]));
        let root = match root_kind {
            0 => {
                frame.slots.push(Slot::Direct(value));
                NameRes::Local(0)
            }
            1 => {
                frame.slots.push(Slot::Cell(Heap::new(RefCell::new(value))));
                NameRes::Local(0)
            }
            _ => {
                frame
                    .captures
                    .push(Capture::Cell(Heap::new(RefCell::new(value))));
                NameRes::Capture(0)
            }
        };
        let place = Place {
            root,
            projs: vec![Proj::ListIdx(0)],
            span: Span::new(0, 0),
        };
        let allocation = interp
            .with_place(&frame, &place, |value| {
                let PlaceValue::Value(Value::List(items)) = value else {
                    unreachable!()
                };
                items.as_slice().as_ptr()
            })
            .unwrap_or_else(|_| panic!("valid injected place"));
        let mut selected = place.clone();
        if windowed {
            let range = |start, end| Value::Struct {
                id: interp.world().range,
                fields: Heap::new(vec![Value::Int(start), Value::Int(end), Value::Bool(false)]),
            };
            selected.projs.push(Proj::Slice(range(0, 3)));
            selected.projs.push(Proj::Slice(range(1, 3)));
        }
        let signal = interp
            .remove_vacancy(&mut frame, &selected, if windowed { 1 } else { 2 })
            .expect_err("a present value is not the transferred vacancy");
        let Signal::Panic(panic) = *signal else {
            panic!("an invalid vacancy raises a panic")
        };
        assert_eq!(panic.message, "invalid list vacancy");
        interp
            .with_place(&frame, &place, |value| {
                let PlaceValue::Value(Value::List(items)) = value else {
                    unreachable!()
                };
                assert!(matches!(
                    items.as_slice(),
                    [Value::Unit, Value::Unit, Value::Int(2)]
                ));
                assert_eq!(items.as_slice().as_ptr(), allocation);
            })
            .unwrap_or_else(|_| panic!("a failed vacancy removal restores the root"));
        assert!(
            interp
                .remove_vacancy(&mut frame, &selected, usize::from(!windowed))
                .is_ok()
        );
        interp
            .with_place(&frame, &place, |value| {
                let PlaceValue::Value(Value::List(items)) = value else {
                    unreachable!()
                };
                assert!(matches!(items.as_slice(), [Value::Unit, Value::Int(2)]));
                assert_eq!(items.as_slice().as_ptr(), allocation);
            })
            .unwrap_or_else(|_| panic!("valid injected place"));
    }
}

#[test]
fn mutating_loop_cleans_taken_and_unvisited_owners_after_close_failures() {
    for closing in ["", "panic(\"close {n}\")"] {
        let source = format!(
            r#"
resource Token {{ n: Int }}
fn close(token: Token) uses io {{
    match token {{ Token(n: n) => {{
        print("closed {{n}}")
        {closing}
    }} }}
}}
fn main() uses io {{
    var items = [Token(n: 1), Token(n: 2), Token(n: 3)]
    for inout item in &items {{ panic("loop stopped") }}
}}
"#
        );
        let (output, result) = run(&source, 32, "main");
        assert_eq!(output, "closed 1\nclosed 3\nclosed 2\n");
        let panic = failure(result);
        assert_eq!(panic.message, "loop stopped");
        assert_eq!(
            panic.suppressed.len(),
            if closing.is_empty() { 0 } else { 3 }
        );
    }
}

#[test]
fn mutating_loop_vacancy_uses_captured_nested_indices_and_preserves_units() {
    let source = r#"
resource Row { xs: List<()> }
fn close(row: Row) uses io {
    match row { Row(xs: xs) => print("remaining {xs}") }
}
fn main() uses io {
    var row = Row(xs: [(), (), ()])
    for inout item in &row.xs { panic("loop stopped") }
}
"#;
    for collection in ["row.xs", "row.xs[1..3]", "row.xs[0..3][1..3]"] {
        let source = source.replace("&row.xs {", &format!("&{collection} {{"));
        let (output, result) = run(&source, 32, "main");
        assert_eq!(output, "remaining [(), ()]\n", "{collection}");
        assert_eq!(failure(result).message, "loop stopped");
    }
    let source = source
        .replace("List<()>", "List<Int>")
        .replace("[(), (), ()]", "[9, 1, 2, 8]")
        .replace("&row.xs {", "&row.xs[0..4][1..3] {");
    let (output, result) = run(&source, 32, "main");
    assert_eq!(output, "remaining [9, 2, 8]\n");
    assert_eq!(failure(result).message, "loop stopped");
    let source = r#"
resource Row { xs: List<List<Int>> }
fn close(row: Row) uses io {
    match row { Row(xs: xs) => print("remaining {xs}") }
}
fn index() -> Int uses io {
    print("index")
    1
}
fn main() uses io {
    var row = Row(xs: [[9], [1, 2], [8]])
    for inout item in &row.xs[index()] { panic("loop stopped") }
}
"#;
    let (output, result) = run(source, 32, "main");
    assert_eq!(output, "index\nremaining [[9], [2], [8]]\n");
    assert_eq!(failure(result).message, "loop stopped");
}

#[test]
fn mutating_loop_hides_only_the_transferred_vacancy_on_abnormal_exit() {
    for (body, limit, expected, failed) in [
        ("item += 10", 32, "remaining [11, 12]\n", false),
        ("item += 10; continue", 32, "remaining [11, 12]\n", false),
        ("item += 10; break", 32, "remaining [11, 2]\n", false),
        ("item += 10; return", 32, "remaining [11, 2]\n", false),
        ("stop()", 32, "remaining [2]\n", true),
        ("stop()", 2, "remaining [2]\n", true),
        ("exit(4)", 32, "remaining [2]\n", true),
    ] {
        let effects = if body == "exit(4)" { "io, proc" } else { "io" };
        let body = body.replace("; ", "\n");
        let source = format!(
            r#"
resource Row {{ xs: List<Int> }}
fn close(row: Row) uses io {{
    match row {{ Row(xs: xs) => print("remaining {{xs}}") }}
}}
fn stop() {{ deeper() }}
fn deeper() {{ panic("loop stopped") }}
fn main() uses {effects} {{
    var row = Row(xs: [1, 2])
    for inout item in &row.xs {{ {body} }}
}}
"#
        );
        let (output, result) = run(&source, limit, "main");
        assert_eq!(output, expected, "{body}/{limit}");
        assert_eq!(result.is_err(), failed, "{body}/{limit}");
    }
}

#[test]
fn tuple_delivery_closes_only_the_restored_prefix_and_remaining_rhs() {
    for (target, limit, failed) in [
        ("values[0]", 32, false),
        ("values[4]", 32, true),
        ("values[stop()]", 32, true),
        ("values[stop()]", 2, true),
        ("values[{ return }]", 32, false),
    ] {
        let source = format!(
            r#"
resource Marker {{ name: String }}
fn close(value: Marker) uses io {{
    match value {{ Marker(name: name) => print(name) }}
}}
fn stop() -> Int {{ deeper() }}
fn deeper() -> Int {{ panic("target stopped") }}
fn main() uses io {{
    var first = Marker(name: "old-first")
    var second = Marker(name: "old-second")
    var values = [0]
    close(first)
    close(second)
    (first, ({target}, second)) = (Marker(name: "new-first"), (1, Marker(name: "new-second")))
}}
"#
        );
        let (output, result) = run(&source, limit, "main");
        assert_eq!(
            output, "old-first\nold-second\nnew-second\nnew-first\n",
            "{target}"
        );
        assert_eq!(result.is_err(), failed, "{target}");
        if failed {
            let panic = failure(result);
            if limit == 2 {
                resource_limit(&panic, limit, 3, "deeper");
            }
        }
    }
}

#[test]
fn consuming_list_slice_closes_residue_and_pending_result_on_every_exit() {
    for (selection, closing, limit, expected, failed) in [
        ("1..2", "", 32, "closed 3\nclosed 1\nclosed 2\n", false),
        ("0..0", "", 32, "closed 3\nclosed 2\nclosed 1\n", false),
        ("0..3", "", 32, "closed 3\nclosed 2\nclosed 1\n", false),
        ("1..4", "", 32, "closed 3\nclosed 2\nclosed 1\n", true),
        ("0..stop()", "", 32, "closed 3\nclosed 2\nclosed 1\n", true),
        ("0..stop()", "", 2, "closed 3\nclosed 2\nclosed 1\n", true),
        (
            "1..4",
            "panic(\"close {n}\")",
            32,
            "closed 3\nclosed 2\nclosed 1\n",
            true,
        ),
        (
            "1..2",
            "panic(\"close {n}\")",
            32,
            "closed 3\nclosed 1\nclosed 2\n",
            true,
        ),
    ] {
        let source = format!(
            r#"
resource Token {{ n: Int }}
fn close(token: Token) uses io {{
    match token {{ Token(n: n) => {{
        print("closed {{n}}")
        {closing}
    }} }}
}}
fn stop() -> Int {{ deeper() }}
fn deeper() -> Int {{ panic("index stopped") }}
fn main() uses io {{
    let items = [Token(n: 1), Token(n: 2), Token(n: 3)]
    let selected = items[{selection}]
}}
"#
        );
        let (output, result) = run(&source, limit, "main");
        assert_eq!(output, expected, "{selection}/{closing}/{limit}");
        assert_eq!(result.is_err(), failed, "{selection}/{closing}/{limit}");
        if !closing.is_empty() {
            let failure = failure(result);
            let expected = if selection == "1..4" {
                assert_eq!(failure.message, "slice 1..4 is out of bounds (length 3)");
                vec!["close 3", "close 2", "close 1"]
            } else {
                assert_eq!(failure.message, "close 3");
                vec!["close 1", "close 2"]
            };
            assert_eq!(
                failure
                    .suppressed
                    .iter()
                    .map(|failure| failure.message.as_str())
                    .collect::<Vec<_>>(),
                expected
            );
        } else if limit == 2 {
            resource_limit(&failure(result), 2, 3, "deeper");
        }
    }
    let source = "fn main() {\nlet items = [1, 2, 3]\nlet selected = items[1..2]\nassert selected[0] == 2\nassert items[0] == 1\n}";
    let (output, result) = run(source, 32, "main");
    assert!(result.is_ok());
    assert!(output.is_empty());
}

#[test]
fn consuming_slice_cleanup_failure_preserves_outer_owners() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) uses io {
    match token { Token(n: n) => {
        print("closed {n}")
        if n > 0 { panic("close {n}") }
    } }
}
fn main() uses io {
    let outer = Token(n: 0)
    let items = [Token(n: 1), Token(n: 2), Token(n: 3)]
    let selected = items[1..2]
}
"#;
    let (output, result) = run(source, 32, "main");
    assert_eq!(output, "closed 3\nclosed 1\nclosed 2\nclosed 0\n");
    let failure = failure(result);
    assert_eq!(failure.message, "close 3");
    assert_eq!(
        failure
            .suppressed
            .iter()
            .map(|failure| failure.message.as_str())
            .collect::<Vec<_>>(),
        ["close 1", "close 2"]
    );
}

#[test]
fn successful_nested_slice_cleanup_leaves_later_caller_unwind_current() {
    let source = r#"
resource Token { n: Int }
fn close(token: Token) uses io { match token { Token(n: n) => print("closed {n}") } }
fn main() uses io {
    let outer = Token(n: 0)
    let selected = {
        let items = [Token(n: 1), Token(n: 2), Token(n: 3)]
        items[1..2]
    }
    print("after")
    panic("later")
}
"#;
    let (output, result) = run(source, 32, "main");
    assert_eq!(output, "closed 3\nclosed 1\nafter\nclosed 2\nclosed 0\n");
    let failure = failure(result);
    assert_eq!(failure.message, "later");
    assert!(failure.suppressed.is_empty());
}

#[test]
fn consuming_slice_evaluates_base_then_index_once() {
    for (end, trace, failed) in [
        (2, "base\nindex\nclosed 3\nclosed 1\nclosed 2\n", false),
        (4, "base\nindex\nclosed 3\nclosed 2\nclosed 1\n", true),
    ] {
        let source = format!(
            r#"
resource Token {{ n: Int }}
fn close(token: Token) uses io {{ match token {{ Token(n: n) => print("closed {{n}}") }} }}
fn make() -> List<Token> uses io {{
    print("base")
    [Token(n: 1), Token(n: 2), Token(n: 3)]
}}
fn end() -> Int uses io {{ print("index")
    {end}
}}
fn main() uses io {{ let selected = make()[1..end()] }}
"#
        );
        let (output, result) = run(&source, 32, "main");
        assert_eq!(output, trace);
        assert_eq!(result.is_err(), failed);
    }
}

#[test]
fn entry_zero_refuses_the_body_and_one_admits_it() {
    let (output, result) = run(ENTRY, 0, "main");
    assert!(output.is_empty());
    let panic = failure(result);
    assert_eq!(
        resource_limit(&panic, 0, 1, "main").site,
        FailureSite::HostEntry
    );
    let (output, result) = run(ENTRY, 1, "main");
    assert!(result.is_ok());
    assert_eq!(output, "body\n");
}

#[test]
#[should_panic(expected = "the host enters no function with an interface bound")]
fn the_host_enters_no_function_with_an_interface_bound() {
    let _ = run(
        "interface Describe {
    fn describe(value: Self) -> String
}

fn show<T: Describe>(value: T) -> String {
    value.describe()
}

fn main() {}
",
        1,
        "show",
    );
}

#[test]
fn each_selected_test_has_a_fresh_root_budget_and_typed_result() {
    let (modules, checked) = load(ENTRY);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let refused =
        crate::interp::run_tests_with_profile(&checked, &units, TEST_SEED, None, profile(0))
            .expect("checked tests");
    assert_eq!(refused.failed(), 2);
    for test in refused.tests {
        assert!(test.output.is_empty());
        let detail = test.failure_detail.expect("typed refusal");
        resource_limit(&detail, 0, 1, &format!("test \"{}\"", test.name));
        assert!(
            test.failure
                .expect("rendered refusal")
                .contains("host entry (source caller unavailable)")
        );
    }
    let admitted =
        crate::interp::run_tests_with_profile(&checked, &units, TEST_SEED, None, profile(1))
            .expect("checked tests");
    assert_eq!(admitted.passed(), 2);
    assert_eq!(admitted.tests[0].output, "first\n");
    assert_eq!(admitted.tests[1].output, "second\n");
    assert!(
        admitted
            .tests
            .iter()
            .all(|test| test.failure_detail.is_none())
    );
}

#[test]
fn four_named_frames_use_exact_logical_admission() {
    let (output, result) = run(CHAIN, 3, "main");
    assert!(output.is_empty());
    let panic = failure(result);
    assert!(matches!(
        resource_limit(&panic, 3, 4, "leaf").site,
        FailureSite::Source { .. }
    ));
    assert_eq!(
        panic
            .stack
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        ["main", "first", "second", "leaf"]
    );
    let (output, result) = run(CHAIN, 4, "main");
    assert!(result.is_ok());
    assert_eq!(output, "7\n");
}

#[test]
fn closure_and_function_value_calls_share_the_same_counter() {
    let (_, result) = run(VALUES, 2, "main");
    resource_limit(&failure(result), 2, 3, "increment");
    let (output, result) = run(VALUES, 3, "main");
    assert!(result.is_ok());
    assert_eq!(output, "2 3\n");
}

#[test]
fn loops_defaults_and_sequential_returns_do_not_accumulate_depth() {
    let (_, result) = run(SEQUENTIAL, 1, "loop_only");
    assert!(matches!(result, Ok(Value::Int(100))));
    let (_, result) = run(SEQUENTIAL, 1, "main");
    resource_limit(&failure(result), 1, 2, "leaf");
    let (output, result) = run(SEQUENTIAL, 2, "main");
    assert!(result.is_ok());
    assert_eq!(output, "100\n");
}

#[test]
fn implicit_close_is_exempt_and_its_helper_is_an_ordinary_call() {
    let (output, result) = run(CLEANUP, 1, "main");
    assert_eq!(output, "closed implicit\n");
    resource_limit(&failure(result), 1, 2, "helper");
    let (output, result) = run(CLEANUP, 2, "main");
    assert!(result.is_ok());
    assert_eq!(output, "closed implicit\nhelper\n");
    let (output, result) = run(CLEANUP, 2, "explicit_entry");
    assert_eq!(output, "closed explicit\n");
    resource_limit(&failure(result), 2, 3, "helper");
}

#[test]
fn refused_transferred_resource_parameters_close_before_the_caller() {
    let (output, result) = run(TRANSFERRED, 1, "main");
    resource_limit(&failure(result), 1, 2, "take");
    assert_eq!(output, "closed borrowed\nclosed value\nclosed outer\n");
}

#[test]
fn zero_host_entry_closes_owned_arguments_without_entering_the_body() {
    let (modules, checked) = load(TRANSFERRED);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let id = crate::check::types::StructId(
        checked
            .world
            .structs
            .iter()
            .position(|info| info.module == checked.entry && info.name == "Ledger")
            .expect("resource fixture") as u32,
    );
    let args = ["first", "second"]
        .into_iter()
        .map(|name| Value::Struct {
            id,
            fields: Heap::new(vec![Value::str(name)]),
        })
        .collect();
    let mut output = Vec::new();
    let mut err = Vec::new();
    let result = {
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut err);
        let mut interp = Interp::with_profile(&checked, &units, &mut driver, profile(0))
            .expect("matching driver profile");
        let result = interp.call_named_fn_with(named(&checked, "own"), args);
        assert_eq!(interp.depth.active(), 0);
        assert!(interp.stack.is_empty());
        result
    };
    let panic = failure(result);
    assert_eq!(
        resource_limit(&panic, 0, 1, "own").site,
        FailureSite::HostEntry
    );
    assert!(panic.suppressed.is_empty());
    assert_eq!(
        String::from_utf8(output).expect("text"),
        "closed second\nclosed first\n"
    );
    assert!(err.is_empty());
}

#[test]
fn termination_keeps_its_primary_and_continues_cleanup_after_depth_refusals() {
    let (modules, checked) = load(TERMINATION_CLEANUP);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let launch = crate::authority::Launch::unflagged(&checked);
    for use_vm in [false, true] {
        for requested in [0, 4] {
            for budget in [1, 2] {
                let mut output = Vec::new();
                let mut stderr = Vec::new();
                let outcome = {
                    let args = vec!["argument".to_string(); requested as usize];
                    let inner = crate::runtime::ProductionDriver::new(
                        args,
                        TEST_SEED,
                        &mut output,
                        &mut stderr,
                    );
                    let mut driver = driver::FinishSpy::new(inner, profile(budget));
                    let outcome = if use_vm {
                        crate::vm::run_main_with_profile(
                            &checked,
                            &units,
                            &launch,
                            &mut driver,
                            profile(budget),
                        )
                    } else {
                        crate::interp::run_main_with_profile(
                            &checked,
                            &units,
                            &launch,
                            &mut driver,
                            profile(budget),
                        )
                    };
                    assert_eq!((driver.begins, driver.finishes), (1, 1));
                    assert_eq!(driver.requested_exits(), [requested]);
                    outcome
                };
                assert!(outcome.entry_error.is_none() && outcome.configuration_error.is_none());
                let failure = outcome
                    .failure_detail
                    .expect("termination remains typed even for exit zero");
                assert_eq!(failure.cause, FailureCause::Termination(requested));
                assert_eq!(
                    outcome.code,
                    if requested == 0 && budget == 1 {
                        1
                    } else {
                        requested
                    }
                );
                if budget == 1 {
                    assert_eq!(failure.suppressed.len(), 2);
                    for suppressed in &failure.suppressed {
                        resource_limit(suppressed, 1, 2, "helper");
                        assert!(suppressed.suppressed.is_empty());
                    }
                    let rendered = outcome.failure.expect("cleanup failures are rendered");
                    assert_eq!(rendered.matches("suppressed resource limit reached: guest-call-depth (limit 1, attempted 2)").count(), 2);
                    assert_eq!(
                        String::from_utf8(output).expect("text"),
                        "closed second\nclosed first\n"
                    );
                } else {
                    assert!(failure.suppressed.is_empty());
                    assert!(outcome.failure.is_none());
                    assert_eq!(
                        String::from_utf8(output).expect("text"),
                        "closed second\nhelper\nclosed first\nhelper\n"
                    );
                }
                assert!(stderr.is_empty());
            }
        }
    }
}

#[test]
fn nested_cleanup_limits_remain_visible_beneath_later_exit_requests() {
    let (modules, checked) = load(NESTED_TERMINATION_CLEANUP);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let launch = crate::authority::Launch::unflagged(&checked);
    for use_vm in [false, true] {
        for requested in [0, 7] {
            for budget in [1, 2] {
                let mut output = Vec::new();
                let mut stderr = Vec::new();
                let outcome = {
                    let inner = crate::runtime::ProductionDriver::new(
                        vec!["argument".to_string(); requested as usize],
                        TEST_SEED,
                        &mut output,
                        &mut stderr,
                    );
                    let mut driver = driver::FinishSpy::new(inner, profile(budget));
                    let outcome = if use_vm {
                        crate::vm::run_main_with_profile(
                            &checked,
                            &units,
                            &launch,
                            &mut driver,
                            profile(budget),
                        )
                    } else {
                        crate::interp::run_main_with_profile(
                            &checked,
                            &units,
                            &launch,
                            &mut driver,
                            profile(budget),
                        )
                    };
                    assert_eq!((driver.begins, driver.finishes), (1, 1));
                    assert_eq!(driver.requested_exits(), [requested, 4]);
                    outcome
                };
                assert!(outcome.entry_error.is_none() && outcome.configuration_error.is_none());
                assert_eq!(
                    outcome.code,
                    if requested == 0 && budget == 1 {
                        1
                    } else {
                        requested
                    }
                );
                let failure = outcome.failure_detail.expect("typed termination");
                assert_eq!(failure.cause, FailureCause::Termination(requested));
                let later_exit = &failure.suppressed[0];
                assert_eq!(later_exit.cause, FailureCause::Termination(4));
                let nested = if use_vm {
                    assert!(later_exit.suppressed.is_empty());
                    failure.suppressed.get(1)
                } else {
                    assert_eq!(failure.suppressed.len(), 1);
                    later_exit.suppressed.first()
                };
                assert_eq!(
                    failure.suppressed.len() + later_exit.suppressed.len(),
                    if budget == 1 { 2 } else { 1 }
                );
                let mut expected_headlines = vec!["suppressed exit(4)"];
                let mut expected_panic_headlines = vec!["suppressed panic: exit(4)"];
                if budget == 1 {
                    let nested = nested.expect("the cleanup helper is refused");
                    resource_limit(nested, 1, 2, "helper");
                    assert!(nested.suppressed.is_empty());
                    let message = "suppressed resource limit reached: guest-call-depth (limit 1, attempted 2)";
                    expected_headlines.push(message);
                    expected_panic_headlines.push(message);
                } else {
                    assert!(nested.is_none());
                }
                let rendered = outcome.failure.expect("the later exit is rendered");
                let headlines = |text: &str| {
                    text.lines()
                        .filter(|line| line.starts_with("suppressed "))
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                };
                assert_eq!(headlines(&rendered), expected_headlines);
                assert_eq!(
                    headlines(&crate::interp::render_panic(&failure, &units)),
                    expected_panic_headlines
                );
                assert_eq!(
                    String::from_utf8(output).expect("text"),
                    if budget == 1 {
                        "closed outer\nclosed inner\nclosed remaining\n"
                    } else {
                        "closed outer\nclosed inner\nhelper\nclosed remaining\n"
                    }
                );
                assert!(stderr.is_empty());
            }
        }
    }
}

#[test]
fn drivers_finish_once_after_success_root_refusal_and_configuration_refusal() {
    let (modules, checked) = load(ENTRY);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let launch = crate::authority::Launch::unflagged(&checked);
    for use_vm in [false, true] {
        for (configured, requested) in [(1, 1), (0, 0), (2, 1)] {
            let mut output = Vec::new();
            let mut stderr = Vec::new();
            let outcome = {
                let inner = crate::runtime::ProductionDriver::new(
                    Vec::new(),
                    TEST_SEED,
                    &mut output,
                    &mut stderr,
                );
                let mut driver = driver::FinishSpy::new(inner, profile(configured));
                let outcome = if use_vm {
                    crate::vm::run_main_with_profile(
                        &checked,
                        &units,
                        &launch,
                        &mut driver,
                        profile(requested),
                    )
                } else {
                    crate::interp::run_main_with_profile(
                        &checked,
                        &units,
                        &launch,
                        &mut driver,
                        profile(requested),
                    )
                };
                assert_eq!((driver.begins, driver.finishes), (1, 1));
                assert!(driver.requested_exits().is_empty());
                if configured != requested || requested == 0 {
                    assert!(driver.effect_trace().is_empty());
                }
                outcome
            };
            assert!(stderr.is_empty());
            assert!(outcome.entry_error.is_none());
            if configured != requested {
                assert_eq!(outcome.code, 1);
                assert!(outcome.failure_detail.is_none());
                assert_eq!(
                    outcome.configuration_error,
                    Some(crate::execution::ConfigurationError::DriverCallDepth {
                        configured,
                        requested
                    })
                );
                assert_eq!(
                    outcome.failure.as_deref(),
                    Some("error: driver max-call-depth differs: configured 2, requested 1")
                );
                assert!(output.is_empty());
            } else if requested == 0 {
                assert_eq!(outcome.code, 1);
                assert!(outcome.configuration_error.is_none());
                resource_limit(
                    &outcome.failure_detail.expect("typed root refusal"),
                    0,
                    1,
                    "main",
                );
                assert!(output.is_empty());
            } else {
                assert_eq!(outcome.code, 0);
                assert!(outcome.failure.is_none() && outcome.failure_detail.is_none());
                assert!(outcome.configuration_error.is_none());
                assert_eq!(String::from_utf8(output).expect("text"), "body\n");
            }
        }
    }
}

#[test]
fn copy_inout_fields_keep_complete_nominal_owners_on_failure_and_refill_on_success() {
    for (ty, initial, mutation, before, after) in [
        ("Int", "1", "field += 1", "1", "2"),
        (
            "String",
            "\"before\"",
            "field = \"after\"",
            "before",
            "after",
        ),
        ("List<Int>", "[1]", "field.push(2)", "[1]", "[1, 2]"),
    ] {
        for fails in [false, true] {
            let stop = if fails { "let zero = 1 / 0" } else { "" };
            let source = format!(
                r#"
resource Owner {{ field: {ty} }}
fn close(value: Owner) uses io {{
    match value {{ Owner(field: field) => print("closed {{field}}") }}
}}
fn change(field: inout {ty}) {{
    {mutation}
    {stop}
}}
fn main() uses io {{
    var owner = Owner(field: {initial})
    change(&owner.field)
}}
"#
            );
            let (output, result) = run(&source, 8, "main");
            assert_eq!(
                output,
                format!("closed {}\n", if fails { before } else { after })
            );
            if fails {
                assert_eq!(failure(result).message, "division by zero");
            } else {
                assert!(result.is_ok());
            }
        }
    }
}

#[test]
fn resolved_named_ufcs_seating_preserves_disjoint_move_and_copy_siblings() {
    let source = r#"
resource Marker { name: String }
struct Pair { first: Marker, count: Int, second: Marker }
fn close(value: Marker) uses io {
    match value { Marker(name: name) => print("closed {name}") }
}
fn change(first: inout Marker, count: inout Int, second: inout Marker, extra: Int = 3) uses io {
    first.name = "changed first"
    count += extra
    second.name = "changed second"
}
fn forward<T>(value: inout T) {}
fn index(value: Int) -> Int uses io {
    print("index {value}")
    value
}
fn main() uses io {
    var pair = Pair(first: Marker(name: "first"), count: 1, second: Marker(name: "second"))
    pair.first.change(second: &pair.second, count: &pair.count)
    forward(&pair.first)
    var counts = [10, 20]
    change(second: &pair.second, count: &counts[index(1)], first: &pair.first)
    print("counts {counts}, original {pair.count}")
}
"#;
    let (output, result) = run(source, 8, "main");
    assert!(result.is_ok());
    assert_eq!(
        output,
        "index 1\ncounts [10, 23], original 4\nclosed changed second\nclosed changed first\n"
    );
}

#[test]
fn copy_inout_transfer_requires_unobserved_direct_storage() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/wirm_ownership/copy_inout_seating_preserves_values_and_nominal_failure_observers-01.wzi"
    );
    let (modules, checked) = load(source);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let info = checked.world.fn_info(named(&checked, "main"));
    let call = *checked.module_tables()[0]
        .call_resolutions
        .iter()
        .find(|(_, call)| !call.inout_sources.is_empty())
        .unwrap()
        .0;
    let mut output = Vec::new();
    let mut err = Vec::new();
    let mut driver =
        crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut err);
    let interp = Interp::with_profile(&checked, &units, &mut driver, profile(32)).unwrap();
    let mut frame = interp.new_frame(info.module, info.body);
    assert!(!frame.closing);
    frame.slots[0] = Slot::Direct(Value::unit());
    let mut place = Place {
        root: NameRes::Local(0),
        projs: Vec::new(),
        span: Span::new(0, 0),
    };
    assert!(interp.can_move_copy_inout(&frame, call, &place));
    place.projs.push(Proj::Field(0));
    assert!(interp.can_move_copy_inout(&frame, call, &place));
    place.projs.push(Proj::ListIdx(0));
    assert!(interp.can_move_copy_inout(&frame, call, &place));
    place
        .projs
        .push(Proj::Key(MapKey::of(&Value::Int(0)).unwrap()));
    assert!(interp.can_move_copy_inout(&frame, call, &place));
    place.projs.push(Proj::Slice(Value::unit()));
    assert!(!interp.can_move_copy_inout(&frame, call, &place));
    place.projs.clear();
    frame.closing = true;
    assert!(!interp.can_move_copy_inout(&frame, call, &place));
    frame.closing = false;
    frame.slots[0] = Slot::Cell(Heap::new(RefCell::new(Value::unit())));
    assert!(!interp.can_move_copy_inout(&frame, call, &place));
    place.root = NameRes::Capture(0);
    assert!(!interp.can_move_copy_inout(&frame, call, &place));
}

#[test]
fn ordinary_copy_inout_seating_avoids_cow_and_shared_aliases_still_detach() {
    for (source, shared) in [
        (
            include_str!(
                "../../../tests/fixtures/embedded/programs/wirm_ownership/copy_inout_seating_preserves_values_and_nominal_failure_observers-01.wzi"
            ),
            false,
        ),
        (
            include_str!(
                "../../../tests/fixtures/embedded/programs/wirm_ownership/copy_inout_seating_preserves_values_and_nominal_failure_observers-02.wzi"
            ),
            true,
        ),
    ] {
        let (modules, checked) = load(source);
        let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
        let mut output = Vec::new();
        crate::interp::heap::reset_counters();
        let result = crate::interp::run_main(
            &checked,
            &units,
            vec!["main.wzi".into()],
            TEST_SEED,
            &mut output,
        );
        let counters = crate::interp::heap::counters();
        crate::interp::heap::stop_counters();
        assert!(result.is_ok(), "{result:?}");
        if shared {
            assert!(counters.cow_clones > 0, "{counters:?}");
        } else {
            assert_eq!(counters.cow_clones, 0, "{counters:?}");
        }
    }
}

#[test]
fn nominal_cleanup_owners_and_canonical_close_frames_prevent_copy_transfer() {
    let source = format!(
        include_str!(
            "../../../tests/fixtures/embedded/templates/wirm_ownership/nominal_copy_inout_seating_retains_original-01.wzi"
        ),
        body = "()",
        close_body = "()"
    );
    let (modules, checked) = load(&source);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let main = checked.world.fn_info(named(&checked, "main"));
    let close = checked.world.fn_info(named(&checked, "close"));
    let call = *checked.module_tables()[0]
        .call_resolutions
        .iter()
        .find(|(expr, call)| {
            !call.inout_sources.is_empty()
                && !checked.module_tables()[0].pre_call_drops[expr].is_empty()
        })
        .unwrap()
        .0;
    let mut output = Vec::new();
    let mut err = Vec::new();
    let mut driver =
        crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut err);
    let interp = Interp::with_profile(&checked, &units, &mut driver, profile(32)).unwrap();
    assert!(interp.new_frame(close.module, close.body).closing);
    assert!(!interp.const_frame(main.module).closing);
    let mut frame = interp.new_frame(main.module, main.body);
    let slot = checked.module_tables()[0].pre_call_drops[&call][0].slot;
    frame.slots[slot as usize] = Slot::Direct(Value::unit());
    let place = Place {
        root: NameRes::Local(slot),
        projs: vec![Proj::Field(0)],
        span: Span::new(0, 0),
    };
    assert!(!interp.can_move_copy_inout(&frame, call, &place));
}

#[test]
fn retained_nominal_copy_inout_preserves_primary_and_suppressed_failure() {
    let source = format!(
        include_str!(
            "../../../tests/fixtures/embedded/templates/wirm_ownership/nominal_copy_inout_seating_retains_original-01.wzi"
        ),
        body = "panic(\"callee\")",
        close_body = "panic(\"close\")"
    );
    let (output, result) = run(&source, 32, "main");
    let panic = failure(result);
    assert_eq!(output, "closed [1]\n");
    assert_eq!(panic.message, "callee");
    assert_eq!(panic.suppressed.len(), 1);
    assert_eq!(panic.suppressed[0].message, "close");
}

#[test]
fn copy_inout_cell_stays_observable_during_callback_reentry() {
    let source = include_str!(
        "../../../tests/fixtures/embedded/programs/wirm_ownership/copy_inout_seating_preserves_values_and_nominal_failure_observers-02.wzi"
    );
    let (output, result) = run(source, 32, "main");
    assert!(result.is_ok());
    assert_eq!(output, "[1]\n[1, 2]\n[3]\n[3, 4]\n7\n[7, 8]\n");
}

#[test]
fn proved_replacement_moves_the_direct_owner_and_preserves_real_aliases() {
    let (modules, checked) = load("fn main() {\n var values = [1]\n values = values\n}");
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let main = checked.world.fn_info(named(&checked, "main"));
    let (read, slot) = replacement_read(&checked, main.body, main.module);
    for shared in [false, true] {
        let mut output = Vec::new();
        let mut err = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut err);
        let mut interp = Interp::with_profile(&checked, &units, &mut driver, profile(32)).unwrap();
        let mut frame = interp.new_frame(main.module, main.body);
        crate::interp::heap::reset_counters();
        let values = WzList::new(vec![Value::Int(1)]);
        let alias = shared.then(|| values.clone());
        frame.slots[slot as usize] = Slot::Direct(Value::List(values));
        let retains = crate::interp::heap::counters().retains;
        let Value::List(mut values) = interp.eval_resolved_name(&mut frame, read).unwrap() else {
            panic!("the proved read retains the list value");
        };
        assert_eq!(crate::interp::heap::counters().retains, retains);
        assert!(matches!(
            frame.slots[slot as usize],
            Slot::Direct(Value::Unit)
        ));
        values.push(Value::Int(2));
        assert_eq!(
            crate::interp::heap::counters().cow_clones,
            u64::from(shared)
        );
        if let Some(alias) = &alias {
            assert!(matches!(alias.as_slice(), [Value::Int(1)]));
        }
        let place = Place {
            root: NameRes::Local(slot),
            projs: Vec::new(),
            span: modules[0].ast().expr(read).span,
        };
        interp
            .place_write(&mut frame, &place, Value::List(values))
            .unwrap();
        assert!(matches!(
            &frame.slots[slot as usize],
            Slot::Direct(Value::List(values))
                if matches!(values.as_slice(), [Value::Int(1), Value::Int(2)])
        ));
        drop(frame);
        drop(alias);
        drop(interp);
        let counters = crate::interp::heap::counters();
        crate::interp::heap::stop_counters();
        assert_eq!(counters.live, 0, "{counters:?}");
        assert_eq!(counters.allocations, counters.logical_frees, "{counters:?}");
    }
}

#[test]
fn replacement_requires_its_exact_body_and_direct_slot_at_execution() {
    let (modules, checked) = load("fn main() {\n var values = [1]\n values = values\n}");
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let main = checked.world.fn_info(named(&checked, "main"));
    let (read, slot) = replacement_read(&checked, main.body, main.module);
    for cell in [false, true] {
        let mut output = Vec::new();
        let mut err = Vec::new();
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), TEST_SEED, &mut output, &mut err);
        let mut interp = Interp::with_profile(&checked, &units, &mut driver, profile(32)).unwrap();
        let mut frame = interp.new_frame(main.module, main.body);
        crate::interp::heap::reset_counters();
        let value = Value::List(WzList::new(vec![Value::Int(1)]));
        if cell {
            frame.slots[slot as usize] = Slot::Cell(Heap::new(RefCell::new(value)));
        } else {
            frame.slots[slot as usize] = Slot::Direct(value);
            frame.bounds_key = None;
        }
        let retains = crate::interp::heap::counters().retains;
        let value = interp.eval_resolved_name(&mut frame, read).unwrap();
        assert_eq!(crate::interp::heap::counters().retains, retains + 1);
        assert!(matches!(value, Value::List(_)));
        assert!(matches!(interp.read_slot(&frame, slot), Value::List(_)));
        drop(value);
        drop(frame);
        drop(interp);
        let counters = crate::interp::heap::counters();
        crate::interp::heap::stop_counters();
        assert_eq!(counters.live, 0, "{counters:?}");
        assert_eq!(counters.allocations, counters.logical_frees, "{counters:?}");
    }
}

#[test]
fn replacement_normal_writeback_preserves_a_snapshot() {
    let source = r#"
fn main() uses io {
    var values = [1]
    let snapshot = values
    values = values
    values.push(2)
    print("{snapshot} {values}")
}
"#;
    let (output, result) = run(source, 8, "main");
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(output, "[1] [1, 2]\n");
}

#[test]
fn replacement_rhs_failure_unwinds_with_primary_and_suppressed_cleanup() {
    let source = r#"
resource Guard { name: String }
fn close(guard: Guard) uses io {
    match guard {
        Guard(name: name) => {
            print("closed {name}")
            panic("close")
        }
    }
}
fn main() uses io {
    var value = 8
    let guard = Guard(name: "held")
    value = value / (1 - 1)
}
"#;
    let (_, checked) = load(source);
    let main = checked.world.fn_info(named(&checked, "main"));
    replacement_read(&checked, main.body, main.module);
    let (output, result) = run(source, 8, "main");
    let panic = failure(result);
    assert_eq!(output, "closed held\n");
    assert_eq!(panic.message, "division by zero");
    assert_eq!(panic.suppressed.len(), 1);
    assert_eq!(panic.suppressed[0].message, "close");
}

#[test]
fn a_replaced_concat_builder_extends_in_place_and_an_alias_still_copies() {
    for element in ["Int", "List<Int>"] {
        let retains = [64, 128, 256].map(|n| {
            let counters = concat_builder_counters(n, element, false);
            assert_eq!(counters.cow_clones, 0, "{element} {n}: {counters:?}");
            counters.retains
        });
        assert_eq!(
            retains[2] - retains[1],
            2 * (retains[1] - retains[0]),
            "{element}"
        );
        let aliased = concat_builder_counters(64, element, true);
        assert_eq!(aliased.cow_clones, 64, "{element}: {aliased:?}");
    }
}

#[test]
fn a_transferred_replacement_unwinds_from_a_later_argument_and_the_callee() {
    for (body, message) in [
        ("out = joined(out, stop())", "after the transfer"),
        ("out = failing(out)", "inside the callee"),
    ] {
        let source = format!(
            "fn stop() -> List<Int> uses io {{\n    print(\"stopping\")\n    panic(\"after the transfer\")\n}}\nfn joined(left: List<Int>, right: List<Int>) -> List<Int> {{ left.concat(right) }}\nfn failing(values: List<Int>) -> List<Int> uses io {{\n    print(\"{{values.len()}}\")\n    panic(\"inside the callee\")\n}}\nfn main() uses io {{\n    var out = [1, 2]\n    {body}\n}}\n"
        );
        let (_, checked) = load(&source);
        let main = checked.world.fn_info(named(&checked, "main"));
        replacement_read(&checked, main.body, main.module);
        crate::interp::heap::reset_counters();
        let (_, result) = run(&source, 8, "main");
        let counters = crate::interp::heap::counters();
        crate::interp::heap::stop_counters();
        assert_eq!(failure(result).message, message);
        assert_eq!(counters.live, 0, "{body}: {counters:?}");
        assert_eq!(
            counters.allocations, counters.logical_frees,
            "{body}: {counters:?}"
        );
    }
}

#[test]
fn a_transferred_replacement_survives_a_depth_refusal_in_a_nested_call() {
    let source = "fn deep(values: List<Int>, n: Int) -> List<Int> {\n    if n == 0 { values } else { deep(values, n - 1) }\n}\nfn main() {\n    var out = [1]\n    out = deep(out, 16)\n}\n";
    let (_, checked) = load(source);
    let main = checked.world.fn_info(named(&checked, "main"));
    replacement_read(&checked, main.body, main.module);
    crate::interp::heap::reset_counters();
    let (_, result) = run(source, 8, "main");
    let counters = crate::interp::heap::counters();
    crate::interp::heap::stop_counters();
    let panic = failure(result);
    resource_limit(&panic, 8, 9, "deep");
    assert_eq!(counters.live, 0, "{counters:?}");
    assert_eq!(counters.allocations, counters.logical_frees, "{counters:?}");
}
