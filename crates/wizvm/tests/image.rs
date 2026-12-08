use std::path::Path;

use wizexec::execution::ExecutionProfile;
use wizexec::runtime::{ProductionDriver, RuntimeDriver};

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
