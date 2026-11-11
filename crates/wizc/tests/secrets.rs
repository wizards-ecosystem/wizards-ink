//! `Secret`, `std.secrets` and `std.crypto` ([ADR-0139], G-134): a holder that never shows, compares or
//! orders its bytes, a draw the simulation replays and production does not, and digests held to the
//! published vectors on every backend.

#[path = "support/backends.rs"]
mod backends;

use wizc::authority::{Allowance, Launch};
use wizc::diagnostics::Severity;
use wizc::execution::ExecutionProfile;
use wizc::interp::{self, RunOutcome};
use wizc::project;
use wizc::runtime::{ProductionDriver, RuntimeDriver, SimulationDriver};
use wizc::vm;

const MINTED: [&str; 2] = [
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_is_minted_exposed_and_compared-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_is_minted_exposed_and_compared-02.wzi"
    ),
];
const REFUSED: [&str; 6] = [
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_has_no_equality_order_or_hash-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_has_no_equality_order_or_hash-02.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_has_no_equality_order_or_hash-03.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_has_no_equality_order_or_hash-04.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_has_no_equality_order_or_hash-05.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/a_secret_has_no_equality_order_or_hash-06.wzi"
    ),
];
const MOVES: &str =
    include_str!("fixtures/embedded/programs/secrets/a_secret_is_copy_and_transfer-01.wzi");
const EFFECT: [&str; 3] = [
    include_str!("fixtures/embedded/programs/secrets/a_secret_draw_carries_its_own_effect-01.wzi"),
    include_str!("fixtures/embedded/programs/secrets/a_secret_draw_carries_its_own_effect-02.wzi"),
    include_str!("fixtures/embedded/programs/secrets/a_secret_draw_carries_its_own_effect-03.wzi"),
];
const TWIN: [&str; 3] = [
    include_str!(
        "fixtures/embedded/programs/secrets/the_twin_is_seeded_apart_from_random_and_the_scheduler-01.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/the_twin_is_seeded_apart_from_random_and_the_scheduler-02.wzi"
    ),
    include_str!(
        "fixtures/embedded/programs/secrets/the_twin_is_seeded_apart_from_random_and_the_scheduler-03.wzi"
    ),
];
const BOUNDS: [&str; 3] = [
    include_str!("fixtures/embedded/programs/secrets/a_draw_outside_its_bounds_is_a_panic-01.wzi"),
    include_str!("fixtures/embedded/programs/secrets/a_draw_outside_its_bounds_is_a_panic-02.wzi"),
    include_str!("fixtures/embedded/programs/secrets/a_draw_outside_its_bounds_is_a_panic-03.wzi"),
];
const TRACED: &str = include_str!(
    "fixtures/embedded/programs/secrets/a_trace_names_the_draw_and_never_its_bytes-01.wzi"
);
const FAULT: &str =
    include_str!("fixtures/embedded/programs/secrets/a_fault_report_leaves_secret_text_out-01.wzi");
const DIGESTS: &str = include_str!(
    "fixtures/embedded/programs/secrets/std_crypto_digests_agree_on_every_backend-01.wzi"
);
const CRYPTO: &str = include_str!("../src/standard/crypto.wzi");

const URL_SAFE: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

struct Simulated {
    backend: &'static str,
    lines: Vec<String>,
    trace: Vec<String>,
    failure: Option<String>,
}

fn finished(backend: &'static str, driver: &SimulationDriver, outcome: RunOutcome) -> Simulated {
    Simulated {
        backend,
        lines: driver.stdout.lines().map(str::to_owned).collect(),
        trace: driver
            .effect_trace()
            .iter()
            .map(|event| event.operation.to_string())
            .collect(),
        failure: outcome.failure,
    }
}

