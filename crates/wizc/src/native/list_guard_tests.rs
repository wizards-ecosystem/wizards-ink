use super::*;
use crate::check::types::ModuleId;
use crate::execution::FailureCause;
use crate::span::Span;

pub(super) fn compile(source: &str) -> (crate::check::Checked, Program) {
    let modules = crate::project::with_prelude(vec![
        crate::project::analyze_source("main", "main.wzi", source.to_string())
            .expect("the fixture analyzes"),
    ])
    .expect("the prelude loads");
    let checked = crate::project::check_modules(&modules, 0).expect("the fixture checks");
    assert!(
        checked
            .module_tables()
            .iter()
            .all(|tables| tables.diagnostics.is_empty()),
        "the fixture checks cleanly"
    );
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("the fixture compiles");
    (checked, program)
}

#[derive(Debug, PartialEq)]
struct Outcome {
    stdout: String,
    trap: Option<(String, FailureCause, ModuleId, Span)>,
}

fn run(
    program: &Program,
    checked: &crate::check::Checked,
    native: Option<&NativeProgram>,
) -> Outcome {
    let main = checked.main_fn().expect("main");
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut stdout,
        &mut stderr,
    );
    let result = match native {
        Some(native) => crate::vm::Vm::new_native(program, checked, &mut driver, native)
            .expect("native vm")
            .call_named_fn(main),
        None => crate::vm::Vm::new(program, checked, &mut driver)
            .expect("vm")
            .call_named_fn(main),
    };
    drop(driver);
    Outcome {
        stdout: String::from_utf8(stdout).expect("utf-8"),
        trap: result
            .err()
            .map(|panic| (panic.message, panic.cause, panic.module, panic.span)),
    }
}

/// Runs `main` on the VM and with its loops native, and returns the VM's outcome
/// once the two agree on the output and on any trap's message and site.
fn agree(source: &str) -> Outcome {
    let (checked, program) = compile(source);
    let native = NativeProgram::compile(&program).expect("the fixture lowers natively");
    let main = program
        .fn_body(checked.main_fn().expect("main"))
        .expect("main body");
    assert_eq!(native.require_native_hot_paths(&program, main), Ok(()));
    let vm = run(&program, &checked, None);
    assert_eq!(run(&program, &checked, Some(&native)), vm);
    vm
}

fn trap(outcome: &Outcome) -> &str {
    &outcome.trap.as_ref().expect("the program traps").0
}

pub(super) const SHORT_WITH_BRANCH: &str = "\
fn main() uses io {
    var xs = [1, 2]
    var skipped = 0
    for i in 0..100 {
        if i > 1000 {
            skipped = skipped + 1
        }
        xs[i % 8] = 5
    }
    print(\"{xs[0]} {skipped}\")
}
";

pub(super) const SHORT: &str = "\
fn main() uses io {
    var xs = [1, 2]
    for i in 0..100 {
        xs[i % 8] = 5
    }
    print(\"{xs[0]}\")
}
";

pub(super) const SHARED_WITH_BRANCH: &str = "\
fn main() uses io {
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
    let ys = xs
    var skipped = 0
    for i in 0..100 {
        if i > 1000 {
            skipped = skipped + 1
        }
        xs[i % 8] = 5
    }
    print(\"{ys[0]} {xs[0]} {ys[7]} {skipped}\")
}
";

pub(super) const SHARED: &str = "\
fn main() uses io {
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
    let ys = xs
    for i in 0..100 {
        xs[i % 8] = 5
    }
    print(\"{ys[0]} {xs[0]} {ys[7]}\")
}
";

pub(super) const SUMMED_WITH_BRANCH: &str = "\
fn main() uses io {
    var xs = [1, 2]
    var skipped = 0
    for i in 0..100 {
        let a = i % 4
        let b = i % 3
        if i > 1000 {
            skipped = skipped + 1
        }
        xs[a + b] = 5
    }
    print(\"{xs[0]} {skipped}\")
}
";

