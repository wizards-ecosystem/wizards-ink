#[cfg(target_os = "linux")]
mod binding;
mod calls;
#[cfg(not(target_family = "wasm"))]
mod component;
mod dirty;
#[cfg(not(target_family = "wasm"))]
mod native;
mod places;
mod tasks;
mod unwind;

use super::*;

use crate::check::types::FnId;
use crate::execution::{CallDepth, ExecutionProfile};
use crate::interp::ModuleUnit;
use crate::interp::value::TaskResult;
use crate::project;

use super::tasks::{SchedulerTaskHandle, TaskState};

#[test]
fn coverage_sessions_require_quiescence_and_allow_completed_session_reuse() {
    for unfinished in [false, true] {
        let source = if unfinished {
            include_str!("../../../tests/fixtures/embedded/programs/coverage/cleanup_failure.wzi")
        } else {
            include_str!("../../../tests/fixtures/embedded/programs/coverage/cleanup_paths.wzi")
        };
        let modules = project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap();
        let checked = project::check_modules(&modules, 0).unwrap();
        let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
        let program = crate::vm::compile(&checked, &units).unwrap();
        let mut driver = crate::runtime::SimulationDriver::new(41);
        let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
        if unfinished {
            vm.bound_matrix(crate::vm::fault_matrix::MatrixOptions {
                steps_per_phase: 200,
                ..Default::default()
            })
            .unwrap();
            vm.enable_coverage().unwrap();
            vm.call_test(1)
                .expect_err("the looping cleanup cannot finish");
            let report = vm.take_coverage(&units).unwrap().unwrap();
            assert!(!report.cleanup_complete);
            assert!(!report.unfinished_bodies.is_empty());
            assert!(vm.enable_coverage().unwrap_err().contains("quiescent"));
            assert!(vm.coverage.is_none());
        } else {
            for _ in 0..2 {
                vm.enable_coverage().unwrap();
                vm.call_test(0).unwrap();
                assert!(vm.take_coverage(&units).unwrap().unwrap().cleanup_complete);
            }
        }
    }
}
