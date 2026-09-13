use wizc::syntax::tree::Child;

fn main() {
    let data = wizards_ink_fuzz::input();
    let source = wizards_ink_fuzz::source(&data, 0, wizards_ink_fuzz::MAX_SOURCE_BYTES);
    let lexed = wizc::syntax::lex(&source).expect("bounded source lexes within profile v1");
    let parsed = wizc::syntax::parse(&source).expect("bounded source parses within profile v1");
    assert_eq!(parsed.tree.reconstruct(&lexed, &source), source);
    assert!((parsed.tree.root.0 as usize) < parsed.tree.nodes.len());
    for node in &parsed.tree.nodes {
        assert!(node.span.end >= node.span.start);
        assert!((node.span.end as usize) <= source.len());
        for child in &node.children {
            match child {
                Child::Node(id) => assert!((id.0 as usize) < parsed.tree.nodes.len()),
                Child::Token(index) => {
                    assert!((*index as usize) < lexed.tokens.len());
                }
            }
        }
    }
}
