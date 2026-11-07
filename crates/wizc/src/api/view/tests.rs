use super::*;

use std::sync::Arc;

use crate::api::{Session, diagnostics_of_with_request};
use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};
use crate::diagnostics::{Applicability, Label, Severity, TextEdit};
use crate::span::Span;

fn program() -> (Vec<ModuleData>, Checked) {
    let mut modules = vec![
        project::analyze_source(
            "z",
            "z.wzi",
            "// \u{e9}\u{1f600}\r\nfn main() {}\r\n".to_string(),
        )
        .unwrap(),
        project::analyze_source("a", "a.wzi", "fn other() {}\n".to_string()).unwrap(),
    ];
    let mut checked = project::check_modules(&modules, 0).unwrap();
    let diagnostic = Diagnostic {
        severity: Severity::Warning,
        labels: vec![Label {
            span: Span::new(5, 9),
            message: "emoji".to_string(),
        }],
        ..Diagnostic::error("z-lex", Span::new(3, 9), "Unicode")
    }
    .with_fixit(
        "replace",
        vec![TextEdit {
            span: Span::new(3, 9),
            replacement: "\u{3bb}".to_string(),
        }],
        Applicability::MaybeIncorrect,
    );
    Arc::make_mut(&mut modules[0].lexed).diagnostics = vec![
        Diagnostic::error("retracted", Span::new(5, 9), "hidden"),
        diagnostic,
    ];
    Arc::make_mut(&mut modules[0].lexed).holes = vec![Some(5), None];
    Arc::make_mut(&mut modules[0].parsed).unparsed_holes = vec![5];
    for (index, code) in [(0, "suppressed-lower"), (1, "a-lower")] {
        modules[index].lowered = Arc::new(crate::lower::Lowered {
            module: modules[index].ast().clone(),
            diagnostics: vec![Diagnostic::error(code, Span::new(0, 2), "lower")],
        });
    }
    checked.module_tables[0].diagnostics = vec![Diagnostic::error(
        "z-semantic",
        Span::new(3, 9),
        "same span",
    )];
    checked.module_tables[1].diagnostics = vec![Diagnostic::error(
        "a-semantic",
        Span::new(2, 2),
        "empty span",
    )];
    (modules, checked)
}

