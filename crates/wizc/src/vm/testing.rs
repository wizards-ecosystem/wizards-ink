use crate::check::Checked;
use crate::interp::{ModuleUnit, TestOutcome};
use wizexec::authority::{Allowance, AuditLog};
use wizvm::testing::Tests;

use super::compile;

pub fn run_tests(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
) -> Result<TestOutcome, wizexec::interp::ExecutionError> {
    run_tests_launched(
        checked,
        units,
        seed,
        filter,
        wizexec::execution::ExecutionProfile::default(),
        &Allowance::default(),
        None,
    )
}

pub fn run_tests_launched(
    checked: &Checked,
    units: &[ModuleUnit<'_>],
    seed: u64,
    filter: Option<&str>,
    profile: wizexec::execution::ExecutionProfile,
    allowance: &Allowance,
    audit: Option<&mut AuditLog>,
) -> Result<TestOutcome, wizexec::interp::ExecutionError> {
    let program = compile(checked, units)?;
    Tests::select(&program, filter).run_bounded(seed, profile, allowance, audit)
}
