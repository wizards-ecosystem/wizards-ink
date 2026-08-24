//! Authority: computed from effects, never promised.

use wizc::api::Session;
use wizc::authority::{Allowance, manifest};
use wizc::check::effects::EffectSet;
use wizc::project;

fn session(source: &str) -> Session {
    let modules = vec![project::analyze_source(
        "main",
        "main.wzi",
        source.to_string(),
    )];
    let session = Session::from_modules(modules, 0);
    let found = session.diagnostics();
    assert!(found.is_empty(), "{found:?}");
    session
}

const PROGRAM: &str = "\
import std.fs
import std.io

/// Reads a file, which is the only reason this package needs fs.read.
pub fn load(path: String) -> String uses fs.read {
    fs.read_text(path).unwrap_or(\"\")
}

pub fn shout(text: String) uses io {
    print(text)
}

/// A middleware: it forwards whatever its caller passes and absorbs nothing,
/// so it contributes nothing to the manifest.
pub fn twice(step: fn() -> Int) -> Int {
    step() + step()
}

fn main() uses io {
    shout(\"hi\")
}
";

fn ground(session: &Session, name: &str) -> EffectSet {
    let index = session
        .checked
        .world
        .fns
        .iter()
        .position(|f| f.name == name)
        .expect("a function");
    session.checked.effects.fns[index].ground.clone()
}

#[test]
fn a_manifest_is_derived_from_what_the_compiler_proved() {
    let session = session(PROGRAM);
    let found = manifest(&session);
    let program: Vec<&str> = found.program.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(program, vec!["io"], "running it only prints");
    let package: Vec<&str> = found.package.iter().map(|r| r.effect.as_str()).collect();
    assert_eq!(package, vec!["fs.read", "io"], "its API can do more");
    assert!(!found.full_authority);
}

#[test]
fn a_manifest_says_where_an_effect_comes_from() {
    let found = manifest(&session(PROGRAM));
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
    let found = manifest(&session(PROGRAM));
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
    let world = &session.checked.world;
    let allowance = Allowance::parse(world, &["fs".to_string()], false).expect("a grant");
    assert!(allowance.permits(world, "fs.read"));
    assert!(allowance.permits(world, "fs.write"));
    assert!(!allowance.permits(world, "io"));
}

#[test]
fn no_flags_grants_everything_the_program_declares() {
    let session = session(PROGRAM);
    let world = &session.checked.world;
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
    let world = &session.checked.world;
    let allowance = Allowance::parse(world, &[], true).expect("a denial");
    assert_eq!(
        allowance.missing(world, &ground(&session, "main")),
        vec!["io".to_string()]
    );
}

#[test]
fn an_effect_nobody_declared_cannot_be_granted() {
    let session = session(PROGRAM);
    let world = &session.checked.world;
    assert!(Allowance::parse(world, &["nonsense".to_string()], false).is_err());
    // A scoped grant is refused rather than silently widened.
    assert!(Allowance::parse(world, &["fs.read:./data".to_string()], false).is_err());
}
