use crate::check::types::ModuleId;
use crate::execution::{CallDepth, ExecutionProfile, FailureCause, TaskKey};
use crate::interp::value::{Value as GuestValue, WzList};
use crate::native::{
    NativeChunk, NativeProgram, NativeTransitions, reset_transitions, transitions,
};
use crate::span::Span;
use crate::vm::code::{BodyId, Mode as OperandMode, Operand, Place, Proj, ScalarType};

use super::*;

pub(crate) fn compile(source: &str) -> (crate::check::Checked, Program) {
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

#[derive(PartialEq, Eq, Debug)]
pub(crate) struct Outcome {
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

/// Compiles `source`, lowers it natively, and requires that every loop `main`
/// reaches runs natively.
fn native_hot(source: &str) -> (crate::check::Checked, Program, NativeProgram) {
    let (checked, program) = compile(source);
    let native = NativeProgram::compile(&program).expect("the fixture lowers natively");
    let main = program
        .fn_body(checked.main_fn().expect("main"))
        .expect("main body");
    assert_eq!(native.require_native_hot_paths(&program, main), Ok(()));
    (checked, program, native)
}

/// Runs `main` on the VM, then natively with the transition counters reset, and
/// returns the VM's outcome and the native run's transitions once the two agree
/// on the output and on any trap's message and site.
pub(crate) fn compare(
    program: &Program,
    checked: &crate::check::Checked,
    native: &NativeProgram,
) -> (Outcome, NativeTransitions) {
    let vm = run(program, checked, None);
    reset_transitions();
    let natively = run(program, checked, Some(native));
    let transitions = transitions();
    assert_eq!(natively, vm);
    (vm, transitions)
}

/// Runs `main` on the VM and with its loops native, and returns the VM's outcome
/// once the two agree on the output and on any trap's message and site.
fn agree(source: &str) -> Outcome {
    let (checked, program, native) = native_hot(source);
    compare(&program, &checked, &native).0
}

fn trap(outcome: &Outcome) -> &str {
    &outcome.trap.as_ref().expect("the program traps").0
}

pub(crate) const SHORT_WITH_BRANCH: &str = "\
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

pub(crate) const SHORT: &str = "\
fn main() uses io {
    var xs = [1, 2]
    for i in 0..100 {
        xs[i % 8] = 5
    }
    print(\"{xs[0]}\")
}
";

pub(crate) const SHARED_WITH_BRANCH: &str = "\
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

pub(crate) const SHARED: &str = "\
fn main() uses io {
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
    let ys = xs
    for i in 0..100 {
        xs[i % 8] = 5
    }
    print(\"{ys[0]} {xs[0]} {ys[7]}\")
}
";

pub(crate) const SUMMED_WITH_BRANCH: &str = "\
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

pub(crate) const SUMMED: &str = "\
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

pub(crate) const NESTED: &str = "\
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

pub(crate) const SEQUENTIAL: &str = "\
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

pub(crate) const IN_BOUNDS: &str = "\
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

pub(crate) const CONTINUATION: &str = "fn same(values: List<Int>) -> List<Int> {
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
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_short_list_written_past_its_end_behind_a_second_loop_entry_traps_like_the_vm() {
    assert_eq!(trap(&agree(SHORT_WITH_BRANCH)), OUT_OF_BOUNDS);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_short_list_written_past_its_end_in_a_single_entry_loop_traps_like_the_vm() {
    assert_eq!(trap(&agree(SHORT)), OUT_OF_BOUNDS);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_shared_list_written_behind_a_second_loop_entry_is_copied_like_the_vm() {
    assert_eq!(agree(SHARED_WITH_BRANCH).stdout, "1 5 8 0\n");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_shared_list_written_in_a_single_entry_loop_is_copied_like_the_vm() {
    assert_eq!(agree(SHARED).stdout, "1 5 8\n");
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_summed_index_written_behind_a_second_loop_entry_traps_like_the_vm() {
    assert_eq!(trap(&agree(SUMMED_WITH_BRANCH)), OUT_OF_BOUNDS);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_summed_index_written_in_a_single_entry_loop_traps_like_the_vm() {
    assert_eq!(trap(&agree(SUMMED)), OUT_OF_BOUNDS);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn an_inner_loop_entered_from_its_outer_loop_traps_like_the_vm() {
    assert_eq!(trap(&agree(NESTED)), OUT_OF_BOUNDS);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_loop_entered_from_the_loop_before_it_traps_like_the_vm() {
    assert_eq!(trap(&agree(SEQUENTIAL)), OUT_OF_BOUNDS);
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_list_shared_by_a_call_result_is_copied_after_the_call_like_the_vm() {
    assert_eq!(
        agree(CONTINUATION).stdout,
        "91 99 100
"
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn guarded_accesses_agree_with_the_vm_across_yields_and_both_loop_entries() {
    assert_eq!(agree(IN_BOUNDS).stdout, "9546189 2858 2859\n");
}

const COPIED_BEFORE_A_WRITE_LOOP: &str = "\
fn main() uses io {
    var xs: List<Int> = []
    for i in 0..8 {
        xs.push(i + 1)
    }
    let ys = xs
    for i in 0..20000 {
        xs[i % 8] = i
    }
    print(\"{ys[0]} {xs[0]} {ys[7]} {xs[7]}\")
}
";

/// Native code builds `xs` and copies it into `ys`, which makes the list
/// shared, so the write loop's guard accepts a shared list. The loop's first
/// write finds the owner's tag shared and copies the list, as the VM's
/// copy-on-write does, so `ys` keeps every element. One region runs from the
/// build loop through the copy and the write loop, yielding once per
/// 4,000-unit quantum, and falls back at `print`.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_guarded_write_copies_a_list_native_code_shared_like_the_vm() {
    let (checked, program, native) = native_hot(COPIED_BEFORE_A_WRITE_LOOP);
    let (vm, transitions) = compare(&program, &checked, &native);
    assert_eq!(vm.stdout, "1 19992 8 19999\n");
    assert_eq!(
        (
            transitions.region_starts,
            transitions.vm_fallbacks,
            transitions.exports,
            transitions.yields
        ),
        (4, 4, 4, 20_000 / 4_000),
        "{transitions:?}"
    );
}

const TRAP_IN_A_REFUSED_REGION: &str = "\
fn main() uses io {
    var xs: List<Int> = []
    for i in 0..5 {
        xs.push(i * 7)
    }
    var total = 0
    for i in 0..40000 {
        total += xs[i % 8]
    }
    print(\"{total}\")
}
";

const TRAP_THROUGH_AN_EXPORTED_BORROW: &str = "\
fn main() uses io {
    var xs: List<Int> = []
    for i in 0..8 {
        xs.push(i)
    }
    var total = 0
    for i in 0..100 {
        total += xs[xs.len() - 9 + i]
    }
    print(\"{total}\")
}
";

/// A copy of a borrow shares its owner's list, so a write through the owner
/// must copy the list first, as the VM's copy-on-write does, and the copy keeps
/// every element. The helper that copies retags the owner in memory; compiled
/// code must reload the owner's tag rather than trust the unique tag it cached.
/// No compiled program copies a borrow, so the body is built by hand. It ends in
/// a loop that reads both lists' lengths, and stops at that loop's back edge
/// with its fuel spent, which keeps both lists in the state.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_write_through_an_owner_after_a_copy_of_its_borrow_leaves_the_copy_alone() {
    let mut program = crate::native::tests::program(
        vec![
            Op::Load(
                1,
                Operand {
                    place: Place {
                        root: Root::Local(0),
                        path: 0,
                    },
                    mode: OperandMode::Borrow,
                },
            ),
            Op::Load(
                2,
                Operand {
                    place: Place {
                        root: Root::Local(1),
                        path: 0,
                    },
                    mode: OperandMode::Copy,
                },
            ),
            Op::Release(1),
            Op::Int(3, 0),
            Op::Int(4, 99),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand {
                    place: Place {
                        root: Root::Local(4),
                        path: 0,
                    },
                    mode: OperandMode::Move,
                },
            ),
            Op::IterLen(5, 0),
            Op::IterLen(5, 2),
            Op::Jump(6),
            Op::Jump(0),
        ],
        6,
    );
    program.paths.push(vec![Proj::Index(3)]);
    let body = &mut program.bodies[0];
    let int = Some(ScalarType::Int);
    body.scalar = vec![false, false, false, true, true, true];
    body.scalar_types = vec![None, None, None, int, int, int];
    body.scalar_results = vec![None, None, None, int, int, None, int, int, None, None];
    body.result_scalar = None;
    let native = NativeProgram::compile(&program).expect("the body lowers natively");
    let mut depth = CallDepth::new(ExecutionProfile::default());
    let root = depth.admit().expect("root admission");
    let mut state = native.start_region(BodyId(0)).expect("a region at pc 0");
    state.write_owned(
        0,
        GuestValue::List(WzList::new((1..=4).map(GuestValue::Int).collect())),
    );

    let (chunk, _) = native
        .run_chunk(&mut state, &mut depth, TaskKey::ROOT, 1)
        .expect("the region runs");
    assert!(matches!(chunk, NativeChunk::Yielded));
    let ints = |list: Option<GuestValue>| match list {
        Some(GuestValue::List(list)) => list
            .as_slice()
            .iter()
            .map(|value| match value {
                GuestValue::Int(value) => *value,
                other => panic!("not an integer: {other:?}"),
            })
            .collect::<Vec<_>>(),
        other => panic!("not a list: {other:?}"),
    };
    assert_eq!(ints(state.take_owned(2)), [1, 2, 3, 4]);
    assert_eq!(ints(state.take_owned(0)), [99, 2, 3, 4]);

    state.retire_calls(&mut depth);
    depth.retire(root);
}

/// A list of five fails its read loop's guard, which needs eight. Native code
/// starts one region at the build loop, fails the guard where the build loop
/// falls into the read loop, and exports once; the VM runs the read loop for
/// the rest of the activation and traps at index 5, as it does alone.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_trap_in_a_refused_loop_region_matches_the_vm() {
    let (checked, program, native) = native_hot(TRAP_IN_A_REFUSED_REGION);
    let (vm, transitions) = compare(&program, &checked, &native);
    assert_eq!(trap(&vm), "index 5 is out of bounds (length 5)");
    assert_eq!(
        (
            transitions.region_starts,
            transitions.vm_fallbacks,
            transitions.exports
        ),
        (1, 1, 1),
        "{transitions:?}"
    );
}

/// `xs.len()` copies `xs` while the read's borrow of it is live, which makes the
/// list shared, and compiled code leaves for the VM at `len` in the loop's first
/// turn, exporting that borrow beside its owner. The VM computes index -1 and
/// traps through the exported borrow, as it does alone. The loop's call to
/// `len` keeps it off the native hot path, so only the build loop's region
/// starts, and it exports once.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_trap_through_a_borrow_exported_across_a_copy_of_its_owner_matches_the_vm() {
    let (checked, program) = compile(TRAP_THROUGH_AN_EXPORTED_BORROW);
    let native = NativeProgram::compile(&program).expect("the fixture lowers natively");
    let (vm, transitions) = compare(&program, &checked, &native);
    assert_eq!(trap(&vm), "index -1 is out of bounds (length 8)");
    assert_eq!(
        (
            transitions.region_starts,
            transitions.vm_fallbacks,
            transitions.exports
        ),
        (2, 2, 2),
        "{transitions:?}"
    );
}
