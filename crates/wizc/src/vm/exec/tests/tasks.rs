use super::*;

/// Runs a program and reports how many scheduler slots it ever needed.
fn slots(source: &str) -> (usize, usize) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables[0].diagnostics
    );
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("program is executable");
    let mut out = Vec::new();
    let main = match checked.world.module(checked.entry).values.get("main") {
        Some(def) if def.sole_fn().is_some() => def.sole_fn().expect("checked"),
        _ => unreachable!("a main"),
    };
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut out,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");
    assert!(vm.call_named_fn(main).is_ok(), "the program panicked");
    (vm.tasks.len(), vm.scopes.len())
}

#[test]
fn a_retired_thread_gives_its_slot_back() {
    // Two hundred spawns, one at a time: `main` plus one child is all the
    // scheduler should ever have needed.
    let (tasks, scopes) = slots(
        "fn main() {\n    var total = 0\n    for i in 1..=200 {\n        scope {\n            let t = spawn i\n            total += t.join()\n        }\n    }\n}\n",
    );
    assert_eq!(tasks, 2);
    assert_eq!(scopes, 1);
}

#[test]
fn a_ledger_with_holes_still_finds_its_threads() {
    // A thread that retires mid-scope leaves a hole in its scope's ledger,
    // and the spawn after it lands past that hole. Compaction moves the
    // survivors, so their recorded places have to move with them.
    let (tasks, scopes) = slots(
        "fn main() {
    scope {
        let a = spawn 1
        let b = spawn 2
        let _ = a.join()
        let c = spawn 3
        let _ = b.join() + c.join()
    }
}
",
    );
    assert_eq!(scopes, 1);
    assert!(tasks <= 4, "{tasks} slots for at most three live threads");
}

#[test]
fn concurrent_threads_get_their_own_slots() {
    let (tasks, _) = slots(
        "fn main() {\n    scope {\n        let a = spawn 1\n        let b = spawn 2\n        let c = spawn 3\n        let _ = a.join() + b.join() + c.join()\n    }\n}\n",
    );
    assert_eq!(tasks, 4);
}

#[test]
fn deep_task_trees_cancel_without_host_recursion() {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(checked.module_tables[0].diagnostics.is_empty());
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("program is executable");
    let mut out = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut out,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");

    const DEPTH: usize = 20_000;
    vm.task_mut(0).open.push(0);
    for owner in 0..DEPTH {
        let child = owner + 1;
        let owner_key = TaskKey {
            slot: owner as u32,
            generation: 0,
        };
        let child_key = TaskKey {
            slot: child as u32,
            generation: 0,
        };
        vm.scopes.push(Some(Scope {
            owner: owner_key,
            frame: None,
            entry: Vec::new(),
            children: vec![Some(child_key)],
            retired: 0,
            live: 1,
            failure: None,
            results: Vec::new(),
            settled_at: 0,
        }));
        vm.tasks.push(Some(Task {
            key: child_key,
            depth: CallDepth::new(ExecutionProfile::default()),
            entry: None,
            heap: None,
            state: TaskState::Running,
            scope: Some(owner),
            open: (child < DEPTH).then_some(child).into_iter().collect(),
            joiners: VecDeque::new(),
            child_slot: 0,
            resume: None,
            observation_wait: 0,
            handle: SchedulerTaskHandle::Heap(Heap::new(RefCell::new(TaskResult::Running(
                child_key,
            )))),
            cancelling: false,
            global_cancel: false,
            deadlocked: false,
        }));
        vm.task_generations.push(0);
        vm.ready_queued.push(false);
    }

    vm.cancel_task(TaskKey {
        slot: 1,
        generation: 0,
    });
    assert!(
        vm.tasks[1..]
            .iter()
            .all(|task| task.as_ref().is_some_and(|task| task.cancelling))
    );
}

#[test]
fn a_deep_chain_of_stuck_owners_reports_one_deadlock() {
    let source = "resource Waiter {
    ch: Channel<Int>
}

fn close(w: Waiter) {
    match w {
        Waiter(ch: ch) => {
            let _ = ch.receive()
        }
    }
}

fn chain(n: Int, ch: Channel<Int>, ready: Channel<Int>) -> Int {
    if n == 0 {
        ready.send(1)
        let _w = Waiter(ch: ch)
        0
    } else {
        scope {
            let t = spawn chain(n - 1, ch, ready)
            t.join()
        }
    }
}

