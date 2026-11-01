use super::*;

use crate::compiler_control::{CompilerLimits, CompilerUsage};

/// `é` is two bytes, so a column counted in bytes lands past the thing it points at.
const LINE: &str = "let s = \"hé\" + wrong";

fn chars_in(text: &str, bytes: usize) -> usize {
    let mut bytes = bytes.min(text.len());
    while !text.is_char_boundary(bytes) {
        bytes -= 1;
    }
    text[..bytes].chars().count()
}

fn display_width(text: &str) -> usize {
    unicode_width::UnicodeWidthStr::width(text)
}

fn at_wrong() -> Span {
    let start = LINE.find("wrong").expect("in the line") as u32;
    Span::new(start, start + "wrong".len() as u32)
}

fn request_for(usage: CompilerUsage) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            answer_bytes: usage.answer_bytes,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn diagnostic_with_children(source: &str) -> Diagnostic {
    let wrong = source.find("wrong").expect("wrong in fixture") as u32;
    let note = source.find('l').expect("label in fixture") as u32;
    let mut diagnostic = Diagnostic::error(
        "render-test",
        Span::new(wrong, wrong + 5),
        "bad\u{1b} message",
    )
    .with_fixit(
        "replace\u{7f} it",
        Vec::new(),
        Applicability::MachineApplicable,
    );
    diagnostic.labels.push(Label {
        span: Span::new(note, note + 1),
        message: "look here".to_string(),
    });
    diagnostic
}

fn controlled_render(
    request: &CompilerRequest,
    path: &str,
    source: &str,
    diagnostic: &Diagnostic,
) -> Result<String, CompilerError> {
    let prepared = Source::new_with_request(request, path, source)?;
    let mut answer = request.answer()?;
    prepared.render_into(diagnostic, &mut answer)?;
    let rendered = answer.finish()?;
    prepared.retire_with_request()?;
    Ok(rendered)
}

#[test]
fn excerpt_text_retirement_is_conditional_and_cancellation_safe() {
    for (source, span, expected_retirement) in [("", Span::new(0, 0), 0), ("x", Span::new(0, 1), 1)]
    {
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = Source::new_with_request(&request, "main.wzi", source).unwrap();
        let excerpt = Excerpt::new(request.control(), &prepared.source, span).unwrap();
        assert_eq!(u64::from(!excerpt.shown.is_empty()), expected_retirement);
        let before = request.usage();
        excerpt.retire(request.control()).unwrap();
        assert_eq!(request.usage().work - before.work, expected_retirement);
        prepared.retire_with_request().unwrap();
        request.try_publish().unwrap();
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let prepared = Source::new_with_request(&request, "main.wzi", "x").unwrap();
    let excerpt = Excerpt::new(request.control(), &prepared.source, Span::new(0, 1)).unwrap();
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        excerpt.retire(request.control()),
        Err(CompilerError::Cancelled)
    );
    drop(prepared);
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn controlled_rendering_matches_the_ordinary_bytes_and_reuses_its_index() {
    let source = "header\nlet value = \"h\u{e9}\" + wrong\r\nlast\n";
    let diagnostic = diagnostic_with_children(source);
    let expected = render(&diagnostic, "ma\u{1b}in.wzi", source).unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    let prepared = Source::new_with_request(&request, "ma\u{1b}in.wzi", source).unwrap();
    let first = prepared.render(&diagnostic).unwrap();
    let second = prepared.render(&diagnostic).unwrap();
    assert_eq!(first, expected);
    assert_eq!(second, expected);
    prepared.retire_with_request().unwrap();
    request.try_publish().unwrap();
}

#[test]
fn ordinary_render_into_returns_a_writer_failure() {
    struct RefusingWriter;

    impl fmt::Write for RefusingWriter {
        fn write_str(&mut self, _: &str) -> fmt::Result {
            Err(fmt::Error)
        }
    }

    let source = Source::new("main.wzi", LINE).unwrap();
    let error = source
        .render_into(
            &Diagnostic::error("test", at_wrong(), "here"),
            &mut RefusingWriter,
        )
        .unwrap_err();
    assert!(matches!(error, RenderError::Write(_)));
}

#[test]
fn ordinary_render_into_unwinds_when_the_writer_panics() {
    struct PanickingWriter;

    impl fmt::Write for PanickingWriter {
        fn write_str(&mut self, _: &str) -> fmt::Result {
            panic!("writer panic")
        }
    }

    let source = Source::new("main.wzi", LINE).unwrap();
    let diagnostic = Diagnostic::error("test", at_wrong(), "here");
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = source.render_into(&diagnostic, &mut PanickingWriter);
    }));
    assert!(panic.is_err());
}

