use super::*;
use wizir::code::Op;

pub(super) const CASE: &str =
    "crates/wizc/tests/programs/core/a_failing_close_never_closes_its_own_argument_again.wzi";

pub(super) fn check(case: &Case, built: &Built, bytes: &[u8]) {
    let mut changed = image::decode(bytes).expect("the self-hosted image verifies");
    let closer = changed
        .bodies
        .iter_mut()
        .find(|body| body.retires_argument)
        .expect("the image includes a retiring close");
    closer.retires_argument = false;
    let malformed = image::encode(&changed).expect("the mutation encodes");
    let error = image::decode(&malformed).expect_err("a close that does not retire is refused");
    assert!(
        matches!(error, image::ImageError::Unverified(_)),
        "the verifier must refuse the mutation: {error}"
    );

    let mut changed = image::decode(bytes).expect("the original image verifies");
    let units: Vec<_> = built.modules.iter().map(ModuleData::unit).collect();
    let body = changed
        .bodies
        .iter_mut()
        .find(|body| body.name == "main")
        .expect("the image has main");
    let literals: Vec<_> = body
        .code
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| matches!(op, Op::Int(_, 1)).then_some(pc))
        .collect();
    assert_eq!(literals.len(), 1, "main has one resource payload literal");
    let pc = literals[0];
    let Op::Int(dst, _) = body.code[pc] else {
        unreachable!()
    };
    body.code[pc] = Op::Bool(dst, true);
    let wrong_type = image::encode(&changed).expect("the type mutation encodes");
    match image::decode(&wrong_type) {
        Err(image::ImageError::Unverified(_)) => {}
        Err(error) => panic!("the encoded mutation failed before verification: {error}"),
        Ok(_) => {
            let wrong = vm::decode_for(&wrong_type, &built.checked, &units)
                .expect("the accepted mutant binds to the source");
            let interpreted = observe(built, case, Engine::Compiled(&wrong));
            let native = wizgen::compile(&wrong).expect("native lowers");
            let compiled = observe(built, case, Engine::CompiledNative(&wrong, &native));
            assert_eq!(
                interpreted, compiled,
                "the engines disagree on the erased-field mutant"
            );
            assert_eq!(
                interpreted.stdout,
                b"made o\nclosing o\nclosed inner true\n"
            );
            assert_eq!(interpreted.exit, 1);
            assert!(interpreted.stderr.contains("panic: before"));
        }
    }

    let body = changed
        .bodies
        .iter_mut()
        .find(|body| body.name == "main")
        .unwrap();
    body.code[pc] = Op::Int(dst, 2);
    let changed = image::encode(&changed).expect("the value mutation encodes");
    let program = vm::decode_for(&changed, &built.checked, &units)
        .expect("a value-only mutation verifies against the source");
    let interpreted = observe(built, case, Engine::Compiled(&program));
    let native = wizgen::compile(&program).expect("the mutated image lowers to native code");
    let compiled = observe(built, case, Engine::CompiledNative(&program, &native));
    assert_eq!(
        interpreted, compiled,
        "the engines disagree on the accepted mutant"
    );
    assert_eq!(interpreted.stdout, b"made o\nclosing o\nclosed inner 2\n");
    assert_eq!(interpreted.exit, 1);
    assert!(interpreted.stderr.contains("panic: before"));
}

pub(super) fn terminal(case: &Case, built: &Built, bytes: &[u8]) {
    let mut changed = image::decode(bytes).expect("the original image verifies");
    let index = changed
        .bodies
        .iter()
        .position(|body| body.name == "main")
        .unwrap();
    let body = &changed.bodies[index];
    let pc = body
        .code
        .iter()
        .position(|op| matches!(op, Op::Return(_)))
        .expect("main returns");
    let Op::Return(result) = body.code[pc] else {
        unreachable!()
    };
    let units: Vec<_> = built.modules.iter().map(ModuleData::unit).collect();
    for (terminal, expected) in [
        (Op::Unreachable, "panic: invalid WIR control flow"),
        (
            Op::Panic(result),
            "panic: invalid WIR value: expected String",
        ),
    ] {
        changed.bodies[index].code[pc] = terminal;
        let encoded = image::encode(&changed).expect("a terminal instruction encodes");
        let program = vm::decode_for(&encoded, &built.checked, &units)
            .expect("a terminal instruction with no successors is structurally valid");
        let interpreted = observe(built, case, Engine::Compiled(&program));
        let native = wizgen::compile(&program).expect("the terminal lowers");
        let compiled = observe(built, case, Engine::CompiledNative(&program, &native));
        assert_eq!(interpreted, compiled);
        assert_eq!(interpreted.stdout, b"Hello, Wizzy!\n");
        assert_eq!(interpreted.exit, 1);
        assert!(
            interpreted.stderr.contains(expected),
            "{}",
            interpreted.stderr
        );
    }
}
