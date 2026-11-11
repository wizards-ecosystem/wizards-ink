use wizc::api::Session;
use wizc::authority::{Allowance, AuditLog, Launch, manifest};
use wizc::check::effects::FnEffects;
use wizc::project;

const PROGRAM: &str = include_str!("fixtures/embedded/programs/authority/any_session-01.wzi");
const RICH: &str =
    include_str!("fixtures/embedded/programs/authority/g053_manifest_rich_facts.wzi");

fn session(source: &str) -> Session {
    let session = any_session(source);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    session
}

fn any_session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    Session::from_modules(modules, 0).unwrap()
}

fn point(source: &str, offset: usize) -> wizc::span::At {
    let prefix = &source[..offset];
    wizc::span::At {
        line: prefix.bytes().filter(|byte| *byte == b'\n').count() as u32,
        column: prefix.rsplit('\n').next().unwrap().chars().count() as u32,
    }
}

fn assert_location(location: &wizc::api::Location, source: &str, start: usize, end: usize) {
    assert_eq!(location.span.start as usize, start);
    assert_eq!(location.span.end as usize, end);
    assert_eq!(location.start, point(source, start));
    assert_eq!(location.end, point(source, end));
}

fn declaration<'category>(
    category: &'category wizc::authority::ManifestCategory,
    module: &str,
    name: &str,
) -> &'category wizc::authority::ManifestDeclaration {
    category
        .declarations
        .iter()
        .find(|row| row.module == module && row.name == name)
        .unwrap()
}

fn ground(session: &Session, name: &str) -> FnEffects {
    let index = session
        .checked
        .world()
        .fns
        .iter()
        .position(|function| function.name == name)
        .expect("a function");
    session.checked.effects().fns[index].clone()
}

fn inferred_effects(category: &wizc::authority::ManifestCategory) -> Vec<&str> {
    category
        .inferred
        .iter()
        .map(|requirement| requirement.effect.as_str())
        .collect()
}

#[test]
fn a_manifest_keeps_real_declarations_and_their_separate_capture_facts() {
    let session = session(RICH);
    let found = manifest(&session).unwrap();
    assert!(found.unsound.is_none());
    assert!(found.program.inferred.is_empty());
    assert_eq!(found.program.declarations.len(), 1);
    let main = declaration(&found.program, "main", "main");
    let start = RICH.find("fn main").unwrap() + 3;
    assert_eq!(main.declared_at.file, "main.wzi");
    assert_location(&main.declared_at, RICH, start, start + 4);
    assert_eq!(found.package.inferred.len(), 1);
    assert_eq!(found.package.inferred[0].effect, "io");
    assert_eq!(found.package.inferred[0].reached_by, vec!["main.shout"]);
    let answer = declaration(&found.package, "main", "answer");
    assert_eq!(
        serde_json::to_value(&answer.callable).unwrap(),
        serde_json::json!({
            "inferred": [], "declared": ["io"], "reserved": ["io"],
            "behavior": [], "origins": [], "forwards": [],
            "cleanup_forwards": [], "evidence": [], "unknown": false
        })
    );
    let shout = declaration(&found.package, "main", "shout");
    assert_eq!(shout.callable.inferred, vec!["io"]);
    assert_eq!(shout.callable.behavior, vec!["state"]);
    assert_eq!(shout.callable.origins.len(), 1);
    assert_eq!(shout.callable.origins[0].module, "std");
    assert_eq!(shout.callable.origins[0].effect, "io");
    assert_eq!(shout.callable.origins[0].provenance, "ambient");
    let twice = declaration(&found.package, "main", "twice");
    assert_eq!(twice.callable.forwards, vec!["step"]);
    assert!(twice.callable.inferred.is_empty());
    assert_eq!(
        declaration(&found.package, "main", "consume")
            .callable
            .cleanup_forwards,
        vec!["T"]
    );
    let choices: Vec<_> = found
        .package
        .declarations
        .iter()
        .filter(|row| row.module == "main" && row.name == "choose")
        .collect();
    let expected: Vec<_> = RICH
        .match_indices("fn choose")
        .map(|(start, _)| start + 3)
        .collect();
    assert_eq!(choices.len(), 2);
    for (row, start) in choices.iter().zip(expected) {
        assert_location(&row.declared_at, RICH, start, start + 6);
    }
    assert_eq!(found.tests.inferred.len(), 1);
    assert_eq!(found.tests.inferred[0].effect, "io");
    assert_eq!(found.tests.inferred[0].reached_by, vec!["test \"output\""]);
    assert_eq!(found.tests.declarations.len(), 2);
    for name in ["pure", "output"] {
        let row = declaration(&found.tests, "main", name);
        let start = RICH.find(&format!("test \"{name}\"")).unwrap();
        let end = start + RICH[start..].find("\n}").unwrap() + 2;
        assert_location(&row.declared_at, RICH, start, end);
        assert!(row.callable.declared.is_none());
        assert!(row.callable.forwards.is_empty());
        assert!(row.callable.cleanup_forwards.is_empty());
        if name == "pure" {
            assert!(row.callable.inferred.is_empty());
            assert!(row.callable.behavior.is_empty());
        } else {
            assert_eq!(row.callable.inferred, vec!["io"]);
            assert_eq!(row.callable.behavior, vec!["state"]);
        }
    }
    let deny = Allowance::parse(session.checked.world(), &[], true).unwrap();
    assert!(
        wizc::authority::Launch::authorize(&session.checked, &deny)
            .unwrap()
            .root()
            .effects()
            .is_empty()
    );
}