fn simulate(source: &str, seed: u64) -> Vec<Simulated> {
    let source = source.to_owned();
    std::thread::spawn(move || {
        let (modules, checked) = backends::checked(&source);
        let units = backends::units(&modules);
        let launch = Launch::unflagged(&checked);
        let mut runs = Vec::new();
        let mut tree = SimulationDriver::new(seed);
        let outcome = interp::run_main_with_driver(&checked, &units, &launch, &mut tree);
        runs.push(finished("tree", &tree, outcome));
        let mut bytecode = SimulationDriver::new(seed);
        let outcome = vm::run_main_with_driver(&checked, &units, &launch, &mut bytecode);
        runs.push(finished("VM", &bytecode, outcome));
        let program = vm::compile(&checked, &units).expect("an executable program");
        let native = wizc::native::NativeProgram::compile(&program).expect("a native program");
        let mut machine = SimulationDriver::new(seed);
        let outcome = vm::run_main_on(
            &checked,
            &units,
            &launch,
            &mut machine,
            ExecutionProfile::default(),
            Some(vm::NativeTier {
                program: &program,
                native: &native,
            }),
        );
        runs.push(finished("native", &machine, outcome));
        runs
    })
    .join()
    .expect("the backends finish")
}

/// What `source` prints on every backend, which must agree.
fn printed_everywhere(source: &str, seed: u64) -> Vec<String> {
    let mut runs = simulate(source, seed);
    runs.retain(|run| {
        !run.failure
            .as_deref()
            .is_some_and(|failure| failure.contains(interp::VM_ONLY))
    });
    for run in &runs {
        assert_eq!(run.failure, None, "{}", run.backend);
        assert_eq!(
            run.lines, runs[0].lines,
            "{} against the tree walker",
            run.backend
        );
    }
    runs.into_iter().next().expect("a run").lines
}

fn production(source: &str, tree_walk: bool) -> Vec<String> {
    let source = source.to_owned();
    std::thread::spawn(move || {
        let (modules, checked) = backends::checked(&source);
        let units = backends::units(&modules);
        let launch = Launch::unflagged(&checked);
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let mut driver = ProductionDriver::new(Vec::new(), 7, &mut out, &mut err);
        let outcome = if tree_walk {
            interp::run_main_with_driver(&checked, &units, &launch, &mut driver)
        } else {
            vm::run_main_with_driver(&checked, &units, &launch, &mut driver)
        };
        drop(driver);
        assert_eq!(outcome.failure, None);
        String::from_utf8(out)
            .expect("UTF-8 output")
            .lines()
            .map(str::to_owned)
            .collect()
    })
    .join()
    .expect("the program finishes")
}

fn is_token(text: &str, length: usize) -> bool {
    text.len() == length && text.chars().all(|character| URL_SAFE.contains(character))
}

#[test]
fn a_secret_is_minted_exposed_and_compared() {
    let ambient = printed_everywhere(MINTED[0], 7);
    assert!(is_token(&ambient[0], 43), "{}", ambient[0]);
    assert_eq!(ambient[1], "<redacted>");
    assert_eq!(ambient[2..8], ["5", "5", "true", "true", "false", "false"]);
    assert_eq!(
        ambient[8..],
        ["correct horse battery", "not text at 0", "Bytes[ff fe]"]
    );
    let capability = printed_everywhere(MINTED[1], 7);
    assert!(is_token(&capability[0], 22), "{}", capability[0]);
    assert_eq!(capability[1..], ["3", "7"]);
}

#[test]
fn the_native_tier_declines_the_bodies_that_touch_a_secret() {
    let source = MINTED[0].to_owned();
    let declined = std::thread::spawn(move || {
        let (modules, checked) = backends::checked(&source);
        let units = backends::units(&modules);
        let program = vm::compile(&checked, &units).expect("an executable program");
        let native = wizc::native::NativeProgram::compile(&program).expect("a native program");
        let main = program
            .bodies()
            .iter()
            .position(|body| body.name == "main")
            .expect("a main body");
        !native.supports(vm::code::BodyId(main as u32))
    })
    .join()
    .expect("the tier answers");
    assert!(
        declined,
        "the native tier compiled a body that draws and compares secrets"
    );
}