#[test]
fn controlled_rendering_has_exact_work_storage_and_answer_boundaries() {
    let source = "header\nlet value = \"h\u{e9}\" + wrong\r\nlast\n";
    let diagnostic = diagnostic_with_children(source);
    let expected = render(&diagnostic, "main.wzi", source).unwrap();
    let measured = CompilerRequest::new(CompilerProfile::default());
    let rendered = controlled_render(&measured, "main.wzi", source, &diagnostic).unwrap();
    assert_eq!(rendered, expected);
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(usage.answer_bytes, u64::try_from(expected.len()).unwrap());
    measured.try_publish().unwrap();
    drop(rendered);

    let exact = request_for(usage);
    let rendered = controlled_render(&exact, "main.wzi", source, &diagnostic).unwrap();
    assert_eq!(rendered, expected);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
    drop(rendered);

    for limits in [
        CompilerUsage {
            work: usage.work - 1,
            ..usage
        },
        CompilerUsage {
            storage: usage.storage - 1,
            ..usage
        },
        CompilerUsage {
            answer_bytes: usage.answer_bytes - 1,
            ..usage
        },
    ] {
        let refused = request_for(limits);
        let error = controlled_render(&refused, "main.wzi", source, &diagnostic).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.poll(), Err(error.clone()));
        assert_eq!(refused.try_publish(), Err(error));
    }
}

#[test]
fn controlled_source_retirement_is_an_exact_running_boundary() {
    let source = "header\nlet value = wrong\n";
    let diagnostic = diagnostic_with_children(source);
    let measured = CompilerRequest::new(CompilerProfile::default());
    let prepared = Source::new_with_request(&measured, "main.wzi", source).unwrap();
    let rendered = prepared.render(&diagnostic).unwrap();
    let before_retirement = measured.usage();
    prepared.retire_with_request().unwrap();
    let complete = measured.usage();
    assert!(complete.work > before_retirement.work);
    measured.try_publish().unwrap();
    drop(rendered);

    let refused = request_for(CompilerUsage {
        work: complete.work - 1,
        ..complete
    });
    let prepared = Source::new_with_request(&refused, "main.wzi", source).unwrap();
    let rendered = prepared.render(&diagnostic).unwrap();
    assert_eq!(refused.usage(), before_retirement);
    let error = prepared.retire_with_request().unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.try_publish(), Err(error));
    drop(rendered);
}

