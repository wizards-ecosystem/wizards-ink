//! Authority: computed from effects, never promised.

use wizc::api::Session;
use wizc::authority::{Allowance, manifest};
use wizc::check::effects::EffectSet;
use wizc::project;

fn session(source: &str) -> Session {
    let session = any_session(source);
    let found = session.diagnostics().unwrap();
    assert!(found.is_empty(), "{found:?}");
    session
}

/// A session on a program that is *not* expected to check.
fn any_session(source: &str) -> Session {
    let modules = vec![project::analyze_source("main", "main.wzi", source.to_string()).unwrap()];
    Session::from_modules(modules, 0).unwrap()
}

const PROGRAM: &str = include_str!("fixtures/embedded/programs/authority/any_session-01.wzi");

fn ground(session: &Session, name: &str) -> EffectSet {
    let index = session
        .checked
        .world()
        .fns
        .iter()
        .position(|f| f.name == name)
        .expect("a function");
    session.checked.effects().fns[index].ground.clone()
}

#[test]
fn a_manifest_is_derived_from_what_the_compiler_proved() {
    let session = session(PROGRAM);
    let found = manifest(&session).unwrap();
    let program: Vec<&str> = found.program.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(program, vec!["io"], "running it only prints");
    let package: Vec<&str> = found.package.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(package, vec!["fs.read", "io"], "its API can do more");
    assert!(!found.full_authority);
}

#[test]
fn a_manifest_says_where_an_effect_comes_from() {
    let found = manifest(&session(PROGRAM)).unwrap();
    let fs_read = found
        .package
        .iter()
        .find(|r| r.effect == "fs.read")
        .expect("fs.read");
    assert_eq!(fs_read.reached_by, vec!["main.load".to_string()]);
}

#[test]
fn a_forwarding_parameter_is_not_a_requirement() {
    // `twice` has whatever its caller passes and absorbs nothing, so a
    // middleware never inflates the manifest of the package that ships it.
    let found = manifest(&session(PROGRAM)).unwrap();
    for requirement in found.package.iter().chain(&found.program) {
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
        allowance.missing(world, &ground(&session, "main")),
        vec!["io".to_string()]
    );
}

#[test]
fn an_effect_nobody_declared_cannot_be_granted() {
    let session = session(PROGRAM);
    let world = session.checked.world();
    assert!(Allowance::parse(world, &["nonsense".to_string()], false).is_err());
    // A scoped grant is refused rather than silently widened.
    assert!(matches!(
        Allowance::parse(world, &["fs.read:./data".to_string()], false),
        Err(wizc::authority::AllowanceError::Scoped(_))
    ));
}

#[test]
fn a_wrong_clause_does_not_stop_the_manifest() {
    // A manifest reads the *inferred* effects, and a wrong `uses` clause is the
    // declaration disagreeing with that inference: the inference is complete
    // either way. Refusing to answer was the wall a marked calculus rules out
    // ([ADR-0029]).
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/a_wrong_clause_does_not_stop_the_manifest-01.wzi"
    ));
    assert!(session.checked.has_errors(), "the clause really is wrong");
    let manifest = wizc::authority::manifest(&session).unwrap();
    assert!(manifest.unsound.is_none(), "{:?}", manifest.unsound);
    let effects: Vec<&str> = manifest.program.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(effects, vec!["io"]);
}

#[test]
fn an_unresolved_call_says_the_manifest_may_understate() {
    // An unknown name is different in kind: its effects are unknown, so
    // anything downstream of it is missing from the answer. The manifest still
    // comes out, and it says why it cannot be trusted.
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

/// A hole is a warning, so no error blocks the manifest, yet every summary
/// downstream of it is unknown. The manifest must say it may understate rather
/// than present the lower bound as the whole answer.
#[test]
fn a_hole_says_the_manifest_may_understate() {
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/a_hole_says_the_manifest_may_understate-01.wzi"
    ));
    assert!(!session.checked.has_errors(), "a hole is not an error");
    let manifest = wizc::authority::manifest(&session).unwrap();
    let why = manifest.unsound.expect("a reason");
    assert!(why.contains("incomplete"), "{why}");
    let effects: Vec<&str> = manifest.program.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(effects, vec!["io"], "what was found is still reported");
}

/// A `pub fn` is part of the package manifest whether or not `main` reaches
/// it, so a hole in one leaves the package answer a lower bound.
#[test]
fn an_unknown_public_summary_makes_the_package_incomplete() {
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/an_unknown_public_summary_makes_the_package_incomplete-01.wzi"
    ));
    let manifest = wizc::authority::manifest(&session).unwrap();
    let why = manifest.unsound.expect("a reason");
    assert!(why.contains("incomplete"), "{why}");
    let program: Vec<&str> = manifest.program.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(
        program,
        vec!["io"],
        "what `main` was proved to do still stands"
    );
    assert!(
        manifest.package.is_empty(),
        "nothing proved, nothing listed"
    );
}

/// A test block has no clause, but `wzi test` still runs it, so a hole in one
/// leaves the test manifest a lower bound.
#[test]
fn an_unknown_test_summary_makes_the_test_manifest_incomplete() {
    let session = any_session(include_str!(
        "fixtures/embedded/programs/authority/an_unknown_test_summary_makes_the_test_manifest_incomplete-01.wzi"
    ));
    let manifest = wizc::authority::manifest(&session).unwrap();
    let why = manifest.unsound.expect("a reason");
    assert!(why.contains("incomplete"), "{why}");
    let program: Vec<&str> = manifest.program.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(program, vec!["io"]);
}

/// A hole nobody can reach from `main`, a `pub fn`, or a test changes no
/// summary the manifest reads, so the manifest stays sound.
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
    let program: Vec<&str> = manifest.program.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(program, vec!["io"]);
}
