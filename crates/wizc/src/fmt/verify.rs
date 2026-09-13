use super::*;

pub(super) fn verify(
    meter: &dyn Budget,
    source: &str,
    source_lexed: &Lexed,
    source_parsed: &Parsed,
    output: &str,
    output_lexed: &Lexed,
    output_parsed: &Parsed,
) -> Result<(), FormatError> {
    let broken = !output_lexed.diagnostics.is_empty() || !output_parsed.diagnostics.is_empty();
    let same_shape = !broken
        && shapes_equal(
            meter,
            &shape(meter, source, source_lexed, source_parsed)?,
            &shape(meter, output, output_lexed, output_parsed)?,
        )?;
    let left = comments(meter, source, source_lexed)?;
    let right = comments(meter, output, output_lexed)?;
    let same_comments = texts_equal(meter, &left, &right)?;
    if broken || !same_shape || !same_comments {
        let reason = if broken {
            "the result does not parse"
        } else if !same_shape {
            "the result is a different program"
        } else {
            "a comment was moved or lost"
        };
        let diagnostic = crate::compiler_control::diagnostics::new(
            meter,
            crate::diagnostics::Severity::Error,
            "fmt-unstable",
            crate::span::Span::new(0, 0),
            format_args!(
                "`wzi fmt` refused to rewrite this file: {reason}. This is a formatter bug: please report it with the file."
            ),
        )?;
        let mut diagnostics = Vec::new();
        let mut capacity = 0;
        crate::compiler_control::materialize::push_prepaid(
            meter,
            &mut diagnostics,
            &mut capacity,
            diagnostic,
        )?;
        return Err(FormatError::Diagnostics(diagnostics));
    }
    meter.poll()?;
    Ok(())
}

