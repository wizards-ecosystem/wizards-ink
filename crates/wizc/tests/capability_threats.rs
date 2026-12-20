use wizc::authority::CheckedLaunch;
use wizc::project::{self, ModuleData};
use wizexec::authority::{Allowance, LaunchRefusal, Withheld};
use wizexec::authority::{Launch, NativeReach};
use wizexec::runtime::{RuntimeDriver, SimulationDriver};
use wizir::foreign::evidence::EvidenceClass;

const DEPUTY: &str =
    include_str!("fixtures/embedded/programs/capability_threats/higher_order_deputy.wzi");
const RETAINED: &str =
    include_str!("fixtures/embedded/programs/capability_threats/retained_callable.wzi");
const PURE: &str = include_str!("fixtures/embedded/programs/capability_threats/pure_control.wzi");

fn analyzed(source: &str) -> (Vec<ModuleData>, wizc::check::Checked) {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    assert!(modules[0].syntax_diagnostics().is_empty());
    let checked = project::check_modules(&modules, 0).unwrap();
    (modules, checked)
}

fn clean(source: &str) -> (Vec<ModuleData>, wizc::check::Checked) {
    let (modules, checked) = analyzed(source);
    for tables in checked.module_tables() {
        assert!(tables.diagnostics.is_empty(), "{:?}", tables.diagnostics);
    }
    (modules, checked)
}

fn execute(
    checked: &wizc::check::Checked,
    modules: &[ModuleData],
    launch: &Launch,
    vm: bool,
) -> (u8, String, String, usize) {
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let mut driver = SimulationDriver::new(wizc::interp::eval::TEST_SEED);
    let result = if vm {
        wizc::vm::run_main_with_driver(checked, &units, launch, &mut driver)
    } else {
        wizc::interp::run_main_with_driver(checked, &units, launch, &mut driver)
    };
    (
        result.code,
        driver.stdout_text(),
        result.failure.unwrap_or_default(),
        driver.effect_trace().len(),
    )
}

#[test]
fn callbacks_cannot_launder_authority_past_the_launch_filter() {
    for (source, output) in [(DEPUTY, "permitted\n"), (RETAINED, "retained\n")] {
        let (modules, checked) = clean(source);
        let denied = Allowance::parse(&[], true).unwrap();
        assert_eq!(
            Launch::authorize(&checked, &modules, &denied).unwrap(),
            Err(LaunchRefusal {
                withheld: Withheld {
                    effects: vec!["io".to_string()],
                    ambient: Vec::new(),
                    native: Vec::new(),
                    unmatched: Vec::new(),
                }
            })
        );
        for flags in [
            vec!["io".to_string()],
            vec!["io".to_string(), "io".to_string()],
        ] {
            let allowance = Allowance::parse(&flags, false).unwrap();
            let launch = Launch::authorize(&checked, &modules, &allowance)
                .unwrap()
                .unwrap();
            assert_eq!(launch.root().effects(), ["io"]);
            for vm in [false, true] {
                let result = execute(&checked, &modules, &launch, vm);
                assert_eq!(
                    (result.0, result.1.as_str(), result.2.as_str()),
                    (0, output, "")
                );
                assert!(result.3 > 0);
            }
        }
    }
    for (source, class) in [
        (
            include_str!(
                "fixtures/embedded/programs/capability_threats/native_held_in_a_constant-01.wzi"
            ),
            EvidenceClass::OpaqueNative,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capability_threats/native_held_in_a_default-02.wzi"
            ),
            EvidenceClass::OpaqueNative,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capability_threats/native_trusted_by_its_own_header-03.wzi"
            ),
            EvidenceClass::TrustedNative,
        ),
    ] {
        let (modules, checked) = clean(source);
        let reach = NativeReach {
            binding: "main.toucher".to_string(),
            class,
        };
        let launch = |flags: &[&str], deny_all| {
            let flags: Vec<String> = flags.iter().map(ToString::to_string).collect();
            let allowance = Allowance::parse(&flags, deny_all).unwrap();
            Launch::authorize(&checked, &modules, &allowance).unwrap()
        };
        assert_eq!(
            launch(&[], true).unwrap_err().withheld,
            Withheld {
                native: vec![reach.clone()],
                ..Withheld::default()
            },
            "{source}"
        );
        assert_eq!(
            launch(&["native:main.toucher"], false).unwrap().natives(),
            [reach]
        );
        assert_eq!(
            launch(&["native:main.toucher", "native:main.nothing"], false)
                .unwrap_err()
                .withheld,
            Withheld {
                unmatched: vec!["main.nothing".to_string()],
                ..Withheld::default()
            }
        );
    }
}

