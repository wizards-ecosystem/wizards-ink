use super::*;

pub(super) fn verify(
    budget: &dyn Budget,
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
            budget,
            &shape(budget, source, source_lexed, source_parsed)?,
            &shape(budget, output, output_lexed, output_parsed)?,
        )?;
    let left = comments(budget, source, source_lexed)?;
    let right = comments(budget, output, output_lexed)?;
    let same_comments = texts_equal(budget, &left, &right)?;
    if broken || !same_shape || !same_comments {
        let reason = if broken {
            "the result does not parse"
        } else if !same_shape {
            "the result is a different program"
        } else {
            "a comment was moved or lost"
        };
        let diagnostic = crate::compiler_control::diagnostics::new(
            budget,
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
            budget,
            &mut diagnostics,
            &mut capacity,
            diagnostic,
        )?;
        return Err(FormatError::Diagnostics(diagnostics));
    }
    budget.poll()?;
    Ok(())
}

pub(super) fn semantic_optional_inner(
    budget: &dyn Budget,
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> FResult<Option<NodeId>> {
    budget.work(1)?;
    match tree.kind(node) {
        K::OptionalType => find_node(budget, tree, node, is_type),
        K::PathType => option_path_inner(budget, tree, lexed, source, node),
        _ => Ok(None),
    }
}

pub(super) fn option_path_inner(
    budget: &dyn Budget,
    tree: &SyntaxTree,
    lexed: &Lexed,
    source: &str,
    node: NodeId,
) -> FResult<Option<NodeId>> {
    budget.work(1)?;
    if tree.kind(node) != K::PathType {
        return Ok(None);
    }
    let mut head = None;
    for child in &tree.node(node).children {
        budget.work(1)?;
        let Child::Token(index) = child else { continue };
        let token = lexed.tokens[*index as usize];
        if is_trivia(token.kind) || matches!(token.kind, T::Newline | T::Eof) {
            continue;
        }
        if head.is_some() {
            return Ok(None);
        }
        if token.kind != T::Ident || !text_eq(budget, token.span.text(source), "Option")? {
            return Ok(None);
        }
        head = Some(*index);
    }
    if head.is_none() {
        return Ok(None);
    }
    let Some(args) = find_node(budget, tree, node, |kind| kind == K::TypeArgList)? else {
        return Ok(None);
    };
    let mut inner = None;
    for child in &tree.node(args).children {
        budget.work(1)?;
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

pub(super) fn find_node(
    budget: &dyn Budget,
    tree: &SyntaxTree,
    node: NodeId,
    keep: impl Fn(K) -> bool,
) -> FResult<Option<NodeId>> {
    for child in &tree.node(node).children {
        budget.work(1)?;
        if let Child::Node(child) = child
            && keep(tree.kind(*child))
        {
            return Ok(Some(*child));
        }
    }
    Ok(None)
}

fn shapes_equal(budget: &dyn Budget, left: &[(K, String)], right: &[(K, String)]) -> FResult<bool> {
    budget.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for ((left_kind, left_text), (right_kind, right_text)) in left.iter().zip(right) {
        budget.work(1)?;
        if left_kind != right_kind || !text_eq(budget, left_text, right_text)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn shape(
    budget: &dyn Budget,
    source: &str,
    lexed: &Lexed,
    parsed: &Parsed,
) -> FResult<Buffer<(K, String)>> {
    let mut entries = Buffer::new();
    let tree = &parsed.tree;
    budget.nodes(1)?;
    let mut pending = Buffer::from_iter(budget, [(K::Module, Child::Node(tree.root))])?;
    while !pending.is_empty() {
        budget.work(1)?;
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
                    normalize_line_endings(budget, text)?
                } else {
                    copy_text(budget, text)?
                };
                budget.nodes(1)?;
                entries.push(budget, (kind, text))?;
                continue;
            }
        };
        let kind = tree.kind(node);
        budget.nodes(1)?;
        if let Some(inner) = semantic_optional_inner(budget, tree, lexed, source, node)? {
            entries.push(budget, (K::OptionalType, String::new()))?;
            budget.nodes(1)?;
            pending.push(budget, (K::OptionalType, Child::Node(inner)))?;
            continue;
        }
        entries.push(budget, (kind, String::new()))?;
        if kind == K::UsesClause {
            let mut paths = Buffer::new();
            for child in &tree.node(node).children {
                budget.work(1)?;
                let Child::Node(path) = child else { continue };
                if tree.kind(*path) != K::EffectPath {
                    continue;
                }
                let mut text = String::new();
                let mut capacity = 0;
                for child in &tree.node(*path).children {
                    budget.work(1)?;
                    if let Child::Token(index) = child {
                        let token = lexed.tokens[*index as usize];
                        if !is_trivia(token.kind) {
                            append_text(budget, &mut text, &mut capacity, token.span.text(source))?;
                        }
                    }
                }
                paths.push(budget, text)?;
            }
            sort_paths(budget, &mut paths)?;
            for path in paths {
                budget.work(1)?;
                budget.nodes(1)?;
                entries.push(budget, (K::EffectPath, path))?;
            }
            continue;
        }
        for child in tree.node(node).children.iter().rev() {
            budget.work(1)?;
            budget.nodes(1)?;
            pending.push(budget, (kind, *child))?;
        }
    }
    Ok(entries)
}

fn comments(budget: &dyn Budget, source: &str, lexed: &Lexed) -> FResult<Buffer<String>> {
    let mut comments = Buffer::new();
    for token in &lexed.tokens {
        budget.work(1)?;
        if matches!(token.kind, T::Comment | T::DocComment) {
            let text = scan::trim_end(budget, token.span.text(source))?;
            comments.push(budget, copy_text(budget, text)?)?;
        }
    }
    Ok(comments)
}

fn texts_equal(budget: &dyn Budget, left: &[String], right: &[String]) -> FResult<bool> {
    budget.work(1)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (left, right) in left.iter().zip(right) {
        budget.work(1)?;
        if !text_eq(budget, left, right)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
