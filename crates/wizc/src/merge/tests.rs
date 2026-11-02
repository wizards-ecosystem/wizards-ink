use super::*;

const BASE: &str = "fn work() {\n    let x = 1\n}\n";

fn merged(base: &str, ours: &str, theirs: &str) -> String {
    match merge(base, ours, theirs).unwrap() {
        Outcome::Merged(text) => text,
        Outcome::Conflict(reason) => panic!("expected a merge, got a conflict: {reason}"),
    }
}

fn conflicted(base: &str, ours: &str, theirs: &str) -> &'static str {
    match merge(base, ours, theirs).unwrap() {
        Outcome::Merged(text) => panic!("expected a conflict, got:\n{text}"),
        Outcome::Conflict(reason) => reason,
    }
}

#[test]
fn one_side_gained_an_effect() {
    let ours = "fn work() uses io {\n    let x = 1\n}\n";
    assert_eq!(merged(BASE, ours, BASE), ours);
    assert_eq!(merged(BASE, BASE, ours), ours);
}

#[test]
fn both_sides_gained_a_different_one() {
    let ours = "fn work() uses io {\n    let x = 1\n}\n";
    let theirs = "fn work() uses fs.read {\n    let x = 1\n}\n";
    assert_eq!(
        merged(BASE, ours, theirs),
        "fn work() uses fs.read, io {\n    let x = 1\n}\n"
    );
}

#[test]
fn a_removal_is_not_resurrected_by_the_unchanged_side() {
    let base = "fn work() uses io {\n    let x = 1\n}\n";
    assert_eq!(merged(base, BASE, base), BASE);
    assert_eq!(merged(base, base, BASE), BASE);
}

#[test]
fn independent_removals_are_combined() {
    let base = "fn work() uses fs.read, io {\n    let x = 1\n}\n";
    let ours = "fn work() uses io {\n    let x = 1\n}\n";
    let theirs = "fn work() uses fs.read {\n    let x = 1\n}\n";
    assert_eq!(merged(base, ours, theirs), BASE);
}

#[test]
fn divergent_public_headroom_is_a_conflict() {
    let base = "pub fn work() {\n    let x = 1\n}\n";
    let ours = "pub fn work() uses io {\n    let x = 1\n}\n";
    let theirs = "pub fn work() uses fs.read {\n    let x = 1\n}\n";
    assert_eq!(
        conflicted(base, ours, theirs),
        "both sides added different public effect headroom"
    );
}

#[test]
fn public_headroom_one_side_already_approved_can_merge() {
    let base = "pub fn work() {\n    let x = 1\n}\n";
    let ours = "pub fn work() uses io {\n    let x = 1\n}\n";
    let theirs = "pub fn work() uses fs.read, io {\n    let x = 1\n}\n";
    assert_eq!(merged(base, ours, theirs), theirs);
}

#[test]
fn a_clause_that_only_reordered_merges_to_the_same_thing() {
    let ours = "fn work() uses fs.read, io {\n    let x = 1\n}\n";
    let theirs = "fn work() uses io, fs.read {\n    let x = 1\n}\n";
    assert_eq!(merged(BASE, ours, theirs), ours);
}

#[test]
fn every_function_is_merged_independently() {
    let base = "fn a() {\n    let x = 1\n}\n\nfn b() {\n    let y = 2\n}\n";
    let ours = "fn a() uses io {\n    let x = 1\n}\n\nfn b() {\n    let y = 2\n}\n";
    let theirs = "fn a() {\n    let x = 1\n}\n\nfn b() uses fs.read {\n    let y = 2\n}\n";
    assert_eq!(
        merged(base, ours, theirs),
        "fn a() uses io {\n    let x = 1\n}\n\nfn b() uses fs.read {\n    let y = 2\n}\n"
    );
}

#[test]
fn real_code_is_left_to_git() {
    let ours = "fn work() uses io {\n    let x = 2\n}\n";
    let theirs = "fn work() {\n    let x = 3\n}\n";
    assert_eq!(
        conflicted(BASE, ours, theirs),
        "the two sides changed more than effect clauses"
    );
}

#[test]
fn a_new_function_is_left_to_git() {
    let ours = "fn work() {\n    let x = 1\n}\n\nfn extra() {\n}\n";
    assert_eq!(
        conflicted(BASE, ours, BASE),
        "the two sides changed more than effect clauses"
    );
}

#[test]
fn identical_sides_need_no_thought() {
    assert_eq!(merged(BASE, BASE, BASE), BASE);
}

#[test]
fn a_return_type_or_generics_do_not_confuse_the_clause() {
    let base = "fn work<T: Show>(x: T) -> Int {\n    1\n}\n";
    let ours = "fn work<T: Show>(x: T) -> Int uses io {\n    1\n}\n";
    assert_eq!(merged(base, ours, base), ours);
}