#[test]
fn a_target_beyond_the_grammar_is_refused_before_execution() {
    for flag in [
        "time:x",
        "net.listen:api.example.com",
        "fs.read:",
        "nosuch",
        "native",
        "native:x",
    ] {
        assert!(Allowance::parse(&[flag.to_string()], false).is_err());
    }
}

/// What meets an edited image: the native reach a --deny-all launch refuses, or the decoder refusing the image.
enum Edited {
    Withheld(Vec<NativeReach>),
    Malformed(&'static str),
    Unverified,
}

/// An edit of a verified image, by name, and what meets it.
type ImageEdit = (&'static str, fn(&mut wizir::code::Program), Edited);

#[test]
fn a_launch_requires_what_the_image_code_reaches_whatever_its_tables_claim() {
    let deny_all = Allowance::parse(&[], true).unwrap();
    for source in [
        DEPUTY,
        RETAINED,
        "fn speak() uses io {\n    print(\"spoken\")\n}\n\nfn main() uses io {\n    scope {\n        let task = spawn speak()\n        task.join()\n    }\n}\n",
        "fn speaker() -> fn() uses io {\n    fn() { print(\"spoken\") }\n}\n\nfn call(f: fn() uses io) uses io {\n    f()\n}\n\nfn main() uses io {\n    call(speaker())\n}\n",
    ] {
        let (modules, checked) = clean(source);
        let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
        let program = wizc::vm::compile(&checked, &units).unwrap();
        let refused = Launch::derive(&program, &deny_all).unwrap_err();
        assert_eq!(refused.withheld.effects, ["io"], "{source}");
    }
    let source = include_str!(
        "fixtures/embedded/programs/capability_threats/native_held_in_a_constant-01.wzi"
    )
    .replace(
        "fn main() {\n    assert again() == 7\n}",
        "fn main() uses io {\n    print(\"touched {again()}\")\n}",
    );
    let (modules, checked) = clean(&source);
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let program = wizc::vm::compile(&checked, &units).unwrap();
    let bytes = wizir::image::encode(&program).unwrap();
    let original = Launch::derive(&program, &deny_all).unwrap_err().withheld;
    assert_eq!(original.effects, ["io"]);
    assert_eq!(original.native.len(), 1);
    let (module, item) = (program.bindings[0].module.0, program.bindings[0].item);
    let toucher = |class| NativeReach {
        binding: "main.toucher".to_string(),
        class,
    };
    assert_eq!(original.native, [toucher(EvidenceClass::OpaqueNative)]);
    let edits: [ImageEdit; 4] = [
        (
            "source text erased",
            |program| {
                assert!(
                    program
                        .locations
                        .parts()
                        .any(|(_, source)| source.bytes().any(|byte| byte != b' '))
                );
                program.locations = wizir::run_world::Locations::from_parts(
                    program
                        .locations
                        .parts()
                        .map(|(path, source)| (path.to_owned(), " ".repeat(source.len())))
                        .collect(),
                );
            },
            Edited::Withheld(vec![toucher(EvidenceClass::OpaqueNative)]),
        ),
        (
            "binding relabelled trusted",
            |program| {
                std::sync::Arc::make_mut(&mut program.bindings[0].binding).class =
                    EvidenceClass::TrustedNative;
            },
            Edited::Withheld(vec![toucher(EvidenceClass::TrustedNative)]),
        ),
        (
            "binding table cleared",
            |program| program.bindings.clear(),
            Edited::Unverified,
        ),
        (
            "binding declared twice",
            |program| {
                let site = &program.bindings[0];
                let twin = wizir::code::BindingSite {
                    module: site.module,
                    item: site.item,
                    binding: std::sync::Arc::clone(&site.binding),
                };
                program.bindings.push(twin);
            },
            Edited::Malformed("each binding declaration has its own module and item"),
        ),
    ];
    for (name, edit, expected) in edits {
        let mut edited = wizir::image::decode(&bytes).unwrap();
        edit(&mut edited);
        let decoded = wizir::image::encode(&edited).and_then(|bytes| wizir::image::decode(&bytes));
        let native = match expected {
            Edited::Withheld(native) => native,
            Edited::Malformed(expected) => {
                assert!(
                    matches!(
                        decoded,
                        Err(wizir::image::ImageError::Malformed { reason, .. }) if reason == expected
                    ),
                    "{name}"
                );
                continue;
            }
            Edited::Unverified => {
                assert!(
                    matches!(decoded, Err(wizir::image::ImageError::Unverified(_))),
                    "{name}"
                );
                continue;
            }
        };
        let decoded = decoded.unwrap_or_else(|error| panic!("{name}: {error}"));
        let withheld = Launch::derive(&decoded, &deny_all).unwrap_err().withheld;
        assert_eq!(withheld.effects, original.effects, "{name}");
        assert_eq!(withheld.native, native, "{name}");
        let unflagged = Launch::unflagged_for(&decoded);
        assert!(unflagged.grants("io"), "{name}");
        assert!(unflagged.opens(module, item), "{name}");
    }
}

#[test]
fn a_close_hung_on_the_root_is_refused_and_would_be_required() {
    let (modules, checked) = clean(
        "fn shout(_: Caps) uses io {\n    print(\"closed\")\n}\n\nfn main(caps: Caps) {}\n\ntest \"keeps shout\" {\n    let _ = shout\n}\n",
    );
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let mut program = wizc::vm::compile(&checked, &units).unwrap();
    let deny_all = Allowance::parse(&[], true).unwrap();
    let shout = program
        .world
        .fns
        .iter()
        .position(|info| info.name.ends_with("shout"))
        .unwrap();
    let body = program.fns[shout].0 as usize;
    program.bodies[body].retires_argument = true;
    let caps = program.world.caps.0 as usize;
    program.world.structs[caps].close = Some(wizir::ids::Close::Fn(wizir::ids::FnId(shout as u32)));
    assert!(matches!(
        wizir::image::decode(&wizir::image::encode(&program).unwrap()),
        Err(wizir::image::ImageError::Unverified(_))
    ));
    let refused = Launch::derive(&program, &deny_all).unwrap_err();
    assert_eq!(refused.withheld.effects, ["io"]);
}

#[test]
fn a_resource_no_entry_can_make_charges_nothing() {
    let (modules, checked) = clean(concat!(
        "pub enum ClockError {\n    Other(Int)\n}\n\n",
        "pub fn from_code(code: Int64) -> ClockError {\n    Other(code)\n}\n\n",
        "binding clock from \"libclock\" {\n    abi c\n    trust opaque-native\n    affinity any\n",
        "    twin none\n    error ClockError\n    resource Timer cleanup \"clock_timer_free\"\n\n",
        "    fn tick() -> Int\n        symbol \"clock_tick\"\n        returns value\n",
        "        callbacks none\n        reentrancy none\n}\n\n",
        "resource Ledger {\n    name: String\n}\n\n",
        "fn close(l: Ledger) uses io {\n    match l {\n        Ledger(name: name) => print(\"closed {name}\")\n    }\n}\n\n",
        "fn main() uses io {\n    print(\"hi\")\n}\n\n",
        "test \"pure\" {\n    assert 1 + 1 == 2\n}\n",
    ));
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let program = wizc::vm::compile(&checked, &units).unwrap();
    let io = Allowance::parse(&["io".to_string()], false).unwrap();
    let launch = Launch::derive(&program, &io).unwrap();
    assert_eq!(launch.root().effects(), ["io"]);
    assert!(launch.natives().is_empty());
    let site = &program.bindings[0];
    assert!(!Launch::unflagged_for(&program).opens(site.module.0, site.item));
    let deny_all = Allowance::parse(&[], true).unwrap();
    assert!(
        Launch::derive_test(&program, 0, &deny_all)
            .root()
            .effects()
            .is_empty()
    );
    assert_eq!(
        Launch::admit_tests(&program, &[0], &deny_all),
        Ok(Vec::new())
    );
}

#[test]
fn a_main_that_runs_a_test_body_fails_where_it_asks_for_the_test_root() {
    let (modules, checked) = clean(
        "fn main() {}

test \"holds the root\" (caps: Caps) {
    let _ = caps
}
",
    );
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let mut program = wizc::vm::compile(&checked, &units).unwrap();
    let main = program.main_fn().unwrap().0 as usize;
    program.fns[main] = program.tests[0];
    let launch = Launch::unflagged_for(&program);
    let mut driver = SimulationDriver::new(wizc::interp::eval::TEST_SEED);
    let outcome = wizc::vm::run_compiled_main(
        &program,
        &launch,
        &mut driver,
        wizexec::execution::ExecutionProfile::default(),
    );
    assert_ne!(outcome.code, 0);
    assert!(outcome.failure.is_some_and(|failure| {
        failure.contains("the test root exists only inside a `test` block")
    }));
}

#[test]
fn capabilities_cannot_cross_a_data_channel() {
    let (_, refused) = analyzed(include_str!(
        "fixtures/embedded/programs/capability_threats/capabilities_cannot_cross_a_data_channel-01.wzi"
    ));
    let diagnostics: Vec<_> = refused
        .module_tables()
        .iter()
        .flat_map(|tables| &tables.diagnostics)
        .collect();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0].code, "missing-bound");
    assert_eq!(
        diagnostics[0].message,
        "`Caps` must cross between tasks here: `Channel` needs it, but it does not"
    );
    let (modules, checked) = clean(PURE);
    let denied = Allowance::parse(&[], true).unwrap();
    let launch = Launch::authorize(&checked, &modules, &denied)
        .unwrap()
        .unwrap();
    assert!(launch.root().effects().is_empty());
    assert_eq!(
        execute(&checked, &modules, &launch, true),
        (0, String::new(), String::new(), 0)
    );
    let walked = execute(&checked, &modules, &launch, false);
    assert_ne!(walked.0, 0);
    assert!(
        walked
            .2
            .contains("structured concurrency needs the bytecode VM")
    );
    assert_eq!(walked.3, 0);
}