#[test]
fn a_secret_is_copy_and_transfer() {
    backends::assert_everywhere(MOVES, "7 7 <redacted>\n7\n7", None);
}

fn errors(source: &str) -> Vec<wizc::diagnostics::Diagnostic> {
    let modules = backends::modules(source.to_owned());
    let checked = project::check_modules(&modules, 0).unwrap();
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().cloned())
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect()
}

#[test]
fn a_secret_has_no_equality_order_or_hash() {
    for source in &REFUSED[..2] {
        let found = errors(source);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].code, "secret-equality");
        assert!(
            found[0].message.contains("secrets.equal"),
            "{}",
            found[0].message
        );
        assert!(found[0].fixits[0].message.contains("secrets.equal"));
    }
    let found = errors(REFUSED[5]);
    assert_eq!(
        found.iter().map(|found| found.code).collect::<Vec<_>>(),
        ["secret-equality"]
    );
    for source in [REFUSED[2], REFUSED[3]] {
        let found = errors(source);
        assert!(
            found.iter().any(|found| found.code == "missing-bound"),
            "{found:?}"
        );
        assert!(found.iter().all(|found| found.code != "secret-equality"));
    }
    assert!(
        !errors(REFUSED[4]).is_empty(),
        "a Secret has no JSON encoding"
    );
}

fn granted(source: &str, allow: &[&str], deny_all: bool) -> Result<(), Vec<String>> {
    let (_modules, checked) = backends::checked(source);
    let flags: Vec<String> = allow.iter().map(|grant| (*grant).to_string()).collect();
    let allowance = Allowance::parse(checked.world(), &flags, deny_all).unwrap();
    match Launch::authorize(&checked, &allowance) {
        Ok(_) => Ok(()),
        Err(refusal) => Err(refusal.withheld.effects),
    }
}

#[test]
fn a_secret_draw_carries_its_own_effect() {
    for source in &EFFECT[..2] {
        let found = errors(source);
        assert!(
            found
                .iter()
                .any(|found| matches!(found.code, "missing-effect" | "wrong-effects")),
            "{found:?}"
        );
    }
    assert!(errors(EFFECT[2]).is_empty());
    assert_eq!(
        granted(EFFECT[2], &["random"], false),
        Err(vec!["secrets".to_string()])
    );
    assert_eq!(
        granted(EFFECT[2], &[], true),
        Err(vec!["secrets".to_string()])
    );
    assert_eq!(granted(EFFECT[2], &["secrets"], false), Ok(()));
}

#[test]
fn the_twin_is_seeded_apart_from_random_and_the_scheduler() {
    let first = printed_everywhere(TWIN[0], 7);
    assert!(is_token(&first[0], 43));
    assert_eq!(
        printed_everywhere(TWIN[0], 7),
        first,
        "the same seed replays the draw"
    );
    assert_ne!(
        printed_everywhere(TWIN[0], 8),
        first,
        "another seed draws another secret"
    );
    assert_eq!(
        printed_everywhere(TWIN[1], 7)[1],
        first[0],
        "a replayable draw does not move it"
    );
    assert_eq!(
        printed_everywhere(TWIN[2], 7)[1],
        first[0],
        "scheduling does not move it"
    );
}

#[test]
fn a_draw_outside_its_bounds_is_a_panic() {
    for (source, message) in BOUNDS.into_iter().zip([
        "secrets.token needs 0 <= bytes <= 1048576, got -1",
        "secrets.bytes needs 0 <= bytes <= 1048576, got 2000000",
        "secrets.int needs low <= high, got 3 and 2",
    ]) {
        backends::traps_everywhere(source, message, 4);
    }
}

#[test]
fn production_draws_differ() {
    for tree_walk in [true, false] {
        let first = production(TWIN[0], tree_walk);
        let second = production(TWIN[0], tree_walk);
        assert!(is_token(&first[0], 43) && is_token(&second[0], 43));
        assert_ne!(first, second);
    }
}

