use wizrt::{
    Body, Builtin, Callee, DecodeError, EncodeError, ExecutionError, ExecutionLimits, Image,
    ImportSet, Instruction as I, MAX_ARTIFACT_BYTES, Platform, Trap, ValidationError,
    ValueType as T, decode, encode, execute, execute_with_limits, run,
};

#[derive(Default)]
struct Capture {
    stdout: String,
    stderr: String,
    fail: bool,
}

impl Platform for Capture {
    type Error = &'static str;

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error> {
        if self.fail {
            return Err("write refused");
        }
        self.stdout.push_str(text);
        Ok(())
    }

    fn stderr(&mut self, text: &str) -> Result<(), Self::Error> {
        if self.fail {
            return Err("write refused");
        }
        self.stderr.push_str(text);
        Ok(())
    }
}

fn hello() -> Image {
    Image::new(
        0,
        vec!["hello".to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                2,
                vec![
                    I::String { dst: 0, string: 0 },
                    I::Call {
                        dst: 1,
                        callee: Callee::Builtin(Builtin::Print),
                        arguments: 0,
                        count: 1,
                    },
                    I::Return { src: 1 },
                ],
            )
            .unwrap(),
        ],
    )
    .unwrap()
}

fn random_instruction(state: &mut u32, registers: u32, length: usize) -> I {
    let register = |state: &mut u32| random_register(state, registers);
    let target = |state: &mut u32| next_u32(state) % (length as u32 + 2);
    match next_u32(state) % 32 {
        0 => I::Nop,
        1 => I::Int {
            dst: register(state),
            value: i64::from(next_u32(state)),
        },
        2 => I::Bool {
            dst: register(state),
            value: next_u32(state).is_multiple_of(2),
        },
        3 => I::String {
            dst: register(state),
            string: next_u32(state) % 2,
        },
        4 => I::Unit {
            dst: register(state),
        },
        5 => I::Copy {
            dst: register(state),
            src: register(state),
        },
        6 => I::Move {
            dst: register(state),
            src: register(state),
        },
        7 => I::Release {
            register: register(state),
        },
        opcode @ 8..=12 => random_binary(state, registers, opcode),
        opcode @ 13..=17 => random_immediate(state, registers, opcode),
        18 => I::NegateInt {
            dst: register(state),
            src: register(state),
        },
        19 => I::Not {
            dst: register(state),
            src: register(state),
        },
        opcode @ 20..=25 => random_binary(state, registers, opcode),
        26 => I::Jump {
            target: target(state),
        },
        27 => I::JumpIfFalse {
            condition: register(state),
            target: target(state),
        },
        28 => I::JumpIfTrue {
            condition: register(state),
            target: target(state),
        },
        29 => I::Call {
            dst: register(state),
            callee: Callee::Body(next_u32(state) % 2),
            arguments: register(state),
            count: next_u32(state) % 2,
        },
        30 => I::Call {
            dst: register(state),
            callee: Callee::Builtin(match next_u32(state) % 3 {
                0 => Builtin::Print,
                1 => Builtin::Eprint,
                _ => Builtin::Panic,
            }),
            arguments: register(state),
            count: next_u32(state) % 2,
        },
        _ => I::Return {
            src: register(state),
        },
    }
}

fn random_binary(state: &mut u32, registers: u32, opcode: u32) -> I {
    let dst = random_register(state, registers);
    let lhs = random_register(state, registers);
    let rhs = random_register(state, registers);
    match opcode {
        8 => I::AddInt { dst, lhs, rhs },
        9 => I::SubInt { dst, lhs, rhs },
        10 => I::MulInt { dst, lhs, rhs },
        11 => I::DivInt { dst, lhs, rhs },
        12 => I::RemInt { dst, lhs, rhs },
        20 => I::Equal { dst, lhs, rhs },
        21 => I::NotEqual { dst, lhs, rhs },
        22 => I::Less { dst, lhs, rhs },
        23 => I::LessEqual { dst, lhs, rhs },
        24 => I::Greater { dst, lhs, rhs },
        _ => I::GreaterEqual { dst, lhs, rhs },
    }
}