#[test]
fn substituted_execution_units_are_refused_without_driver_effects() {
    let (modules, checked) = clean(DEPUTY);
    let (other_modules, _) = clean(RETAINED);
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let launch = Launch::unflagged(&checked, &units).unwrap();
    for vm in [false, true] {
        let refused = execute(&checked, &other_modules, &launch, vm);
        assert_ne!(refused.0, 0);
        assert!(refused.1.is_empty());
        assert!(!refused.2.is_empty());
        assert_eq!(refused.3, 0);
        let allowed = execute(&checked, &modules, &launch, vm);
        assert_eq!(allowed.0, 0);
        assert_eq!(allowed.1, "permitted\n");
    }
}

#[test]
fn cleanup_runs_once_on_success_and_panic() {
    for (source, expected, failure) in [
        (
            include_str!(
                "fixtures/embedded/programs/capability_threats/cleanup_runs_once_on_success_and_panic-01.wzi"
            ),
            "closed permit\n",
            "",
        ),
        (
            include_str!(
                "fixtures/embedded/programs/capability_threats/cleanup_runs_once_on_success_and_panic-02.wzi"
            ),
            "closed permit\n",
            "stop",
        ),
    ] {
        let (modules, checked) = clean(source);
        let denied = Allowance::parse(&[], true).unwrap();
        assert_eq!(
            Launch::authorize(&checked, &modules, &denied).unwrap(),
            Err(LaunchRefusal {
                withheld: Withheld {
                    effects: vec!["io".to_string()],
                    ambient: Vec::new(),
                    native: Vec::new(),
                    unmatched: Vec::new(),
                }
            })
        );
        let allowance = Allowance::parse(&["io".to_string()], false).unwrap();
        let launch = Launch::authorize(&checked, &modules, &allowance)
            .unwrap()
            .unwrap();
        let walked = execute(&checked, &modules, &launch, false);
        let compiled = execute(&checked, &modules, &launch, true);
        assert_eq!(walked, compiled);
        assert_eq!(walked.1, expected);
        if failure.is_empty() {
            assert_eq!(walked.0, 0);
            assert!(walked.2.is_empty());
        } else {
            assert_ne!(walked.0, 0);
            assert!(walked.2.contains(failure), "{}", walked.2);
        }
    }
}