#[test]
fn controlled_rendering_observes_cancellation_and_keeps_the_first_stop_sticky() {
    let source = "let value = wrong\n";
    let diagnostic = diagnostic_with_children(source);

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    let error = Source::new_with_request(&cancelled, "main.wzi", source)
        .expect_err("cancelled construction");
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(error));

    let request = CompilerRequest::new(CompilerProfile::default());
    let prepared = Source::new_with_request(&request, "main.wzi", source).unwrap();
    let before = request.usage();
    assert!(request.cancel_handle().cancel());
    assert_eq!(prepared.render(&diagnostic), Err(CompilerError::Cancelled));
    assert_eq!(
        prepared.retire_with_request(),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(request.usage(), before);
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn controlled_rendering_preserves_malformed_span_behavior() {
    let source = "let a = 1\nlet h\u{e9}llo = wrong\n";
    let middle = u32::try_from(source.find('\u{e9}').expect("wide character")).unwrap() + 1;
    for span in [
        Span::new(14, 10),
        Span::new(500, 505),
        Span::new(0, 9_999),
        Span::new(u32::MAX, u32::MAX),
        Span::new(5, 5),
        Span::new(middle, middle + 2),
    ] {
        let diagnostic = Diagnostic::error("probe", span, "boom");
        let expected = render(&diagnostic, "f.wzi", source).unwrap();
        let request = CompilerRequest::new(CompilerProfile::default());
        let rendered = controlled_render(&request, "f.wzi", source, &diagnostic).unwrap();
        assert_eq!(rendered, expected, "{span:?}");
        request.try_publish().unwrap();
    }
}

#[test]
fn controlled_edits_precharge_selection_and_output_owners() {
    let edits = [
        TextEdit {
            span: Span::new(1, 2),
            replacement: "one".to_string(),
        },
        TextEdit {
            span: Span::new(3, 3),
            replacement: "two".to_string(),
        },
    ];
    let measured = CompilerRequest::new(CompilerProfile::default());
    let output = apply_with_request(&measured, "abcd", &edits)
        .unwrap()
        .unwrap();
    assert_eq!(output, "aonectwod");
    let usage = measured.usage();
    measured.try_publish().unwrap();
    drop(output);

    let exact = request_for(usage);
    let output = apply_with_request(&exact, "abcd", &edits).unwrap().unwrap();
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
    drop(output);

    let one_under = request_for(CompilerUsage {
        work: usage.work - 1,
        ..usage
    });
    let error = apply_with_request(&one_under, "abcd", &edits).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = request_for(usage);
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        apply_with_request(&cancelled, "abcd", &edits),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
}

#[test]
fn a_column_counts_characters() {
    let rendered = render(
        &Diagnostic::error("test", at_wrong(), "here"),
        "main.wzi",
        LINE,
    )
    .unwrap();
    assert!(rendered.contains("main.wzi:1:16"), "{rendered}");
}

#[test]
fn the_caret_lands_under_the_span() {
    let rendered = render(
        &Diagnostic::error("test", at_wrong(), "here"),
        "main.wzi",
        LINE,
    )
    .unwrap();
    let caret_line = rendered.lines().last().expect("a caret line");
    let source_line = rendered
        .lines()
        .find(|l| l.contains(LINE))
        .expect("the source line");
    // Characters on both sides: the caret line is ASCII and the source line is not.
    let carets = chars_in(caret_line, caret_line.find('^').expect("carets"));
    let word = chars_in(source_line, source_line.find("wrong").expect("the word"));
    assert_eq!(carets, word, "\n{rendered}");
    assert_eq!(caret_line.matches('^').count(), "wrong".len());
}

#[test]
fn a_control_character_in_the_source_is_spelled_out_not_emitted() {
    let line = "let s = \"\u{1b}[2K\u{1b}[Gspoof.wzi: ok\" + wrong";
    let start = line.find("wrong").expect("in the line") as u32;
    let span = Span::new(start, start + "wrong".len() as u32);
    let rendered = render(
        &Diagnostic::error("test", span, "here"),
        "ma\u{1b}in.wzi",
        line,
    )
    .unwrap();
    assert!(
        !rendered.chars().any(|c| c.is_control() && c != '\n'),
        "{rendered:?}"
    );
    assert!(rendered.contains("<U+001B>[2K"), "{rendered}");
    assert!(rendered.contains("ma<U+001B>in.wzi"), "{rendered}");
    // The caret counts the spelled-out form's columns, not the invisible original's.
    let caret_line = rendered.lines().last().expect("a caret line");
    let source_line = rendered
        .lines()
        .find(|l| l.contains("spoof.wzi"))
        .expect("the source line");
    assert_eq!(
        caret_line.find('^').expect("carets"),
        source_line.find("wrong").expect("the word"),
        "\n{rendered}"
    );
}

#[test]
fn a_control_character_in_a_message_is_spelled_out_too() {
    let rendered =
        render(
            &Diagnostic::error("test", at_wrong(), "`\u{1b}` is not part of the syntax")
                .with_fixit("drop the \u{7f}", vec![], Applicability::MachineApplicable),
            "main.wzi",
            LINE,
        )
        .unwrap();
    assert!(rendered.contains("`<U+001B>` is not"), "{rendered}");
    assert!(rendered.contains("drop the <U+007F>"), "{rendered}");
}

#[test]
fn a_caret_is_as_wide_as_the_characters_it_covers() {
    let start = LINE.find("\"hé\"").expect("in the line") as u32;
    let span = Span::new(start, start + "\"hé\"".len() as u32);
    let rendered = render(&Diagnostic::error("test", span, "here"), "main.wzi", LINE).unwrap();
    let caret_line = rendered.lines().last().expect("a caret line");
    // Four characters, five bytes.
    assert_eq!(caret_line.matches('^').count(), 4, "\n{rendered}");
}

#[test]
fn every_line_terminator_the_spec_names_ends_a_line() {
    for source in ["first\nwrong", "first\r\nwrong", "first\rwrong"] {
        let start = source.find("wrong").expect("in the source") as u32;
        let rendered = render(
            &Diagnostic::error("test", Span::new(start, start + 5), "here"),
            "main.wzi",
            source,
        )
        .unwrap();
        assert!(rendered.contains("main.wzi:2:1"), "{source:?}: {rendered}");
        assert!(rendered.contains("2 | wrong"), "{source:?}: {rendered}");
    }
}

#[test]
fn a_long_line_is_windowed_around_the_span() {
    let line = format!("let x = {}wrong", " ".repeat(4000));
    let start = line.find("wrong").expect("in the line") as u32;
    let rendered = render(
        &Diagnostic::error("test", Span::new(start, start + 5), "here"),
        "main.wzi",
        &line,
    )
    .unwrap();
    for shown in rendered.lines() {
        assert!(
            shown.chars().count() < EXCERPT_WIDTH + 40,
            "{shown:?} is {} characters",
            shown.chars().count()
        );
    }
    let source_line = rendered.lines().nth(2).expect("the source line");
    let caret_line = rendered.lines().nth(3).expect("the caret line");
    assert!(
        source_line.contains("wrong"),
        "
{rendered}"
    );
    assert_eq!(
        caret_line.matches('^').count(),
        5,
        "
{rendered}"
    );
    assert_eq!(
        caret_line.find('^'),
        source_line.find("wrong"),
        "
{rendered}"
    );
}

#[test]
fn a_caret_run_is_bounded_too() {
    let line = format!("let x = {}", "a".repeat(50_000));
    let rendered = render(
        &Diagnostic::error("test", Span::new(8, 50_008), "here"),
        "main.wzi",
        &line,
    )
    .unwrap();
    let caret_line = rendered.lines().nth(3).expect("the caret line");
    assert!(
        caret_line.matches('^').count() <= EXCERPT_WIDTH,
        "{} carets",
        caret_line.matches('^').count()
    );
}

#[test]
fn a_span_from_somewhere_else_does_not_abort() {
    let source = "let a = 1
let bcd = 2
";
    for span in [
        Span::new(14, 10),
        Span::new(500, 505),
        Span::new(0, 9_999),
        Span::new(u32::MAX, u32::MAX),
        Span::new(5, 5),
    ] {
        let rendered = render(&Diagnostic::error("probe", span, "boom"), "f.wzi", source).unwrap();
        assert!(rendered.contains("probe"), "{span:?}");
    }
    let unicode = "let s = \"héllo\"
";
    for start in 0..unicode.len() as u32 + 4 {
        let _ = render(
            &Diagnostic::error("probe", Span::new(start, start + 2), "boom"),
            "f.wzi",
            unicode,
        )
        .unwrap();
    }
}

#[test]
fn a_caret_is_padded_in_columns() {
    let line = "let s = \"漢字漢字\" ; ok";
    let semi = line.find(';').expect("the semicolon") as u32;
    let rendered = render(
        &Diagnostic::error("test", Span::new(semi, semi + 1), "here"),
        "main.wzi",
        line,
    )
    .unwrap();
    let source_line = rendered.lines().nth(2).expect("the source line");
    let caret_line = rendered.lines().nth(3).expect("the caret line");
    // Columns before the mark, which differ from its byte offset on this source line.
    let columns_before =
        |text: &str, mark: char| display_width(&text[..text.find(mark).expect("the mark")]);
    assert_eq!(
        columns_before(caret_line, '^'),
        columns_before(source_line, ';'),
        "\n{rendered}"
    );
}

#[test]
fn a_reversed_span_has_no_length() {
    assert_eq!(Span::new(5, 2).len(), 0);
    assert_eq!(Span::new(2, 5).len(), 3);
}

#[test]
fn a_caret_follows_the_tabs_before_it() {
    let source = "\tlet\t= wrong";
    let start = source.find("wrong").expect("in the line") as u32;
    let span = Span::new(start, start + "wrong".len() as u32);
    let rendered = render(&Diagnostic::error("test", span, "here"), "main.wzi", source).unwrap();
    assert!(rendered.contains("1 | \tlet\t= wrong"), "{rendered}");
    assert!(rendered.contains("main.wzi:1:8"), "{rendered}");
    assert_eq!(
        rendered.lines().last().expect("a caret line"),
        "  | \t   \t  ^^^^^",
    );
}

#[test]
fn a_caret_run_keeps_the_tabs_it_covers() {
    let caret_line = |source: &str, covered: &str| {
        let start = source.find(covered).expect("in the line") as u32;
        let span = Span::new(start, start + covered.len() as u32);
        let rendered =
            render(&Diagnostic::error("test", span, "here"), "main.wzi", source).unwrap();
        rendered.lines().last().expect("a caret line").to_owned()
    };
    assert_eq!(caret_line("a x\ty b", "x\ty"), "  |   ^\t^");
    assert_eq!(caret_line("a\tb", "\t"), "  |  ^");
    assert_eq!(caret_line("a \tb", "\tb"), "  |   \t^");
}
