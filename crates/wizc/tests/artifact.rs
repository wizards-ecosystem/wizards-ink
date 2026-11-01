use wizc::artifact::{self, BuildError};
use wizc::interp::ModuleUnit;
use wizc::project::{self, ModuleData};

const PORTABLE: &str = include_str!(
    "fixtures/embedded/programs/artifact/compiler_vm_and_detached_runtime_agree_on_the_scalar_contract-01.wzi"
);

#[derive(Default)]
struct Capture(String);

impl wizrt::Platform for Capture {
    type Error = core::convert::Infallible;

    fn stdout(&mut self, text: &str) -> Result<(), Self::Error> {
        self.0.push_str(text);
        Ok(())
    }

    fn stderr(&mut self, text: &str) -> Result<(), Self::Error> {
        self.0.push_str(text);
        Ok(())
    }
}

fn program(source: &str) -> (Vec<ModuleData>, usize) {
    (
        project::with_prelude(vec![
            project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
        ])
        .unwrap(),
        0,
    )
}

fn units(modules: &[ModuleData]) -> Vec<ModuleUnit<'_>> {
    modules.iter().map(|module| module.unit()).collect()
}

fn build(source: &str) -> Result<Vec<u8>, BuildError> {
    let (modules, entry) = program(source);
    let checked = project::check_modules(&modules, entry).unwrap();
    assert!(
        checked
            .module_tables()
            .iter()
            .flat_map(|tables| &tables.diagnostics)
            .all(|diagnostic| diagnostic.severity != wizc::diagnostics::Severity::Error),
        "source must have no errors"
    );
    artifact::build(&checked, &units(&modules))
}

#[test]
fn compiler_vm_and_detached_runtime_agree_on_the_scalar_contract() {
    let (modules, entry) = program(PORTABLE);
    let checked = project::check_modules(&modules, entry).unwrap();
    let units = units(&modules);

    let mut expected = Vec::new();
    wizc::vm::run_main(
        &checked,
        &units,
        Vec::new(),
        wizc::interp::eval::TEST_SEED,
        &mut expected,
    )
    .unwrap();

    let bytes = artifact::build(&checked, &units).unwrap();
    let mut actual = Capture::default();
    wizrt::run(&bytes, &mut actual).unwrap();
    assert_eq!(actual.0.as_bytes(), expected);
    assert_eq!(actual.0, "portable\n");
}

#[test]
fn independent_compiler_allocations_produce_identical_bytes() {
    assert_eq!(build(PORTABLE).unwrap(), build(PORTABLE).unwrap());
}

#[test]
fn unreachable_nonportable_code_does_not_pollute_the_artifact() {
    let source = include_str!(
        "fixtures/embedded/programs/artifact/unreachable_nonportable_code_does_not_pollute_the_artifact-01.wzi"
    );
    let bytes = build(source).unwrap();
    let mut capture = Capture::default();
    wizrt::run(&bytes, &mut capture).unwrap();
    assert_eq!(capture.0, "reachable\n");
}

#[test]
fn a_reachable_nonportable_operation_fails_without_an_artifact() {
    let error = build(include_str!(
        "fixtures/embedded/programs/artifact/a_reachable_nonportable_operation_fails_without_an_artifact-01.wzi"
    ))
    .unwrap_err();
    assert!(matches!(
        error,
        BuildError::UnsupportedInstruction {
            instruction: "aggregate construction",
            ..
        }
    ));
}

#[test]
fn an_entry_is_mandatory() {
    assert_eq!(
        build(include_str!(
            "fixtures/embedded/programs/artifact/an_entry_is_mandatory-01.wzi"
        )),
        Err(BuildError::MissingMain)
    );
}

#[test]
fn defaults_and_generic_signatures_are_explicitly_refused_by_version_one() {
    let default = build(include_str!(
        "fixtures/embedded/programs/artifact/a_default_argument_is_explicitly_outside_portable_v1-01.wzi"
    ))
    .unwrap_err();
    assert!(matches!(
        default,
        BuildError::UnsupportedInstruction {
            instruction: "unsupported call",
            ..
        }
    ));

    let generic = build(include_str!(
        "fixtures/embedded/programs/artifact/a_generic_signature_is_explicitly_outside_portable_v1-01.wzi"
    ))
    .unwrap_err();
    assert!(matches!(generic, BuildError::UnsupportedSignature { .. }));
}