#[test]
fn every_public_prelude_function_keeps_its_internal_location_without_editor_jumps() {
    let checked = session(RICH);
    let found = manifest(&checked).unwrap();
    let source = include_str!("../src/prelude.wzi");
    let prelude = checked
        .modules
        .iter()
        .find(|module| module.is_prelude())
        .unwrap();
    assert_eq!(prelude.path, "<prelude>");
    let rows: Vec<_> = found
        .package
        .declarations
        .iter()
        .filter(|row| row.declared_at.file == "<prelude>")
        .collect();
    let expected: Vec<_> = source
        .match_indices("pub fn ")
        .map(|(start, _)| {
            let start = start + 7;
            let len = source[start..]
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .count();
            (start, start + len)
        })
        .collect();
    assert_eq!(rows.len(), expected.len());
    for (row, (start, end)) in rows.iter().zip(expected) {
        assert_eq!(row.module, prelude.name);
        assert_eq!(row.name, &source[start..end]);
        assert_location(&row.declared_at, source, start, end);
    }
    assert_eq!(rows.iter().filter(|row| row.name == "map").count(), 3);
    let definition_source = include_str!(
        "fixtures/embedded/programs/prelude/a_definition_in_the_prelude_is_not_a_place_to_jump_to-01.wzi"
    );
    let checked = session(definition_source);
    let at = definition_source.find("map(").unwrap() as u32;
    assert!(checked.definition("main.wzi", at).unwrap().is_none());
}

#[test]
fn manifest_declarations_track_body_and_ceiling_transitions_in_their_real_module() {
    let sources = [
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_base.wzi"),
        include_str!(
            "fixtures/embedded/programs/effects/public_authority_transition_unchanged.wzi"
        ),
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_increase.wzi"),
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_base.wzi"),
        include_str!("fixtures/embedded/programs/effects/public_authority_transition_ceiling.wzi"),
    ];
    let make = |source: &str| {
        Session::from_modules(
            vec![
                project::analyze_source("main", "main.wzi", RICH.to_string()).unwrap(),
                project::analyze_source("other", "other.wzi", source.to_string()).unwrap(),
            ],
            0,
        )
        .unwrap()
    };
    let mut edited = make(sources[0]);
    for (index, source) in sources.iter().enumerate() {
        edited.edit("other.wzi", source).unwrap();
        let found = manifest(&edited).unwrap();
        assert_eq!(
            serde_json::to_value(&found).unwrap(),
            serde_json::to_value(manifest(&make(source)).unwrap()).unwrap()
        );
        let answer = declaration(&found.package, "other", "answer");
        assert_eq!(answer.declared_at.file, "other.wzi");
        let start = source.find("fn answer").unwrap() + 3;
        assert_location(&answer.declared_at, source, start, start + 6);
        assert_eq!(
            answer.callable.inferred,
            if index == 2 { vec!["io"] } else { vec![] }
        );
        assert_eq!(
            answer.callable.declared.as_ref().unwrap(),
            &if index == 4 {
                vec!["audit", "io"]
            } else {
                vec!["io"]
            }
        );
        assert_eq!(
            answer.callable.reserved,
            if index == 2 {
                vec![]
            } else if index == 4 {
                vec!["audit", "io"]
            } else {
                vec!["io"]
            }
        );
        assert!(found.program.inferred.is_empty());
        assert_eq!(
            found.package.inferred[0].reached_by,
            if index == 2 {
                vec!["main.shout", "other.answer"]
            } else {
                vec!["main.shout"]
            }
        );
    }
}

