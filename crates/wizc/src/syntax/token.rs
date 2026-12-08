use crate::level::Level;
use wizir::span::Span;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub struct Token {
    pub kind: TokenKind,
    #[serde(with = "wizexec::span::SpanFields")]
    pub span: Span,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, serde::Serialize)]
pub enum TokenKind {
    Whitespace,
    Newline,
    Comment,
    DocComment,

    Ident,
    Int,
    Float,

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
    Supervise,
    Resource,
    Opaque,
    Interface,
    Conform,
    // Reserved words: lexed as one kind, rejected with guidance at parse time
    Reserved,

    // Spec 08: string literal pieces.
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
    /// `<<`. A right shift is two flush `>` tokens, so nested generic closers stay two tokens ([ADR-0157]).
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
                | Self::Supervise
                | Self::Resource
                | Self::Opaque
                | Self::Interface
                | Self::Conform
                | Self::Reserved
        )
    }
}

/// Whether `text` is a keyword at any supported level, so a name that crosses packages can never be one.
pub fn keyword(text: &str) -> Option<TokenKind> {
    Level::SUPPORTED
        .iter()
        .find_map(|level| keyword_at(text, *level))
}

pub fn keyword_at(text: &str, level: Level) -> Option<TokenKind> {
    use TokenKind as T;
    if level.switches().cell_binding {
        match text {
            "cell" => return Some(T::Var),
            "var" => return Some(T::Reserved),
            _ => {}
        }
    }
    Some(match text {
        "fn" => T::Fn,
        "let" => T::Let,
        "var" => T::Var,
        "struct" => T::Struct,
        "enum" => T::Enum,
        "match" => T::Match,
        "if" => T::If,
        "else" => T::Else,
        "for" => T::For,
        "while" => T::While,
        "loop" => T::Loop,
        "in" => T::In,
        "break" => T::Break,
        "continue" => T::Continue,
        "return" => T::Return,
        "try" => T::Try,
        "import" => T::Import,
        "as" => T::As,
        "pub" => T::Pub,
        "inout" => T::Inout,
        "true" => T::True,
        "false" => T::False,
        "test" => T::Test,
        "assert" => T::Assert,
        "uses" => T::Uses,
        "effect" => T::Effect,
        "spawn" => T::Spawn,
        "scope" => T::Scope,
        "supervise" => T::Supervise,
        "resource" => T::Resource,
        "opaque" => T::Opaque,
        "interface" => T::Interface,
        "conform" => T::Conform,
        "trait" | "impl" | "actor" | "shared" | "unsafe" | "extern" | "where" | "defer" | "do"
        | "query" | "requires" | "ensures" | "spec" | "fip" | "component" => T::Reserved,
        _ => return None,
    })
}