fn shapes_equal(meter: &dyn Budget, left: &[(K, String)], right: &[(K, String)]) -> FResult<bool> {
    meter.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for ((lk, lt), (rk, rt)) in left.iter().zip(right) {
        meter.work(1)?;
        if lk != rk || !text_eq(meter, lt, rt)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn texts_equal(meter: &dyn Budget, left: &[String], right: &[String]) -> FResult<bool> {
    meter.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right) {
        meter.work(1)?;
        if !text_eq(meter, left, right)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn shape(
    meter: &dyn Budget,
    source: &str,
    lexed: &Lexed,
    parsed: &Parsed,
) -> FResult<Buffer<(K, String)>> {
    let mut out = Buffer::new();
    let tree = &parsed.tree;
    meter.nodes(1)?;
    let mut pending = Buffer::from_iter(meter, [(K::Module, Child::Node(tree.root))])?;
    while !pending.is_empty() {
        meter.work(1)?;
        let (kind, child) = pending.pop().expect("a shape frame");
        let node = match child {
            Child::Node(node) => node,
            Child::Token(index) => {
                let token = lexed.tokens[index as usize];
                if is_trivia(token.kind) || matches!(token.kind, T::Newline | T::Eof | T::Comma) {
                    continue;
                }
                let text = token.span.text(source);
                let text = if token.kind == T::StringText {
                    normalize_line_endings(meter, text)?
                } else {
                    copy_text(meter, text)?
                };
                meter.nodes(1)?;
                out.push(meter, (kind, text))?;
                continue;
            }
        };
        let kind = tree.kind(node);
        meter.nodes(1)?;
        if let Some(inner) = semantic_optional_inner(meter, tree, lexed, source, node)? {
            out.push(meter, (K::OptionalType, String::new()))?;
            meter.nodes(1)?;
            pending.push(meter, (K::OptionalType, Child::Node(inner)))?;
            continue;
        }
        out.push(meter, (kind, String::new()))?;
        if kind == K::UsesClause {
            let mut paths = Buffer::new();
            for child in &tree.node(node).children {
                meter.work(1)?;
                let Child::Node(path) = child else { continue };
                if tree.kind(*path) != K::EffectPath {
                    continue;
                }
                let mut text = String::new();
                let mut capacity = 0;
                for child in &tree.node(*path).children {
                    meter.work(1)?;
                    if let Child::Token(index) = child {
                        let token = lexed.tokens[*index as usize];
                        if !is_trivia(token.kind) {
                            append_text(meter, &mut text, &mut capacity, token.span.text(source))?;
                        }
                    }
                }
                paths.push(meter, text)?;
            }
            sort_paths(meter, &mut paths)?;
            for path in paths {
                meter.work(1)?;
                meter.nodes(1)?;
                out.push(meter, (K::EffectPath, path))?;
            }
            continue;
        }
        for child in tree.node(node).children.iter().rev() {
            meter.work(1)?;
            meter.nodes(1)?;
            pending.push(meter, (kind, *child))?;
        }
    }
    Ok(out)
}

pub(super) fn semantic_optional_inner(
    meter: &dyn Budget,
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> FResult<Option<NodeId>> {
    meter.work(1)?;
    match tree.kind(node) {
        K::OptionalType => find_node(meter, tree, node, is_type),
        K::PathType => option_path_inner(meter, tree, lexed, source, node),
        _ => Ok(None),
    }
}

pub(super) fn find_node(
    meter: &dyn Budget,
    tree: &SyntaxTree,
    node: NodeId,
    keep: impl Fn(K) -> bool,
) -> FResult<Option<NodeId>> {
    for child in &tree.node(node).children {
        meter.work(1)?;
        if let Child::Node(child) = child
            && keep(tree.kind(*child))
        {
            return Ok(Some(*child));
        }
    }
    Ok(None)
}

pub(super) fn option_path_inner(
    meter: &dyn Budget,
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> FResult<Option<NodeId>> {
    meter.work(1)?;
    if tree.kind(node) != K::PathType {
        return Ok(None);
    }
    let mut head = None;
    for child in &tree.node(node).children {
        meter.work(1)?;
        let Child::Token(index) = child else { continue };
        let token = lexed.tokens[*index as usize];
        if is_trivia(token.kind) || matches!(token.kind, T::Newline | T::Eof) {
            continue;
        }
        if head.is_some() {
            return Ok(None);
        }
        if token.kind != T::Ident || !text_eq(meter, token.span.text(source), "Option")? {
            return Ok(None);
        }
        head = Some(*index);
    }
    if head.is_none() {
        return Ok(None);
    }
    let Some(args) = find_node(meter, tree, node, |kind| kind == K::TypeArgList)? else {
        return Ok(None);
    };
    let mut inner = None;
    for child in &tree.node(args).children {
        meter.work(1)?;
        let Child::Node(child) = child else { continue };
        if !is_type(tree.kind(*child)) {
            continue;
        }
        if inner.is_some() {
            return Ok(None);
        }
        inner = Some(*child);
    }
    Ok(inner)
}

fn comments(meter: &dyn Budget, source: &str, lexed: &Lexed) -> FResult<Buffer<String>> {
    let mut comments = Buffer::new();
    for token in &lexed.tokens {
        meter.work(1)?;
        if matches!(token.kind, T::Comment | T::DocComment) {
            let text = scan::trim_end(meter, token.span.text(source))?;
            comments.push(meter, copy_text(meter, text)?)?;
        }
    }
    Ok(comments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::RetireWithRequest;
    use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerRequest};

    fn unstable(request: &CompilerRequest) -> Result<Vec<Diagnostic>, FormatError> {
        let source = "fn main() {}\n";
        let output = "fn other() {}\n";
        let source_lexed = crate::syntax::lex(source).unwrap();
        let source_parsed = crate::syntax::parse(source).unwrap();
        let output_lexed = crate::syntax::lex(output).unwrap();
        let output_parsed = crate::syntax::parse(output).unwrap();
        match verify(
            request.control(),
            source,
            &source_lexed,
            &source_parsed,
            output,
            &output_lexed,
            &output_parsed,
        ) {
            Err(FormatError::Diagnostics(diagnostics)) => Ok(diagnostics),
            Err(error) => Err(error),
            Ok(()) => panic!("different syntax unexpectedly verified"),
        }
    }

    #[test]
    fn unstable_diagnostic_collection_has_exact_shell_slot_and_nested_retirement() {
        const RETIREMENT_WORK: u64 = 4;
        let measured = CompilerRequest::new(CompilerProfile::default());
        let diagnostics = unstable(&measured).unwrap();
        assert_eq!(diagnostics.len(), 1);
        let construction = measured.usage();
        diagnostics.retire_with_request(&measured).unwrap();
        let complete = measured.usage();
        assert_eq!(complete.work, construction.work + RETIREMENT_WORK);
        assert_eq!(complete.storage, construction.storage);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(
            CompilerLimits {
                work: complete.work,
                storage: complete.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let diagnostics = unstable(&exact).unwrap();
        assert_eq!(exact.usage(), construction);
        diagnostics.retire_with_request(&exact).unwrap();
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(
            CompilerLimits {
                work: complete.work - 1,
                storage: complete.storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let diagnostics = unstable(&one_under).unwrap();
        assert_eq!(one_under.usage(), construction);
        let error = diagnostics.retire_with_request(&one_under).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            unstable(&cancelled),
            Err(FormatError::Compiler(CompilerError::Cancelled))
        );
        assert_eq!(cancelled.usage(), Default::default());
    }
}