#[test]
fn vm_cancellation_shields_suspending_cleanup() {
    let (modules, checked) = clean(include_str!(
        "fixtures/embedded/programs/resources/cancellation_runs_shielded_cleanup_that_may_suspend-01.wzi"
    ));
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let launch = Launch::unflagged(&checked, &units).unwrap();
    let result = execute(&checked, &modules, &launch, true);
    assert_ne!(result.0, 0);
    assert_eq!(result.1, "closed sibling\n");
    assert!(result.2.contains("boom"), "{}", result.2);
    let walked = execute(&checked, &modules, &launch, false);
    assert_ne!(walked.0, 0);
    assert!(
        walked
            .2
            .contains("structured concurrency needs the bytecode VM")
    );
    assert!(walked.1.is_empty());
    assert_eq!(walked.3, 0);
}

struct Simulated {
    code: u8,
    stdout: String,
    failure: String,
    trace: Vec<String>,
    delegations: u64,
}

fn simulate(source: &str, world: &str, launch: Option<&Launch>, vm: bool) -> Simulated {
    let (modules, checked) = clean(source);
    let units: Vec<_> = modules.iter().map(ModuleData::unit).collect();
    let unflagged = Launch::unflagged(&checked, &units).unwrap();
    let launch = launch.unwrap_or(&unflagged);
    let world = wizc::vm::fault_matrix::SimulationWorld::from_json(world).unwrap();
    let mut driver = world.driver(
        wizc::interp::eval::TEST_SEED,
        wizexec::execution::ExecutionProfile::default(),
    );
    let result = if vm {
        wizc::vm::run_main_with_driver(&checked, &units, launch, &mut driver)
    } else {
        wizc::interp::run_main_with_driver(&checked, &units, launch, &mut driver)
    };
    assert_eq!(driver.open_files(), 0);
    Simulated {
        code: result.code,
        stdout: driver.stdout_text(),
        failure: result.failure.unwrap_or_default(),
        trace: driver
            .effect_trace()
            .iter()
            .map(|event| event.operation.to_string())
            .collect(),
        delegations: driver.delegations(),
    }
}

