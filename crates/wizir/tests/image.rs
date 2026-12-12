use std::path::Path;

use wizir::builtin::Builtin;
use wizir::code::{Callee, Op, Program, Root};
use wizir::ids::Close;
use wizir::image::{ImageError, decode, encode};
use wizir::verify::InvalidBytecode;

#[test]
fn a_seed_image_verifies_and_encodes_to_its_own_bytes_without_the_compiler() {
    let seed =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/corpus/wirm_image/collections.wzm");
    let bytes = std::fs::read(&seed).expect("the seed image");
    let program = wizir::image::decode(&bytes).unwrap_or_else(|error| {
        panic!(
            "the seed does not decode ({error}); after a change to the image format or the built-in              types, write the seeds again: cargo run -p wizc --example image_seeds"
        )
    });
    assert_eq!(
        wizir::image::encode(&program).expect("a decoded program encodes"),
        bytes
    );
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