#[test]
fn a_manifest_is_derived_from_what_the_compiler_proved() {
    let session = session(PROGRAM);
    let found = manifest(&session).unwrap();
    let program = inferred_effects(&found.program);
    assert_eq!(program, vec!["io"], "running it only prints");
    let package = inferred_effects(&found.package);
    assert_eq!(package, vec!["fs.read", "io"], "its API can do more");
    assert!(!found.full_authority);
}

#[test]
fn exit_is_termination_only_and_spawning_is_full_authority() {
    let exiting = manifest(&session("fn main() uses proc {\n    exit(0)\n}\n")).unwrap();
    assert!(!exiting.full_authority);
    assert_eq!(inferred_effects(&exiting.program), vec!["proc"]);
    let spawning = manifest(&session(
        "import std.process\n\nfn main(caps: Caps) uses process {\n    let runner = process.runner(caps)\n    let cmd = process.Command(exe: \"x\", argv: [], cwd: \".\", env: [], stdin: process.Stdio.Null, stdout: process.Stdio.Null, stderr: process.Stdio.Null)\n    let _ = process.spawn(runner, cmd)\n}\n",
    ))
    .unwrap();
    assert!(spawning.full_authority);
    assert_eq!(inferred_effects(&spawning.program), vec!["process"]);
    assert!(spawning.program.inferred[0].full_authority);
}

#[test]
fn a_manifest_says_where_an_effect_comes_from() {
    let found = manifest(&session(PROGRAM)).unwrap();
    let fs_read = found
        .package
        .inferred
        .iter()
        .find(|requirement| requirement.effect == "fs.read")
        .expect("fs.read");
    assert_eq!(fs_read.reached_by, vec!["main.load".to_string()]);
}

#[test]
fn a_forwarding_parameter_is_not_a_requirement() {
    // `twice` absorbs nothing, so a middleware never inflates the manifest of its package.
    let found = manifest(&session(PROGRAM)).unwrap();
    for requirement in found.package.inferred.iter().chain(&found.program.inferred) {
        assert!(
            !requirement
                .reached_by
                .iter()
                .any(|name| name == "main.twice"),
            "{:?}",
            requirement.reached_by
        );
    }
}

#[test]
fn a_grant_is_a_namespace() {
    let session = session(PROGRAM);
    let world = session.checked.world();
    let allowance = Allowance::parse(world, &["fs".to_string()], false).expect("a grant");
    assert!(allowance.permits(world, "fs.read"));
    assert!(allowance.permits(world, "fs.write"));
    assert!(!allowance.permits(world, "io"));
}

#[test]
fn no_flags_grants_everything_the_program_declares() {
    let session = session(PROGRAM);
    let world = session.checked.world();
    let allowance = Allowance::parse(world, &[], false).expect("no grant");
    assert!(allowance.permits(world, "io"));
    assert!(
        allowance
            .missing(world, &ground(&session, "load"))
            .is_empty()
    );
}

#[test]
fn deny_all_grants_nothing() {
    let session = session(PROGRAM);
    let world = session.checked.world();
    let allowance = Allowance::parse(world, &[], true).expect("a denial");
    assert_eq!(
        allowance.missing(world, &ground(&session, "main")).effects,
        vec!["io".to_string()]
    );
}

#[test]
fn an_effect_nobody_declared_cannot_be_granted() {
    let session = session(PROGRAM);
    let world = session.checked.world();
    assert!(Allowance::parse(world, &["nonsense".to_string()], false).is_err());
}

fn parsed(session: &Session, flags: &[&str]) -> Result<Allowance, wizc::authority::AllowanceError> {
    let flags: Vec<String> = flags.iter().map(|flag| (*flag).to_string()).collect();
    Allowance::parse(session.checked.world(), &flags, false)
}

#[test]
fn a_scoped_grant_covers_its_effect_and_bounds_it() {
    let session = session(PROGRAM);
    let world = session.checked.world();
    let allowance = parsed(&session, &["fs.read:./data", "env:HOME,PATH"]).unwrap();
    assert!(allowance.permits(world, "fs.read"));
    assert!(allowance.permits(world, "env"));
    assert!(!allowance.permits(world, "fs.write"));
    assert!(!allowance.permits(world, "io"));
}