#[test]
fn controlled_program_diagnostics_preserve_module_order_scalar_positions_and_payloads() {
    let (modules, checked) = program();
    assert_eq!(checked.module_tables.len(), modules.len() + 1);
    let view = ProgramView::new(&modules, &checked);
    let expected = serde_json::to_value(view.diagnostics().unwrap()).unwrap();
    let request = CompilerRequest::new(
        CompilerLimits {
            diagnostics: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let found = view.diagnostics_with_request(&request).unwrap();
    assert_eq!(serde_json::to_value(&found).unwrap(), expected);
    assert_eq!(
        found
            .iter()
            .map(|entry| (entry.file.as_str(), entry.diagnostic.code))
            .collect::<Vec<_>>(),
        [
            ("z.wzi", "z-lex"),
            ("z.wzi", "z-semantic"),
            ("a.wzi", "a-lower"),
            ("a.wzi", "a-semantic")
        ]
    );
    assert_eq!(found[0].start, At { line: 0, column: 3 });
    assert_eq!(found[0].end, At { line: 0, column: 5 });
    assert_eq!(found[3].start, At { line: 0, column: 2 });
    assert_eq!(found[3].end, found[3].start);
    assert_eq!(found[0].diagnostic, modules[0].lexed.diagnostics[1]);
    let before = request.control().usage();
    assert_eq!(
        serde_json::to_value(diagnostics_of_with_request(&request, &modules, &checked).unwrap())
            .unwrap(),
        expected
    );
    assert!(request.control().usage().work > before.work);
    assert!(request.control().usage().storage > before.storage);
    assert_eq!(request.control().usage().diagnostics, 0);
    assert_eq!(
        diagnostics_of_with_request(&request, &modules[..1], &checked).unwrap(),
        ProgramView::new(&modules[..1], &checked)
            .diagnostics()
            .unwrap()
    );
    request.try_publish().unwrap();
    assert!(matches!(
        view.diagnostics_with_request(&request),
        Err(CompilerError::Invalidated)
    ));
}

#[test]
fn indexed_diagnostics_preserve_payloads_and_omit_exact_index_rebuild_cost() {
    let (modules, checked) = program();
    let checked = Arc::new(checked);
    let preparation = CompilerRequest::new(CompilerProfile::default());
    let indices = super::super::positions::ProgramIndices::new(
        preparation.control(),
        &modules,
        &[],
        &checked,
    )
    .unwrap();
    let indexed = ProgramView::indexed(&modules, &checked, &indices);
    let measured = CompilerRequest::new(CompilerProfile::default());
    let expected = indexed.diagnostics_with_request(&measured).unwrap();
    let usage = measured.control().usage();
    let standalone = CompilerRequest::new(CompilerProfile::default());
    indexed.validate_snapshot(&standalone).unwrap();
    let found = ProgramView::new(&modules, &checked)
        .diagnostics_with_request(&standalone)
        .unwrap();
    assert_eq!(
        serde_json::to_value(&found).unwrap(),
        serde_json::to_value(&expected).unwrap()
    );
    let rebuilding = CompilerRequest::new(CompilerProfile::default());
    for module in &modules {
        SourceIndex::new(rebuilding.control(), &module.source)
            .unwrap()
            .retire(rebuilding.control())
            .unwrap();
    }
    let rebuild = rebuilding.control().usage();
    let mut combined = usage;
    combined.work += rebuild.work;
    combined.storage += rebuild.storage;
    assert_eq!(standalone.control().usage(), combined);
    assert!(rebuild.work > 0 && rebuild.storage > 0);
    for (work, storage, succeeds) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let request = CompilerRequest::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = indexed.diagnostics_with_request(&request);
        if succeeds {
            assert_eq!(
                serde_json::to_value(result.unwrap()).unwrap(),
                serde_json::to_value(&expected).unwrap()
            );
            assert_eq!(request.control().usage(), usage);
        } else {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        }
    }
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    cancelled.cancel_handle().cancel();
    assert_eq!(
        indexed.diagnostics_with_request(&cancelled),
        Err(CompilerError::Cancelled)
    );
    indices.prepare_retirement(preparation.control()).unwrap();
}

#[test]
fn retained_diagnostic_indices_validate_snapshots_and_real_empty_or_error_programs() {
    for source in [
        "// é😀\r\nfn main() {}\r\n",
        "// é😀\r\nfn main() { unknown }\r\n",
    ] {
        let module = project::analyze_source("main", "main.wzi", source.to_owned()).unwrap();
        let mut session = Session::from_modules(vec![module], 0).unwrap();
        let indexed = session.diagnostics().unwrap();
        let view = session.view();
        let standalone = ProgramView::new(view.modules, view.checked)
            .diagnostics()
            .unwrap();
        assert_eq!(
            serde_json::to_value(&indexed).unwrap(),
            serde_json::to_value(standalone).unwrap()
        );
        assert_eq!(indexed.is_empty(), !source.contains("unknown"));
        session.modules[0].source.push(' ');
        let request = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            session.diagnostics_with_request(&request),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }
}

#[test]
fn malformed_primary_spans_return_sticky_invalidated_without_partial_success() {
    let (modules, mut checked) = program();
    for span in [Span::new(9, 3), Span::new(4, 5), Span::new(99, 100)] {
        checked.module_tables[0].diagnostics[0].span = span;
        let view = ProgramView::new(&modules, &checked);
        let request = CompilerRequest::new(CompilerProfile::default());
        assert!(matches!(
            view.diagnostics_with_request(&request),
            Err(CompilerError::Invalidated)
        ));
        assert!(request.control().usage().storage > 0);
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
        assert!(matches!(
            view.diagnostics_with_request(&request),
            Err(CompilerError::Invalidated)
        ));
    }
    checked.module_tables[0].diagnostics[0].span = Span::new(3, 9);
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        ProgramView::new(&modules, &checked)
            .diagnostics_with_request(&request)
            .unwrap()
            .len(),
        4
    );
    request.try_publish().unwrap();

    checked.module_tables.truncate(modules.len() - 1);
    let request = CompilerRequest::new(CompilerProfile::default());
    assert!(matches!(
        diagnostics_of_with_request(&request, &modules, &checked),
        Err(CompilerError::Invalidated)
    ));
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn session_diagnostic_projection_obeys_shared_control_without_requerying() {
    let module =
        project::analyze_source("main", "main.wzi", "fn main() { unknown }\n".to_string()).unwrap();
    let session = Session::from_modules(vec![module], 0).unwrap();
    let before = session.query_counts();
    for cancelled in [false, true] {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        if cancelled {
            assert!(request.cancel_handle().cancel());
        }
        let error = session
            .diagnostics_with_request(&request)
            .expect_err("stopped projection");
        if cancelled {
            assert_eq!(error, CompilerError::Cancelled);
        } else {
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        }
        assert_eq!(request.control().usage(), CompilerUsage::default());
        assert_eq!(request.try_publish(), Err(error));
        assert_eq!(session.query_counts(), before);
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    let found = session.diagnostics_with_request(&request).unwrap();
    assert!(!found.is_empty());
    assert_eq!(
        serde_json::to_value(found).unwrap(),
        serde_json::to_value(session.diagnostics().unwrap()).unwrap()
    );
    assert_eq!(session.query_counts(), before);
    request.try_publish().unwrap();
}

#[test]
fn controlled_file_lookup_and_utf16_positions_preserve_view_semantics() {
    let (modules, checked) = program();
    let view = ProgramView::new(&modules, &checked);
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        view.files_with_request(&request).unwrap(),
        view.files().unwrap()
    );
    for file in ["z.wzi", "./z.wzi", "z"] {
        let positions = view
            .positions_with_request(&request, file)
            .unwrap()
            .unwrap();
        for offset in modules[0]
            .source
            .char_indices()
            .map(|(offset, _)| offset as u32)
            .chain(std::iter::once(modules[0].source.len() as u32))
        {
            let expected = view.at_utf16(file, offset).unwrap().unwrap();
            assert_eq!(
                positions.utf16_span(Span::new(offset, offset)).unwrap(),
                (expected, expected)
            );
        }
        assert_eq!(
            positions.utf16_span(Span::new(3, 9)).unwrap(),
            (At { line: 0, column: 3 }, At { line: 0, column: 6 })
        );
        positions.retire_with_request(&request).unwrap();
    }
    assert!(
        view.positions_with_request(&request, "absent.wzi")
            .unwrap()
            .is_none()
    );

    let mut aliases = modules.clone();
    aliases[0].name = "a.wzi".to_string();
    let aliases = ProgramView::new(&aliases, &checked);
    for file in ["a.wzi", "./a.wzi"] {
        let positions = aliases
            .positions_with_request(&request, file)
            .unwrap()
            .unwrap();
        assert_eq!(
            positions.utf16_span(Span::new(0, 9)).unwrap().1,
            aliases.at_utf16(file, 9).unwrap().unwrap()
        );
        positions.retire_with_request(&request).unwrap();
    }
    assert_ne!(
        aliases.at_utf16("a.wzi", 9).unwrap(),
        aliases.at_utf16("./a.wzi", 9).unwrap()
    );

    let session = Session::from_modules(
        vec![project::analyze_source("main", "main.wzi", "fn main() {}".to_string()).unwrap()],
        0,
    )
    .unwrap();
    assert!(session.modules.iter().any(ModuleData::is_prelude));
    assert_eq!(
        session.view().files_with_request(&request).unwrap(),
        ["main.wzi"]
    );
    request.try_publish().unwrap();
    assert!(matches!(
        view.files_with_request(&request),
        Err(CompilerError::Invalidated)
    ));
}

#[test]
fn controlled_positions_reject_malformed_spans_and_share_sticky_control() {
    let (modules, checked) = program();
    let view = ProgramView::new(&modules, &checked);
    for span in [Span::new(9, 3), Span::new(4, 5), Span::new(0, u32::MAX)] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let positions = view
            .positions_with_request(&request, "z.wzi")
            .unwrap()
            .unwrap();
        assert!(positions.utf16_span(Span::new(3, 9)).is_ok());
        assert_eq!(positions.utf16_span(span), Err(CompilerError::Invalidated));
        assert_eq!(
            positions.utf16_span(Span::new(3, 9)),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(
            positions.retire_with_request(&request),
            Err(CompilerError::Invalidated)
        );
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let positions = view
        .positions_with_request(&request, "z.wzi")
        .unwrap()
        .unwrap();
    let before = request.control().usage();
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        positions.utf16_span(Span::new(3, 9)),
        Err(CompilerError::Cancelled)
    );
    assert!(matches!(
        view.files_with_request(&request),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(
        positions.retire_with_request(&request),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(request.control().usage(), before);
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));

    for enumerate in [false, true] {
        let request = CompilerRequest::new(
            CompilerLimits {
                work: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = if enumerate {
            view.files_with_request(&request).err().unwrap()
        } else {
            view.positions_with_request(&request, "z.wzi")
                .err()
                .unwrap()
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(request.control().usage(), CompilerUsage::default());
        assert_eq!(request.try_publish(), Err(error));
    }
}
