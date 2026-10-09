use super::*;
use crate::compiler_control::{CompilerLimits, CompilerUsage};
use crate::db::phase::with_test_meter;

const VALID: &str = include_str!("../../../../../examples/v0.2/resources.wzi");
const RECOVERED: &str = include_str!(
    "../../../tests/fixtures/embedded/syntax-errors/type-syntax/opaque_is_a_keyword_not_a_name-01.wzi"
);

#[test]
fn source_and_recovered_trees_retain_exact_tokens_and_significant_spans() {
    for source in ["", "  \n", "\"界 {1 + @}\"", VALID, RECOVERED] {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            Ok(super::lexed(source, &lexed, meter)? && tree(source, &lexed, &parsed.tree, meter)?)
        });
        assert!(result.unwrap());
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
    }
}

#[test]
fn wrong_ranges_indices_cycles_and_duplicate_tokens_are_refused() {
    let source = "1 + 2";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    for corrupt in 0..6 {
        let mut lexed = (*lexed).clone();
        let mut syntax = parsed.tree.clone();
        match corrupt {
            0 => lexed.tokens[0].span.end = source.len() as u32 + 1,
            1 => syntax.root = NodeId(u32::MAX),
            2 => syntax.nodes[syntax.root.0 as usize]
                .children
                .push(Child::Node(syntax.root)),
            3 => syntax.nodes[syntax.root.0 as usize]
                .children
                .push(Child::Token(0)),
            4 => syntax.nodes[syntax.root.0 as usize]
                .children
                .push(Child::Node(NodeId(u32::MAX))),
            _ => syntax.nodes[syntax.root.0 as usize].span = Span::new(0, 0),
        }
        let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, _| {
            tree(source, &lexed, &syntax, meter)
        });
        assert!(!result.unwrap(), "corruption {corrupt}");
    }
}

#[test]
fn invariant_inspection_has_exact_and_one_under_work_and_storage_boundaries() {
    let source = "1 + 2";
    let lexed = crate::syntax::lex(source).unwrap();
    let parsed = crate::syntax::parse(source).unwrap();
    let run = |limits| {
        with_test_meter(limits, source, |meter, _| {
            tree(source, &lexed, &parsed.tree, meter)
        })
    };
    let (baseline, usage) = run(CompilerLimits::V1);
    assert!(baseline.unwrap());
    assert!(usage.work > 0 && usage.storage > 0);
    for (work, storage, succeeds) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let (result, actual) = run(CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        });
        if succeeds {
            assert!(result.unwrap());
            assert_eq!(actual, usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    assert_eq!(
        run(CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        })
        .1,
        CompilerUsage::default()
    );
}

#[test]
fn cancellation_and_invariant_panic_do_not_publish_a_result() {
    let lexed = crate::syntax::lex("1").unwrap();
    let parsed = crate::syntax::parse("1").unwrap();
    let (result, _) = with_test_meter(CompilerLimits::V1, "1", |meter, control| {
        control.cancel_handle().cancel();
        tree("1", &lexed, &parsed.tree, meter)
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    let mut corrupted = parsed.tree.clone();
    corrupted.root = NodeId(u32::MAX);
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        with_test_meter(CompilerLimits::V1, "1", |meter, _| {
            assert!(tree("1", &lexed, &corrupted, meter)?);
            Ok(())
        })
    }));
    assert!(panic.is_err());
    assert_eq!(crate::syntax::parse("1").unwrap().tree, parsed.tree);
}
