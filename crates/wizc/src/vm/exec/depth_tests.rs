mod cancellation;
mod plans;

use super::*;

use crate::check::types::FnId;
use crate::execution::ExecutionProfile;
use crate::execution::{ExecutionOptions, ResourceLimit};
use crate::project::{self, ModuleData};
use crate::vm::code::{OwnershipClass, resume_plan};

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
const TASK_ROOTS: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/guest_depth_vm/children_inherit_the_limit_and_do_not_inherit_occupied_depth_or_ancestry-01.wzi"
);
const CHILD_FAILURE: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/guest_depth_vm/a_child_limit_cancels_and_closes_its_waiting_sibling_before_root_cleanup-01.wzi"
);
const REFUSED_SPAWN: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/guest_depth_vm/a_zero_limit_cleanup_spawn_has_an_unpublished_child_identity-01.wzi"
);
const REFUSED_MOVE: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/guest_depth_vm/a_refused_spawn_closes_what_it_would_have_moved-01.wzi"
);
const PRESTART_CANCEL: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/guest_depth_vm/cancellation_retires_a_reserved_child_without_running_its_body-01.wzi"
);
const RETURN_DELIVERY: &str = include_str!(
    "../../../tests/fixtures/embedded/programs/guest_depth_vm/a_failed_writeback_retains_callee_depth_through_owned_return_cleanup-01.wzi"
);

fn profile(max_call_depth: u32) -> ExecutionProfile {
    ExecutionOptions { max_call_depth }
        .validate()
        .expect("supported profile")
}

fn backends() -> &'static [bool] {
    #[cfg(not(target_family = "wasm"))]
    {
        &[false, true]
    }
    #[cfg(target_family = "wasm")]
    {
        &[false]
    }
}

fn load(source: &str) -> (Vec<ModuleData>, Checked) {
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
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| &tables.diagnostics)
            .collect::<Vec<_>>()
    );
    (modules, checked)
}

fn named(checked: &Checked, name: &str) -> FnId {
    FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.module == checked.entry && info.name == name)
            .expect("fixture entry") as u32,
    )
}

fn run(source: &str, limit: u32, name: &str, use_native: bool) -> (String, Trap<Value>) {
    let (modules, checked) = load(source);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let program = crate::vm::compile(&checked, &units).expect("executable fixture");
    #[cfg(not(target_family = "wasm"))]
    let native = use_native
        .then(|| crate::native::NativeProgram::compile(&program).expect("native compilation"));
    let mut output = Vec::new();
    let mut stderr = Vec::new();
    let result = {
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut output, &mut stderr);
        let result = {
            #[cfg(not(target_family = "wasm"))]
            let mut vm = match &native {
                Some(native) => Vm::new_native_with_profile(
                    &program,
                    &checked,
                    &mut driver,
                    native,
                    profile(limit),
                ),
                None => Vm::new_with_profile(&program, &checked, &mut driver, profile(limit)),
            }
            .expect("valid execution profile");
            #[cfg(target_family = "wasm")]
            let mut vm = {
                assert!(!use_native);
                Vm::new_with_profile(&program, &checked, &mut driver, profile(limit))
                    .expect("valid execution profile")
            };
            vm.fuel = 2;
            let result = vm.call_named_fn(named(&checked, name));
            assert_eq!(
                vm.task(0).depth.active(),
                0,
                "root cleanup retires its calls"
            );
            assert!(vm.frames.is_empty());
            assert!(
                vm.tasks.iter().skip(1).all(Option::is_none),
                "failed scopes quiesce"
            );
            result
        };
        crate::runtime::RuntimeDriver::finish(&mut driver);
        result
    };
    assert!(stderr.is_empty());
    (String::from_utf8(output).expect("text output"), result)
}

