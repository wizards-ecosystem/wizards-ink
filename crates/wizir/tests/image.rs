use std::path::Path;

use wizir::builtin::Builtin;
use wizir::code::{Callee, Op, Program, Proj, Rep, Root};
use wizir::ids::Close;
use wizir::image::{ImageError, MAGIC, decode, encode};
use wizir::verify::InvalidBytecode;

#[test]
fn source_seed_images_verify_and_round_trip_without_the_compiler() {
    let seeds = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/wirm_image");
    for name in ["hello", "structs", "enums", "collections"] {
        let bytes = std::fs::read(seeds.join(format!("{name}.wzm"))).expect("the source seed");
        let program = decode(&bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(encode(&program).expect("a decoded program encodes"), bytes);
    }
}

#[test]
fn iterated_enum_arguments_keep_their_representation_across_loop_edges() {
    let seed = include_bytes!("../../../fuzz/corpus/wirm_image/enums.wzm");
    let mut program = decode(seed).expect("the enum elements are narrowed before the calls");
    let body = &program.bodies[0];
    let (pc, dst, operand, index) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::IterElem(dst, operand, index) => Some((pc, dst, operand, index)),
            _ => None,
        })
        .expect("an enum element is read from the list");
    let narrowing = body.narrowings[pc].expect("iteration over an erased list has a narrowing");
    assert!(
        matches!(narrowing, Rep::Enum(id) if program.world.enums[id.0 as usize].name == "Shape")
    );

    let refused = |program: &Program, expected| {
        let error = decode(&encode(program).expect("a malformed program can encode"))
            .expect_err("verification refuses the mutation");
        assert_eq!(error, ImageError::Unverified(expected));
    };
    let call = body.code[pc + 1..]
        .iter()
        .position(|op| matches!(op, Op::Call(_, Callee::Fn(_), ..)))
        .expect("the element reaches a named function")
        + pc
        + 1;
    for altered in [None, Some(Rep::Enum(program.world.option))] {
        program.bodies[0].narrowings[pc] = altered;
        refused(
            &program,
            InvalidBytecode {
                body: Some(0),
                pc: Some(call as u32),
                invariant: "a call's argument has its parameter's type",
            },
        );
    }
    let body = &mut program.bodies[0];
    body.narrowings[pc] = Some(narrowing);
    let mut wrong_source = operand;
    wrong_source.place.root = Root::Local(index);
    body.code[pc] = Op::IterElem(dst, wrong_source, index);
    refused(
        &program,
        InvalidBytecode {
            body: Some(0),
            pc: Some(pc as u32),
            invariant: "an iteration element reads a collection and moves only from an owned one",
        },
    );

    program.bodies[0].code[pc] = Op::IterElem(dst, operand, index);
    program.bodies[0]
        .frames
        .pop()
        .expect("the exit has a frame");
    refused(
        &program,
        InvalidBytecode {
            body: Some(0),
            pc: None,
            invariant: "frames name every branch target and instruction after an end",
        },
    );

    let mut program = decode(seed).expect("the enum seed verifies");
    let area = program
        .bodies
        .iter()
        .position(|body| body.name == "area")
        .expect("the match body");
    let (field, target, mut source) = program.bodies[area]
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Load(target, source)
                if matches!(
                    program.paths[source.place.path as usize].as_slice(),
                    [Proj::Field(_)]
                ) =>
            {
                Some((pc, target, source))
            }
            _ => None,
        })
        .expect("the match reads a variant field");
    source.place.path = program.paths.len() as u32;
    program.paths.push(vec![Proj::Field(2)]);
    program.bodies[area].code[field] = Op::Load(target, source);
    refused(
        &program,
        InvalidBytecode {
            body: Some(area as u32),
            pc: Some(field as u32),
            invariant: "a projection matches its input representation and fields",
        },
    );
}