fn random_immediate(state: &mut u32, registers: u32, opcode: u32) -> I {
    let dst = random_register(state, registers);
    let src = random_register(state, registers);
    let value = i64::from(next_u32(state));
    match opcode {
        13 => I::AddIntImmediate { dst, src, value },
        14 => I::SubIntImmediate { dst, src, value },
        15 => I::MulIntImmediate { dst, src, value },
        16 => I::DivIntImmediate { dst, src, value },
        _ => I::RemIntImmediate { dst, src, value },
    }
}

fn random_register(state: &mut u32, registers: u32) -> u32 {
    next_u32(state) % (registers + 2)
}

fn next_u32(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

#[test]
fn canonical_bytes_round_trip_and_run_without_compiler_state() {
    let image = hello();
    let bytes = encode(&image).unwrap();
    assert_eq!(decode(&bytes), Ok(image));

    let mut platform = Capture::default();
    assert!(run(&bytes, &mut platform).is_ok());
    assert_eq!(platform.stdout, "hello\n");
    assert!(platform.stderr.is_empty());
}

#[test]
fn direct_calls_and_checked_scalar_control_flow_execute() {
    let main = Body::new(
        vec![],
        T::Unit,
        8,
        vec![
            I::Int { dst: 0, value: 40 },
            I::Int { dst: 1, value: 2 },
            I::Call {
                dst: 2,
                callee: Callee::Body(1),
                arguments: 0,
                count: 2,
            },
            I::Int { dst: 3, value: 42 },
            I::Equal {
                dst: 4,
                lhs: 2,
                rhs: 3,
            },
            I::JumpIfTrue {
                condition: 4,
                target: 8,
            },
            I::String { dst: 5, string: 0 },
            I::Call {
                dst: 6,
                callee: Callee::Builtin(Builtin::Panic),
                arguments: 5,
                count: 1,
            },
            I::Unit { dst: 7 },
            I::Return { src: 7 },
        ],
    )
    .unwrap();
    let add = Body::new(
        vec![T::Int, T::Int],
        T::Int,
        3,
        vec![
            I::AddInt {
                dst: 2,
                lhs: 0,
                rhs: 1,
            },
            I::Return { src: 2 },
        ],
    )
    .unwrap();
    let image = Image::new(0, vec!["wrong result".to_string()], vec![main, add]).unwrap();
    assert!(execute(&image, &mut Capture::default()).is_ok());
}

#[test]
fn every_scalar_opcode_round_trips_and_executes() {
    let image = Image::new(
        0,
        vec!["a".to_string(), "b".to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                8,
                vec![
                    I::Nop,
                    I::Int { dst: 0, value: 8 },
                    I::Int { dst: 1, value: 2 },
                    I::Copy { dst: 2, src: 0 },
                    I::Move { dst: 2, src: 2 },
                    I::Release { register: 2 },
                    I::AddInt {
                        dst: 2,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::SubInt {
                        dst: 2,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::MulInt {
                        dst: 2,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::DivInt {
                        dst: 2,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::RemInt {
                        dst: 2,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::AddIntImmediate {
                        dst: 2,
                        src: 0,
                        value: 3,
                    },
                    I::SubIntImmediate {
                        dst: 2,
                        src: 0,
                        value: 3,
                    },
                    I::MulIntImmediate {
                        dst: 2,
                        src: 0,
                        value: 3,
                    },
                    I::DivIntImmediate {
                        dst: 2,
                        src: 0,
                        value: 2,
                    },
                    I::RemIntImmediate {
                        dst: 2,
                        src: 0,
                        value: 3,
                    },
                    I::NegateInt { dst: 2, src: 0 },
                    I::Bool {
                        dst: 3,
                        value: true,
                    },
                    I::Not { dst: 4, src: 3 },
                    I::Equal {
                        dst: 4,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::NotEqual {
                        dst: 4,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::Less {
                        dst: 4,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::LessEqual {
                        dst: 4,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::Greater {
                        dst: 4,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::GreaterEqual {
                        dst: 4,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::String { dst: 5, string: 0 },
                    I::String { dst: 6, string: 1 },
                    I::Equal {
                        dst: 4,
                        lhs: 5,
                        rhs: 6,
                    },
                    I::NotEqual {
                        dst: 4,
                        lhs: 5,
                        rhs: 6,
                    },
                    I::Less {
                        dst: 4,
                        lhs: 5,
                        rhs: 6,
                    },
                    I::LessEqual {
                        dst: 4,
                        lhs: 5,
                        rhs: 6,
                    },
                    I::Greater {
                        dst: 4,
                        lhs: 5,
                        rhs: 6,
                    },
                    I::GreaterEqual {
                        dst: 4,
                        lhs: 5,
                        rhs: 6,
                    },
                    I::JumpIfFalse {
                        condition: 3,
                        target: 34,
                    },
                    I::JumpIfTrue {
                        condition: 3,
                        target: 35,
                    },
                    I::Jump { target: 36 },
                    I::String { dst: 5, string: 0 },
                    I::Call {
                        dst: 7,
                        callee: Callee::Builtin(Builtin::Print),
                        arguments: 5,
                        count: 1,
                    },
                    I::Call {
                        dst: 7,
                        callee: Callee::Builtin(Builtin::Eprint),
                        arguments: 5,
                        count: 1,
                    },
                    I::Unit { dst: 7 },
                    I::Return { src: 7 },
                ],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let bytes = encode(&image).unwrap();
    assert_eq!(decode(&bytes), Ok(image.clone()));
    let mut capture = Capture::default();
    assert!(run(&bytes, &mut capture).is_ok());
    assert_eq!(capture.stdout, "a\n");
    assert_eq!(capture.stderr, "a");
}

#[test]
fn duplicate_and_unused_strings_are_not_alternate_encodings() {
    let duplicate = Image::new(
        0,
        vec!["same".to_string(), "same".to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                4,
                vec![
                    I::String { dst: 0, string: 0 },
                    I::String { dst: 1, string: 1 },
                    I::Equal {
                        dst: 2,
                        lhs: 0,
                        rhs: 1,
                    },
                    I::Unit { dst: 3 },
                    I::Return { src: 3 },
                ],
            )
            .unwrap(),
        ],
    );
    assert_eq!(duplicate, Err(ValidationError::NonCanonicalStrings));

    let unused = Image::new(
        0,
        vec!["unused".to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                1,
                vec![I::Unit { dst: 0 }, I::Return { src: 0 }],
            )
            .unwrap(),
        ],
    );
    assert_eq!(unused, Err(ValidationError::UnusedString));
}

#[test]
fn register_types_and_initialization_are_verified_across_control_flow() {
    let valid = Image::new(
        0,
        vec![],
        vec![
            Body::new(
                vec![],
                T::Unit,
                2,
                vec![
                    I::Bool {
                        dst: 0,
                        value: true,
                    },
                    I::JumpIfTrue {
                        condition: 0,
                        target: 4,
                    },
                    I::Int { dst: 1, value: 1 },
                    I::Jump { target: 5 },
                    I::Nop,
                    I::Unit { dst: 1 },
                    I::Return { src: 1 },
                ],
            )
            .unwrap(),
        ],
    );
    assert!(valid.is_ok());

    let uninitialized = Image::new(
        0,
        vec![],
        vec![
            Body::new(
                vec![],
                T::Unit,
                2,
                vec![
                    I::Bool {
                        dst: 0,
                        value: true,
                    },
                    I::JumpIfTrue {
                        condition: 0,
                        target: 4,
                    },
                    I::Unit { dst: 1 },
                    I::Jump { target: 4 },
                    I::Return { src: 1 },
                ],
            )
            .unwrap(),
        ],
    );
    assert_eq!(
        uninitialized,
        Err(ValidationError::UninitializedRegister { body: 0, pc: 4 })
    );
}

#[test]
fn call_signatures_are_verified_before_execution() {
    let image = Image::new(
        0,
        vec!["not an integer".to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                3,
                vec![
                    I::String { dst: 0, string: 0 },
                    I::Call {
                        dst: 1,
                        callee: Callee::Body(1),
                        arguments: 0,
                        count: 1,
                    },
                    I::Unit { dst: 2 },
                    I::Return { src: 2 },
                ],
            )
            .unwrap(),
            Body::new(vec![T::Int], T::Int, 1, vec![I::Return { src: 0 }]).unwrap(),
        ],
    );
    assert_eq!(image, Err(ValidationError::TypeMismatch { body: 0, pc: 1 }));
}

#[test]
fn malformed_code_cannot_reach_a_platform_operation_before_refusal() {
    let mut bytes = encode(&hello()).unwrap();
    bytes[45..49].copy_from_slice(&3_u32.to_le_bytes());
    bytes[50..54].copy_from_slice(&4_u32.to_le_bytes());
    let mut invalid = Vec::new();
    invalid.push(8);
    invalid.extend_from_slice(&2_u32.to_le_bytes());
    invalid.extend_from_slice(&2_u32.to_le_bytes());
    invalid.extend_from_slice(&2_u32.to_le_bytes());
    bytes.splice(77..77, invalid);
    let length = bytes.len() as u32;
    bytes[12..16].copy_from_slice(&length.to_le_bytes());

    let mut platform = Capture::default();
    assert!(matches!(
        run(&bytes, &mut platform),
        Err(ExecutionError::Decode(DecodeError::InvalidImage(
            ValidationError::UninitializedRegister { body: 0, pc: 2 }
        )))
    ));
    assert!(platform.stdout.is_empty());
    assert!(platform.stderr.is_empty());
}

#[test]
fn imports_are_exact_validated_metadata_not_authority() {
    let image = hello();
    assert!(image.imports().contains(ImportSet::STDOUT));
    assert!(!image.imports().contains(ImportSet::STDERR));
    let bytes = encode(&image).unwrap();
    assert_eq!(u32::from_le_bytes(bytes[28..32].try_into().unwrap()), 1);

    let mut understated = bytes.clone();
    understated[28..32].copy_from_slice(&0_u32.to_le_bytes());
    assert_eq!(decode(&understated), Err(DecodeError::ImportsMismatch));

    let mut unknown = bytes;
    unknown[28..32].copy_from_slice(&4_u32.to_le_bytes());
    assert_eq!(decode(&unknown), Err(DecodeError::UnknownImports));
}

#[test]
fn panic_is_an_internal_terminal_not_a_platform_import() {
    let image = Image::new(
        0,
        vec!["boom".to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                1,
                vec![
                    I::String { dst: 0, string: 0 },
                    I::Call {
                        dst: 0,
                        callee: Callee::Builtin(Builtin::Panic),
                        arguments: 0,
                        count: 1,
                    },
                ],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    assert_eq!(image.imports(), ImportSet::default());
    assert!(matches!(
        execute(&image, &mut Capture::default()),
        Err(ExecutionError::Trap(Trap::Panic(message))) if message == "boom"
    ));
}

#[test]
fn execution_is_bounded_by_steps_depth_live_registers_and_output() {
    let looping = Image::new(
        0,
        vec![],
        vec![Body::new(vec![], T::Unit, 0, vec![I::Jump { target: 0 }]).unwrap()],
    )
    .unwrap();
    assert!(matches!(
        execute_with_limits(
            &looping,
            &mut Capture::default(),
            ExecutionLimits::new(32, 1, 0)
        ),
        Err(ExecutionError::Trap(Trap::StepLimitExceeded))
    ));

    let recursive = Image::new(
        0,
        vec![],
        vec![
            Body::new(
                vec![],
                T::Unit,
                1,
                vec![
                    I::Call {
                        dst: 0,
                        callee: Callee::Body(0),
                        arguments: 0,
                        count: 0,
                    },
                    I::Return { src: 0 },
                ],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    assert!(matches!(
        execute_with_limits(
            &recursive,
            &mut Capture::default(),
            ExecutionLimits::new(100, 4, 100)
        ),
        Err(ExecutionError::ResourceLimit(wizrt::ResourceLimit {
            limit: 4,
            attempted: 5,
            site: Some(wizrt::CallSite { body: 0, pc: 0 }),
            callee: 0,
        }))
    ));
    assert!(matches!(
        execute_with_limits(
            &recursive,
            &mut Capture::default(),
            ExecutionLimits::new(100, 100, 3)
        ),
        Err(ExecutionError::Trap(Trap::LiveRegisterLimitExceeded))
    ));

    let output_loop = Image::new(
        0,
        vec!["x".to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                2,
                vec![
                    I::String { dst: 0, string: 0 },
                    I::Call {
                        dst: 1,
                        callee: Callee::Builtin(Builtin::Print),
                        arguments: 0,
                        count: 1,
                    },
                    I::Jump { target: 1 },
                ],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let limits = ExecutionLimits::new(100, 1, 2).with_max_output_bytes(5);
    assert_eq!(limits.max_output_bytes(), 5);
    let mut platform = Capture::default();
    assert!(matches!(
        execute_with_limits(&output_loop, &mut platform, limits),
        Err(ExecutionError::Trap(Trap::OutputLimitExceeded))
    ));
    assert_eq!(platform.stdout, "x\nx\n");

    let mixed_output = Image::new(
        0,
        vec!["x".to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                2,
                vec![
                    I::String { dst: 0, string: 0 },
                    I::Call {
                        dst: 1,
                        callee: Callee::Builtin(Builtin::Print),
                        arguments: 0,
                        count: 1,
                    },
                    I::Call {
                        dst: 1,
                        callee: Callee::Builtin(Builtin::Eprint),
                        arguments: 0,
                        count: 1,
                    },
                    I::Call {
                        dst: 1,
                        callee: Callee::Builtin(Builtin::Print),
                        arguments: 0,
                        count: 1,
                    },
                    I::Call {
                        dst: 1,
                        callee: Callee::Builtin(Builtin::Eprint),
                        arguments: 0,
                        count: 1,
                    },
                    I::Return { src: 1 },
                ],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let mut platform = Capture::default();
    assert!(matches!(
        execute_with_limits(
            &mixed_output,
            &mut platform,
            ExecutionLimits::new(100, 1, 2).with_max_output_bytes(5)
        ),
        Err(ExecutionError::Trap(Trap::OutputLimitExceeded))
    ));
    assert_eq!(platform.stdout, "x\nx\n");
    assert_eq!(platform.stderr, "x");
}

#[test]
fn arithmetic_faults_are_runtime_traps_in_every_build_mode() {
    for (instruction, expected) in [
        (
            I::AddInt {
                dst: 2,
                lhs: 0,
                rhs: 1,
            },
            Trap::ArithmeticOverflow,
        ),
        (
            I::DivInt {
                dst: 2,
                lhs: 0,
                rhs: 1,
            },
            Trap::DivisionByZero,
        ),
    ] {
        let rhs = if expected == Trap::DivisionByZero {
            0
        } else {
            1
        };
        let image = Image::new(
            0,
            vec![],
            vec![
                Body::new(
                    vec![],
                    T::Unit,
                    4,
                    vec![
                        I::Int {
                            dst: 0,
                            value: i64::MAX,
                        },
                        I::Int { dst: 1, value: rhs },
                        instruction,
                        I::Unit { dst: 3 },
                        I::Return { src: 3 },
                    ],
                )
                .unwrap(),
            ],
        )
        .unwrap();
        assert!(matches!(
            execute(&image, &mut Capture::default()),
            Err(ExecutionError::Trap(found)) if found == expected
        ));
    }
}

#[test]
fn a_platform_refusal_is_not_reported_as_guest_success() {
    let mut platform = Capture {
        fail: true,
        ..Capture::default()
    };
    assert!(matches!(
        execute(&hello(), &mut platform),
        Err(ExecutionError::Platform("write refused"))
    ));
}

#[test]
fn every_truncated_prefix_is_refused() {
    let bytes = encode(&hello()).unwrap();
    for length in 0..bytes.len() {
        assert!(
            decode(&bytes[..length]).is_err(),
            "accepted prefix {length}"
        );
    }
}

#[test]
fn every_single_byte_mutation_is_refused_or_canonical() {
    let bytes = encode(&hello()).unwrap();
    for offset in 0..bytes.len() {
        for replacement in 0_u8..=u8::MAX {
            if replacement == bytes[offset] {
                continue;
            }
            let mut mutated = bytes.clone();
            mutated[offset] = replacement;
            if let Ok(image) = decode(&mutated) {
                assert_eq!(encode(&image).unwrap(), mutated, "byte {offset}");
            }
        }
    }
}

#[test]
fn version_length_opcode_and_trailing_bytes_are_closed() {
    let bytes = encode(&hello()).unwrap();

    let mut version = bytes.clone();
    version[8] = 2;
    assert_eq!(decode(&version), Err(DecodeError::UnknownVersion));

    let mut length = bytes.clone();
    length[12..16].copy_from_slice(&1_u32.to_le_bytes());
    assert_eq!(decode(&length), Err(DecodeError::LengthMismatch));

    let simple = Image::new(
        0,
        vec![],
        vec![
            Body::new(
                vec![],
                T::Unit,
                1,
                vec![I::Unit { dst: 0 }, I::Return { src: 0 }],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let mut opcode = encode(&simple).unwrap();
    opcode[45] = 255;
    assert_eq!(decode(&opcode), Err(DecodeError::UnknownOpcode));

    let mut trailing = bytes.clone();
    trailing.push(0);
    let new_length = trailing.len() as u32;
    trailing[12..16].copy_from_slice(&new_length.to_le_bytes());
    assert_eq!(decode(&trailing), Err(DecodeError::TrailingBytes));
}

#[test]
fn every_closed_header_and_body_discriminant_is_refused() {
    let bytes = encode(&hello()).unwrap();

    let mut imports = bytes.clone();
    imports[28..32].copy_from_slice(&4_u32.to_le_bytes());
    assert_eq!(decode(&imports), Err(DecodeError::UnknownImports));

    let mut understated_imports = bytes.clone();
    understated_imports[28..32].copy_from_slice(&0_u32.to_le_bytes());
    assert_eq!(
        decode(&understated_imports),
        Err(DecodeError::ImportsMismatch)
    );

    let mut builtin = bytes;
    builtin[68] = 255;
    assert_eq!(decode(&builtin), Err(DecodeError::UnknownBuiltin));

    let simple = Image::new(
        0,
        vec![],
        vec![
            Body::new(
                vec![],
                T::Unit,
                1,
                vec![I::Unit { dst: 0 }, I::Return { src: 0 }],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let mut value_type = encode(&simple).unwrap();
    value_type[40] = 255;
    assert_eq!(decode(&value_type), Err(DecodeError::UnknownValueType));
}

#[test]
fn body_storage_has_one_canonical_reachable_order() {
    let unit_body = || {
        Body::new(
            vec![],
            T::Unit,
            1,
            vec![I::Unit { dst: 0 }, I::Return { src: 0 }],
        )
        .unwrap()
    };
    assert_eq!(
        Image::new(0, vec![], vec![unit_body(), unit_body()]),
        Err(ValidationError::UnreachableBody)
    );

    let entry = Body::new(
        vec![],
        T::Unit,
        1,
        vec![
            I::Call {
                dst: 0,
                callee: Callee::Body(2),
                arguments: 0,
                count: 0,
            },
            I::Return { src: 0 },
        ],
    )
    .unwrap();
    assert_eq!(
        Image::new(0, vec![], vec![entry, unit_body(), unit_body()]),
        Err(ValidationError::NonCanonicalBodyOrder { body: 0, pc: 0 })
    );
}

#[test]
fn structural_validation_rejects_every_cross_reference_class() {
    let unit = I::Unit { dst: 0 };
    let ret = I::Return { src: 0 };
    let cases = [
        (
            vec![I::Unit { dst: 1 }, ret],
            ValidationError::RegisterOutOfBounds { body: 0, pc: 0 },
        ),
        (
            vec![I::String { dst: 0, string: 1 }, ret],
            ValidationError::StringOutOfBounds { body: 0, pc: 0 },
        ),
        (
            vec![I::Jump { target: 2 }, ret],
            ValidationError::JumpOutOfBounds { body: 0, pc: 0 },
        ),
        (
            vec![
                I::Call {
                    dst: 0,
                    callee: Callee::Body(1),
                    arguments: 0,
                    count: 0,
                },
                ret,
            ],
            ValidationError::BodyOutOfBounds { body: 0, pc: 0 },
        ),
        (
            vec![
                I::Call {
                    dst: 0,
                    callee: Callee::Builtin(Builtin::Print),
                    arguments: 0,
                    count: 0,
                },
                ret,
            ],
            ValidationError::ArityMismatch { body: 0, pc: 0 },
        ),
        (vec![unit], ValidationError::FallsOffBody { body: 0 }),
    ];

    for (code, expected) in cases {
        let body = Body::new(vec![], T::Unit, 1, code).unwrap();
        assert_eq!(
            Image::new(0, vec!["x".to_string()], vec![body]),
            Err(expected)
        );
    }
}

#[test]
fn strings_are_bounded_before_encoding_or_decoding_allocates_from_their_claim() {
    assert_eq!(
        Image::new(
            0,
            vec!["x".repeat(1_048_577)],
            vec![
                Body::new(
                    vec![],
                    T::Unit,
                    1,
                    vec![I::Unit { dst: 0 }, I::Return { src: 0 }],
                )
                .unwrap(),
            ],
        ),
        Err(ValidationError::StringTooLong)
    );
}

#[test]
fn encoding_refuses_an_oversized_image_during_length_preflight() {
    const STRING_COUNT: usize = 64;
    const STRING_BYTES: usize = MAX_ARTIFACT_BYTES / STRING_COUNT;

    let mut strings = Vec::new();
    let mut code = Vec::new();
    for index in 0..STRING_COUNT {
        let mut string = format!("{index:02}");
        string.push_str(&"x".repeat(STRING_BYTES - string.len()));
        strings.push(string);
        code.push(I::String {
            dst: 0,
            string: index as u32,
        });
    }
    code.push(I::Unit { dst: 0 });
    code.push(I::Return { src: 0 });
    let image = Image::new(
        0,
        strings,
        vec![Body::new(vec![], T::Unit, 1, code).unwrap()],
    )
    .unwrap();

    assert_eq!(encode(&image), Err(EncodeError::TooLarge));
}

#[test]
fn collection_claims_require_enough_encoded_bytes_before_allocation() {
    let simple = Image::new(
        0,
        vec![],
        vec![
            Body::new(
                vec![],
                T::Unit,
                1,
                vec![I::Unit { dst: 0 }, I::Return { src: 0 }],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let encoded = encode(&simple).unwrap();

    for count_offset in [20, 24] {
        let mut claimed = encoded[..32].to_vec();
        let length = claimed.len() as u32;
        claimed[12..16].copy_from_slice(&length.to_le_bytes());
        claimed[count_offset..count_offset + 4].copy_from_slice(&1_048_576_u32.to_le_bytes());
        assert_eq!(decode(&claimed), Err(DecodeError::Truncated));
    }

    let mut instructions = encoded[..46].to_vec();
    let length = instructions.len() as u32;
    instructions[12..16].copy_from_slice(&length.to_le_bytes());
    instructions[41..45].copy_from_slice(&1_048_576_u32.to_le_bytes());
    assert_eq!(decode(&instructions), Err(DecodeError::Truncated));
}

#[test]
fn instruction_budget_is_aggregate_across_bodies() {
    let first_count = 524_288_u32;
    let second_count = 524_289_u32;
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"WIZART\0\0");
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&0_u16.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&2_u32.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    for count in [first_count, second_count] {
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&1_u32.to_le_bytes());
        bytes.push(3);
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes.extend(std::iter::repeat_n(0, count as usize - 1));
        bytes.push(31);
        bytes.extend_from_slice(&0_u32.to_le_bytes());
    }
    let length = bytes.len() as u32;
    bytes[12..16].copy_from_slice(&length.to_le_bytes());

    assert_eq!(decode(&bytes), Err(DecodeError::CountOutOfBounds));
}

#[test]
fn validation_state_budget_is_aggregate_across_bodies() {
    let mut bodies = Vec::new();
    for _ in 0..65 {
        bodies.push(Body::new(vec![], T::Unit, 1_048_576, vec![I::Jump { target: 0 }]).unwrap());
    }

    assert_eq!(
        Image::new(0, vec![], bodies),
        Err(ValidationError::ValidationStateTooLarge)
    );
}

#[test]
fn arbitrary_bytes_never_bypass_the_decoder() {
    let mut state = 0x9e37_79b9_u32;
    for length in 0..512 {
        let mut bytes = vec![0_u8; length];
        for byte in &mut bytes {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state as u8;
        }
        assert!(decode(&bytes).is_err());
    }
}

#[test]
fn every_accepted_small_image_respects_the_verifier_at_runtime() {
    let mut state = 0x5eed_c0de_u32;
    let mut accepted = 0_usize;
    for _ in 0..100_000 {
        let registers = next_u32(&mut state) % 5;
        let length = (next_u32(&mut state) % 8 + 1) as usize;
        let mut code = Vec::with_capacity(length);
        for _ in 0..length.saturating_sub(1) {
            code.push(random_instruction(&mut state, registers, length));
        }
        code.push(if next_u32(&mut state).is_multiple_of(2) {
            I::Return {
                src: random_register(&mut state, registers),
            }
        } else {
            I::Jump {
                target: next_u32(&mut state) % (length as u32 + 2),
            }
        });

        let strings = if code
            .iter()
            .any(|instruction| matches!(instruction, I::String { string: 0, .. }))
        {
            vec!["x".to_string()]
        } else {
            Vec::new()
        };
        let Ok(body) = Body::new(vec![], T::Unit, registers, code) else {
            continue;
        };
        let Ok(image) = Image::new(0, strings, vec![body]) else {
            continue;
        };
        accepted += 1;

        let result = execute_with_limits(
            &image,
            &mut Capture::default(),
            ExecutionLimits::new(128, 16, 64).with_max_output_bytes(1024),
        );
        assert!(
            !matches!(
                result,
                Err(ExecutionError::Trap(
                    Trap::InvalidImage
                        | Trap::InvalidState
                        | Trap::UninitializedRegister
                        | Trap::TypeMismatch
                        | Trap::EntryReturnedValue
                ))
            ),
            "accepted image reached a verifier guard: {image:?}"
        );
    }
    assert!(
        accepted >= 1_000,
        "only generated {accepted} accepted images"
    );
}