#[test]
fn a_target_on_an_effect_with_nothing_to_narrow_is_refused() {
    let session = session(PROGRAM);
    for effect in ["io", "time", "random", "proc", "secrets"] {
        let error = parsed(&session, &[&format!("{effect}:x")]).unwrap_err();
        assert_eq!(error.to_string(), format!("`{effect}` takes no target"));
    }
}

#[test]
fn process_takes_an_executable_target_and_proc_takes_none() {
    let session = session(PROGRAM);
    let world = session.checked.world();
    let allowance = parsed(&session, &["process:./tool"]).unwrap();
    assert!(allowance.permits(world, "process"));
    assert!(!allowance.permits(world, "proc"));
    let whole = parsed(&session, &["process"]).unwrap();
    assert!(!whole.permits(world, "proc"));
    assert!(parsed(&session, &["process:"]).is_err());
    assert_eq!(
        parsed(&session, &["proc:./tool"]).unwrap_err().to_string(),
        "`proc` takes no target"
    );
}

#[test]
fn a_malformed_target_is_refused() {
    let session = session(PROGRAM);
    for flag in ["fs.read:", "env:", "env:1BAD", "env:A,,B", "env:A B"] {
        assert!(
            matches!(
                parsed(&session, &[flag]),
                Err(wizc::authority::AllowanceError::Target { .. })
            ),
            "{flag}"
        );
    }
    assert!(matches!(
        parsed(&session, &["nonsense:x"]),
        Err(wizc::authority::AllowanceError::Unknown(_))
    ));
}

#[test]
fn a_wrong_clause_does_not_stop_the_manifest() {
    // The wrong clause disagrees with a complete inference ([ADR-0029]).
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/a_wrong_clause_does_not_stop_the_manifest-01.wzi"
    ));
    assert!(session.checked.has_errors(), "the clause really is wrong");
    let manifest = wizc::authority::manifest(&session).unwrap();
    assert!(manifest.unsound.is_none(), "{:?}", manifest.unsound);
    let effects = inferred_effects(&manifest.program);
    assert_eq!(effects, vec!["io"]);
}

#[test]
fn an_unresolved_call_says_the_manifest_may_understate() {
    // An unknown name's effects are unknown, so the manifest says it cannot be trusted.
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/an_unresolved_call_says_the_manifest_may_understate-01.wzi"
    ));
    let manifest = wizc::authority::manifest(&session).unwrap();
    let why = manifest.unsound.expect("a reason");
    assert!(why.contains("unknown-name"), "{why}");
    assert!(why.contains("may reach an effect"), "{why}");
    assert!(
        !why.contains("  "),
        "no line-continuation whitespace: {why:?}"
    );
}

#[test]
fn only_a_clause_being_wrong_is_not_unsoundness() {
    for source in [
        // missing-effect
        include_str!(
            "fixtures/embedded/programs/authority/only_a_clause_being_wrong_is_not_unsoundness-01.wzi"
        ),
        // dead-effect on a private function
        include_str!(
            "fixtures/embedded/programs/authority/only_a_clause_being_wrong_is_not_unsoundness-02.wzi"
        ),
    ] {
        let session = any_session(source);
        assert!(session.checked.has_errors(), "{source}");
        assert!(
            wizc::authority::manifest(&session)
                .unwrap()
                .unsound
                .is_none(),
            "a clause disagreeing with inference does not weaken the manifest:\n{source}"
        );
    }
}

/// Every summary downstream of the warning is unknown, so the lower bound must say so.
#[test]
fn a_hole_says_the_manifest_may_understate() {
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/a_hole_says_the_manifest_may_understate-01.wzi"
    ));
    assert!(!session.checked.has_errors(), "a hole is not an error");
    let manifest = wizc::authority::manifest(&session).unwrap();
    let why = manifest.unsound.expect("a reason");
    assert!(why.contains("incomplete"), "{why}");
    let effects = inferred_effects(&manifest.program);
    assert_eq!(effects, vec!["io"], "what was found is still reported");
}

