use crate::compiler_control::{
    ACCOUNTING_VERSION, CompilerControl, CompilerError, CompilerLimits, CompilerUsage,
};
use crate::fmt::doc::*;

fn empty(budget: &dyn Budget) -> Result<String, CompilerError> {
    let mut arena = Arena::new(budget);
    let root = arena.nil()?;
    arena.render(root, 90)
}

fn grouped(budget: &dyn Budget) -> Result<String, CompilerError> {
    let mut arena = Arena::new(budget);
    let text = arena.text("x")?;
    let root = arena.group(text)?;
    arena.render(root, 90)
}

fn check(
    build: fn(&dyn Budget) -> Result<String, CompilerError>,
    expected: &str,
    work: u64,
    storage: u64,
) {
    for (work_limit, storage_limit) in [
        (work, storage),
        (work + 1, storage + 1),
        (work - 1, storage),
        (work, storage - 1),
    ] {
        let limits = CompilerLimits {
            work: work_limit,
            storage: storage_limit,
            ..CompilerLimits::V1
        };
        let control = CompilerControl::new(limits.validate().unwrap());
        let result = build(&control);
        if work_limit >= work && storage_limit >= storage {
            assert_eq!(result.as_deref(), Ok(expected));
            assert_eq!(
                control.usage(),
                CompilerUsage {
                    work,
                    storage,
                    ..CompilerUsage::default()
                }
            );
        } else {
            let error = CompilerError::BudgetExceeded {
                accounting_version: ACCOUNTING_VERSION,
                limits,
            };
            assert_eq!(result, Err(error.clone()));
            assert_eq!(control.stop_reason(), Some(error));
        }
    }
}

#[test]
fn empty_layout_has_a_hand_enumerated_build_and_render_bill() {
    check(empty, "\n", 8, 228);
}

#[test]
fn fitting_counts_its_own_frame_and_scan_before_rendering() {
    check(grouped, "x\n", 23, 456);
}

#[test]
fn cancellation_refuses_arena_growth_without_an_owned_document() {
    let control = CompilerControl::new(crate::compiler_control::CompilerProfile::default());
    let mut arena = Arena::new(&control);
    control.cancel_handle().cancel();
    assert_eq!(arena.text("x"), Err(CompilerError::Cancelled));
    assert!(arena.nodes.is_empty());
    assert!(arena.must_break.is_empty());
    assert_eq!(control.usage(), CompilerUsage::default());
}