fn limit(failure: &Panic, expected: u32, attempted: u64) -> &ResourceLimit {
    let FailureCause::ResourceLimit(cause) = &failure.cause else {
        panic!("expected a resource limit: {failure:?}");
    };
    assert_eq!(cause.limit, expected);
    assert_eq!(cause.attempted, attempted);
    assert_eq!(failure.message, cause.to_string());
    cause
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn roots_and_selected_tests_have_exact_fresh_allowances() {
    for &native in backends() {
        let (output, result) = run(ENTRY, 0, "main", native);
        assert!(output.is_empty());
        let failure = result.expect_err("zero refuses root");
        assert_eq!(limit(&failure, 0, 1).site, FailureSite::HostEntry);
        let (output, result) = run(ENTRY, 1, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "body\n");
    }
    let (modules, checked) = load(ENTRY);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let tests = crate::vm::run_tests_with_profile(&checked, &units, 41, None, profile(0))
        .expect("valid tests");
    assert_eq!(tests.failed(), 2);
    for test in tests.tests {
        assert!(test.output.is_empty());
        assert_eq!(
            limit(&test.failure_detail.expect("typed refusal"), 0, 1).task,
            TaskKey::ROOT
        );
    }
    assert_eq!(
        crate::vm::run_tests_with_profile(&checked, &units, 41, None, profile(1))
            .expect("valid tests")
            .passed(),
        2
    );
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_four_call_chain_keeps_its_permits_across_entry_yields() {
    for &native in backends() {
        let (output, result) = run(CHAIN, 3, "main", native);
        assert!(output.is_empty());
        let failure = result.expect_err("fourth entry exceeds three");
        assert_eq!(limit(&failure, 3, 4).callee.name, "leaf");
        assert_eq!(
            failure
                .stack
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["main", "first", "second", "leaf"]
        );
        let (output, result) = run(CHAIN, 4, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "7\n");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn function_values_and_synthetic_defaults_obey_the_same_boundary() {
    for &native in backends() {
        let (_, result) = run(VALUES, 2, "main", native);
        assert_eq!(
            limit(&result.expect_err("nested value call"), 2, 3)
                .callee
                .name,
            "increment"
        );
        let (output, result) = run(VALUES, 3, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "2 3\n");
        let (_, result) = run(SEQUENTIAL, 1, "loop_only", native);
        assert!(matches!(result, Ok(Value::Int(100))));
        let (output, result) = run(SEQUENTIAL, 2, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "100\n");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn cleanup_is_exempt_while_explicit_close_and_helpers_count() {
    for &native in backends() {
        let (output, result) = run(CLEANUP, 1, "main", native);
        assert_eq!(output, "closed implicit\n");
        assert_eq!(
            limit(&result.expect_err("helper refused at saturation"), 1, 2)
                .callee
                .name,
            "helper"
        );
        let (output, result) = run(CLEANUP, 2, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "closed implicit\nhelper\n");
        let (output, result) = run(CLEANUP, 2, "explicit_entry", native);
        assert_eq!(output, "closed explicit\n");
        limit(&result.expect_err("explicit close owns depth"), 2, 3);
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn refused_transferred_arguments_close_without_copyout_or_body_effects() {
    for &native in backends() {
        let (output, result) = run(TRANSFERRED, 1, "main", native);
        assert_eq!(
            limit(&result.expect_err("callee refused"), 1, 2)
                .callee
                .name,
            "take"
        );
        assert_eq!(output, "closed borrowed\nclosed value\nclosed outer\n");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn children_inherit_the_limit_and_do_not_inherit_occupied_depth_or_ancestry() {
    for &native in backends() {
        let (output, result) = run(TASK_ROOTS, 2, "main", native);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(output, "14\n");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_child_limit_cancels_and_closes_its_waiting_sibling_before_root_cleanup() {
    for &native in backends() {
        let (output, result) = run(CHILD_FAILURE, 1, "main", native);
        let failure = result.expect_err("child helper refused");
        let cause = limit(&failure, 1, 2);
        assert_ne!(cause.task, TaskKey::ROOT);
        assert_eq!(cause.callee.name, "leaf");
        assert!(failure.suppressed.is_empty(), "{failure:?}");
        assert_eq!(output, "closed failing\nclosed waiting\nclosed root\n");
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn cancellation_retires_a_reserved_child_without_running_its_body() {
    for &native in backends() {
        let (output, result) = run(PRESTART_CANCEL, 1, "main", native);
        let failure = result.expect_err("the parent fails before yielding");
        assert_eq!(failure.cause, FailureCause::Panic);
        assert_eq!(failure.message, "stop before child entry");
        assert!(failure.suppressed.is_empty());
        assert!(output.is_empty());
    }
}

#[test]
fn a_failed_writeback_retains_callee_depth_through_owned_return_cleanup() {
    let (modules, checked) = load(RETURN_DELIVERY);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let program = crate::vm::compile(&checked, &units).expect("executable fixture");
    let root = program.fns[named(&checked, "main").0 as usize];
    let callee = program.fns[named(&checked, "transfer").0 as usize];
    let info = program.body(root);
    let site = Site {
        module: info.module,
        span: info.span,
    };
    let mut output = Vec::new();
    let mut stderr = Vec::new();
    let failure = {
        let mut driver =
            crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut output, &mut stderr);
        let mut vm = Vm::new_with_profile(&program, &checked, &mut driver, profile(2))
            .expect("valid profile");
        vm.push_frame(
            root,
            Vec::new(),
            Vec::new(),
            Ret {
                dst: 0,
                caller_base: usize::MAX,
                writebacks: 0,
                named: false,
                cache_const: None,
            },
            site,
            CallAdmission::Guest,
        )
        .expect("root admitted");
        for _ in 0..64 {
            if vm.frames.last().expect("a live frame").body == callee {
                break;
            }
            assert!(
                vm.step()
                    .expect("pre-delivery instructions succeed")
                    .is_none()
            );
        }
        let frame = vm.frames.last().expect("callee frame");
        assert_eq!(frame.body, callee);
        assert_eq!(vm.task(0).depth.active(), 2);
        let entries = &program.writebacks[frame.writebacks as usize];
        assert_eq!(entries.len(), 1);
        let Root::Local(slot) = entries[0].source.place.root else {
            panic!("a local list owns this place")
        };
        let caller_base = frame.caller_base;
        vm.set_reg(
            caller_base,
            slot,
            Value::List(WzList::from_values(std::iter::empty())),
        );
        let failure = vm
            .run_scheduled(site)
            .expect_err("the host-invalidated writeback fails");
        assert_eq!(vm.task(0).depth.active(), 0);
        assert!(vm.frames.is_empty());
        drop(vm);
        crate::runtime::RuntimeDriver::finish(&mut driver);
        failure
    };
    assert_eq!(failure.cause, FailureCause::Panic);
    assert!(failure.message.contains("out of bounds"), "{failure:?}");
    assert_eq!(failure.suppressed.len(), 3, "{failure:?}");
    for cleanup in &failure.suppressed[..2] {
        assert_eq!(limit(cleanup, 2, 3).callee.name, "helper");
    }
    assert_eq!(failure.suppressed[2].cause, FailureCause::Panic);
    assert_eq!(failure.suppressed[2].message, "invalid list vacancy");
    assert_eq!(
        String::from_utf8(output).expect("text"),
        "closed argument\nclosed result\n"
    );
    assert!(stderr.is_empty());
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_zero_limit_cleanup_spawn_has_an_unpublished_child_identity() {
    let (modules, checked) = load(REFUSED_SPAWN);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let program = crate::vm::compile(&checked, &units).expect("executable fixture");
    let mut spawn_sites = Vec::new();
    let mut thunks = Vec::new();
    for body in program
        .bodies()
        .iter()
        .filter(|body| body.module == checked.entry)
    {
        for (pc, op) in body.code.iter().enumerate() {
            match op {
                Op::Spawn(..) => spawn_sites.push(FailureSite::Source {
                    module: body.module,
                    span: body.spans[pc],
                }),
                Op::Closure(_, thunk, _) => thunks.push(program.body(*thunk)),
                _ => {}
            }
        }
    }
    assert_eq!(spawn_sites.len(), 1);
    assert_eq!(thunks.len(), 1);
    #[cfg(not(target_family = "wasm"))]
    let native = crate::native::NativeProgram::compile(&program).expect("native compilation");
    let marker = crate::check::types::StructId(
        checked
            .world
            .structs
            .iter()
            .position(|info| info.module == checked.entry && info.name == "Marker")
            .expect("resource fixture") as u32,
    );
    let execute = |driver: &mut dyn crate::runtime::RuntimeDriver,
                   use_native: bool,
                   flags: [bool; 2]| {
        let failure = {
            #[cfg(not(target_family = "wasm"))]
            let mut vm = if use_native {
                Vm::new_native_with_profile(&program, &checked, driver, &native, profile(0))
            } else {
                Vm::new_with_profile(&program, &checked, driver, profile(0))
            }
            .expect("valid profile");
            #[cfg(target_family = "wasm")]
            let mut vm = {
                assert!(!use_native);
                Vm::new_with_profile(&program, &checked, driver, profile(0)).expect("valid profile")
            };
            let args = ["first", "second"]
                .into_iter()
                .zip(flags)
                .map(|(name, spawn)| Value::Struct {
                    id: marker,
                    fields: Heap::new(vec![Value::str(name), Value::Bool(spawn)]),
                })
                .collect();
            let failure = vm
                .call_named_fn_with(named(&checked, "own"), args)
                .expect_err("host entry refused");
            assert_eq!(vm.task(0).depth.active(), 0);
            assert!(vm.tasks.iter().skip(1).all(Option::is_none));
            assert!(vm.ready.is_empty());
            failure
        };
        driver.finish();
        failure
    };
    for &use_native in backends() {
        for flags in [[false, true], [true, true]] {
            let mut output = Vec::new();
            let mut stderr = Vec::new();
            let failure = {
                let mut driver =
                    crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut output, &mut stderr);
                execute(&mut driver, use_native, flags)
            };
            let mut simulation = crate::runtime::SimulationDriver::with_profile(41, profile(0));
            let simulated = execute(&mut simulation, use_native, flags);
            assert_eq!(failure, simulated);
            assert_eq!(limit(&failure, 0, 1).site, FailureSite::HostEntry);
            assert_eq!(
                failure.suppressed.len(),
                flags.into_iter().filter(|flag| *flag).count()
            );
            for child in &failure.suppressed {
                let cause = limit(child, 0, 1);
                assert_ne!(cause.task, TaskKey::ROOT);
                assert_eq!(cause.site, spawn_sites[0]);
                assert_eq!(cause.callee.module, thunks[0].module);
                assert_eq!(cause.callee.span, thunks[0].span);
                assert_eq!(cause.callee.name, thunks[0].name);
            }
            if flags[0] {
                let first = limit(&failure.suppressed[0], 0, 1).task;
                let reused = limit(&failure.suppressed[1], 0, 1).task;
                assert_eq!(first.slot(), reused.slot());
                assert_eq!(first.generation() + 1, reused.generation());
            }
            let output = String::from_utf8(output).expect("text");
            assert_eq!(output, "closed second\nclosed first\n");
            assert_eq!(simulation.stdout, output);
            assert!(stderr.is_empty() && simulation.stderr.is_empty());
            assert!(
                simulation.decisions().is_empty(),
                "unpublished children are never scheduled"
            );
        }
    }
}

#[test]
#[cfg_attr(miri, ignore = "Miri cannot run the code Cranelift compiles")]
fn a_refused_spawn_closes_what_it_would_have_moved() {
    let (modules, checked) = load(REFUSED_MOVE);
    let units = modules.iter().map(ModuleData::unit).collect::<Vec<_>>();
    let program = crate::vm::compile(&checked, &units).expect("executable fixture");
    #[cfg(not(target_family = "wasm"))]
    let native = crate::native::NativeProgram::compile(&program).expect("native compilation");
    let marker = crate::check::types::StructId(
        checked
            .world
            .structs
            .iter()
            .position(|info| info.module == checked.entry && info.name == "Marker")
            .expect("resource fixture") as u32,
    );
    for &use_native in backends() {
        let mut output = Vec::new();
        let mut stderr = Vec::new();
        let failure = {
            let mut driver =
                crate::runtime::ProductionDriver::new(Vec::new(), 41, &mut output, &mut stderr);
            #[cfg(not(target_family = "wasm"))]
            let mut vm = if use_native {
                Vm::new_native_with_profile(&program, &checked, &mut driver, &native, profile(0))
            } else {
                Vm::new_with_profile(&program, &checked, &mut driver, profile(0))
            }
            .expect("valid profile");
            #[cfg(target_family = "wasm")]
            let mut vm = {
                assert!(!use_native);
                Vm::new_with_profile(&program, &checked, &mut driver, profile(0))
                    .expect("valid profile")
            };
            let args = ["first", "second"]
                .into_iter()
                .map(|name| Value::Struct {
                    id: marker,
                    fields: Heap::new(vec![Value::str(name)]),
                })
                .collect();
            vm.call_named_fn_with(named(&checked, "own"), args)
                .expect_err("host entry refused")
        };
        assert_eq!(limit(&failure, 0, 1).site, FailureSite::HostEntry);
        assert_eq!(failure.suppressed.len(), 2);
        let output = String::from_utf8(output).expect("text");
        assert_eq!(
            output,
            "closed second
closed second token
closed first
closed first token
"
        );
        assert!(stderr.is_empty());
    }
}
