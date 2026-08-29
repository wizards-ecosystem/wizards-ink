use crate::span::Span;
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, salsa::Update)]
pub enum TokenKind {
    // Trivia (kept: the token stream is lossless)
    Whitespace,
    Newline,
    Comment,
    DocComment,

    Ident,
    Int,
    Float,

    // Keywords
    Fn,
    Let,
    Var,
    Struct,
    Enum,
    Match,
    If,
    Else,
    For,
    In,
    Break,
    Continue,
    Return,
    Try,
    Import,
    As,
    Pub,
    Inout,
    True,
    False,
    Test,
    Assert,
    Uses,
    Effect,
    Spawn,
    Scope,
    Resource,
    Opaque,
    // Reserved words: lexed as one kind, rejected with guidance at parse time
    Reserved,

    // String literal pieces (mode-stack lexing; see spec 08)
    StringOpen,
    StringText,
    HoleOpen,
    HoleClose,
    FormatSpec,
    StringClose,

    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Eq,
    EqEq,
    BangEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Bang,
    AmpAmp,
    PipePipe,
    Pipe,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    QuestionQuestion,
    QuestionDot,
    Question,
    /// `???` — a typed hole ([docs/design/compiler-architecture.md]).
    Hole,
    Arrow,
    FatArrow,
    Dot,
    DotDot,
    DotDotEq,
    Comma,
    Colon,
    Amp,
    LParen,
    RParen,
    LBracket,
    RBracket,
    LBrace,
    RBrace,

    Error,
    Eof,
}

pub fn keyword(text: &str) -> Option<TokenKind> {
    use TokenKind::*;
    Some(match text {
        "fn" => Fn,
        "let" => Let,
        "var" => Var,
        "struct" => Struct,
        "enum" => Enum,
        "match" => Match,
        "if" => If,
        "else" => Else,
        "for" => For,
        "in" => In,
        "break" => Break,
        "continue" => Continue,
        "return" => Return,
        "try" => Try,
        "import" => Import,
        "as" => As,
        "pub" => Pub,
        "inout" => Inout,
        "true" => True,
        "false" => False,
        "test" => Test,
        "assert" => Assert,
        "uses" => Uses,
        "effect" => Effect,
        "spawn" => Spawn,
        "scope" => Scope,
        "resource" => Resource,
        "opaque" => Opaque,
        "trait" | "impl" | "actor" | "shared" | "unsafe" | "extern" | "where" | "defer"
        | "while" | "do" | "loop" | "query" | "requires" | "ensures" | "spec" | "fip"
        | "component" | "deterministic" => Reserved,
        _ => return None,
    })
}