#[test]
fn a_comment_before_the_clause_stays_and_the_clause_merges() {
    for before in [
        "fn f() -> Int // note\n    ",
        "fn f() -> Int\n    // note\n    ",
    ] {
        let side = |row: &str| format!("{before}uses {row}\n{{\n    1\n}}\n");
        assert_eq!(
            merged(&side("io"), &side("a, io"), &side("b, io")),
            side("a, b, io")
        );
        let header = before.trim_end();
        let bare = format!("{header}\n{{\n    1\n}}\n");
        let removed = merged(&side("a, b"), &side("a"), &side("b"));
        assert_eq!(removed, bare);
        assert!(
            crate::syntax::parse(&removed)
                .unwrap()
                .diagnostics
                .is_empty()
        );
    }
}

#[test]
fn a_comment_inside_the_clause_is_left_to_git() {
    let side = |row: &str| format!("fn f() uses {row}, // note\n    z\n{{\n    1\n}}\n");
    conflicted(&side("io"), &side("a, io"), &side("b, io"));
}

#[test]
fn a_comment_before_the_clause_may_end_on_any_letter() {
    let side = include_str!(
        "../../tests/fixtures/embedded/layout-inputs/merge/a_comment_before_the_clause_may_end_on_any_letter-01.wzi"
    );
    assert_eq!(
        merged(
            side,
            &side.replace("io", "a, io"),
            &side.replace("io", "b, io")
        ),
        side.replace("io", "a, b, io")
    );
}

#[test]
fn a_merge_that_empties_a_clause_keeps_code_out_of_the_comment() {
    for base in [
        include_str!(
            "../../tests/fixtures/embedded/layout-inputs/merge/a_merge_that_empties_a_clause_keeps_code_out_of_the_comment-01.wzi"
        ),
        include_str!(
            "../../tests/fixtures/embedded/layout-inputs/merge/a_merge_that_empties_a_clause_keeps_code_out_of_the_comment-02.wzi"
        ),
    ] {
        let removed = merged(base, &base.replace("a, b", "a"), &base.replace("a, b", "b"));
        assert_eq!(removed, base.replace("uses a, b ", ""));
        assert!(
            crate::syntax::parse(&removed)
                .unwrap()
                .diagnostics
                .is_empty()
        );
        assert_eq!(
            merged(
                &base.replace("a, b", "c"),
                &base.replace("a, b", "a, c"),
                &base.replace("a, b", "b, c"),
            ),
            base.replace("a, b", "a, b, c")
        );
    }
}

#[test]
fn a_merged_result_that_loses_its_clauses_goes_to_git() {
    let side = include_str!(
        "../../tests/fixtures/embedded/layout-inputs/merge/a_merged_result_that_loses_its_clauses_goes_to_git-01.wzi"
    );
    let expected = [BTreeSet::from(["a".to_string()])];
    let swallowed = side.replace("\n    uses a", " uses a");
    let db = RootDatabase::default();
    let holds = |text: &str| {
        publish_default(|request| holds_clauses(request, &db, text, 0, &expected)).unwrap()
    };
    assert!(holds(side));
    assert!(!holds(&swallowed));
}

#[test]
fn a_brace_in_a_parameter_default_is_not_the_body() {
    let base = include_str!(
        "../../tests/fixtures/embedded/layout-inputs/merge/a_brace_in_a_parameter_default_is_not_the_body-01.wzi"
    );
    assert_eq!(
        merged(
            base,
            &base.replace(" uses a, b", ""),
            &base.replace("a, b", "a, b, c")
        ),
        base.replace("a, b", "c")
    );
}

#[test]
fn a_comment_before_the_brace_lines_up_with_the_clause_rule() {
    for (base, run) in [
        (
            include_str!(
                "../../tests/fixtures/embedded/layout-inputs/merge/a_comment_before_the_brace_lines_up_with_the_clause_rule-01.wzi"
            ),
            " uses a, b",
        ),
        (
            include_str!(
                "../../tests/fixtures/embedded/layout-inputs/merge/a_comment_before_the_brace_lines_up_with_the_clause_rule-02.wzi"
            ),
            "\n    uses a, b",
        ),
        (
            include_str!(
                "../../tests/fixtures/embedded/layout-inputs/merge/a_comment_before_the_brace_lines_up_with_the_clause_rule-03.wzi"
            ),
            " uses a, b",
        ),
    ] {
        let bare = base.replace(run, "");
        let added = base.replace("a, b", "a, b, c");
        let only_added = base.replace("a, b", "c");
        assert_eq!(merged(base, &bare, &added), only_added);
        assert_eq!(merged(base, &added, &bare), only_added);
        assert_eq!(merged(base, &base.replace("a, b", "a"), &bare), bare);
        assert_eq!(merged(&bare, &bare, base), base);
        assert_eq!(merged(&bare, base, &bare), base);
        assert_eq!(
            merged(
                &bare,
                &base.replace("a, b", "a"),
                &base.replace("a, b", "b")
            ),
            base
        );
    }
}
