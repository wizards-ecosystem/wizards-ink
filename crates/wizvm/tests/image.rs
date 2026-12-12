use std::path::Path;

use wizexec::execution::{ExecutionProfile, FailureCause};
use wizexec::runtime::{ProductionDriver, RuntimeDriver};
use wizir::code::Op;

#[test]
fn a_corpus_image_runs_from_its_file_without_the_compiler() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bytes =
        std::fs::read(root.join("fuzz/corpus/wirm_image/collections.wzm")).expect("the seed image");
    let recorded = std::fs::read_to_string(root.join("examples/v0.1/collections.stdout"))
        .expect("the recorded output");
    let program = wizir::image::decode(&bytes).expect("the seed decodes and verifies");
    let main = program.main.expect("the seed has a `main`");
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut driver = ProductionDriver::new(Vec::new(), 0, &mut stdout, &mut stderr);
    {
        let mut vm = wizvm::Vm::start(&program, &mut driver, ExecutionProfile::default())
            .expect("the machine starts");
        vm.call_named_fn(main.function).expect("`main` returns");
    }
    driver.finish().expect("stdout flushes");
    drop(driver);
    assert_eq!(String::from_utf8(stdout).expect("UTF-8 output"), recorded);
}

#[test]
fn an_invalid_iteration_position_raises_a_guest_failure() {
    let seed = include_bytes!("../../../fuzz/corpus/wirm_image/enums.wzm");
    let mut program = wizir::image::decode(seed).expect("the enum seed verifies");
    let main = program.main.expect("the seed has a main");
    let main_body = program.fns[main.function.0 as usize].0 as usize;
    let body = &mut program.bodies[main_body];
    let (element, cursor) = body
        .code
        .iter()
        .enumerate()
        .find_map(|(pc, op)| match *op {
            Op::IterElem(_, _, cursor) => Some((pc, cursor)),
            _ => None,
        })
        .expect("the enum seed iterates a list");
    let site = (body.module, body.spans[element]);
    let initial = body.code[..element]
        .iter_mut()
        .find(|op| matches!(**op, Op::Int(reg, 0) if reg == cursor))
        .expect("the loop cursor starts at zero");
    *initial = Op::Int(cursor, -1);
    let image = wizir::image::encode(&program).expect("the program encodes");
    let program = wizir::image::decode(&image).expect("cursor type verification passes");
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut driver = ProductionDriver::new(Vec::new(), 0, &mut stdout, &mut stderr);
    let mut vm = wizvm::Vm::start(&program, &mut driver, ExecutionProfile::default())
        .expect("the machine starts");
    let failure = vm
        .call_named_fn(main.function)
        .expect_err("the invalid cursor fails");
    assert_eq!(failure.cause, FailureCause::Panic);
    assert_eq!((failure.module, failure.span), site);
    assert_eq!(failure.message, "invalid WIR iterator position");
}
