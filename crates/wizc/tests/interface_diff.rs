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
const TWO_CACHES: &str = include_str!(
    "fixtures/embedded/programs/queries/equal_effect_text_from_distinct_retained_modules_stays_nominal-01.wzi"
);
const CACHE: &str = include_str!(
    "fixtures/embedded/programs/queries/equal_effect_text_from_distinct_retained_modules_stays_nominal-02.wzi"
);
const NAMESPACE_READ: &str = include_str!(
    "fixtures/embedded/programs/queries/sealed_namespace_members_are_compared_even_with_unchanged_display-01.wzi"
);
const NAMESPACE_WRITE: &str = include_str!(
    "fixtures/embedded/programs/queries/sealed_namespace_members_are_compared_even_with_unchanged_display-02.wzi"
);

fn session(source: &str) -> Session {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    request.try_publish().unwrap();
    session
}

fn program(sources: &[(&str, &str)]) -> Session {
    let modules = sources
        .iter()
        .map(|(name, source)| {
            wizc::project::analyze_source(name, &format!("{name}.wzi"), (*source).into()).unwrap()
        })
        .collect();
    Session::from_modules(modules, 0).unwrap()
}

fn request() -> CompilerRequest {
    CompilerRequest::new(CompilerProfile::default())
}

fn diff(base: &str, patch: &str) -> wizc::api::InterfaceDiff {
    interface_diff_with_request(&request(), &session(base), &session(patch)).unwrap()
}

fn diff_sessions(base: &Session, patch: &Session) -> wizc::api::InterfaceDiff {
    interface_diff_with_request(&request(), base, patch).unwrap()
}

fn moved(result: &wizc::api::InterfaceDiff) -> Vec<(Moved, Direction)> {
    result
        .changes
        .iter()
        .map(|change| (change.clause, change.direction))
        .collect()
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
    check_version_bump_with_request(&request, &base, &patch, "1.2.3", "1.2.4")
        .unwrap_err()
        .retire_with_request(&request)
        .unwrap();
    check_version_bump_with_request(&request, &base, &patch, "1.2.3", "2.0.0")
        .unwrap()
        .retire_with_request(&request)
        .unwrap();
    request.try_publish().unwrap();
}

#[test]
fn authority_transition_and_interface_diff_agree_on_the_same_edit() {
    let two_caches_after = TWO_CACHES.replace("uses first.cache", "uses second.cache");
    let split = |main: &str| {
        vec![
            ("main", main.to_string()),
            ("first", CACHE.to_string()),
            ("second", CACHE.to_string()),
        ]
    };
    let single = |source: &str| vec![("main", source.to_string())];
    let mut edits = Vec::new();
    for (before, after) in [
        (BEFORE, GROWTH),
        (GROWTH, BEFORE),
        (BEFORE, CEILING),
        (CEILING, BEFORE),
        (NAMESPACE_READ, NAMESPACE_WRITE),
    ] {
        edits.push((single(before), single(after)));
    }
    edits.push((split(TWO_CACHES), split(&two_caches_after)));
    let build = |modules: &[(&str, String)]| {
        program(
            &modules
                .iter()
                .map(|(name, text)| (*name, text.as_str()))
                .collect::<Vec<_>>(),
        )
    };
    for (before, after) in edits {
        let (before_main, after_main) = (&before[0].1, &after[0].1);
        let mut current = build(&before);
        let transition = current
            .authority_transition_with_request(
                &request(),
                "main.wzi",
                after_main,
                0,
                before_main.find("answer").unwrap() as u32,
                after_main.find("answer").unwrap() as u32,
            )
            .unwrap();
        assert_eq!(
            transition.public_compatibility,
            PublicCompatibility::Assessed(diff_sessions(&build(&before), &build(&after)).verdict),
            "{before_main} => {after_main}"
        );
    }
}

#[test]
fn a_visibility_move_is_unassessed_by_the_transition_and_decided_by_the_diff() {
    let private = GROWTH.replace("pub fn", "fn");
    for (before, after, verdict) in [
        (GROWTH, private.as_str(), Verdict::Breaking),
        (private.as_str(), GROWTH, Verdict::Additive),
    ] {
        let transition = session(before)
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
            PublicCompatibility::Unassessed
        );
        assert_eq!(diff(before, after).verdict, verdict);
    }
}