/// A `pub fn` is part of the package manifest whether or not `main` reaches it.
#[test]
fn an_unknown_public_summary_makes_the_package_incomplete() {
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/an_unknown_public_summary_makes_the_package_incomplete-01.wzi"
    ));
    let manifest = wizc::authority::manifest(&session).unwrap();
    let why = manifest.unsound.expect("a reason");
    assert!(why.contains("incomplete"), "{why}");
    assert!(
        manifest
            .package
            .declarations
            .iter()
            .any(|row| row.module == "main" && row.callable.unknown)
    );
    let program = inferred_effects(&manifest.program);
    assert_eq!(
        program,
        vec!["io"],
        "what `main` was proved to do still stands"
    );
    assert!(
        manifest.package.inferred.is_empty(),
        "nothing proved, nothing listed"
    );
}

/// A test block has no clause, but `wzi test` still runs it.
#[test]
fn an_unknown_test_summary_makes_the_test_manifest_incomplete() {
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/an_unknown_test_summary_makes_the_test_manifest_incomplete-01.wzi"
    ));
    let manifest = wizc::authority::manifest(&session).unwrap();
    let why = manifest.unsound.expect("a reason");
    assert!(why.contains("incomplete"), "{why}");
    assert!(manifest.tests.declarations[0].callable.unknown);
    assert!(manifest.tests.declarations[0].callable.declared.is_none());
    let program = inferred_effects(&manifest.program);
    assert_eq!(program, vec!["io"]);
}

#[test]
fn an_unreachable_unknown_function_does_not_make_the_manifest_incomplete() {
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/an_unreachable_unknown_function_does_not_make_the_manifest_incomplete-01.wzi"
    ));
    assert!(
        session
            .effects()
            .unwrap()
            .iter()
            .any(|row| row.function == "lonely" && row.unknown),
        "the hole is still recorded on the function that has it"
    );
    let manifest = wizc::authority::manifest(&session).unwrap();
    assert!(manifest.unsound.is_none(), "{:?}", manifest.unsound);
    let program = inferred_effects(&manifest.program);
    assert_eq!(program, vec!["io"]);
}

const READER: &str = "import std.fs

fn main(caps: Caps) uses fs.read {
    let _ = fs.read_only(caps, \"./a\")
}
";

#[test]
fn several_scoped_grants_for_one_effect_union_in_the_root_and_the_report() {
    let session = session(READER);
    let allowance = parsed(&session, &["fs.read:./b", "fs.read:./a"]).unwrap();
    let launch = Launch::authorize(&session.checked, &allowance).unwrap();
    let targets: Vec<&str> = launch
        .root()
        .bounds()
        .iter()
        .map(|bound| bound.target.as_str())
        .collect();
    assert_eq!(targets, ["./a", "./b"]);

    let mut log = AuditLog::new(allowance.mode(), &[]);
    log.minted(&launch, session.checked.entry());
    let report = serde_json::to_value(log.report(manifest(&session).unwrap())).unwrap();
    assert_eq!(report["mode"], "restricted");
    assert_eq!(
        report["root"],
        serde_json::json!([
            { "effect": "fs.read", "target": "./a" },
            { "effect": "fs.read", "target": "./b" },
        ])
    );
    assert_eq!(report["summary"]["minted"], 2);
}

#[test]
fn a_mode_is_a_property_of_the_flags() {
    let session = session(READER);
    let world = session.checked.world();
    let mode = |flags: &[&str], deny_all| {
        let flags: Vec<String> = flags.iter().map(|flag| (*flag).to_string()).collect();
        serde_json::to_value(Allowance::parse(world, &flags, deny_all).unwrap().mode()).unwrap()
    };
    assert_eq!(mode(&[], false), "open");
    assert_eq!(mode(&["fs"], false), "restricted");
    assert_eq!(mode(&["fs.read:./a"], false), "restricted");
    assert_eq!(mode(&[], true), "restricted");
}

#[test]
fn an_open_launch_reports_the_manifest_beside_its_events() {
    let session = session(READER);
    let launch = Launch::unflagged(&session.checked);
    let allowance = Allowance::default();
    let mut log = AuditLog::new(allowance.mode(), &[]);
    log.minted(&launch, session.checked.entry());
    let found = manifest(&session).unwrap();
    let expected = serde_json::to_value(&found).unwrap();
    let report = serde_json::to_value(log.report(found)).unwrap();
    assert_eq!(report["static"], expected);
    assert_eq!(report["mode"], "open");
    let event = &report["events"][0];
    assert_eq!(event["index"], 0);
    assert_eq!(event["kind"], "minted");
    assert_eq!(event["boundary"], "package");
    assert_eq!(event["enforcer"], "language-check");
}