fn fails(ready: Channel<Int>) -> Int {
    let _ = ready.receive()
    panic(\"boom\")
}

fn main() {
    let ch: Channel<Int> = channel(0)
    let ready: Channel<Int> = channel(1)
    scope {
        let _c = spawn chain(1000, ch, ready)
        let _f = spawn fails(ready)
    }
}
";
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(
        checked.module_tables[0].diagnostics.is_empty(),
        "{:?}",
        checked.module_tables[0].diagnostics
    );
    let units: Vec<ModuleUnit<'_>> = modules.iter().map(|m| m.unit()).collect();
    let program = crate::vm::compile(&checked, &units).expect("program is executable");
    let main = checked
        .world
        .module(checked.entry)
        .values
        .get("main")
        .and_then(|def| def.sole_fn())
        .expect("a main");
    let mut out = Vec::new();
    let mut stderr = Vec::new();
    let mut driver = crate::runtime::ProductionDriver::new(
        Vec::new(),
        crate::interp::eval::TEST_SEED,
        &mut out,
        &mut stderr,
    );
    let mut vm = Vm::new(&program, &checked, &mut driver).expect("program matches its check");
    let failure = vm.call_named_fn(main).expect_err("the root deadlocks");
    assert_eq!(
        failure.message,
        "every task is blocked: the program cannot make progress"
    );
    let suppressed: Vec<&str> = failure
        .suppressed
        .iter()
        .map(|f| f.message.as_str())
        .collect();
    assert_eq!(suppressed, ["boom"]);
}

#[test]
fn cancellation_aborts_call_consultations_without_panic_credit() {
    let modules = project::with_prelude(vec![
        project::analyze_source(
            "main",
            "main.wzi",
            include_str!("../../../../tests/fixtures/embedded/programs/coverage/depth_limit.wzi")
                .to_string(),
        )
        .unwrap(),
    ])
    .unwrap();
    let checked = project::check_modules(&modules, 0).unwrap();
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(&checked, &units).unwrap();
    let recurse = FnId(
        checked
            .world
            .fns
            .iter()
            .position(|info| info.module == checked.entry && info.name == "recurse")
            .unwrap() as u32,
    );
    let recursive_body = program.fns[recurse.0 as usize];
    let call = program
        .body(recursive_body)
        .code
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Fn(id), ..) if *id == recurse))
        .unwrap();
    let mut executions = Vec::new();
    for observed in [false, true] {
        let mut driver = crate::runtime::SimulationDriver::new(41);
        let failure = {
            let mut vm = Vm::new(&program, &checked, &mut driver).unwrap();
            if observed {
                vm.enable_coverage().unwrap();
            }
            let root = program.tests[0];
            let site = Site {
                module: program.body(root).module,
                span: program.body(root).span,
            };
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
            .unwrap();
            for _ in 0..100 {
                if vm
                    .frames
                    .last()
                    .is_some_and(|frame| frame.body == recursive_body && frame.pc == call)
                {
                    break;
                }
                vm.step().unwrap();
            }
            assert_eq!(vm.frames.len(), 2);
            assert_eq!(vm.frames[1].pc, call);
            vm.cancel_task(TaskKey::ROOT);
            vm.fuel = 0;
            let failure = vm
                .run_scheduled(site)
                .expect_err("the actual checkpoint cancels");
            assert_eq!(failure.cause, FailureCause::Cancellation);
            assert!(failure.suppressed.is_empty());
            if observed {
                let report = vm.take_coverage(&units).unwrap().unwrap();
                assert!(report.cleanup_complete && report.origin_errors.is_empty());
                assert!(
                    report
                        .failure_kinds
                        .iter()
                        .filter(|summary| matches!(summary.kind.as_str(), "panic" | "assertion"))
                        .all(|summary| summary.failed == 0)
                );
                assert!(
                    report
                        .failure_kinds
                        .iter()
                        .any(|summary| summary.kind == "cancellation" && summary.failed > 0)
                );
                assert!(
                    report
                        .observations
                        .iter()
                        .any(|event| event.outcome == "aborted"
                            && event.failure_kind == Some("cancellation"))
                );
                assert!(report.cleanups.iter().all(|cleanup| cleanup.entered
                    && cleanup.completed
                    && cleanup.failed.is_none()));
            }
            failure.to_json()
        };
        crate::runtime::RuntimeDriver::finish(&mut driver);
        assert_eq!(driver.stdout, "closed depth 3\n");
        executions.push((failure, driver.stdout.clone(), driver.recording()));
    }
    assert_eq!(executions[0], executions[1]);
}