#[test]
fn an_effect_of_another_module_with_the_same_text_is_a_widening() {
    let patch = TWO_CACHES.replace("uses first.cache", "uses second.cache");
    let base = program(&[("main", TWO_CACHES), ("first", CACHE), ("second", CACHE)]);
    let after = program(&[("main", &patch), ("first", CACHE), ("second", CACHE)]);
    let result = diff_sessions(&base, &after);
    assert_eq!(result.verdict, Verdict::ClauseBreaking(Clause::Effect));
    assert_eq!(moved(&result), [(Moved::Uses, Direction::Widened)]);
}

#[test]
fn a_new_namespace_member_widens_the_ceiling_that_names_the_namespace() {
    let result = diff(NAMESPACE_READ, NAMESPACE_WRITE);
    assert_eq!(result.verdict, Verdict::ClauseBreaking(Clause::Effect));
    assert!(moved(&result).contains(&(Moved::Uses, Direction::Widened)));
    let removed = diff(NAMESPACE_WRITE, NAMESPACE_READ);
    assert_eq!(removed.verdict, Verdict::Breaking);
    assert!(
        removed
            .changes
            .iter()
            .any(|change| change.kind == "effect" && change.direction == Direction::Removed)
    );
}

#[test]
fn generic_bounds_are_public_clauses() {
    for (base, patch, verdict, direction) in [
        (
            include_str!(
                "fixtures/embedded/programs/interface/generic_bounds_are_public_clauses-01.wzi"
            ),
            include_str!(
                "fixtures/embedded/programs/interface/generic_bounds_are_public_clauses-02.wzi"
            ),
            Verdict::Breaking,
            Direction::Added,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/interface/generic_bounds_are_public_clauses-02.wzi"
            ),
            include_str!(
                "fixtures/embedded/programs/interface/generic_bounds_are_public_clauses-01.wzi"
            ),
            Verdict::Compatible,
            Direction::Removed,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/interface/generic_bounds_are_public_clauses-03.wzi"
            ),
            include_str!(
                "fixtures/embedded/programs/interface/generic_bounds_are_public_clauses-04.wzi"
            ),
            Verdict::Breaking,
            Direction::Added,
        ),
        (
            include_str!(
                "fixtures/embedded/programs/interface/generic_bounds_are_public_clauses-05.wzi"
            ),
            include_str!(
                "fixtures/embedded/programs/interface/generic_bounds_are_public_clauses-06.wzi"
            ),
            Verdict::Breaking,
            Direction::Added,
        ),
    ] {
        let result = diff(base, patch);
        assert_eq!(result.verdict, verdict, "{base} => {patch}");
        assert_eq!(
            moved(&result),
            [(Moved::Bounds, direction)],
            "{base} => {patch}"
        );
    }
}

#[test]
fn a_default_is_part_of_the_call_interface() {
    let with = include_str!(
        "fixtures/embedded/programs/interface/a_default_is_part_of_the_call_interface-01.wzi"
    );
    let without = include_str!(
        "fixtures/embedded/programs/interface/a_default_is_part_of_the_call_interface-02.wzi"
    );
    let other = include_str!(
        "fixtures/embedded/programs/interface/a_default_is_part_of_the_call_interface-03.wzi"
    );
    for (base, patch, verdict, direction) in [
        (with, without, Verdict::Breaking, Direction::Removed),
        (with, other, Verdict::Breaking, Direction::Changed),
        (without, with, Verdict::Compatible, Direction::Added),
    ] {
        let result = diff(base, patch);
        assert_eq!(result.verdict, verdict, "{base} => {patch}");
        assert_eq!(
            moved(&result),
            [(Moved::Default, direction)],
            "{base} => {patch}"
        );
    }
    let spaced = with.replace("by: Int = 2", "by: Int=2");
    assert!(diff(with, &spaced).changes.is_empty());
}