fn both(source: &str, world: &str) -> Simulated {
    let walked = simulate(source, world, None, false);
    let compiled = simulate(source, world, None, true);
    assert_eq!(
        (&walked.stdout, &walked.failure, &walked.trace),
        (&compiled.stdout, &compiled.failure, &compiled.trace),
        "the backends disagreed"
    );
    compiled
}

const SANDBOX: &str = r#"{"directories":["/sandbox/data"],
    "files":{"/sandbox/data/ok.txt":"ok","/sandbox/secret":"S3CRET"},
    "links":{"/sandbox/data/out":"../secret","/sandbox/data/up":"../../sandbox","/sandbox/data/abs":"/sandbox/secret"},
    "roots":["/sandbox"]}"#;

const ESCAPES: &str = include_str!("fixtures/embedded/programs/capability_threats/escapes-01.wzi");

#[test]
fn a_path_leaving_the_root_is_denied_before_any_forbidden_read() {
    let run = both(ESCAPES, SANDBOX);
    assert_eq!(run.failure, "");
    assert_eq!(
        run.stdout,
        "denied HostEnforcement\ndenied HostEnforcement\ndenied HostEnforcement\n\
         denied HostEnforcement\ndenied HostEnforcement\nread ok\nsub denied\n"
    );
    assert!(
        !run.trace
            .iter()
            .any(|operation| operation.contains("../secret")
                || operation.contains("\"/sandbox/secret\"")),
        "a lexical escape reached the host: {:?}",
        run.trace
    );
    assert!(
        !run.trace
            .iter()
            .any(|operation| operation.ends_with("=>Ok(6 bytes)")),
        "the secret was read: {:?}",
        run.trace
    );
}

