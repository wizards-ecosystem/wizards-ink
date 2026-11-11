use wizrt::{
    Body, Builtin, CallSite, Callee, ExecutionError, ExecutionLimits, Image, Instruction as I,
    ResourceLimit, TargetDriver, Trap, ValueType, encode, execute, execute_with_limits,
    run_with_limits,
};

#[derive(Default)]
struct Capture {
    stdout: String,
    stderr: String,
}

impl TargetDriver for Capture {
    type Error = &'static str;

    wizrt::refuse_all_but_console!();

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error> {
        self.stdout.push_str(text);
        Ok(())
    }

    fn stderr(&mut self, text: &str) -> Result<(), Self::Error> {
        self.stderr.push_str(text);
        Ok(())
    }
}

fn printed_body(string: u32, calls: &[u32]) -> Body {
    let mut code = vec![
        I::String { dst: 0, string },
        I::Call {
            dst: 1,
            callee: Callee::Builtin(Builtin::Print),
            arguments: 0,
            count: 1,
        },
    ];
    code.extend(calls.iter().map(|&body| I::Call {
        dst: 1,
        callee: Callee::Body(body),
        arguments: 0,
        count: 0,
    }));
    code.push(I::Return { src: 1 });
    Body::new(vec![], ValueType::Unit, 2, code).unwrap()
}

#[test]
fn finite_calls_admit_entry_reuse_returned_depth_and_attribute_refusal() {
    let image = Image::new(
        0,
        vec!["callee".to_string(), "entry".to_string()],
        vec![printed_body(1, &[1, 1]), printed_body(0, &[])],
    )
    .unwrap();
    let bytes = encode(&image).unwrap();

    for (limit, expected_failure, expected_stdout) in [
        (
            0,
            Some(ResourceLimit {
                limit: 0,
                attempted: 1,
                site: None,
                callee: 0,
            }),
            "",
        ),
        (
            1,
            Some(ResourceLimit {
                limit: 1,
                attempted: 2,
                site: Some(CallSite { body: 0, pc: 2 }),
                callee: 1,
            }),
            "entry\n",
        ),
        (2, None, "entry\ncallee\ncallee\n"),
    ] {
        let limits = ExecutionLimits::new(32, limit, 8);
        for encoded in [false, true] {
            let mut driver = Capture::default();
            let result = if encoded {
                run_with_limits(&bytes, &mut driver, limits)
            } else {
                execute_with_limits(&image, &mut driver, limits)
            };
            match (expected_failure, result) {
                (Some(expected), Err(ExecutionError::ResourceLimit(actual))) => {
                    assert_eq!(actual, expected);
                    assert_eq!(wizrt::ResourceLimit::BUDGET, "guest-call-depth");
                }
                (None, Ok(_)) => {}
                (_, actual) => panic!("unexpected limit {limit} result: {actual:?}"),
            }
            assert_eq!(driver.stdout, expected_stdout);
            assert!(driver.stderr.is_empty());
        }
    }
    assert_eq!(encode(&image).unwrap(), bytes);
}

#[test]
fn nested_refusal_names_the_call_instruction_and_unentered_body() {
    let image = Image::new(
        0,
        vec![
            "entry".to_string(),
            "leaf".to_string(),
            "middle".to_string(),
        ],
        vec![
            printed_body(0, &[1]),
            printed_body(2, &[2]),
            printed_body(1, &[]),
        ],
    )
    .unwrap();
    let mut driver = Capture::default();
    let error =
        execute_with_limits(&image, &mut driver, ExecutionLimits::new(32, 2, 8)).unwrap_err();
    assert!(matches!(
        error,
        ExecutionError::ResourceLimit(ResourceLimit {
            limit: 2,
            attempted: 3,
            site: Some(CallSite { body: 1, pc: 2 }),
            callee: 2,
        })
    ));
    assert_eq!(driver.stdout, "entry\nmiddle\n");
    assert!(driver.stderr.is_empty());
    assert_eq!(
        error.to_string(),
        "resource limit reached: guest-call-depth (limit 2, attempted 3)\n  at body 1, pc 2 (callee body 2)",
    );
}

#[test]
fn entry_refusal_precedes_body_work_and_has_an_explicit_host_site() {
    let image = Image::new(0, vec!["entry".to_string()], vec![printed_body(0, &[])]).unwrap();
    let mut driver = Capture::default();
    let error =
        execute_with_limits(&image, &mut driver, ExecutionLimits::new(0, 0, 0)).unwrap_err();
    assert!(matches!(
        error,
        ExecutionError::ResourceLimit(ResourceLimit {
            limit: 0,
            attempted: 1,
            site: None,
            callee: 0,
        })
    ));
    assert_eq!(
        error.to_string(),
        "resource limit reached: guest-call-depth (limit 0, attempted 1)\n  at host entry (callee body 0)",
    );
    assert!(driver.stdout.is_empty());
    assert!(driver.stderr.is_empty());
}

#[test]
fn default_profile_and_full_usize_frame_configuration_remain_explicit() {
    let limits = ExecutionLimits::default();
    assert_eq!(limits.max_frames(), 65_536);
    assert_eq!(
        limits,
        ExecutionLimits::new(
            ExecutionLimits::DEFAULT_MAX_STEPS,
            65_536,
            ExecutionLimits::DEFAULT_MAX_LIVE_REGISTERS,
        )
        .with_max_output_bytes(ExecutionLimits::DEFAULT_MAX_OUTPUT_BYTES),
    );
    let image = Image::new(0, vec!["entry".to_string()], vec![printed_body(0, &[])]).unwrap();
    let mut default_platform = Capture::default();
    assert!(execute(&image, &mut default_platform).is_ok());
    let wide_limits = ExecutionLimits::new(32, usize::MAX, 2);
    assert_eq!(wide_limits.max_frames(), usize::MAX);
    let mut wide_platform = Capture::default();
    assert!(execute_with_limits(&image, &mut wide_platform, wide_limits).is_ok());
    assert_eq!(default_platform.stdout, "entry\n");
    assert_eq!(wide_platform.stdout, default_platform.stdout);
    assert_eq!(wide_platform.stderr, default_platform.stderr);
    assert_eq!(
        ExecutionError::<&str>::Trap(Trap::StepLimitExceeded).to_string(),
        "runtime trap: artifact exceeded the instruction-step bound",
    );
}
