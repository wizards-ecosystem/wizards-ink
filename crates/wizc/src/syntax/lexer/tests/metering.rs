use crate::compiler_control::{CompilerLimits, CompilerRequest, CompilerUsage};
use crate::db::phase::with_test_meter;

use super::super::*;

#[test]
fn eof_and_scalar_token_have_exact_work_and_record_costs() {
    for (source, work, storage, tokens) in [
        ("", 2, 160, vec![(TokenKind::Eof, Span::new(0, 0))]),
        (
            "1",
            6,
            224,
            vec![
                (TokenKind::Int, Span::new(0, 1)),
                (TokenKind::Eof, Span::new(1, 1)),
            ],
        ),
    ] {
        let work = work
            + if cfg!(debug_assertions) {
                tokens.len() as u64
            } else {
                0
            };
        let expected = CompilerUsage {
            work,
            storage,
            ..CompilerUsage::default()
        };
        for extra in [0, 1] {
            let limits = CompilerLimits {
                work: work + extra,
                storage: storage + extra,
                ..CompilerLimits::V1
            };
            let (result, usage) =
                with_test_meter(limits, source, |meter, _| lex_with(source, meter));
            let result = result.unwrap();
            assert!(result.diagnostics.is_empty());
            assert_eq!(
                result
                    .tokens
                    .iter()
                    .map(|token| (token.kind, token.span))
                    .collect::<Vec<_>>(),
                tokens,
            );
            assert_eq!(usage, expected);
        }
        for (work, storage) in [(work - 1, storage), (work, storage - 1)] {
            let limits = CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            };
            let (result, usage) =
                with_test_meter(limits, source, |meter, _| lex_with(source, meter));
            assert!(result.unwrap_err().is_limit_stop_under(limits));
            assert!(usage.work <= work);
            assert!(usage.storage <= storage);
        }
    }
}

#[test]
fn repeated_lookahead_pays_for_every_utf8_scalar_it_decodes() {
    // The three lookaheads inspect 1, 1+2, and 1+2+4 bytes.
    let limits = CompilerLimits {
        work: 11,
        ..CompilerLimits::V1
    };
    let look = |meter: &PhaseMeter<'_>| {
        Ok([
            scan::nth(meter, "aé💡", 0)?,
            scan::nth(meter, "aé💡", 1)?,
            scan::nth(meter, "aé💡", 2)?,
        ])
    };
    let (result, usage) = with_test_meter(limits, "aé💡", |meter, _| look(meter));
    assert_eq!(result.unwrap(), [Some('a'), Some('é'), Some('💡')]);
    assert_eq!(usage.work, 11);
    assert_eq!(usage.storage, 0);
    let limits = CompilerLimits { work: 10, ..limits };
    let (result, usage) = with_test_meter(limits, "aé💡", |meter, _| look(meter));
    assert!(result.unwrap_err().is_limit_stop_under(limits));
    assert_eq!(usage.work, 8);
}

#[test]
fn fresh_string_frames_are_charged_even_when_the_stack_reuses_slots() {
    let source = "\"\" \"\" \"\"";
    let limits = CompilerLimits {
        storage: 992,
        ..CompilerLimits::V1
    };
    let (result, usage) = with_test_meter(limits, source, |meter, _| lex_with(source, meter));
    let result = result.unwrap();
    assert!(result.diagnostics.is_empty());
    assert_eq!(result.tokens.len(), 9);
    // Nine tokens + result + three frames; sixteen token slots + four stack slots.
    assert_eq!(usage.storage, 13 * 64 + 20 * 8);
    let limits = CompilerLimits {
        storage: 991,
        ..limits
    };
    let (result, _) = with_test_meter(limits, source, |meter, _| lex_with(source, meter));
    assert!(result.unwrap_err().is_limit_stop_under(limits));
}

