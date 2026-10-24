use crate::span::Span;
use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize)]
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
    While,
    Loop,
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
    Interface,
    Conform,
    // Reserved words: lexed as one kind, rejected with guidance at parse time
    Reserved,

    // String literal pieces (mode-stack lexing; see spec 08)
    StringOpen,
    StringText,
    HoleOpen,
    HoleClose,
    HoleRejected,
    FormatSpec,
    StringClose,
    StringRejected,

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
    /// `<<`. A right shift is two flush `>` tokens, so nested generic
    /// closers stay two tokens ([ADR-0157]).
    LtLt,
    Gt,
    GtEq,
    Bang,
    AmpAmp,
    PipePipe,
    Pipe,
    Caret,
    Tilde,
    PlusEq,
    MinusEq,
    StarEq,
    SlashEq,
    PercentEq,
    QuestionQuestion,
    QuestionDot,
    Question,
    /// `???`: a typed hole ([docs/design/compiler-architecture.md]).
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

impl TokenKind {
    pub fn is_word(self) -> bool {
        matches!(
            self,
            Self::Ident
                | Self::Fn
                | Self::Let
                | Self::Var
                | Self::Struct
                | Self::Enum
                | Self::Match
                | Self::If
                | Self::Else
                | Self::For
                | Self::While
                | Self::Loop
                | Self::In
                | Self::Break
                | Self::Continue
                | Self::Return
                | Self::Try
                | Self::Import
                | Self::As
                | Self::Pub
                | Self::Inout
                | Self::True
                | Self::False
                | Self::Test
                | Self::Assert
                | Self::Uses
                | Self::Effect
                | Self::Spawn
                | Self::Scope
                | Self::Resource
                | Self::Opaque
                | Self::Interface
                | Self::Conform
                | Self::Reserved
        )
    }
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
        "while" => While,
        "loop" => Loop,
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
        "interface" => Interface,
        "conform" => Conform,
        "trait" | "impl" | "actor" | "shared" | "unsafe" | "extern" | "where" | "defer" | "do"
        | "query" | "requires" | "ensures" | "spec" | "fip" | "component" | "deterministic" => {
            Reserved
        }
        _ => return None,
    })
}
