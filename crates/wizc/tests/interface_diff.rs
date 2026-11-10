use wizc::api::{
    Clause, Direction, InterfaceError, Moved, PublicCompatibility, RetireWithRequest, Session,
    Verdict, VersionRefusal, check_version_bump_with_request, diff_certificate_with_request,
    interface_diff_with_request,
};
use wizc::compiler_control::{CompilerLimits, CompilerProfile, CompilerRequest};

const BEFORE: &str =
    include_str!("fixtures/embedded/programs/queries/g053_authority_transition_before.wzi");
const GROWTH: &str =
    include_str!("fixtures/embedded/programs/queries/g053_authority_transition_growth.wzi");
const CEILING: &str =
    include_str!("fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi");

const PURE: &str = include_str!(
    "fixtures/embedded/programs/interface/an_inferred_fip_change_is_displayed_and_leaves_the_verdict_alone-01.wzi"
);
const ALLOCATES: &str = include_str!(
    "fixtures/embedded/programs/interface/an_inferred_fip_change_is_displayed_and_leaves_the_verdict_alone-02.wzi"
);
const ADDED: &str =
    include_str!("fixtures/embedded/programs/interface/each_verdict_has_a_fixture_pair-01.wzi");
const READS: &str = include_str!(
    "fixtures/embedded/programs/interface/the_certificate_is_adr_0034s_sentence-01.wzi"
);
const READS_FILE: &str = include_str!(
    "fixtures/embedded/programs/interface/the_certificate_is_adr_0034s_sentence-02.wzi"
);
const THROUGH_CALLS: &str =
    include_str!("fixtures/embedded/programs/interface/fip_follows_calls_and_recursion-01.wzi");
const CONFORMING: &str =
    include_str!("fixtures/embedded/programs/interface/conformances_are_interface_items-01.wzi");
const NOT_CONFORMING: &str =
    include_str!("fixtures/embedded/programs/interface/conformances_are_interface_items-02.wzi");

fn session(source: &str) -> Session {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    request.try_publish().unwrap();
    session
}

fn request() -> CompilerRequest {
    CompilerRequest::new(CompilerProfile::default())
}

fn diff(base: &str, patch: &str) -> wizc::api::InterfaceDiff {
    interface_diff_with_request(&request(), &session(base), &session(patch)).unwrap()
}

#[test]
fn each_verdict_has_a_fixture_pair() {
    let retyped = PURE.replace("-> Int", "-> Float").replace("n + 1", "1.0");
    for (base, patch, expected) in [
        (PURE, ADDED, Verdict::Additive),
        (BEFORE, GROWTH, Verdict::Compatible),
        (CEILING, BEFORE, Verdict::Compatible),
        (BEFORE, CEILING, Verdict::ClauseBreaking(Clause::Effect)),
        (PURE, retyped.as_str(), Verdict::Breaking),
        (ADDED, PURE, Verdict::Breaking),
    ] {
        let result = diff(base, patch);
        assert_eq!(
            result.verdict,
            expected,
            "{}",
            serde_json::to_string(&result).unwrap()
        );
    }
}

#[test]
fn an_effect_widening_names_the_clause_and_direction() {
    let result = diff(BEFORE, CEILING);
    let [change] = result.changes.as_slice() else {
        panic!("{}", serde_json::to_string(&result).unwrap());
    };
    assert_eq!(change.clause, Moved::Uses);
    assert_eq!(change.direction, Direction::Widened);
    assert_eq!(change.before.as_deref(), Some("uses io"));
    assert_eq!(change.after.as_deref(), Some("uses fs.read, io"));
    assert_eq!(
        change.verdict,
        Some(Verdict::ClauseBreaking(Clause::Effect))
    );
    let narrowing = diff(CEILING, BEFORE);
    assert_eq!(narrowing.changes[0].direction, Direction::Narrowed);
}

#[test]
fn a_covering_clause_is_not_a_widening() {
    let base = BEFORE.replace("uses io", "uses fs.read, io");
    let patch = BEFORE.replace("uses io", "uses fs, io");
    assert_eq!(diff(&base, &patch).changes[0].direction, Direction::Widened);
    assert_eq!(diff(&patch, &base).verdict, Verdict::Compatible);
}