#[test]
fn multiline_validation_pays_for_copy_sort_and_repeated_line_inspection() {
    // Close/indent 5, copy setup 13, keys 4, canonical sort 80, dedup 10, lines 25.
    let limits = CompilerLimits {
        work: 137,
        storage: 32,
        ..CompilerLimits::V1
    };
    let source = "\"\"\"\n  a\n  b\n  \"\"\"";
    let validate = |meter: &PhaseMeter<'_>| {
        let mut lexer = Lexer {
            meter,
            source,
            token_capacity: 0,
            diagnostic_capacity: 0,
            stack_capacity: 0,
            position: 0,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
            holes: Vec::new(),
            hole_capacity: 0,
            hole_parents: Vec::new(),
            parent_capacity: 0,
            stack: Vec::new(),
        };
        lexer.validate_multiline_string(4, &[4, 8, 12], 14)?;
        assert!(lexer.diagnostics.is_empty());
        Ok(())
    };
    let (result, usage) = with_test_meter(limits, source, |meter, _| validate(meter));
    result.unwrap();
    assert_eq!(
        usage,
        CompilerUsage {
            work: 137,
            storage: 32,
            ..CompilerUsage::default()
        }
    );
    for limits in [
        CompilerLimits {
            work: 136,
            ..limits
        },
        CompilerLimits {
            storage: 31,
            ..limits
        },
    ] {
        let (result, _) = with_test_meter(limits, source, |meter, _| validate(meter));
        assert!(result.unwrap_err().is_limit_stop_under(limits));
    }
}

#[test]
fn unicode_trimming_pays_for_both_directions() {
    let limits = CompilerLimits {
        work: 10,
        ..CompilerLimits::V1
    };
    let source = " \té \u{2003}";
    let (result, usage) = with_test_meter(limits, source, |meter, _| scan::trim(meter, source));
    assert_eq!(result.unwrap(), "é");
    assert_eq!(usage.work, 10);
    assert_eq!(usage.storage, 0);
}

#[test]
fn diagnostic_refusal_is_a_control_error_before_message_or_fixit_creation() {
    let limits = CompilerLimits {
        diagnostics: 0,
        ..CompilerLimits::V1
    };
    let (result, usage) = with_test_meter(limits, ";", |meter, _| lex_with(";", meter));
    assert!(result.unwrap_err().is_limit_stop_under(limits));
    assert_eq!(usage.work, 3);
    assert_eq!(usage.storage, 0);
    assert_eq!(usage.diagnostics, 0);

    let limits = CompilerLimits {
        diagnostics: 1,
        ..limits
    };
    let (result, usage) = with_test_meter(limits, ";", |meter, _| lex_with(";", meter));
    let result = result.unwrap();
    assert_eq!(usage.diagnostics, 1);
    let diagnostic = &result.diagnostics[0];
    assert_eq!(diagnostic.code, "no-semicolons");
    assert_eq!(diagnostic.message, "Wizzy has no semicolons");
    let fixit = &diagnostic.fixits[0];
    assert_eq!(fixit.message, "remove it: statements end at newlines");
    assert_eq!(fixit.applicability, Applicability::MachineApplicable);
    assert_eq!(fixit.edits[0].span, Span::new(0, 1));
    assert_eq!(fixit.edits[0].replacement, "");
}

#[test]
fn cancellation_before_next_cursor_read_preserves_the_completed_prefix() {
    let (result, usage) = with_test_meter(CompilerLimits::V1, "aé", |meter, control| {
        let mut lexer = Lexer {
            meter,
            source: "aé",
            token_capacity: 0,
            diagnostic_capacity: 0,
            stack_capacity: 0,
            position: 0,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
            holes: Vec::new(),
            hole_capacity: 0,
            hole_parents: Vec::new(),
            parent_capacity: 0,
            stack: Vec::new(),
        };
        assert_eq!(lexer.bump()?, Some('a'));
        control.cancel_handle().cancel();
        let error = lexer.bump().unwrap_err();
        assert_eq!(lexer.position, 1);
        assert!(lexer.tokens.is_empty());
        Err::<(), _>(error)
    });
    assert_eq!(result.unwrap_err(), CompilerError::Cancelled);
    assert_eq!(usage.work, 2);
    assert_eq!(usage.storage, 0);
}