pub(super) const SUMMED: &str = "\
fn main() uses io {
    var xs = [1, 2]
    for i in 0..100 {
        let a = i % 4
        let b = i % 3
        xs[a + b] = 5
    }
    print(\"{xs[0]}\")
}
";

pub(super) const NESTED: &str = "\
fn main() uses io {
    var xs = [1, 2]
    var rounds = 0
    for j in 0..3 {
        rounds = rounds + j
        for i in 0..100 {
            xs[i % 8] = 5
        }
    }
    print(\"{xs[0]} {rounds}\")
}
";

pub(super) const SEQUENTIAL: &str = "\
fn main() uses io {
    var xs: List<Int> = []
    for k in 0..2 {
        xs.push(k)
    }
    for i in 0..100 {
        xs[i % 8] = 5
    }
    print(\"{xs[0]}\")
}
";

pub(super) const IN_BOUNDS: &str = "\
fn main() uses io {
    var xs: List<Int> = []
    for k in 0..8 {
        xs.push(k)
    }
    var total = 0
    for i in 0..20000 {
        if i % 3 == 0 {
            total = total + xs[i % 8]
        }
        xs[i % 8] = xs[(i + 1) % 8] + 1
    }
    print(\"{total} {xs[0]} {xs[7]}\")
}
";

pub(super) const CONTINUATION: &str = "fn same(values: List<Int>) -> List<Int> {
    values
}

fn bump(n: Int) -> Int {
    n + 1
}

fn main() uses io {
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
    var ys = [0]
    var t = 0
    for i in 0..100 {
        ys = same(xs)
        xs[i % 8] = i
        t = bump(t)
    }
    print(\"{ys[3]} {xs[3]} {t}\")
}
";

const OUT_OF_BOUNDS: &str = "index 2 is out of bounds (length 2)";

#[test]
fn a_short_list_written_past_its_end_behind_a_second_loop_entry_traps_like_the_vm() {
    assert_eq!(trap(&agree(SHORT_WITH_BRANCH)), OUT_OF_BOUNDS);
}

#[test]
fn a_short_list_written_past_its_end_in_a_single_entry_loop_traps_like_the_vm() {
    assert_eq!(trap(&agree(SHORT)), OUT_OF_BOUNDS);
}

#[test]
fn a_shared_list_written_behind_a_second_loop_entry_is_copied_like_the_vm() {
    assert_eq!(agree(SHARED_WITH_BRANCH).stdout, "1 5 8 0\n");
}

#[test]
fn a_shared_list_written_in_a_single_entry_loop_is_copied_like_the_vm() {
    assert_eq!(agree(SHARED).stdout, "1 5 8\n");
}

#[test]
fn a_summed_index_written_behind_a_second_loop_entry_traps_like_the_vm() {
    assert_eq!(trap(&agree(SUMMED_WITH_BRANCH)), OUT_OF_BOUNDS);
}

#[test]
fn a_summed_index_written_in_a_single_entry_loop_traps_like_the_vm() {
    assert_eq!(trap(&agree(SUMMED)), OUT_OF_BOUNDS);
}

#[test]
fn an_inner_loop_entered_from_its_outer_loop_traps_like_the_vm() {
    assert_eq!(trap(&agree(NESTED)), OUT_OF_BOUNDS);
}

#[test]
fn a_loop_entered_from_the_loop_before_it_traps_like_the_vm() {
    assert_eq!(trap(&agree(SEQUENTIAL)), OUT_OF_BOUNDS);
}

#[test]
fn a_list_shared_by_a_call_result_is_copied_after_the_call_like_the_vm() {
    assert_eq!(
        agree(CONTINUATION).stdout,
        "91 99 100
"
    );
}

#[test]
fn guarded_accesses_agree_with_the_vm_across_yields_and_both_loop_entries() {
    assert_eq!(agree(IN_BOUNDS).stdout, "9546189 2858 2859\n");
}