#[test]
fn an_opaque_type_keeps_its_arity_and_bounds_public() {
    let base = include_str!(
        "fixtures/embedded/programs/interface/an_opaque_type_keeps_its_arity_and_bounds_public-01.wzi"
    );
    let arity = diff(
        base,
        include_str!(
            "fixtures/embedded/programs/interface/an_opaque_type_keeps_its_arity_and_bounds_public-02.wzi"
        ),
    );
    assert_eq!(arity.verdict, Verdict::Breaking);
    let bounded = diff(
        base,
        include_str!(
            "fixtures/embedded/programs/interface/an_opaque_type_keeps_its_arity_and_bounds_public-03.wzi"
        ),
    );
    assert_eq!(bounded.verdict, Verdict::Breaking);
    assert_eq!(moved(&bounded), [(Moved::Bounds, Direction::Added)]);
    let sealed = diff(
        base,
        include_str!(
            "fixtures/embedded/programs/interface/an_opaque_type_keeps_its_arity_and_bounds_public-04.wzi"
        ),
    );
    assert!(sealed.changes.is_empty());
    assert_eq!(sealed.verdict, Verdict::Compatible);
}

#[test]
fn nominal_names_carry_their_module() {
    let main = include_str!(
        "fixtures/embedded/programs/interface/nominal_names_carry_their_module-01.wzi"
    );
    let point = include_str!(
        "fixtures/embedded/programs/interface/nominal_names_carry_their_module-02.wzi"
    );
    let rebound = main.replace("a.Point", "b.Point");
    let base = program(&[("main", main), ("a", point), ("b", point)]);
    let patch = program(&[("main", &rebound), ("a", point), ("b", point)]);
    let result = diff_sessions(&base, &patch);
    assert_eq!(result.verdict, Verdict::Breaking);
    let [change] = result.changes.as_slice() else {
        panic!("{}", serde_json::to_string(&result).unwrap());
    };
    assert_ne!(change.before, change.after);
}

#[test]
fn derived_conformances_are_public_facts() {
    let with = include_str!(
        "fixtures/embedded/programs/interface/derived_conformances_are_public_facts-01.wzi"
    );
    let without = include_str!(
        "fixtures/embedded/programs/interface/derived_conformances_are_public_facts-02.wzi"
    );
    let removed = diff(with, without);
    assert_eq!(removed.verdict, Verdict::Breaking);
    assert!(
        removed
            .changes
            .iter()
            .any(|change| change.kind == "conform")
    );
    assert_eq!(diff(without, with).verdict, Verdict::Additive);
    let items = session(with)
        .public_interface_with_request(&request())
        .unwrap()
        .items;
    assert!(
        items
            .iter()
            .any(|item| item.kind == "conform" && item.name.contains("Json"))
    );
}

#[test]
fn private_conformances_are_not_public() {
    let with = include_str!(
        "fixtures/embedded/programs/interface/private_conformances_are_not_public-01.wzi"
    );
    let without = include_str!(
        "fixtures/embedded/programs/interface/private_conformances_are_not_public-02.wzi"
    );
    let result = diff(with, without);
    assert!(
        result.changes.is_empty(),
        "{}",
        serde_json::to_string(&result).unwrap()
    );
    assert_eq!(result.verdict, Verdict::Compatible);
    let items = session(with)
        .public_interface_with_request(&request())
        .unwrap()
        .items;
    assert!(items.iter().all(|item| item.kind != "conform"));
    let hashes = session(with).def_hashes_with_request(&request()).unwrap();
    assert!(hashes.iter().any(|row| row.kind == "conform"));
}

#[test]
fn a_rebound_import_widens_the_certificate() {
    let main = include_str!(
        "fixtures/embedded/programs/interface/a_rebound_import_widens_the_certificate-01.wzi"
    );
    let run = include_str!(
        "fixtures/embedded/programs/interface/a_rebound_import_widens_the_certificate-02.wzi"
    );
    let rebound = main.replace("import alpha as store", "import beta as store");
    let base = program(&[("main", main), ("alpha", run), ("beta", run)]);
    let patch = program(&[("main", &rebound), ("alpha", run), ("beta", run)]);
    let certificate = diff_certificate_with_request(&request(), &base, &patch).unwrap();
    assert!(certificate.bounded);
    assert_eq!(certificate.effects, ["io"]);
}

#[test]
fn a_forwarding_change_has_no_bound() {
    let certificate = diff_certificate_with_request(
        &request(),
        &session(include_str!(
            "fixtures/embedded/programs/interface/a_forwarding_change_has_no_bound-01.wzi"
        )),
        &session(include_str!(
            "fixtures/embedded/programs/interface/a_forwarding_change_has_no_bound-02.wzi"
        )),
    )
    .unwrap();
    assert!(!certificate.bounded);
    assert!(
        certificate.sentence.contains("forwards"),
        "{}",
        certificate.sentence
    );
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
