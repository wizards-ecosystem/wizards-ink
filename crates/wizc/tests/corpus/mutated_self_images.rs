use super::*;
use wizir::code::Op;

/// The program whose Wizzy-built image is mutated: its `main` closes a resource with one payload literal.
const CASE: &str =
    "crates/wizc/tests/programs/core/a_failing_close_never_closes_its_own_argument_again.wzi";

#[test]
fn a_mutated_wizzy_image_is_refused_or_runs_as_the_mutation_says() {
    let cases = cases();
    for (label, mutate) in [
        (CASE, check as fn(&Case, &Built, &[u8])),
        ("examples/v0.1/hello.wzi", terminal),
    ] {
        let case = cases
            .iter()
            .find(|case| case.label == label)
            .unwrap_or_else(|| panic!("missing {label}"));
        let built = built_of(case, None).expect("stage 0 builds the program");
        match wizzy_image(case) {
            Ok(bytes) => mutate(case, &built, &bytes),
            Err(ImageFailure::Refused(why) | ImageFailure::Failed(why)) => panic!("{label}: {why}"),
        }
    }
}

fn check(case: &Case, built: &Built, bytes: &[u8]) {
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
            let wrong = image::decode(&wrong_type).expect("the accepted mutant verifies");
            let interpreted = observe(built, case, Engine::Compiled(&wrong));
            let compiled = observe_loaded(built, case, &wrong, true)
                .expect("the accepted mutant lowers to native code");
            assert_eq!(
                loaded_divergence("native code", &interpreted, &compiled),
                None,
                "the engines disagree on the accepted type mutant"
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
    let program = image::decode(&changed).expect("a value-only mutation verifies");
    let interpreted = observe(built, case, Engine::Compiled(&program));
    let compiled = observe_loaded(built, case, &program, true)
        .expect("the mutated image lowers to native code");
    assert_eq!(
        loaded_divergence("native code", &interpreted, &compiled),
        None,
        "the engines disagree on the accepted mutant"
    );
    assert_eq!(interpreted.stdout, b"made o\nclosing o\nclosed inner 2\n");
    assert_eq!(interpreted.exit, 1);
    assert!(interpreted.stderr.contains("panic: before"));
}

fn terminal(case: &Case, built: &Built, bytes: &[u8]) {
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
    for (terminal, expected) in [
        (Op::Unreachable, "panic: invalid WIR control flow"),
        (
            Op::Panic(result),
            "panic: invalid WIR value: expected String",
        ),
    ] {
        changed.bodies[index].code[pc] = terminal;
        let encoded = image::encode(&changed).expect("a terminal instruction encodes");
        let program = image::decode(&encoded)
            .expect("a terminal instruction with no successors is structurally valid");
        let interpreted = observe(built, case, Engine::Compiled(&program));
        let compiled = observe_loaded(built, case, &program, true).expect("the terminal lowers");
        assert_eq!(
            loaded_divergence("native code", &interpreted, &compiled),
            None
        );
        assert_eq!(interpreted.stdout, b"Hello, Wizzy!\n");
        assert_eq!(interpreted.exit, 1);
        assert!(
            interpreted.stderr.contains(expected),
            "{}",
            interpreted.stderr
        );
    }
}