#[test]
fn a_trace_names_the_draw_and_never_its_bytes() {
    let seed = 7;
    let token = printed_everywhere(TWIN[0], seed).remove(0);
    for run in simulate(TRACED, seed) {
        assert_eq!(run.lines, ["43"], "{}", run.backend);
        assert!(
            run.trace
                .iter()
                .any(|event| event == "secrets.bytes:32=><redacted>"),
            "{}: {:?}",
            run.backend,
            run.trace
        );
        assert!(
            run.trace.iter().all(|event| !event.contains(&token)),
            "{}",
            run.backend
        );
    }
}

#[test]
fn a_fault_report_leaves_secret_text_out() {
    let source = FAULT.to_owned();
    let run = std::thread::spawn(move || {
        let (modules, checked) = backends::checked(&source);
        let units = backends::units(&modules);
        let mut driver = SimulationDriver::new(7);
        let outcome =
            vm::run_main_with_driver(&checked, &units, &Launch::unflagged(&checked), &mut driver);
        finished("VM", &driver, outcome)
    })
    .join()
    .unwrap();
    assert_eq!(run.failure, None);
    assert_eq!(
        run.lines,
        [
            "false",
            "false",
            "false",
            "false",
            "panic: no session for <redacted>"
        ]
    );
}

#[test]
fn a_trace_that_holds_a_secret_is_published_for_its_owner_only() {
    let directory = std::env::temp_dir().join(format!("wizc-secrets-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("trace.json");
    wizc::runtime::files::publish_private(&file, b"secrets.bytes:32=><redacted>").unwrap();
    assert_eq!(
        std::fs::read(&file).unwrap(),
        b"secrets.bytes:32=><redacted>"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "{mode:o}");
    }
    let second = wizc::runtime::files::publish_private(&file, b"replaced").unwrap_err();
    assert_eq!(second.kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(
        std::fs::read(&file).unwrap(),
        b"secrets.bytes:32=><redacted>"
    );
    std::fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn std_crypto_digests_agree_on_every_backend() {
    let expected = [
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
        "true",
    ];
    assert_eq!(printed_everywhere(DIGESTS, 7), expected);
}

#[test]
fn std_crypto_holds_the_published_vectors_whole_and_in_pieces() {
    let source = CRYPTO.to_owned();
    let (tree, bytecode) = std::thread::spawn(move || {
        let (modules, checked) = backends::checked(&source);
        let units = backends::units(&modules);
        let seed = interp::eval::TEST_SEED;
        (
            interp::run_tests(&checked, &units, seed, None).unwrap(),
            vm::run_tests(&checked, &units, seed, None).unwrap(),
        )
    })
    .join()
    .expect("the tests finish");
    for (backend, outcome) in [("tree", tree), ("VM", bytecode)] {
        assert_eq!(outcome.tests.len(), 5, "{backend}");
        let failed: Vec<_> = outcome
            .tests
            .iter()
            .filter(|test| test.failure.is_some())
            .collect();
        assert!(failed.is_empty(), "{backend}: {failed:?}");
    }
}

#[test]
fn the_toolchain_digest_and_the_wizzy_digest_hold_the_same_vectors() {
    let long = "abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu";
    let million = vec![b'a'; 1_000_000];
    let forty = "01234567".repeat(80);
    let vectors: [(&[u8], &str); 6] = [
        (
            b"",
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            b"abc",
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
        (
            b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1",
        ),
        (
            long.as_bytes(),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1",
        ),
        (
            &million,
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0",
        ),
        (
            forty.as_bytes(),
            "594847328451bdfa85056225462cc1d867d877fb388df0ce35f25ab5562bfbb5",
        ),
    ];
    for (message, digest) in vectors {
        assert_eq!(wizc::sha256::sha256_hex(message), digest);
        assert!(CRYPTO.contains(digest), "crypto.wzi lacks {digest}");
    }
}

#[test]
fn std_crypto_is_canonically_formatted() {
    assert_eq!(wizc::fmt::format(CRYPTO).as_deref(), Ok(CRYPTO));
}