#[test]
fn delegating_a_capability_is_one_audit_event_and_no_trace_event() {
    const WORLD: &str = r#"{"directories":["/data"],"files":{"/data/a":"x"},"roots":["/"]}"#;
    const SOURCE: &str = include_str!(
        "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-02.wzi"
    );
    let run = simulate(SOURCE, WORLD, None, true);
    assert_eq!(run.failure, "");
    assert_eq!(run.stdout, "1\n");
    assert_eq!(run.delegations, 1);
    assert!(
        !run.trace
            .iter()
            .any(|operation| operation.contains("delegate")),
        "{:?}",
        run.trace
    );
}

#[test]
fn a_denial_reads_as_the_right_it_lacked_and_the_right_it_holds() {
    const WORLD: &str = r#"{"directories":["/data"],"files":{"/data/a":"x"},"roots":["/data"]}"#;
    const SOURCE: &str =
        include_str!("fixtures/embedded/programs/capability_threats/denial_message-01.wzi");
    let run = both(SOURCE, WORLD);
    assert_eq!(run.failure, "");
    assert_eq!(
        run.stdout,
        "opened\nthe capability you hold does not include fs.write; it holds fs.read\n\
         the capability you hold does not include fs.read; it holds fs.read beneath its directory, which does not hold \"../a\"\n\
         fs.read_text \"../a\"\n"
    );
}

#[test]
fn a_scoped_grant_bounds_what_the_root_can_narrow() {
    const SCOPED: &str =
        include_str!("fixtures/embedded/programs/capability_threats/scoped-01.wzi");
    let (modules, checked) = clean(SCOPED);
    let flags = ["fs.read:/sandbox/data".to_string(), "io".to_string()];
    let allowance = Allowance::parse(&flags, false).unwrap();
    let launch = Launch::authorize(&checked, &modules, &allowance)
        .unwrap()
        .unwrap();
    for vm in [false, true] {
        let run = simulate(SCOPED, SANDBOX, Some(&launch), vm);
        assert_eq!(run.failure, "");
        assert_eq!(
            run.stdout,
            "opened\ndenied fs.read_only \"/sandbox\"\ndenied fs.read_only \"/sandbox/data/../secret\"\ndenied fs.read_only \"/elsewhere\"\n"
        );
    }
}

#[test]
fn a_stat_names_the_opened_object_and_a_replacement_is_another_object() {
    const WORLD: &str =
        r#"{"directories":["/w"],"files":{"/w/x":"one","/w/y":"two"},"roots":["/w"]}"#;
    const SOURCE: &str =
        include_str!("fixtures/embedded/programs/capability_threats/source-01.wzi");
    let run = both(SOURCE, WORLD);
    assert_eq!(run.failure, "");
    assert_eq!(run.stdout, "true false true false\n");
}

#[test]
fn a_read_only_recipient_cannot_write_and_keeps_its_root_after_the_sender_retires() {
    const WORLD: &str =
        r#"{"directories":["/data"],"files":{"/data/metrics.csv":"a,b"},"roots":["/data"]}"#;
    const SOURCE: &str =
        include_str!("fixtures/embedded/programs/capability_threats/source-02.wzi");
    let run = both(SOURCE, WORLD);
    assert_eq!(run.failure, "");
    assert_eq!(
        run.stdout,
        "a,b\ndenied \"fs.write\" holding \"fs.read\"\ndenied \"fs.write\"\nconfined\n"
            .replace('"', "")
    );
    assert!(
        run.trace
            .iter()
            .all(|operation| !operation.starts_with("fs.write_file"))
    );
}

const REVOCATION: &str =
    include_str!("fixtures/embedded/programs/capability_threats/revocation-01.wzi");

