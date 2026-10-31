use super::*;

#[test]
fn reconstruction_preserves_tokens_trivia_and_recovery() {
    for source in [
        "",
        "// before\r\nlet items = [1,\r\n    2] // after\r\n",
        "fn main() {\n    let text = \"界 {1 + 2}\"\n}\n",
        "fn main() { let value = [1, @, 2] }\n",
    ] {
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
    }
}

#[test]
fn deeply_nested_arenas_reconstruct_on_an_ordinary_stack() {
    std::thread::spawn(|| {
        const DEPTH: usize = 20_000;
        let source = format!("{}value{}", "(".repeat(DEPTH), ")".repeat(DEPTH));
        let lexed = crate::syntax::lex(&source).unwrap();
        let mut nodes = vec![Node {
            kind: NodeKind::NameExpr,
            span: lexed.tokens[DEPTH].span,
            children: vec![Child::Token(DEPTH as u32)],
        }];
        let mut root = NodeId(0);
        for open in (0..DEPTH).rev() {
            let close = 2 * DEPTH - open;
            let next = NodeId(nodes.len() as u32);
            nodes.push(Node {
                kind: NodeKind::ParenExpr,
                span: Span {
                    start: lexed.tokens[open].span.start,
                    end: lexed.tokens[close].span.end,
                },
                children: vec![
                    Child::Token(open as u32),
                    Child::Node(root),
                    Child::Token(close as u32),
                ],
            });
            root = next;
        }
        let tree = SyntaxTree { nodes, root };
        assert_eq!(tree.reconstruct(&lexed, &source), source);
    })
    .join()
    .expect("syntax reconstruction fits the ordinary thread stack");
}
