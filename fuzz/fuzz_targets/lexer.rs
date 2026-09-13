fn main() {
    let data = wizards_ink_fuzz::input();
    let source = wizards_ink_fuzz::source(&data, 0, wizards_ink_fuzz::MAX_SOURCE_BYTES);
    let lexed = wizc::syntax::lex(&source).expect("bounded source lexes within profile v1");
    let mut cursor = 0_u32;
    for token in &lexed.tokens {
        assert_eq!(token.span.start, cursor);
        assert!(token.span.end >= token.span.start);
        assert!(source.is_char_boundary(token.span.start as usize));
        assert!(source.is_char_boundary(token.span.end as usize));
        cursor = token.span.end;
    }
    assert_eq!(cursor as usize, source.len());
}