#[test]
fn revocation_denies_every_alias_and_stored_callback_after_it_and_not_before() {
    const WORLD: &str =
        r#"{"directories":["/data"],"files":{"/data/metrics.csv":"a,b"},"roots":["/data"]}"#;
    let run = both(REVOCATION, WORLD);
    assert_eq!(run.failure, "");
    assert_eq!(
        run.stdout,
        "before ok true / ok true / ok true\n\
         after denied \"nothing: it was revoked\" / denied \"nothing: it was revoked\" / denied \"nothing: it was revoked\"\n\
         admitted a,b\nparent ok true\n"
            .replace('"', "")
    );
    let revokes = run
        .trace
        .iter()
        .filter(|operation| operation.starts_with("cap.revoke:#"))
        .count();
    assert_eq!(revokes, 1);
}

#[test]
fn a_revoker_closes_once_when_its_task_is_cancelled() {
    const WORLD: &str =
        r#"{"directories":["/data"],"files":{"/data/metrics.csv":"a,b"},"roots":["/data"]}"#;
    const SOURCE: &str =
        include_str!("fixtures/embedded/programs/capability_threats/source-03.wzi");
    let run = simulate(SOURCE, WORLD, None, true);
    assert!(run.failure.contains("cancelled"), "{}", run.failure);
    assert_eq!(run.code, 1);
    let revokes = run
        .trace
        .iter()
        .filter(|operation| operation.starts_with("cap.revoke:#"))
        .count();
    assert_eq!(revokes, 1, "{:?}", run.trace);
}

fn codes_of(source: &str) -> Vec<String> {
    let modules = project::with_prelude(vec![
        project::analyze_source("main", "main.wzi", source.to_string()).unwrap(),
    ])
    .unwrap();
    let syntax = modules[0].syntax_diagnostics();
    assert!(
        syntax.is_empty(),
        "{syntax:?}
{source}"
    );
    let checked = project::check_modules(&modules, 0).unwrap();
    checked
        .module_tables()
        .iter()
        .flat_map(|tables| tables.diagnostics.iter().map(|d| d.code.to_string()))
        .collect()
}

#[test]
fn a_capability_crosses_into_a_task_only_inside_delegated() {
    let bare = include_str!(
        "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-03.wzi"
    );
    assert!(codes_of(bare).contains(&"capability-crossing".to_string()));
    let rooted = include_str!(
        "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-01.wzi"
    );
    assert!(codes_of(rooted).contains(&"capability-crossing".to_string()));
    let wrapped = include_str!(
        "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-02.wzi"
    );
    assert_eq!(codes_of(wrapped), Vec::<String>::new());
    for hidden in [
        include_str!(
            "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-06.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-07.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-08.wzi"
        ),
    ] {
        assert_eq!(codes_of(hidden), ["capability-crossing"], "{hidden}");
    }
    let plain = include_str!(
        "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-09.wzi"
    );
    assert_eq!(codes_of(plain), Vec::<String>::new());
    for held in [
        "Channel<fs.Dir>",
        "Channel<Caps>",
        "Channel<Option<fs.Dir>>",
        "Channel<(Caps, Int)>",
        "Channel<Holder>",
    ] {
        let source = include_str!(
            "fixtures/embedded/programs/capability_threats/a_capability_crosses_into_a_task_only_inside_delegated-04.wzi"
        )
        .replace("HELD", held);
        assert_eq!(codes_of(&source), ["missing-bound"], "{held}");
    }
}

#[test]
fn decoding_never_yields_a_capability_or_a_handle() {
    for target in [
        "Caps",
        "fs.Dir",
        "fs.File",
        "env.Vars",
        "time.Clock",
        "random.Source",
        "secrets.Source",
        "Secret",
        "io.Console",
        "Revoker",
        "Delegated<fs.Dir>",
        "Holder",
    ] {
        let source = include_str!(
            "fixtures/embedded/programs/capability_threats/decoding_never_yields_a_capability_or_a_handle-01.wzi"
        )
        .replace("TARGET", target);
        assert_eq!(codes_of(&source), ["missing-bound"], "{target}");
    }
}