#[test]
fn rejected_string_owners_have_exact_budget_boundaries() {
    for source in [
        "\"{\" == \"{\"\nlet next = 1\n",
        "\"\"\"\n{(\"broken\nremaining\n\"\"\"\nlet next = 1\n",
        "\"{(\"broken",
        "\"{n:.2\"\nlet next = 1\n",
    ] {
        let run = |limits| with_test_meter(limits, source, |meter, _| lex_with(source, meter));
        let (result, usage) = run(CompilerLimits::V1);
        let lexed = result.unwrap();
        assert!(
            lexed
                .tokens
                .iter()
                .any(|token| token.kind == TokenKind::HoleRejected)
        );
        // A complaint made inside a hole is the parser's to charge, so lexing charges only the others.
        assert_eq!(
            usage.diagnostics,
            (lexed.diagnostics.len() - lexed.holes.len()) as u64
        );
        let mut boundaries = vec![
            (usage.work, usage.storage, usage.diagnostics, true),
            (usage.work - 1, usage.storage, usage.diagnostics, false),
            (usage.work, usage.storage - 1, usage.diagnostics, false),
        ];
        if usage.diagnostics > 0 {
            boundaries.push((usage.work, usage.storage, usage.diagnostics - 1, false));
        }
        for (work, storage, diagnostics, succeeds) in boundaries {
            let limits = CompilerLimits {
                work,
                storage,
                diagnostics,
                ..CompilerLimits::V1
            };
            let (result, actual) = run(limits);
            if succeeds {
                assert_eq!(result.unwrap(), lexed);
                assert_eq!(actual, usage);
            } else {
                assert!(result.unwrap_err().is_limit_stop_under(limits));
            }
        }
        // Given as the answer, a lexing is charged for every complaint it holds, those in holes included.
        let public = |diagnostics| {
            let request = CompilerRequest::new(
                CompilerLimits {
                    diagnostics,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let answer = crate::syntax::lex_with_request(&request, source);
            (answer, request.usage().diagnostics)
        };
        let held = lexed.diagnostics.len() as u64;
        let (answer, charged) = public(held);
        assert_eq!(answer.unwrap().diagnostics, lexed.diagnostics);
        assert_eq!(charged, held);
        let (answer, _) = public(held - 1);
        assert!(answer.unwrap_err().is_limit_stop_under(CompilerLimits {
            diagnostics: held - 1,
            ..CompilerLimits::V1
        }));
        // A parse given as the answer is charged for its own complaints, not its lexer's.
        let parse = |diagnostics| {
            let request = CompilerRequest::new(
                CompilerLimits {
                    diagnostics,
                    ..CompilerLimits::V1
                }
                .validate()
                .unwrap(),
            );
            let answer = crate::syntax::parse_with_request(&request, source);
            (answer, request.usage().diagnostics)
        };
        let (parsed, charged) = parse(CompilerLimits::V1.diagnostics);
        let held = parsed.unwrap().diagnostics.len() as u64;
        assert!(held != 0);
        assert_eq!(charged, held);
        assert!(parse(held).0.is_ok());
        assert!(
            parse(held - 1)
                .0
                .unwrap_err()
                .is_limit_stop_under(CompilerLimits {
                    diagnostics: held - 1,
                    ..CompilerLimits::V1
                })
        );
    }
}

#[test]
fn cancellation_at_a_failed_string_keeps_its_unpublished_owner_chain() {
    let source = "\"{(\"broken\n";
    let (result, _) = with_test_meter(CompilerLimits::V1, source, |meter, control| {
        let mut lexer = Lexer {
            meter,
            source,
            token_capacity: 0,
            diagnostic_capacity: 0,
            stack_capacity: 0,
            position: 0,
            tokens: Vec::new(),
            diagnostics: Vec::new(),
            holes: Vec::new(),
            hole_capacity: 0,
            hole_parents: Vec::new(),
            parent_capacity: 0,
            stack: Vec::new(),
        };
        lexer.normal_token()?;
        lexer.string_piece()?;
        lexer.normal_token()?;
        lexer.normal_token()?;
        let prefix = lexer.tokens.clone();
        assert_eq!(lexer.stack.len(), 3);
        control.cancel_handle().cancel();
        assert_eq!(lexer.string_piece(), Err(CompilerError::Cancelled));
        assert_eq!(lexer.tokens, prefix);
        assert_eq!(lexer.stack.len(), 3);
        Ok(())
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
}
