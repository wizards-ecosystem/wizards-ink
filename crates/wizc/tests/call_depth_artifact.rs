use wizc::{artifact, project};
use wizrt::{CallSite, Callee, ExecutionError, ExecutionLimits, Image, Instruction, ResourceLimit};

const ENTRY: &str = include_str!("fixtures/embedded/programs/guest_depth_tree/entry-01.wzi");
const CHAIN: &str = include_str!(
    "fixtures/embedded/programs/guest_depth_artifact/compiled_scalar_images_obey_the_independently_declared_call_boundaries-01.wzi"
);
const LOOP: &str = include_str!("fixtures/embedded/programs/guest_depth_artifact/loop-01.wzi");
const SEQUENTIAL: &str = include_str!(
    "fixtures/embedded/programs/guest_depth_artifact/compiled_scalar_images_obey_the_independently_declared_call_boundaries-02.wzi"
);

#[derive(Default)]
struct Capture {
    stdout: String,
    stderr: String,
}

impl wizrt::TargetDriver for Capture {
    type Error = core::convert::Infallible;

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

fn image(source: &str) -> (Image, Vec<u8>) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_owned()).unwrap(),
    ])
    .unwrap();
    assert!(
        modules
            .iter()
            .all(|module| module.syntax_diagnostics().is_empty())
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    assert!(!checked.has_errors(), "{:?}", checked.module_tables());
    let units: Vec<_> = modules.iter().map(|module| module.unit()).collect();
    let bytes = artifact::build(&checked, &units).expect("lawful scalar artifact");
    let image = wizrt::decode(&bytes).expect("compiler-produced validated image");
    (image, bytes)
}

fn check(
    image: &Image,
    bytes: &[u8],
    maximum: usize,
    stdout: &str,
    expected: Option<ResourceLimit>,
) {
    for encoded in [false, true] {
        let mut capture = Capture::default();
        let limits = ExecutionLimits::new(2_000, maximum, 128);
        let result = if encoded {
            wizrt::run_with_limits(bytes, &mut capture, limits)
        } else {
            wizrt::execute_with_limits(image, &mut capture, limits)
        };
        match (expected, result) {
            (Some(expected), Err(ExecutionError::ResourceLimit(actual))) => {
                assert_eq!(actual, expected);
            }
            (None, Ok(_)) => {}
            (_, actual) => panic!("unexpected maximum {maximum} outcome: {actual:?}"),
        }
        assert_eq!(capture.stdout, stdout);
        assert!(capture.stderr.is_empty());
    }
    assert_eq!(wizrt::encode(image).expect("canonical encoding"), bytes);
}

fn only_call(image: &Image, body: u32) -> (CallSite, u32) {
    let calls: Vec<_> = image.bodies()[body as usize]
        .code()
        .iter()
        .enumerate()
        .filter_map(|(pc, op)| match op {
            Instruction::Call {
                callee: Callee::Body(callee),
                ..
            } => Some((CallSite { body, pc }, *callee)),
            _ => None,
        })
        .collect();
    assert_eq!(calls.len(), 1);
    calls[0]
}

#[test]
fn compiled_scalar_images_obey_the_independently_declared_call_boundaries() {
    let (entry, bytes) = image(ENTRY);
    check(
        &entry,
        &bytes,
        0,
        "",
        Some(ResourceLimit {
            limit: 0,
            attempted: 1,
            site: None,
            callee: entry.entry(),
        }),
    );
    check(&entry, &bytes, 1, "body\n", None);

    let (chain, bytes) = image(CHAIN);
    let (_, first) = only_call(&chain, chain.entry());
    let (_, second) = only_call(&chain, first);
    let (site, leaf) = only_call(&chain, second);
    check(
        &chain,
        &bytes,
        3,
        "",
        Some(ResourceLimit {
            limit: 3,
            attempted: 4,
            site: Some(site),
            callee: leaf,
        }),
    );
    check(&chain, &bytes, 4, "7\n", None);

    let (arithmetic, bytes) = image(LOOP);
    check(&arithmetic, &bytes, 1, "100\n", None);

    let (sequential, bytes) = image(SEQUENTIAL);
    check(&sequential, &bytes, 2, "100\n", None);
}