#[test]
fn compiler_and_runtime_cover_every_portable_scalar_operation() {
    use std::collections::BTreeSet;

    let source = include_str!(
        "fixtures/embedded/programs/artifact/compiler_and_runtime_cover_every_portable_scalar_operation-01.wzi"
    );
    let (modules, entry) = program(source);
    let checked = project::check_modules(&modules, entry).unwrap();
    let units = units(&modules);
    let mut expected = Vec::new();
    wizc::vm::run_main(
        &checked,
        &units,
        Vec::new(),
        wizc::interp::eval::TEST_SEED,
        &mut expected,
    )
    .unwrap();

    let bytes = artifact::build(&checked, &units).unwrap();
    let image = wizrt::decode(&bytes).unwrap();
    let mut found = BTreeSet::new();
    for instruction in image.bodies().iter().flat_map(|body| body.code()) {
        use wizrt::Instruction as I;
        found.insert(match instruction {
            I::Nop => "nop",
            I::Int { .. } => "int",
            I::Bool { .. } => "bool",
            I::String { .. } => "string",
            I::Unit { .. } => "unit",
            I::Copy { .. } => "copy",
            I::Move { .. } => "move",
            I::Release { .. } => "release",
            I::AddInt { .. } => "add",
            I::SubInt { .. } => "subtract",
            I::MulInt { .. } => "multiply",
            I::DivInt { .. } => "divide",
            I::RemInt { .. } => "remainder",
            I::AddIntImmediate { .. } => "add immediate",
            I::SubIntImmediate { .. } => "subtract immediate",
            I::MulIntImmediate { .. } => "multiply immediate",
            I::DivIntImmediate { .. } => "divide immediate",
            I::RemIntImmediate { .. } => "remainder immediate",
            I::NegateInt { .. } => "negate",
            I::Not { .. } => "not",
            I::Equal { .. } => "equal",
            I::NotEqual { .. } => "not equal",
            I::Less { .. } => "less",
            I::LessEqual { .. } => "less equal",
            I::Greater { .. } => "greater",
            I::GreaterEqual { .. } => "greater equal",
            I::Jump { .. } => "jump",
            I::JumpIfFalse { .. } => "jump if false",
            I::JumpIfTrue { .. } => "jump if true",
            I::Call {
                callee: wizrt::Callee::Body(_),
                ..
            } => "body call",
            I::Call {
                callee: wizrt::Callee::Builtin(wizrt::Builtin::Print),
                ..
            } => "print",
            I::Call {
                callee: wizrt::Callee::Builtin(wizrt::Builtin::Eprint),
                ..
            } => "eprint",
            I::Call {
                callee: wizrt::Callee::Builtin(wizrt::Builtin::Panic),
                ..
            } => "panic",
            I::Return { .. } => "return",
        });
    }
    let required = BTreeSet::from([
        "int",
        "bool",
        "string",
        "unit",
        "copy",
        "move",
        "release",
        "add",
        "subtract",
        "multiply",
        "divide",
        "remainder",
        "add immediate",
        "subtract immediate",
        "multiply immediate",
        "divide immediate",
        "remainder immediate",
        "negate",
        "not",
        "equal",
        "not equal",
        "less",
        "less equal",
        "greater",
        "greater equal",
        "jump",
        "jump if false",
        "jump if true",
        "body call",
        "print",
        "eprint",
        "panic",
        "return",
    ]);
    let missing: Vec<_> = required.difference(&found).copied().collect();
    assert!(
        missing.is_empty(),
        "missing portable instructions: {missing:?}"
    );

    let mut actual = Capture::default();
    wizrt::run(&bytes, &mut actual).unwrap();
    assert_eq!(actual.0.as_bytes(), expected);
    assert_eq!(actual.0, "portable operations\n");
}

/// `Bytes` is outside the closed v1 contract too, refused by name rather than
/// lowered into a domain v1 carries.
#[test]
fn bytes_are_refused_by_name_in_version_one() {
    let error = build(include_str!(
        "fixtures/embedded/programs/artifact/bytes_are_refused_by_name_in_version_one-01.wzi"
    ))
    .unwrap_err();
    assert_eq!(
        error,
        BuildError::UnsupportedDomain {
            body: "header".to_string(),
            domain: "Bytes",
        }
    );
    assert_eq!(
        error.to_string(),
        "body `header` computes in Bytes, which portable bytecode v1 does not carry"
    );
}

#[test]
fn a_refused_domain_is_the_same_on_every_build() {
    for _ in 0..32 {
        assert_eq!(
            build(
                "fn first(value: Uint8) uses io {\n    let wide = value.widen()\n    print(\"{Int(wide)}\")\n}\n\n\
                 fn widen(value: Uint8) -> Int16 {\n    Int16(1)\n}\n\n\
                 fn main() uses io {\n    first(1)\n}\n"
            ),
            Err(BuildError::UnsupportedDomain {
                body: "first".to_string(),
                domain: "Uint8",
            })
        );
    }
}

/// Portable v1's scalar contract is closed: a domain it does not carry is
/// refused by name, and a bit operator on `Int` by its instruction.
#[test]
fn fixed_width_and_raw_domains_are_refused_by_name_in_version_one() {
    assert_eq!(
        build(include_str!(
            "fixtures/embedded/programs/artifact/a_fixed_width_domain_is_refused_by_name-01.wzi"
        )),
        Err(BuildError::UnsupportedDomain {
            body: "checksum".to_string(),
            domain: "Uint8",
        })
    );
    assert_eq!(
        build(include_str!(
            "fixtures/embedded/programs/artifact/a_fixed_width_domain_is_refused_by_name-02.wzi"
        )),
        Err(BuildError::UnsupportedDomain {
            body: "main".to_string(),
            domain: "Float32",
        })
    );
    assert!(matches!(
        build(include_str!(
            "fixtures/embedded/programs/artifact/a_fixed_width_domain_is_refused_by_name-03.wzi"
        )),
        Err(BuildError::UnsupportedInstruction {
            instruction: "fixed-width, raw float, or bit operator",
            ..
        })
    ));
}