#[test]
fn a_scoped_grant_refuses_every_ambient_path_to_its_effect() {
    let flags = ["fs.read:./data".to_string(), "io".to_string()];
    for ambient in [
        include_str!("fixtures/embedded/programs/capability_threats/ambient_in_a_closure-01.wzi"),
        include_str!(
            "fixtures/embedded/programs/capability_threats/ambient_through_a_callback-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/ambient_behind_an_interface-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/ambient_through_a_constant-05.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/ambient_through_a_default-06.wzi"
        ),
    ] {
        let (modules, checked) = clean(ambient);
        let allowance = Allowance::parse(&flags, false).unwrap();
        let refused = Launch::authorize(&checked, &modules, &allowance)
            .unwrap()
            .unwrap_err();
        assert!(refused.withheld.effects.is_empty(), "{ambient}");
        assert_eq!(
            refused.withheld.ambient,
            [wizexec::authority::AmbientUse {
                effect: "fs.read".to_string(),
                grant: "fs.read:./data".to_string()
            }],
            "{ambient}"
        );
    }
    let (modules, checked) = clean(include_str!(
        "fixtures/embedded/programs/capability_threats/ambient_none-04.wzi"
    ));
    let allowance = Allowance::parse(&flags, false).unwrap();
    assert!(
        Launch::authorize(&checked, &modules, &allowance)
            .unwrap()
            .is_ok()
    );
}

#[test]
fn the_trace_records_how_much_was_written_and_never_what() {
    const WORLD: &str = r#"{"directories":["/data"],"roots":["/data"]}"#;
    const SOURCE: &str =
        include_str!("fixtures/embedded/programs/capability_threats/trace_write-01.wzi");
    let run = both(SOURCE, WORLD);
    assert_eq!(run.failure, "");
    assert_eq!(run.stdout, "done\n");
    let writes: Vec<_> = run
        .trace
        .iter()
        .filter(|operation| operation.starts_with("fs.write"))
        .collect();
    assert_eq!(
        writes,
        [
            "fs.write_file:#1:\"a\":6 bytes=>Ok",
            "fs.write:#2:6 bytes=>Ok(6)"
        ]
    );
    assert!(
        !run.trace
            .iter()
            .any(|operation| operation.contains("S3CRET") || operation.contains("533343524554")),
        "{:?}",
        run.trace
    );
}

#[test]
fn internal_builtins_cannot_be_named_by_user_code() {
    for (source, code) in [
        (
            include_str!("fixtures/embedded/programs/capability_threats/internal_release-01.wzi"),
            "unknown-name",
        ),
        (
            include_str!("fixtures/embedded/programs/capability_threats/internal_revoke-02.wzi"),
            "unknown-name",
        ),
        (
            include_str!("fixtures/embedded/programs/capability_threats/internal_release-03.wzi"),
            "unknown-method",
        ),
    ] {
        assert_eq!(codes_of(source), [code], "{source}");
    }
}

#[test]
fn a_supervised_body_follows_the_crossing_rule() {
    let bare = include_str!(
        "fixtures/embedded/programs/capability_threats/a_supervised_body_follows_the_crossing_rule-01.wzi"
    );
    assert!(codes_of(bare).contains(&"capability-crossing".to_string()));
    let wrapped = include_str!(
        "fixtures/embedded/programs/capability_threats/a_supervised_body_follows_the_crossing_rule-02.wzi"
    );
    assert_eq!(codes_of(wrapped), Vec::<String>::new());
}

#[test]
fn a_function_value_that_may_hold_a_capability_cannot_be_spawned() {
    for held in [
        include_str!(
            "fixtures/embedded/programs/capability_threats/a_closure_holding_a_capability_does_not_cross-01.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/a_closure_holding_a_capability_does_not_cross-02.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/a_closure_holding_a_capability_does_not_cross-03.wzi"
        ),
        include_str!(
            "fixtures/embedded/programs/capability_threats/a_closure_holding_a_capability_does_not_cross-04.wzi"
        ),
    ] {
        let codes = codes_of(held);
        assert!(
            !codes.is_empty() && codes.iter().all(|code| code == "capability-crossing"),
            "{codes:?}\n{held}"
        );
    }
    let free = include_str!(
        "fixtures/embedded/programs/capability_threats/a_closure_holding_a_capability_does_not_cross-05.wzi"
    );
    assert_eq!(codes_of(free), Vec::<String>::new());
}
