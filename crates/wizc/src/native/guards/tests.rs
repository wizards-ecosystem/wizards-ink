use super::*;

use crate::execution::{CallDepth, ExecutionProfile, TaskKey};
use crate::interp::value::{Value as GuestValue, WzList};
use crate::native::tests::{
    CONTINUATION, IN_BOUNDS, NESTED, Outcome, SEQUENTIAL, SHARED, SHARED_WITH_BRANCH, SHORT,
    SHORT_WITH_BRANCH, SUMMED, SUMMED_WITH_BRANCH, compare, compile,
};
use crate::native::{NativeChunk, NativeProgram};
use crate::vm::code::{BodyId, Mode as OperandMode, Operand, Place, Proj, Root, ScalarType};

const OUT_OF_BOUNDS: &str = "index 2 is out of bounds (length 2)";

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

/// The native program of `source`, requiring that every loop `main` reaches runs natively.
fn native_hot(source: &str) -> (crate::check::Checked, Program, NativeProgram) {
    let (checked, program) = compile(source);
    let native = NativeProgram::compile(&program).expect("the fixture lowers natively");
    let main = program
        .fn_body(checked.main_fn().expect("main"))
        .expect("main body");
    assert_eq!(native.require_native_hot_paths(&program, main), Ok(()));
    (checked, program, native)
}

/// The VM's outcome, once it and native `main` agree on the output and any trap.
fn agree(source: &str) -> Outcome {
    let (checked, program, native) = native_hot(source);
    compare(&program, &checked, &native).0
}

fn trap(outcome: &Outcome) -> &str {
    &outcome.trap.as_ref().expect("the program traps").0
}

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

/// One region runs from the build loop through the copy and the write loop, and falls back at `print`.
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

/// No compiled program copies a borrow, so the body is built by hand; its final loop keeps both lists in the state.
#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_write_through_an_owner_after_a_copy_of_its_borrow_leaves_the_copy_alone() {
    let mut program = crate::native::tests::program(
        vec![
            Op::Load(1, Operand::local(0, OperandMode::Borrow)),
            Op::Load(2, Operand::local(1, OperandMode::Copy)),
            Op::Release(1),
            Op::Int(3, 0),
            Op::Int(4, 99),
            Op::WritePath(
                Place {
                    root: Root::Local(0),
                    path: 1,
                },
                Operand::local(4, OperandMode::Move),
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
    state.write_owned_packed(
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

/// A list of five fails its read loop's guard of eight, so the VM runs that loop and traps at index 5.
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

/// `len` keeps the loop off the hot path and exports the read's borrow, through which the VM traps.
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