#[test]
fn an_inferred_fip_change_is_displayed_and_leaves_the_verdict_alone() {
    let lost = diff(PURE, ALLOCATES);
    assert_eq!(lost.verdict, Verdict::Compatible);
    let [change] = lost.changes.as_slice() else {
        panic!("{}", serde_json::to_string(&lost).unwrap());
    };
    assert_eq!(change.clause, Moved::Fip);
    assert_eq!(change.direction, Direction::Lost);
    assert_eq!(change.verdict, None);
    let gained = diff(ALLOCATES, PURE);
    assert_eq!(gained.verdict, Verdict::Compatible);
    assert_eq!(gained.changes[0].direction, Direction::Gained);
    let interface = session(PURE)
        .public_interface_with_request(&request())
        .unwrap();
    assert_eq!(interface.items[0].fip, Some(true));
    let fip = |name: &str| {
        session(THROUGH_CALLS)
            .effects()
            .unwrap()
            .into_iter()
            .find(|row| row.function == name)
            .unwrap()
            .fip
    };
    assert!(fip("twice") && fip("clean") && fip("loops"));
    assert!(!fip("grow") && !fip("dirty"));
}

#[test]
fn the_certificate_is_adr_0034s_sentence() {
    let sentence = |base: &str, patch: &str| {
        diff_certificate_with_request(&request(), &session(base), &session(patch))
            .unwrap()
            .sentence
    };
    assert_eq!(
        sentence(BEFORE, GROWTH),
        "this diff cannot perform effects outside {io}, and no public signature changed"
    );
    assert_eq!(
        sentence(BEFORE, CEILING),
        "this diff cannot perform effects outside {}, and one public signature changed"
    );
    assert!(
        sentence(READS, READS_FILE)
            .starts_with("this diff cannot perform effects outside {fs.read}")
    );
}

#[test]
fn a_hole_leaves_the_certificate_without_a_bound() {
    let hole = BEFORE.replace("    1", "    ???");
    let certificate = diff_certificate_with_request(&request(), &session(BEFORE), &session(&hole));
    assert!(!certificate.unwrap().bounded);
}

#[test]
fn def_hash_survives_reformatting_and_follows_every_semantic_edit() {
    let hash_of = |source: &str| {
        let rows = session(source).def_hashes_with_request(&request()).unwrap();
        assert!(rows.iter().all(|row| row.def_hash.scheme == "fmt-1"));
        rows.into_iter()
            .find(|row| row.name == "bump")
            .unwrap()
            .def_hash
            .sha256
    };
    let base = hash_of(PURE);
    assert_eq!(base.len(), 64);
    assert_eq!(
        hash_of(
            &PURE
                .replace("(n: Int)", "( n : Int )")
                .replace("n + 1", "\n\n  n+1")
        ),
        base
    );
    for edited in [
        PURE.replace("n + 1", "n + 2"),
        PURE.replace("n + 1", "n - 1"),
        PURE.replace("n: Int", "m: Int").replace("n + 1", "m + 1"),
        PURE.replace("pub ", ""),
    ] {
        assert_ne!(hash_of(&edited), base, "{edited}");
    }
}

#[test]
fn a_mislabelled_bump_is_refused_and_a_sufficient_one_is_accepted() {
    let (base, patch) = (session(BEFORE), session(CEILING));
    let check = |previous: &str, proposed: &str| {
        check_version_bump_with_request(&request(), &base, &patch, previous, proposed)
    };
    let VersionRefusal::Mislabelled(bump) = check("1.2.3", "1.2.4").unwrap_err() else {
        panic!("not mislabelled");
    };
    assert_eq!(bump.verdict, Verdict::ClauseBreaking(Clause::Effect));
    assert_eq!(bump.required, "a new major version (2.0.0)");
    let message = check("1.2.3", "1.3.0").unwrap_err().to_string();
    assert_eq!(
        message,
        "error[mislabelled-version]: 1.3.0 over 1.2.3 widens a public clause\n  \
         pub fn answer: uses io -> uses fs.read, io     clause-breaking{effect}\n  \
         required: a new major version (2.0.0)\n  \
         certificate: this diff cannot perform effects outside {}, and one public signature changed"
    );
    assert!(check("1.2.3", "2.0.0").is_ok());
    assert!(check("1.2.3", "3.1.0").is_ok());

    let (base, patch) = (session(PURE), session(ADDED));
    let additive = |proposed: &str| {
        check_version_bump_with_request(&request(), &base, &patch, "1.2.3", proposed)
    };
    assert!(matches!(
        additive("1.2.4").unwrap_err(),
        VersionRefusal::Mislabelled(_)
    ));
    assert!(additive("1.3.0").is_ok());
    assert!(additive("2.0.0").is_ok());

    let (base, patch) = (session(BEFORE), session(GROWTH));
    let compatible = |proposed: &str| {
        check_version_bump_with_request(&request(), &base, &patch, "1.2.3", proposed)
    };
    assert!(compatible("1.2.4").is_ok());
}