#[test]
fn images_prove_builtin_results_and_path_selectors() {
    let bytes = include_bytes!("../../../fuzz/corpus/wirm_image/collections.wzm");
    let mut prior = bytes.to_vec();
    prior[MAGIC.len()..][..4].copy_from_slice(&9_u32.to_le_bytes());
    assert!(matches!(decode(&prior), Err(ImageError::UnknownVersion(9))));

    let mut program = decode(bytes).expect("the collection image verifies");
    let body = &mut program.bodies[0];
    let get = body
        .code
        .iter()
        .position(|op| {
            matches!(*op, Op::Call(_, Callee::Builtin(id), ..)
                if program.world.builtins[id.0 as usize].row.kind == Builtin::ListGet)
        })
        .expect("a list get call");
    let expected = Rep::Enum(program.world.option);
    assert_eq!(body.typing.result(get), Some(expected));
    assert_eq!(body.narrowings[get], None);
    for narrowing in [Rep::Int, expected] {
        program.bodies[0].narrowings[get] = Some(narrowing);
        assert!(matches!(
            decode(&encode(&program).expect("encodable program")),
            Err(ImageError::Unverified(InvalidBytecode {
                body: Some(0),
                pc: Some(at),
                invariant: "a narrowing narrows a result its operands leave Any",
            })) if at == get as u32
        ));
    }
    program.bodies[0].narrowings[get] = None;

    let (read, dst, mut operand) = program.bodies[0]
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::ReadPath(dst, operand)
                if matches!(
                    program.paths[operand.place.path as usize].as_slice(),
                    [Proj::Key(_)]
                ) =>
            {
                Some((pc, dst, operand))
            }
            _ => None,
        })
        .expect("a map read with a key selector");
    let Root::Local(map) = operand.place.root else {
        panic!("the map is in a local register");
    };
    operand.place.path = program.paths.len() as u32;
    program.paths.push(vec![Proj::Index(map)]);
    program.bodies[0].code[read] = Op::ReadPath(dst, operand);
    assert!(matches!(
        decode(&encode(&program).expect("encodable program")),
        Err(ImageError::Unverified(InvalidBytecode {
            body: Some(0),
            pc: Some(at),
            invariant: "an operand holds its representation",
        })) if at == read as u32
    ));
}

#[test]
fn builtin_arguments_must_have_the_catalogue_representation() {
    let mut hello = decode(include_bytes!("../../../fuzz/corpus/wirm_image/hello.wzm"))
        .expect("a String can be printed");
    let (pc, source) = hello.bodies[0]
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Call(_, Callee::Builtin(id), source, 1, 0)
                if hello.world.builtins[id.0 as usize].row.kind == Builtin::Print =>
            {
                Some((pc, source))
            }
            _ => None,
        })
        .expect("a print call");
    let original = hello.bodies[0].code[pc - 1];
    assert!(matches!(original, Op::Str(dst, _) if dst == source));
    hello.bodies[0].code[pc - 1] = Op::Int(source, 1);
    let refused = |program: &Program, pc: usize| {
        assert!(matches!(
            decode(&encode(program).expect("encodable program")),
            Err(ImageError::Unverified(InvalidBytecode {
                body: Some(0),
                pc: Some(at),
                invariant: "a builtin argument has its declared representation",
            })) if at == pc as u32
        ));
    };
    refused(&hello, pc);
    hello.bodies[0].code[pc - 1] = original;

    let mut collections = decode(include_bytes!(
        "../../../fuzz/corpus/wirm_image/collections.wzm"
    ))
    .expect("a list and an element can be passed to push");
    let (pc, element, writeback) = collections.bodies[0]
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::Call(_, Callee::Builtin(id), first, 2, writeback)
                if collections.world.builtins[id.0 as usize].row.kind == Builtin::ListPush =>
            {
                Some((pc, first + 1, writeback))
            }
            _ => None,
        })
        .expect("a push call");
    collections.writebacks[writeback as usize][0]
        .source
        .place
        .root = Root::Local(element);
    refused(&collections, pc);

    let mut closes =
        hello
            .world
            .structs
            .iter()
            .enumerate()
            .filter_map(|(resource, info)| match info.close {
                Some(Close::Builtin(builtin)) => Some((resource, builtin)),
                _ => None,
            });
    let (resource, _) = closes
        .next()
        .expect("a prelude resource with a builtin close");
    let (_, other_close) = closes.next().expect("a second prelude resource");
    hello.world.structs[resource].close = Some(Close::Builtin(other_close));
    assert!(matches!(
        decode(&encode(&hello).expect("encodable program")),
        Err(ImageError::Unverified(InvalidBytecode {
            body: None,
            pc: None,
            invariant: "a builtin close takes its resource by value and returns Unit",
        }))
    ));
}
