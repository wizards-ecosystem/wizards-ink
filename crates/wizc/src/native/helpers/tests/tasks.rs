use super::*;

/// `construct_closure` captures the registers its plan names, moving out the
/// ones the plan moves.
#[test]
fn construct_closure_captures_the_registers_its_plan_names() {
    let mut state = state(3);
    state.closure_plans = Rc::new(HashMap::from([(
        (1, 0),
        plan(vec![
            (1, true, ScalarKind::Int),
            (2, false, ScalarKind::Bool),
        ]),
    )]));
    state.write(1, NativeValue::Int(7));
    state.write(2, NativeValue::Bool(true));
    assert_eq!(construct_closure(&mut state, 0, 1, 0), HELPER_SUCCESS);
    assert_eq!([tag(&state, 0), tag(&state, 1)], [SLOT_OBJECT, SLOT_UNINIT]);
    assert_eq!(state.read(2), Some(NativeValue::Bool(true)));
    let Some(NativeObject::ScalarClosure(closure)) = state.take_native_object(0) else {
        panic!("a scalar closure")
    };
    assert_eq!(closure.plan.body, BodyId(1));
    assert_eq!(
        closure.captures,
        [NativeValue::Int(7), NativeValue::Bool(true)]
    );
}

#[test]
fn construct_closure_refuses_a_missing_plan_or_capture_unchanged() {
    let mut state = state(3);
    state.closure_plans = Rc::new(HashMap::from([(
        (1, 0),
        plan(vec![(1, false, ScalarKind::Int)]),
    )]));
    let before = state.registers.clone();
    for (dst, body, captures) in [(3, 1, 0), (0, 2, 0), (0, 1, 1), (0, 1, 0)] {
        assert_eq!(
            construct_closure(&mut state, dst, body, captures),
            HELPER_FALLBACK
        );
        assert_eq!(state.registers, before);
    }

    state.write(1, NativeValue::Int(7));
    state.materialize_elided_allocations = true;
    let before = state.registers.clone();
    assert_eq!(construct_closure(&mut state, 0, 1, 0), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
}

/// `task_join` takes the result of a finished guest task, consuming its
/// handle.
#[test]
fn task_join_takes_a_finished_guest_result() {
    let mut state = state(2);
    state.write_object(1, guest_task(TaskResult::Done(GuestValue::Int(42))));
    assert_eq!(task_join(&mut state, 0, 1), HELPER_SUCCESS);
    assert_eq!(state.read(0), Some(NativeValue::Int(42)));
    assert_eq!(tag(&state, 1), SLOT_UNINIT);
    assert!(state.owns_nothing());
}

#[test]
fn task_join_refuses_unfinished_tasks_and_other_values_unchanged() {
    let mut state = state(11);
    state.write_object(0, guest_task(TaskResult::Running(TaskKey::ROOT)));
    state.write_object(1, guest_task(TaskResult::Cancelled));
    state.write_object(2, guest_task(TaskResult::Done(GuestValue::str("done"))));
    let running = NativeScalarTask::new(state.task_arena());
    running.set_running(TaskKey::ROOT);
    state.write_native_object(3, NativeObject::ScalarTask(running));
    let cancelled = NativeScalarTask::new(state.task_arena());
    cancelled.set_cancelled();
    state.write_native_object(4, NativeObject::ScalarTask(cancelled));
    assert_eq!(list_new(&mut state, 5), HELPER_SUCCESS);
    state.write(6, NativeValue::Int(1));
    let done = NativeScalarTask::new(state.task_arena());
    done.set_done(NativeValue::Int(42));
    state.write_native_object(7, NativeObject::ScalarTask(done));
    stale(&mut state, 8);
    state.write_object(9, guest_task(TaskResult::Exited));
    let exited = NativeScalarTask::new(state.task_arena());
    exited.set_done(NativeValue::Int(7));
    exited.set_exited();
    state.write_native_object(10, NativeObject::ScalarTask(exited));
    let before = state.registers.clone();
    for (dst, src) in [
        (9, 0),
        (6, 9),
        (6, 0),
        (6, 1),
        (6, 2),
        (6, 3),
        (6, 4),
        (6, 5),
        (6, 6),
        (6, 8),
        (6, 9),
        (6, 10),
    ] {
        assert_eq!(task_join(&mut state, dst, src), HELPER_FALLBACK);
        assert_eq!(state.registers, before);
    }

    state.materialize_elided_allocations = true;
    assert_eq!(task_join(&mut state, 6, 7), HELPER_FALLBACK);
    assert_eq!(state.registers, before);
}

/// `start_task` admits a spawned closure's root in the task's own call depth,
/// publishes its handle, compact unless allocations are materialized, and
/// records the task for the VM.
#[test]
fn start_task_starts_a_closure_in_its_own_call_depth() {
    for materialized in [false, true] {
        let mut state = state(3);
        state.closure_plans = Rc::new(HashMap::from([(
            (1, 0),
            plan(vec![(2, false, ScalarKind::Int)]),
        )]));
        state.write(2, NativeValue::Int(7));
        assert_eq!(construct_closure(&mut state, 1, 1, 0), HELPER_SUCCESS);
        state.materialize_elided_allocations = materialized;
        assert_eq!(start_task(&mut state, 0, 1, 9), HELPER_SUCCESS);
        assert_eq!([tag(&state, 0), tag(&state, 1)], [SLOT_OBJECT, SLOT_UNINIT]);
        let handle = state.object_handle(0).expect("the task handle");
        let compact = matches!(&state.objects[handle], Some(NativeObject::ScalarTask(_)));
        assert_eq!(compact, !materialized);

        let mut started = state.take_started_tasks();
        let NativeStartedTask {
            body,
            captures,
            pc,
            mut depth,
            ownership,
            ..
        } = started.pop().expect("one started task");
        assert!(started.is_empty());
        assert_eq!(
            (body, captures, pc),
            (BodyId(1), vec![NativeValue::Int(7)], 9)
        );
        assert_eq!(depth.active(), 1);
        ownership.retire(&mut depth);
        assert_eq!(depth.active(), 0);
    }
}

#[test]
fn start_task_refuses_a_refused_root_or_a_source_that_is_no_closure_unchanged() {
    let mut state = state(3);
    state.closure_plans = Rc::new(HashMap::from([((1, 0), plan(Vec::new()))]));
    assert_eq!(construct_closure(&mut state, 1, 1, 0), HELPER_SUCCESS);
    state.write(2, NativeValue::Int(7));
    let before = state.registers.clone();
    state.task_profile = profile(0);
    assert_eq!(start_task(&mut state, 0, 1, 9), HELPER_FALLBACK);
    state.task_profile = profile(1);
    for (dst, src) in [(3, 1), (0, 3), (0, 2), (0, 0)] {
        assert_eq!(start_task(&mut state, dst, src, 9), HELPER_FALLBACK);
    }
    assert_eq!(state.registers, before);
    assert!(state.take_started_tasks().is_empty());
}

/// `stage_call` copies a direct call chain leaving compiled code, innermost
/// callee first, from the entry's direct-call windows into the state's call
/// frames, and counts each staged frame for admission.
#[test]
fn stage_call_stages_a_chain_from_the_direct_call_windows() {
    let mut state = state(1);
    state.write(0, NativeValue::Int(31));
    let mut windows = [21, SLOT_INT, 22, SLOT_INT, 11, SLOT_INT, 12, SLOT_INT];
    let base = windows.as_mut_ptr();
    state.machine_base = base;
    state.machine_end = base.wrapping_add(8);
    state.machine_stride = 4;
    let (outer, inner) = (base.cast_const(), base.wrapping_add(4).cast_const());
    stage_call(&mut state, outer, 1, 2, 3, 0, 1, 1, inner, 2, 2, 0);
    let own = state.registers.as_ptr();
    stage_call(&mut state, own, 0, 1, 5, 0, 0, 1, outer, 1, 2, 1);

    assert!(!state.staging_failed);
    assert_eq!(state.inline_calls, 2);
    assert!(state.staged.is_empty() && state.staged_active.is_none());
    assert_eq!(state.body, BodyId(2));
    assert_eq!(state.registers, [11, SLOT_INT, 12, SLOT_INT]);
    let frames: Vec<_> = state
        .call_frames
        .iter()
        .map(|frame| {
            (
                frame.body,
                frame.registers.clone(),
                [frame.pc, frame.dst, frame.arg_start, frame.arg_count],
            )
        })
        .collect();
    assert_eq!(
        frames,
        [
            (BodyId(0), vec![31, SLOT_INT], [6, 0, 0, 1]),
            (BodyId(1), vec![21, SLOT_INT, 22, SLOT_INT], [4, 0, 1, 1]),
        ]
    );
}

/// A staging fails, and stays failed, for a stray callee or caller window, a
/// callee wider than a window, an argument range or destination outside the
/// caller, a root window that is not the state's own, or a root of another
/// body, and nothing is staged.
#[test]
fn stage_call_fails_the_staging_for_a_bad_window_range_or_root() {
    let mut windows = [0_i64; 8];
    let stray = [0_i64; 4];
    let base = windows.as_mut_ptr();
    let cases: [fn(&mut NativeState, [*const i64; 3]); 8] = [
        |state, [outer, _, stray]| stage_call(state, outer, 1, 2, 3, 0, 1, 1, stray, 2, 2, 0),
        |state, [_, inner, stray]| stage_call(state, stray, 1, 2, 3, 0, 1, 1, inner, 2, 2, 0),
        |state, [outer, inner, _]| stage_call(state, outer, 1, 2, 3, 0, 1, 1, inner, 2, 3, 0),
        |state, [outer, inner, _]| stage_call(state, outer, 1, 2, 3, 0, 2, 1, inner, 2, 2, 0),
        |state, [outer, inner, _]| stage_call(state, outer, 1, 2, 3, 2, 1, 1, inner, 2, 2, 0),
        |state, [outer, inner, _]| stage_call(state, outer, 0, 1, 5, 0, 0, 1, inner, 1, 2, 1),
        |state, [_, inner, _]| {
            let own = state.registers.as_ptr();
            stage_call(state, own, 7, 1, 5, 0, 0, 1, inner, 1, 2, 1);
        },
        |state, [_, inner, _]| {
            state.staging_failed = true;
            let own = state.registers.as_ptr();
            stage_call(state, own, 0, 1, 5, 0, 0, 1, inner, 1, 2, 1);
        },
    ];
    for case in cases {
        let mut state = state(1);
        state.machine_base = base;
        state.machine_end = base.wrapping_add(8);
        state.machine_stride = 4;
        case(
            &mut state,
            [
                base.cast_const(),
                base.wrapping_add(4).cast_const(),
                stray.as_ptr(),
            ],
        );
        assert!(state.staging_failed);
        assert!(state.staged.is_empty() && state.call_frames.is_empty());
        assert_eq!(
            (state.body, state.registers.len(), state.inline_calls),
            (BodyId(0), 2, 0)
        );
    }
}