#[test]
fn unreadable_and_stale_versions_are_structured_refusals() {
    let (base, patch) = (session(BEFORE), session(GROWTH));
    let refuse = |previous: &str, proposed: &str| {
        check_version_bump_with_request(&request(), &base, &patch, previous, proposed).unwrap_err()
    };
    assert!(matches!(
        refuse("1.2", "1.3.0"),
        VersionRefusal::Unreadable { version } if version == "1.2"
    ));
    assert!(matches!(
        refuse("1.2.3", "1.2.3-rc1"),
        VersionRefusal::Unreadable { .. }
    ));
    assert!(matches!(
        refuse("1.2.3", "1.2.3"),
        VersionRefusal::NotNewer { .. }
    ));
    assert!(matches!(
        refuse("1.2.3", "1.2.2"),
        VersionRefusal::NotNewer { .. }
    ));
}

#[test]
fn a_side_that_does_not_check_is_a_structured_error() {
    let broken = PURE.replace("n + 1", "n + \"x\"");
    let error =
        interface_diff_with_request(&request(), &session(PURE), &session(&broken)).unwrap_err();
    assert!(matches!(
        error,
        InterfaceError::Invalid { side: "patch", .. }
    ));
    let error =
        interface_diff_with_request(&request(), &session(&broken), &session(PURE)).unwrap_err();
    assert!(matches!(
        error,
        InterfaceError::Invalid { side: "base", .. }
    ));
    let error = session(&broken)
        .public_interface_with_request(&request())
        .unwrap_err();
    assert!(error.to_string().contains("error diagnostics"));
    assert!(matches!(
        check_version_bump_with_request(
            &request(),
            &session(&broken),
            &session(PURE),
            "1.0.0",
            "1.0.1"
        ),
        Err(VersionRefusal::Interface(InterfaceError::Invalid { .. }))
    ));
}

#[test]
fn cancellation_and_budget_stop_the_queries() {
    let (base, patch) = (session(BEFORE), session(CEILING));
    let cancelled = request();
    cancelled.cancel_handle().cancel();
    let error = interface_diff_with_request(&cancelled, &base, &patch).unwrap_err();
    assert!(matches!(&error, InterfaceError::Compiler(e) if e.code() == "compiler-cancelled"));
    let starved = CompilerRequest::new(
        CompilerLimits {
            work: 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = base.public_interface_with_request(&starved).unwrap_err();
    assert!(
        matches!(&error, InterfaceError::Compiler(e) if e.code() == "compiler-budget-exceeded")
    );
}

#[test]
fn query_values_retire_within_the_request() {
    let request = request();
    let base = session(BEFORE);
    let patch = session(CEILING);
    base.public_interface_with_request(&request)
        .unwrap()
        .retire_with_request(&request)
        .unwrap();
    base.def_hashes_with_request(&request)
        .unwrap()
        .retire_with_request(&request)
        .unwrap();
    interface_diff_with_request(&request, &base, &patch)
        .unwrap()
        .retire_with_request(&request)
        .unwrap();
    diff_certificate_with_request(&request, &base, &patch)
        .unwrap()
        .retire_with_request(&request)
        .unwrap();
    request.try_publish().unwrap();
}

#[test]
fn authority_transition_and_interface_diff_agree_on_the_same_edit() {
    for (before, after) in [
        (BEFORE, GROWTH),
        (GROWTH, BEFORE),
        (BEFORE, CEILING),
        (CEILING, BEFORE),
    ] {
        let mut current = session(before);
        let transition = current
            .authority_transition_with_request(
                &request(),
                "main.wzi",
                after,
                0,
                before.find("answer").unwrap() as u32,
                after.find("answer").unwrap() as u32,
            )
            .unwrap();
        assert_eq!(
            transition.public_compatibility,
            PublicCompatibility::Assessed(diff(before, after).verdict),
            "{before} => {after}"
        );
    }
}

#[test]
fn conformances_are_interface_items() {
    let removed = diff(CONFORMING, NOT_CONFORMING);
    assert_eq!(removed.verdict, Verdict::Breaking);
    assert!(
        removed
            .changes
            .iter()
            .any(|change| change.kind == "conform")
    );
    assert_eq!(diff(NOT_CONFORMING, CONFORMING).verdict, Verdict::Additive);
}
