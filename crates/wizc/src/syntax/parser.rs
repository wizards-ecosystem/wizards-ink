use crate::diagnostics::{Applicability, Diagnostic, TextEdit};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{Child, Node, NodeId, SyntaxTree, is_trivia};

#[derive(Clone, PartialEq, Eq, Debug, salsa::Update)]
pub struct Parsed {
    pub tree: SyntaxTree,
    pub diagnostics: Vec<Diagnostic>,
    /// Spans the parser read as code because a `{` said so, and then found
    /// were not an expression. Every lexical complaint inside one is about a
    /// reading the parser has retracted ([ADR-0047]).
    pub unparsed_holes: Vec<Span>,
}

pub fn parse(source: &str, lexed: &Lexed) -> Parsed {
    let sig: Vec<usize> = lexed
        .tokens
        .iter()
        .enumerate()
        .filter(|(_, t)| !is_trivia(t.kind) && t.kind != TokenKind::Eof)
        .map(|(i, _)| i)
        .collect();
    let mut parser = Parser {
        source,
        lexed,
        sig,
        pos: 0,
        events: Vec::new(),
        diagnostics: Vec::new(),
        unparsed_holes: Vec::new(),
        nl_significant: true,
        depth: 0,
        depth_refusals: 0,
        reported_too_deep: false,
    };
    parser.module();
    let tree = build_tree(lexed, &parser.events);
    Parsed {
        tree,
        diagnostics: parser.diagnostics,
        unparsed_holes: parser.unparsed_holes,
    }
}

enum Event {
    Open { kind: NodeKind },
    Close,
    Advance,
}

struct MarkOpened {
    index: usize,
}

#[derive(Clone, Copy)]
struct MarkClosed {
    index: usize,
}

struct Parser<'s> {
    source: &'s str,
    lexed: &'s Lexed,
    sig: Vec<usize>,
    pos: usize,
    events: Vec<Event>,
    diagnostics: Vec<Diagnostic>,
    unparsed_holes: Vec<Span>,
    nl_significant: bool,
    /// How deep the tree being built is right now.
    depth: u32,
    /// Monotonic, so an enclosing construct can tell that one of its children
    /// was refused even when a nested statement starts its own diagnostic.
    depth_refusals: u32,
    /// Whether this statement has already been refused for nesting too deep.
    reported_too_deep: bool,
}

/// How deep a program may nest.
///
/// Recursive descent mirrors the source into a tree that every later pass
/// walks recursively as well, so a bound here is a bound on all of them: the
/// checker, the lowering, the formatter and both backends. Without it, a file
/// of fifty thousand open brackets is not a diagnostic but a hang, and
/// eventually a stack the compiler runs off the end of. No program a person
/// writes comes close.
const MAX_NESTING: u32 = 256;

use NodeKind::*;
use TokenKind as T;

impl<'s> Parser<'s> {
    // ---- event plumbing ----

    fn open(&mut self) -> MarkOpened {
        self.events.push(Event::Open { kind: ErrorTree });
        MarkOpened {
            index: self.events.len() - 1,
        }
    }

    fn close(&mut self, m: MarkOpened, kind: NodeKind) -> MarkClosed {
        self.events[m.index] = Event::Open { kind };
        self.events.push(Event::Close);
        MarkClosed { index: m.index }
    }

    fn open_before(&mut self, m: MarkClosed) -> MarkOpened {
        self.events.insert(m.index, Event::Open { kind: ErrorTree });
        MarkOpened { index: m.index }
    }

    fn advance(&mut self) {
        debug_assert!(self.pos < self.sig.len());
        self.events.push(Event::Advance);
        self.pos += 1;
    }

    // ---- cursor ----

    fn nth(&self, n: usize) -> TokenKind {
        self.sig
            .get(self.pos + n)
            .map_or(T::Eof, |&i| self.lexed.tokens[i].kind)
    }

    fn nth_span(&self, n: usize) -> Span {
        self.sig
            .get(self.pos + n)
            .map_or_else(|| self.cur_span(), |&i| self.lexed.tokens[i].span)
    }

    fn at(&self, kind: TokenKind) -> bool {
        self.nth(0) == kind
    }

    fn at_eof(&self) -> bool {
        self.pos >= self.sig.len()
    }

    fn eat(&mut self, kind: TokenKind) -> bool {
        if self.at(kind) {
            self.advance();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, kind: TokenKind) {
        if self.eat(kind) {
            return;
        }
        // A keyword where a name goes is the name the author meant to
        // write. Saying `expected an identifier` leaves them looking at a
        // word that plainly is one, so say which word and why — and take it,
        // so recovery keeps the surrounding construct intact.
        if kind == T::Ident && self.nth(0) != T::Ident && self.nth(0).is_word() {
            let diagnostic = self.name_keyword_diagnostic();
            self.diagnostics.push(diagnostic);
            self.advance();
            return;
        }
        // Past the nesting bound the parser is no longer reading the program
        // that was written, so every token it expects after that is about its
        // own recovery. One breach produced 113 more sentences, every one of
        // them asking for a closing paren — which is the amplification the
        // bound exists to prevent, moved from the stack into the output.
        if self.reported_too_deep {
            return;
        }
        self.err_here("expected", format!("expected {}", token_name(kind)));
    }

    fn skip_newlines(&mut self) {
        while self.at(T::Newline) {
            self.advance();
        }
    }

    fn peek_past_newlines(&self) -> TokenKind {
        let mut n = 0;
        while self.nth(n) == T::Newline {
            n += 1;
        }
        self.nth(n)
    }

    /// Whether the next line continues this one.
    fn continues_past_newlines(&self) -> bool {
        let mut ahead = 0;
        while self.nth(ahead) == T::Newline {
            ahead += 1;
        }
        continues_before(self.nth(ahead), self.flush_right_at(ahead))
    }

    /// The token `ahead` of the cursor ends flush against the next raw token.
    fn flush_right_at(&self, ahead: usize) -> bool {
        match self.sig.get(self.pos + ahead) {
            Some(&i) => self.lexed.tokens.get(i + 1).is_some_and(|t| {
                !matches!(
                    t.kind,
                    T::Whitespace | T::Newline | T::Comment | T::DocComment | T::Eof
                )
            }),
            None => false,
        }
    }

    fn at_past_newlines(&self, kind: TokenKind) -> bool {
        self.peek_past_newlines() == kind
    }

    fn cur_span(&self) -> Span {
        match self.sig.get(self.pos) {
            Some(&i) => self.lexed.tokens[i].span,
            None => {
                let end = self.source.len() as u32;
                Span::new(end, end)
            }
        }
    }

    fn cur_text(&self) -> &'s str {
        self.cur_span().text(self.source)
    }

    /// The current token starts flush against the previous raw token.
    fn flush_left(&self) -> bool {
        match self.sig.get(self.pos) {
            Some(&i) if i > 0 => !matches!(
                self.lexed.tokens[i - 1].kind,
                T::Whitespace | T::Newline | T::Comment | T::DocComment
            ),
            _ => false,
        }
    }

    /// The current token ends flush against the next raw token.
    fn flush_right(&self) -> bool {
        match self.sig.get(self.pos) {
            Some(&i) => self.lexed.tokens.get(i + 1).is_some_and(|t| {
                !matches!(
                    t.kind,
                    T::Whitespace | T::Newline | T::Comment | T::DocComment | T::Eof
                )
            }),
            None => false,
        }
    }

    // ---- diagnostics ----

    fn err_here(&mut self, code: &'static str, message: impl Into<String>) {
        // The lexer already said what is wrong with this token. Saying it
        // again in the grammar's words is two diagnostics for one character,
        // and the second one is the vaguer of the two.
        if self.at(T::Error) {
            return;
        }
        let span = self.cur_span();
        self.diagnostics
            .push(Diagnostic::error(code, span, message));
    }

    fn advance_with_error(&mut self, code: &'static str, message: impl Into<String>) -> MarkClosed {
        self.err_here(code, message);
        let m = self.open();
        if !self.at_eof() && !is_closer(self.nth(0)) {
            self.advance();
        }
        self.close(m, ErrorTree)
    }

    /// `return`, `break` and `continue`, which are expressions of type `Never`
    /// ([ADR-0045](../../../../docs/decisions/0045-never-expressions.md)) and
    /// so parse the same way in statement and in expression position.
    fn jump(&mut self) -> MarkClosed {
        let m = self.open();
        let kind = match self.nth(0) {
            T::Break => BreakStmt,
            T::Continue => ContinueStmt,
            _ => ReturnStmt,
        };
        let is_return = kind == ReturnStmt;
        self.advance();
        if is_return && !self.at(T::Newline) && !self.at(T::RBrace) && !self.at_eof() {
            self.expr(0);
        }
        self.close(m, kind)
    }

    /// What a reserved word is reserved *for*, when that is decided.
    fn decided(text: &str) -> Option<&'static str> {
        Some(match text {
            "query" => "`query fn` is memoization the compiler guarantees, decided in ADR-0035",
            "requires" | "ensures" | "spec" => {
                "contracts and ghost code are the verification dial, ADR-0036"
            }
            "fip" => "`fip` is the inferred allocation badge, ADR-0032",
            "component" => "a `component` is the foreign boundary, ADR-0026",
            "shared" => "`Shared<T>` is acyclic-by-type shared state, ADR-0032",
            "actor" => "actors arrive with `Shared<T>` in v0.3",
            "extern" => "foreign code is a `component`, not a linked symbol — ADR-0026",
            _ => return None,
        })
    }

    fn reserved_error(&mut self) -> MarkClosed {
        let diagnostic = self.reserved_diagnostic();
        self.diagnostics.push(diagnostic);
        let m = self.open();
        self.advance();
        self.close(m, ErrorTree)
    }

    fn name_keyword_diagnostic(&mut self) -> Diagnostic {
        if matches!(self.nth(0), T::Reserved | T::Opaque) {
            return self.reserved_diagnostic();
        }
        let text = self.cur_text();
        Diagnostic::error(
            "keyword-name",
            self.cur_span(),
            format!("`{text}` is a keyword and cannot be used as a name"),
        )
    }

    fn reserved_diagnostic(&mut self) -> Diagnostic {
        let text = self.cur_text();
        let span = self.cur_span();
        match text {
            "while" => Diagnostic::error("one-loop", span, "Wizzy has one loop keyword")
                .with_fixit(
                    "write `for` — a `for` with just a condition is Wizzy's while loop",
                    vec![TextEdit {
                        span,
                        replacement: "for".into(),
                    }],
                    Applicability::MachineApplicable,
                ),
            "loop" => Diagnostic::error(
                "one-loop",
                span,
                "Wizzy has one loop keyword — every loop is `for`, and a `for` with no condition never ends",
            )
            .with_fixit(
                "write `for`",
                vec![TextEdit {
                    span,
                    replacement: "for".into(),
                }],
                Applicability::MachineApplicable,
            ),
            "do" => Diagnostic::error(
                "one-loop",
                span,
                "Wizzy has one loop keyword — `do` does not exist, every loop is `for`",
            ),
            "where" => Diagnostic::error(
                "no-where-clause",
                span,
                "Wizzy has no `where` clauses — write bounds inline as `T: Ord`; match guards use `if`",
            ),
            "defer" => Diagnostic::error(
                "no-defer",
                span,
                "Wizzy has no `defer` — a resource binding is closed automatically when its scope exits",
            ),
            "trait" | "impl" => Diagnostic::error(
                "no-user-traits",
                span,
                format!(
                    "Wizzy has no `{text}` declarations — Eq, Ord, Hash, and Show are derived structurally"
                ),
            ),
            "unsafe" => Diagnostic::error(
                "no-unsafe",
                span,
                "Wizzy has no `unsafe` escape hatch — foreign authority belongs behind a component boundary",
            ),
            "opaque" => Diagnostic::error(
                "opaque-keyword",
                span,
                "`opaque` is now the representation-sealing modifier — rename this identifier before compiling",
            ),
            // A word reserved for a decided feature says which one, and where
            // the decision is written. "Reserved" alone is a dead end; this is
            // a pointer at the ADR that will deliver it.
            _ => Diagnostic::error(
                "reserved-word",
                span,
                match Self::decided(text) {
                    Some(what) => format!("`{text}` is reserved — {what}"),
                    None => format!("`{text}` is reserved for a future version of Wizzy"),
                },
            ),
        }
    }

    /// Reports one construct as deeper than the compiler will follow.
    fn too_deep(&mut self) {
        self.depth_refusals = self.depth_refusals.saturating_add(1);
        // One breach, one diagnostic. A file that nests too deep breaches the
        // bound at every level on the way down, and 492 copies of one sentence
        // is the amplification the bound exists to prevent.
        if self.reported_too_deep {
            return;
        }
        self.reported_too_deep = true;
        let span = self.cur_span();
        self.diagnostics.push(
            Diagnostic::error(
                "nesting-limit",
                span,
                // No number: the counter includes frames the reader cannot
                // see — the enclosing block, the statement's own — so any
                // figure printed here would be one they cannot count to.
                "this nests deeper than Wizzy reads",
            )
            .with_fixit(
                "give the inner part a name and use the name here",
                Vec::new(),
                Applicability::MaybeIncorrect,
            ),
        );
    }

    /// Runs `parse` one level deeper, or refuses.
    ///
    /// Refusing consumes the whole construct rather than resynchronising
    /// inside it, so one over-deep expression is one diagnostic and the items
    /// after it still parse.
    fn nested(&mut self, parse: impl FnOnce(&mut Self) -> MarkClosed) -> MarkClosed {
        self.nested_in(false, parse)
    }

    /// The same, for a construct whose brackets are `<` and `>`.
    ///
    /// Only a type knows that its angles are brackets rather than
    /// comparisons, so only a type says so.
    fn nested_in(
        &mut self,
        angles: bool,
        parse: impl FnOnce(&mut Self) -> MarkClosed,
    ) -> MarkClosed {
        if self.depth >= MAX_NESTING {
            self.too_deep();
            let m = self.open();
            self.skip_balanced(angles);
            return self.close(m, ErrorTree);
        }
        self.depth += 1;
        let closed = parse(self);
        self.depth -= 1;
        closed
    }

    /// Consumes one construct, brackets matched, leaving the closer that
    /// belongs to whoever called down here.
    ///
    /// A construct is not always one token followed by brackets — `List<Int>`
    /// and `f(x)` both start with a name — so this stops only where nothing
    /// is about to open. Stopping at the name left `<Int>` behind, and every
    /// enclosing `>` then failed in turn: one refusal became 259 diagnostics.
    fn skip_balanced(&mut self, angles: bool) {
        let opens = |kind: TokenKind| {
            matches!(kind, T::LParen | T::LBracket | T::LBrace) || (angles && kind == T::Lt)
        };
        let closes = |kind: TokenKind| {
            matches!(kind, T::RParen | T::RBracket | T::RBrace) || (angles && kind == T::Gt)
        };
        let mut open = 0u32;
        while !self.at_eof() {
            let kind = self.nth(0);
            if opens(kind) {
                open += 1;
            } else if closes(kind) {
                if open == 0 {
                    return;
                }
                open -= 1;
            }
            self.advance();
            if open == 0 && !opens(self.nth(0)) {
                return;
            }
        }
    }

    // ---- module and items ----

    fn module(&mut self) {
        let m = self.open();
        loop {
            self.skip_newlines();
            if self.at_eof() {
                break;
            }
            let before = self.pos;
            self.item();
            if !self.at(T::Newline) && !self.at_eof() {
                self.err_here("expected", "expected a newline after this item");
                self.sync_to_newline();
            }
            if self.pos == before {
                self.advance_with_error("expected-item", "expected an item");
                if self.pos == before {
                    self.advance();
                }
            }
        }
        self.close(m, Module);
    }

    fn sync_to_newline(&mut self) {
        if self.at(T::Newline) || self.at_eof() {
            return;
        }
        let m = self.open();
        while !self.at(T::Newline) && !self.at_eof() {
            self.advance();
        }
        self.close(m, ErrorTree);
    }

    fn item(&mut self) {
        let after_pub = usize::from(self.at(T::Pub));
        let has_opaque = self.nth(after_pub) == T::Opaque;
        let kind = self.nth(after_pub + usize::from(has_opaque));
        if has_opaque && !matches!(kind, T::Struct | T::Resource | T::Enum) {
            self.err_here(
                "opaque-item",
                "`opaque` seals a `struct`, `enum`, or `resource` representation",
            );
            self.sync_to_newline();
            return;
        }
        match kind {
            T::Import => self.import_item(),
            T::Struct | T::Resource => self.struct_item(),
            T::Enum => self.enum_item(),
            T::Fn => self.fn_item(),
            T::Let => self.const_item(),
            T::Test => self.test_item(),
            T::Effect => self.effect_item(),
            // A reserved word where an item goes names a whole construct Wizzy
            // does not have, so the whole construct is what is refused. Taking
            // only the word left `Foo {` to be reported as a missing newline
            // and the closing `}` as a bad item: one refusal, three sentences.
            // This is what the statement-level `while`/`loop` arm already does.
            T::Reserved => {
                let diagnostic = self.reserved_diagnostic();
                self.diagnostics.push(diagnostic);
                let m = self.open();
                self.advance();
                while !self.at(T::Newline) && !self.at(T::LBrace) && !self.at_eof() {
                    self.advance();
                }
                if self.at(T::LBrace) {
                    self.skip_balanced(false);
                }
                self.close(m, ErrorTree);
            }
            _ => {
                self.err_here(
                    "expected-item",
                    "expected an item: `import`, `struct`, `enum`, `fn`, `let`, or `test`",
                );
                self.sync_to_newline();
            }
        }
    }

    fn import_item(&mut self) {
        let m = self.open();
        self.expect(T::Import);
        self.expect(T::Ident);
        while self.at(T::Dot) {
            self.advance();
            self.expect(T::Ident);
        }
        if self.at(T::As) {
            let binding = self.open();
            self.advance();
            self.expect(T::Ident);
            self.close(binding, ImportBinding);
        }
        self.close(m, ImportItem);
    }

    fn struct_item(&mut self) {
        let m = self.open();
        self.eat(T::Pub);
        self.eat(T::Opaque);
        if !self.eat(T::Resource) {
            self.expect(T::Struct);
        }
        self.expect(T::Ident);
        if self.at(T::Lt) {
            self.generic_params();
        }
        self.expect(T::LBrace);
        loop {
            while self.at(T::Newline) || self.at(T::Comma) {
                self.advance();
            }
            if self.at(T::RBrace) || self.at_eof() {
                break;
            }
            let f = self.open();
            self.expect(T::Ident);
            self.expect(T::Colon);
            self.type_ref();
            self.close(f, FieldDef);
            if !self.at(T::Newline) && !self.at(T::Comma) && !self.at(T::RBrace) {
                self.err_here("expected", "expected a newline or `,` between fields");
                self.sync_to_newline();
            }
        }
        self.expect(T::RBrace);
        self.close(m, StructItem);
    }

    fn enum_item(&mut self) {
        let m = self.open();
        self.eat(T::Pub);
        self.eat(T::Opaque);
        self.expect(T::Enum);
        self.expect(T::Ident);
        if self.at(T::Lt) {
            self.generic_params();
        }
        self.expect(T::LBrace);
        loop {
            while self.at(T::Newline) || self.at(T::Comma) {
                self.advance();
            }
            if self.at(T::RBrace) || self.at_eof() {
                break;
            }
            let v = self.open();
            self.expect(T::Ident);
            if self.at(T::LParen) {
                self.advance();
                let saved = self.set_nl(false);
                loop {
                    self.skip_newlines();
                    if self.at(T::RParen) || self.at_eof() {
                        break;
                    }
                    self.type_ref();
                    self.skip_newlines();
                    if !self.eat(T::Comma) {
                        break;
                    }
                }
                self.expect(T::RParen);
                self.restore_nl(saved);
            }
            self.close(v, VariantDef);
            if !self.at(T::Newline) && !self.at(T::Comma) && !self.at(T::RBrace) {
                self.err_here("expected", "expected a newline or `,` between variants");
                self.sync_to_newline();
            }
        }
        self.expect(T::RBrace);
        self.close(m, EnumItem);
    }

    fn fn_item(&mut self) {
        let m = self.open();
        self.eat(T::Pub);
        self.expect(T::Fn);
        self.expect(T::Ident);
        if self.at(T::Lt) {
            self.generic_params();
        }
        self.param_list();
        if self.at_past_newlines(T::Arrow) {
            self.skip_newlines();
            self.advance();
            self.type_ref();
        }
        if self.at_past_newlines(T::Uses) {
            self.skip_newlines();
            self.uses_clause();
        }
        if self.at_past_newlines(T::LBrace) {
            self.skip_newlines();
        }
        self.block();
        self.close(m, FnItem);
    }

    fn generic_params(&mut self) {
        let m = self.open();
        self.expect(T::Lt);
        // Newlines inside the brackets are layout, not statement ends: the
        // formatter breaks a long parameter list across lines, and what it
        // writes has to be readable back.
        let saved = self.set_nl(false);
        loop {
            self.skip_newlines();
            let p = self.open();
            self.expect(T::Ident);
            if self.eat(T::Colon) {
                loop {
                    self.expect(T::Ident);
                    if !self.eat(T::Plus) {
                        break;
                    }
                }
            }
            self.close(p, GenericParam);
            if !self.eat(T::Comma) {
                break;
            }
            self.skip_newlines();
            if self.at(T::Gt) {
                break;
            }
        }
        self.skip_newlines();
        self.expect(T::Gt);
        self.restore_nl(saved);
        self.close(m, GenericParamList);
    }

    fn param_list(&mut self) {
        let m = self.open();
        self.expect(T::LParen);
        let saved = self.set_nl(false);
        loop {
            self.skip_newlines();
            if self.at(T::RParen) || self.at_eof() {
                break;
            }
            let p = self.open();
            self.pattern();
            self.expect(T::Colon);
            self.eat(T::Inout);
            self.type_ref();
            if self.eat(T::Eq) {
                self.skip_newlines();
                self.expr(0);
            }
            self.close(p, Param);
            self.skip_newlines();
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::RParen);
        self.restore_nl(saved);
        self.close(m, ParamList);
    }

    fn uses_clause(&mut self) {
        let m = self.open();
        self.expect(T::Uses);
        loop {
            self.effect_path();
            if !self.eat(T::Comma) {
                break;
            }
            self.skip_newlines();
        }
        self.close(m, UsesClause);
    }

    fn effect_path(&mut self) {
        let e = self.open();
        self.expect(T::Ident);
        while self.at(T::Dot) {
            self.advance();
            self.expect(T::Ident);
        }
        self.close(e, EffectPath);
    }

    /// `effect ai` — a module declaring an effect its primitives carry. The
    /// compiler has no built-in effect list (docs/design/effects.md).
    fn effect_item(&mut self) {
        let m = self.open();
        self.eat(T::Pub);
        self.expect(T::Effect);
        self.effect_path();
        self.close(m, EffectItem);
    }

    /// The effect row of a function *type*. A bare row is one effect; more than
    /// one is parenthesised, because a bare comma here cannot be told from the
    /// comma between two parameters.
    fn type_uses_row(&mut self) {
        let m = self.open();
        self.expect(T::Uses);
        if self.eat(T::LParen) {
            let saved = self.set_nl(false);
            loop {
                self.skip_newlines();
                if self.at(T::RParen) || self.at_eof() {
                    break;
                }
                self.effect_path();
                self.skip_newlines();
                if !self.eat(T::Comma) {
                    break;
                }
            }
            self.expect(T::RParen);
            self.restore_nl(saved);
        } else {
            self.effect_path();
        }
        self.close(m, UsesClause);
    }

    fn const_item(&mut self) {
        let m = self.open();
        self.eat(T::Pub);
        self.expect(T::Let);
        self.expect(T::Ident);
        if self.eat(T::Colon) {
            self.type_ref();
        }
        self.expect(T::Eq);
        self.skip_newlines();
        self.expr(0);
        self.close(m, ConstItem);
    }

    fn test_item(&mut self) {
        let m = self.open();
        self.expect(T::Test);
        if self.at(T::StringOpen) {
            self.string_expr();
        } else {
            self.err_here("expected", "expected a test name string");
        }
        if self.at_past_newlines(T::LBrace) {
            self.skip_newlines();
        }
        self.block();
        self.close(m, TestItem);
    }

    // ---- statements ----

    fn block(&mut self) -> MarkClosed {
        self.nested(Self::block_inner)
    }

    fn block_inner(&mut self) -> MarkClosed {
        let m = self.open();
        self.expect(T::LBrace);
        let saved = self.set_nl(true);
        loop {
            self.skip_newlines();
            if self.at(T::RBrace) || self.at_eof() {
                break;
            }
            let before = self.pos;
            self.stmt();
            if !self.at(T::Newline) && !self.at(T::RBrace) && !self.at_eof() {
                self.err_here("expected", "expected a newline to end the statement");
                self.sync_stmt();
            }
            if self.pos == before {
                self.sync_stmt();
                if self.pos == before {
                    self.advance();
                }
            }
        }
        self.expect(T::RBrace);
        self.restore_nl(saved);
        self.close(m, Block)
    }

    fn sync_stmt(&mut self) {
        if self.at(T::Newline) || self.at(T::RBrace) || self.at_eof() {
            return;
        }
        let m = self.open();
        while !self.at(T::Newline) && !self.at(T::RBrace) && !self.at_eof() {
            self.advance();
        }
        self.close(m, ErrorTree);
    }

    fn stmt(&mut self) {
        // Each statement is judged on its own: one that nests too deep says so
        // once, and says nothing about the next.
        self.reported_too_deep = false;
        match self.nth(0) {
            T::Let | T::Var => self.let_stmt(),
            T::For => self.for_stmt(),
            T::Break | T::Continue | T::Return => {
                self.jump();
            }
            T::Assert => {
                let m = self.open();
                self.advance();
                self.expr(0);
                if self.eat(T::Comma) {
                    self.skip_newlines();
                    self.expr(0);
                }
                self.close(m, AssertStmt);
            }
            // `while` and `loop` are `for` with and without a condition. The
            // word is wrong and the loop is not, so the diagnostic is the whole
            // of the damage: parsing it as anything else turns one mistake into
            // a paragraph of them.
            T::Reserved if matches!(self.cur_text(), "while" | "loop") => {
                let diagnostic = self.reserved_diagnostic();
                self.diagnostics.push(diagnostic);
                let m = self.open();
                self.advance();
                self.for_rest(m);
            }
            // `do` is a shape Wizzy does not have, so there is nothing to
            // read it as. Every other reserved word is one somebody meant as
            // a name, and falls through to be read as one.
            T::Reserved if self.cur_text() == "do" => {
                self.reserved_error();
            }
            _ => self.expr_or_assign_stmt(),
        }
    }

    fn let_stmt(&mut self) {
        let m = self.open();
        self.advance();
        self.pattern();
        if self.eat(T::Colon) {
            self.type_ref();
        }
        self.expect(T::Eq);
        self.skip_newlines();
        self.expr(0);
        self.close(m, LetStmt);
    }

    fn for_stmt(&mut self) {
        let m = self.open();
        self.expect(T::For);
        self.for_rest(m);
    }

    fn for_rest(&mut self, m: MarkOpened) {
        if self.at(T::LBrace) {
            self.block();
        } else if self.for_is_iteration() {
            let inout = self.eat(T::Inout);
            self.pattern();
            self.expect(T::In);
            if inout {
                if self.at(T::Amp) {
                    if !self.flush_right() {
                        self.err_here(
                            "amp-spacing",
                            "`&` must be flush against the collection it mutates",
                        );
                    }
                    self.advance();
                } else {
                    self.err_here(
                        "inout-needs-ref",
                        "mutating iteration needs `&` before its collection place",
                    );
                }
            }
            self.expr(0);
            self.block();
        } else {
            self.expr(0);
            self.block();
        }
        self.close(m, ForStmt);
    }

    /// Whether this `for` walks something, rather than testing a condition.
    ///
    /// A reserved word counts as a name: `expect(T::Ident)` takes one and
    /// reports it, so refusing to see one here sent `for spec in xs` down the
    /// condition branch and produced a type error about a loop that is not a
    /// condition and two complaints about a name the reader was told is
    /// reserved.
    fn for_is_iteration(&self) -> bool {
        let mut depth = 0_u32;
        let mut n = 0;
        loop {
            match self.nth(n) {
                T::LParen | T::LBracket => depth += 1,
                T::RParen | T::RBracket => depth = depth.saturating_sub(1),
                T::In if depth == 0 => return true,
                T::LBrace if depth == 0 => return false,
                T::Eof => return false,
                _ => {}
            }
            n += 1;
        }
    }

    fn expr_or_assign_stmt(&mut self) {
        let m = self.open();
        self.expr(0);
        if matches!(
            self.nth(0),
            T::Eq | T::PlusEq | T::MinusEq | T::StarEq | T::SlashEq | T::PercentEq
        ) {
            self.advance();
            self.skip_newlines();
            self.expr(0);
            self.close(m, AssignStmt);
        } else {
            self.close(m, ExprStmt);
        }
    }

    // ---- expressions ----

    fn set_nl(&mut self, significant: bool) -> bool {
        std::mem::replace(&mut self.nl_significant, significant)
    }

    fn restore_nl(&mut self, saved: bool) {
        self.nl_significant = saved;
    }

    fn expr(&mut self, min_bp: u8) -> MarkClosed {
        self.nested(|me| me.expr_inner(min_bp))
    }

    fn expr_inner(&mut self, min_bp: u8) -> MarkClosed {
        // A chain leans left rather than recursing, so its links have to be
        // counted rather than accumulated by the call stack — but into the same
        // counter, because tree depth is what the bound is about and both add
        // to it. Two counters bounded at 256 each let a legal 256 × 256 through:
        // 250 chained links inside 200 nested parens is a tree 50,455 deep, and
        // every pass after the parser walked it off the end of the stack with no
        // diagnostic at all.
        let entry = self.depth;
        let closed = self.expr_chain(min_bp);
        self.depth = entry;
        closed
    }

    fn expr_chain(&mut self, min_bp: u8) -> MarkClosed {
        let mut lhs = self.expr_atom();
        let mut lhs_is_cmp = false;
        let chain_depth = self.depth;
        let mut refused = None;
        loop {
            if refused.is_none() && self.depth >= MAX_NESTING {
                self.too_deep();
                refused = Some(self.open_before(lhs));
                self.depth = chain_depth;
            }
            if self.nl_significant {
                if self.at(T::Newline) {
                    if self.continues_past_newlines() {
                        self.skip_newlines();
                    } else {
                        break;
                    }
                }
            } else {
                self.skip_newlines();
            }

            let k = self.nth(0);
            match k {
                T::Dot | T::QuestionDot if POSTFIX_BP >= min_bp => {
                    if refused.is_some() {
                        self.advance();
                        self.skip_newlines();
                        self.member_name();
                    } else {
                        self.depth += 1;
                        let m = self.open_before(lhs);
                        self.advance();
                        self.skip_newlines();
                        self.member_name();
                        lhs = self.close(m, FieldExpr);
                    }
                    lhs_is_cmp = false;
                }
                T::LParen if POSTFIX_BP >= min_bp => {
                    if refused.is_some() {
                        self.arg_list();
                    } else {
                        self.depth += 1;
                        let m = self.open_before(lhs);
                        self.arg_list();
                        lhs = self.close(m, CallExpr);
                    }
                    lhs_is_cmp = false;
                }
                T::Lt if POSTFIX_BP >= min_bp && self.type_application_ahead() => {
                    if refused.is_some() {
                        self.type_arg_list();
                        self.arg_list();
                    } else {
                        self.depth += 1;
                        let m = self.open_before(lhs);
                        self.type_arg_list();
                        self.arg_list();
                        lhs = self.close(m, CallExpr);
                    }
                    lhs_is_cmp = false;
                }
                T::LBracket if POSTFIX_BP >= min_bp => {
                    let m = if refused.is_none() {
                        self.depth += 1;
                        Some(self.open_before(lhs))
                    } else {
                        None
                    };
                    self.advance();
                    let saved = self.set_nl(false);
                    self.skip_newlines();
                    self.expr(0);
                    self.skip_newlines();
                    self.expect(T::RBracket);
                    self.restore_nl(saved);
                    if let Some(m) = m {
                        lhs = self.close(m, IndexExpr);
                    }
                    lhs_is_cmp = false;
                }
                T::Question => {
                    self.err_here(
                        "bare-question",
                        "`?` marks an optional type; in an expression use `??`, `?.`, or prefix `try`",
                    );
                    let m = refused.is_none().then(|| self.open_before(lhs));
                    self.advance();
                    if !self.at_eof() && !is_closer(self.nth(0)) {
                        self.expr(0);
                    }
                    if let Some(m) = m {
                        lhs = self.close(m, ErrorTree);
                    }
                    lhs_is_cmp = false;
                }
                _ => {
                    if k == T::Gt && self.nth(1) == T::Gt && self.flush_right() {
                        let span = Span::new(self.cur_span().start, self.nth_span(1).end);
                        self.diagnostics.push(Diagnostic::error(
                            "no-bitwise-operators",
                            span,
                            "`>>` is permanently unavailable; use the named `Int.shr` function",
                        ));
                        let m = refused.is_none().then(|| self.open_before(lhs));
                        self.advance();
                        self.advance();
                        self.skip_newlines();
                        self.expr(8);
                        if let Some(m) = m {
                            lhs = self.close(m, ErrorTree);
                        }
                        lhs_is_cmp = false;
                        continue;
                    }
                    let Some((l_bp, r_bp)) = infix_bp(k) else {
                        break;
                    };
                    if l_bp < min_bp {
                        break;
                    }
                    if is_cmp(k) && lhs_is_cmp {
                        self.err_here(
                            "comparison-chain",
                            "comparison operators do not chain — write `a < b && b < c`",
                        );
                    }
                    if k == T::Minus && !self.flush_left() && self.flush_right() {
                        self.err_here(
                            "ambiguous-minus",
                            "`-` flush against its right operand only reads as negation — \
                             write `a - b` for subtraction, or start a new line",
                        );
                    }
                    let m = if refused.is_none() {
                        self.depth += 1;
                        Some(self.open_before(lhs))
                    } else {
                        None
                    };
                    self.advance();
                    self.skip_newlines();
                    self.expr(r_bp);
                    if let Some(m) = m {
                        lhs = self.close(
                            m,
                            if matches!(k, T::DotDot | T::DotDotEq) {
                                RangeExpr
                            } else {
                                BinaryExpr
                            },
                        );
                    }
                    lhs_is_cmp = is_cmp(k);
                }
            }
        }
        match refused {
            Some(m) => self.close(m, ErrorTree),
            None => lhs,
        }
    }

    fn expr_atom(&mut self) -> MarkClosed {
        match self.nth(0) {
            T::Int | T::Float | T::True | T::False => {
                let m = self.open();
                self.advance();
                self.close(m, LiteralExpr)
            }
            T::Ident => {
                let m = self.open();
                self.advance();
                self.close(m, NameExpr)
            }
            T::Hole => {
                let m = self.open();
                self.advance();
                self.close(m, HoleExpr)
            }
            T::Question => self.advance_with_error(
                "bare-question",
                "`?` marks an optional type; in an expression use `??`, `?.`, or prefix `try`",
            ),
            T::StringOpen => self.string_expr(),
            T::LParen => self.paren_or_tuple(),
            T::LBracket => self.list_or_map(),
            T::LBrace => self.block(),
            T::If => self.if_expr(),
            T::Match => self.match_expr(),
            T::Fn => self.closure_expr(),
            T::Try => self.try_expr(),
            T::Spawn => self.spawn_expr(),
            T::Scope => self.scope_expr(),
            T::Minus | T::Bang => {
                let m = self.open();
                if !self.flush_right() {
                    let op = self.cur_text().to_string();
                    self.err_here(
                        "prefix-spacing",
                        format!("prefix `{op}` must be flush against its operand"),
                    );
                }
                self.advance();
                self.expr(PREFIX_BP);
                self.close(m, UnaryExpr)
            }
            // A word held for a future feature is one somebody meant as a
            // name, and the parser takes it as a name where one is declared.
            // Reading it as one here too is what lets `where + 1` stay a
            // single expression instead of splitting into two statements and
            // three more diagnostics. A loop keyword is nobody's variable, so
            // it stays an error tree.
            T::Reserved | T::Opaque => {
                let text = self.cur_text().to_string();
                let is_loop = matches!(text.as_str(), "while" | "loop" | "do");
                let diagnostic = self.reserved_diagnostic();
                self.diagnostics.push(diagnostic);
                let m = self.open();
                self.advance();
                if matches!(text.as_str(), "defer" | "unsafe")
                    && !self.at(T::Newline)
                    && !self.at(T::RBrace)
                    && !self.at_eof()
                {
                    self.expr(PREFIX_BP);
                    self.close(m, ErrorTree)
                } else {
                    self.close(m, if is_loop { ErrorTree } else { NameExpr })
                }
            }
            T::Return | T::Break | T::Continue => self.jump(),
            _ => self.advance_with_error("expected-expression", "expected an expression"),
        }
    }

    fn paren_or_tuple(&mut self) -> MarkClosed {
        let m = self.open();
        self.advance();
        let saved = self.set_nl(false);
        self.skip_newlines();
        if self.at(T::RParen) {
            self.advance();
            self.restore_nl(saved);
            return self.close(m, TupleExpr);
        }
        self.expr(0);
        self.skip_newlines();
        let mut is_tuple = false;
        while self.eat(T::Comma) {
            is_tuple = true;
            self.skip_newlines();
            if self.at(T::RParen) {
                break;
            }
            self.expr(0);
            self.skip_newlines();
        }
        self.expect(T::RParen);
        self.restore_nl(saved);
        self.close(m, if is_tuple { TupleExpr } else { ParenExpr })
    }

    fn member_name(&mut self) {
        if self.at(T::Var) {
            self.advance();
        } else {
            self.expect(T::Ident);
        }
    }

    fn list_or_map(&mut self) -> MarkClosed {
        let m = self.open();
        self.advance();
        let saved = self.set_nl(false);
        self.skip_newlines();
        if self.at(T::Colon) {
            self.err_here(
                "empty-map-literal",
                "the empty-map literal `[:]` was removed — write `Map<K, V>()` with the key and value types",
            );
            self.advance();
            self.expect(T::RBracket);
            self.restore_nl(saved);
            return self.close(m, MapExpr);
        }
        if self.at(T::RBracket) {
            self.advance();
            self.restore_nl(saved);
            return self.close(m, ListExpr);
        }
        let first = self.expr(0);
        self.skip_newlines();
        if self.at(T::Colon) {
            let e = self.open_before(first);
            self.advance();
            self.skip_newlines();
            self.expr(0);
            self.close(e, MapEntry);
            self.skip_newlines();
            while self.eat(T::Comma) {
                self.skip_newlines();
                if self.at(T::RBracket) {
                    break;
                }
                let e = self.open();
                self.expr(0);
                self.expect(T::Colon);
                self.skip_newlines();
                self.expr(0);
                self.close(e, MapEntry);
                self.skip_newlines();
            }
            self.expect(T::RBracket);
            self.restore_nl(saved);
            return self.close(m, MapExpr);
        }
        while self.eat(T::Comma) {
            self.skip_newlines();
            if self.at(T::RBracket) {
                break;
            }
            self.expr(0);
            self.skip_newlines();
        }
        self.expect(T::RBracket);
        self.restore_nl(saved);
        self.close(m, ListExpr)
    }

    fn arg_list(&mut self) {
        let m = self.open();
        self.expect(T::LParen);
        let saved = self.set_nl(false);
        loop {
            self.skip_newlines();
            if self.at(T::RParen) || self.at_eof() {
                break;
            }
            let a = self.open();
            // A label is a name, so a reserved word in that position is the
            // same mistake as one in a field declaration and gets the same
            // answer rather than being parsed as an expression.
            if matches!(self.nth(0), T::Ident | T::Reserved | T::Opaque) && self.nth(1) == T::Colon
            {
                if matches!(self.nth(0), T::Reserved | T::Opaque) {
                    let diagnostic = self.reserved_diagnostic();
                    self.diagnostics.push(diagnostic);
                }
                self.advance();
                self.advance();
                self.skip_newlines();
            }
            if self.at(T::Amp) {
                let r = self.open();
                if !self.flush_right() {
                    self.err_here(
                        "amp-spacing",
                        "`&` must be flush against the argument it mutates",
                    );
                }
                self.advance();
                self.expr(POSTFIX_BP);
                self.close(r, RefExpr);
            } else {
                self.expr(0);
            }
            self.close(a, Arg);
            self.skip_newlines();
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::RParen);
        self.restore_nl(saved);
        self.close(m, ArgList);
    }

    fn if_expr(&mut self) -> MarkClosed {
        let refusals = self.depth_refusals;
        let m = self.open();
        self.expect(T::If);
        self.expr(0);
        self.block();
        // `else` on its own line is an error — spec/01's continuation list is
        // "if and only if", and none of its rules reaches across to an `else`.
        // But refusing to *read* it is what turned one mistake into four: the
        // `if` lost its else branch and was blamed for producing no value, the
        // else body was swallowed by statement recovery, and the function's own
        // closing brace ended up reparented to the module. Say it once, take
        // it, and read the rest of the program.
        if !self.at(T::Else) && self.at_past_newlines(T::Else) {
            let after_block = self.cur_span().start;
            self.skip_newlines();
            let at_else = self.cur_span();
            self.diagnostics.push(
                Diagnostic::error(
                    "else-on-its-own-line",
                    at_else,
                    "`else` continues the line its `}` is on — write `} else {`",
                )
                .with_fixit(
                    "bring it up to the closing brace",
                    vec![TextEdit {
                        span: Span::new(after_block, at_else.start),
                        replacement: " ".into(),
                    }],
                    Applicability::MachineApplicable,
                ),
            );
        }
        if self.at(T::Else) {
            self.advance();
            if self.at(T::If) {
                // `else if` is one more level of tree, so it counts as one:
                // recursing straight back in walked past the bound, and a
                // long chain of them overflowed a stack the CLI happens to
                // make large and a library caller does not.
                if self.depth_refusals != refusals {
                    self.refuse_if_chain();
                } else if self.depth >= MAX_NESTING - 1 {
                    self.too_deep();
                    self.refuse_if_chain();
                } else {
                    self.nested(Self::if_expr);
                }
            } else {
                self.block();
            }
        }
        self.close(
            m,
            if self.depth_refusals == refusals {
                IfExpr
            } else {
                ErrorTree
            },
        )
    }

    fn refuse_if_chain(&mut self) -> MarkClosed {
        let m = self.open();
        let outer_depth = std::mem::replace(&mut self.depth, 0);
        loop {
            self.expect(T::If);
            self.expr(0);
            self.block();
            if !self.at(T::Else) && self.at_past_newlines(T::Else) {
                self.skip_newlines();
            }
            if !self.eat(T::Else) {
                break;
            }
            if !self.at(T::If) {
                self.block();
                break;
            }
        }
        self.depth = outer_depth;
        self.close(m, ErrorTree)
    }

    fn match_expr(&mut self) -> MarkClosed {
        let m = self.open();
        self.expect(T::Match);
        self.expr(0);
        self.expect(T::LBrace);
        let saved = self.set_nl(true);
        loop {
            while self.at(T::Newline) || self.at(T::Comma) {
                self.advance();
            }
            if self.at(T::RBrace) || self.at_eof() {
                break;
            }
            let before = self.pos;
            self.match_arm();
            if !self.at(T::Newline) && !self.at(T::Comma) && !self.at(T::RBrace) && !self.at_eof() {
                self.err_here("expected", "expected a newline or `,` between match arms");
                self.sync_stmt();
            }
            if self.pos == before {
                self.advance();
            }
        }
        self.expect(T::RBrace);
        self.restore_nl(saved);
        self.close(m, MatchExpr)
    }

    fn match_arm(&mut self) {
        let m = self.open();
        self.pattern();
        if self.at(T::If) {
            let g = self.open();
            self.advance();
            self.expr(0);
            self.close(g, MatchGuard);
        }
        self.expect(T::FatArrow);
        self.skip_newlines();
        if self.at(T::LBrace) {
            self.block();
        } else {
            self.expr(0);
        }
        self.close(m, MatchArm);
    }

    fn closure_expr(&mut self) -> MarkClosed {
        let m = self.open();
        self.expect(T::Fn);
        let p = self.open();
        self.expect(T::LParen);
        let saved = self.set_nl(false);
        loop {
            self.skip_newlines();
            if self.at(T::RParen) || self.at_eof() {
                break;
            }
            let param = self.open();
            self.pattern();
            if self.eat(T::Colon) {
                self.type_ref();
            }
            self.close(param, Param);
            self.skip_newlines();
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::RParen);
        self.restore_nl(saved);
        self.close(p, ParamList);
        if self.at(T::Arrow) {
            self.advance();
            self.type_ref();
        }
        self.block();
        self.close(m, ClosureExpr)
    }

    /// `spawn expr` starts a green thread and hands back its `Task`.
    fn spawn_expr(&mut self) -> MarkClosed {
        let m = self.open();
        self.expect(T::Spawn);
        if self.at(T::Newline) || self.at_eof() {
            self.err_here(
                "spawn-newline",
                "`spawn` needs its expression on the same line",
            );
        } else {
            self.expr(0);
        }
        self.close(m, SpawnExpr)
    }

    /// A structured scope, optionally checked for schedule independence.
    fn scope_expr(&mut self) -> MarkClosed {
        let m = self.open();
        self.expect(T::Scope);
        if self.at(T::Reserved) && self.cur_text() == "deterministic" {
            self.advance();
        }
        self.block();
        self.close(m, ScopeExpr)
    }

    fn try_expr(&mut self) -> MarkClosed {
        let m = self.open();
        self.expect(T::Try);
        if self.at(T::Newline) || self.at_eof() {
            self.err_here("try-newline", "`try` needs its operand on the same line");
        } else {
            // Unary level ([ADR-0043](../../../../docs/decisions/0043-try-precedence.md)):
            // tighter than every binary operator, looser than every postfix
            // one, so a chain is still marked once and `a + try f()` reads as
            // written.
            self.expr(PREFIX_BP);
        }
        self.close(m, TryExpr)
    }

    /// A hole whose contents are not an expression.
    ///
    /// The lexer has already read them as code, so the diagnostics under this
    /// point are about a program the author never wrote. They are replaced by
    /// one that names the brace, and the cursor skips to the hole's own close
    /// — which the lexer matched, so nested holes are counted rather than
    /// escaped from. That keeps the mistake inside the string instead of
    /// ending the call the string sits in
    /// ([ADR-0047](../../../../docs/decisions/0047-diagnostics-are-answerable.md)).
    fn unparsed_hole(&mut self, brace: Span, before: usize) {
        self.diagnostics.truncate(before);
        // The lexer cannot close the enclosing string while a hole is open,
        // so the only `"` this can meet belongs to a string nested inside the
        // hole, and stopping there would leave the rest of it unread.
        let mut depth = 0u32;
        while !self.at_eof() {
            match self.nth(0) {
                T::HoleOpen => depth += 1,
                T::HoleClose if depth == 0 => break,
                T::HoleClose => depth -= 1,
                _ => {}
            }
            self.advance();
        }
        // Both braces are text, so both double. Where the lexer never found a
        // close there is nothing to double, and the opening one is the whole
        // repair.
        let mut edits = vec![TextEdit {
            span: brace,
            replacement: "{{".into(),
        }];
        if self.at(T::HoleClose) {
            edits.push(TextEdit {
                span: self.cur_span(),
                replacement: "}}".into(),
            });
        }
        self.diagnostics.push(
            Diagnostic::error(
                "unparsed-hole",
                brace,
                "this `{` opens an interpolation hole, and what follows is not an expression",
            )
            .with_fixit(
                "write `{{` and `}}` for literal braces",
                edits,
                Applicability::MaybeIncorrect,
            ),
        );
        // Only a hole whose close was found is claimed as text. Running to the
        // end of the file means the boundary was never seen, and the lexer's
        // own complaint about it is the useful one.
        if self.at(T::HoleClose) {
            self.unparsed_holes
                .push(Span::new(brace.start, self.cur_span().start));
        }
    }

    fn string_expr(&mut self) -> MarkClosed {
        let m = self.open();
        self.expect(T::StringOpen);
        loop {
            match self.nth(0) {
                T::StringText => self.advance(),
                T::HoleOpen => {
                    let h = self.open();
                    let brace = self.cur_span();
                    self.advance();
                    let saved = self.set_nl(false);
                    let before = self.diagnostics.len();
                    self.expr(0);
                    if self.at(T::FormatSpec) {
                        self.advance();
                    }
                    // Reaching the close means the contents were an expression,
                    // typos and all, and their own diagnostics are the better
                    // ones. Not reaching it means the `{` was read as code and
                    // everything under it is about a program nobody wrote.
                    if !self.at(T::HoleClose) {
                        self.unparsed_hole(brace, before);
                    }
                    self.expect(T::HoleClose);
                    self.restore_nl(saved);
                    self.close(h, StringHole);
                }
                T::StringClose => {
                    self.advance();
                    break;
                }
                _ => break,
            }
        }
        self.close(m, StringExpr)
    }

    // ---- patterns ----

    fn pattern(&mut self) -> MarkClosed {
        self.nested(Self::pattern_inner)
    }

    /// How many tokens the signed integer at `n` takes, or zero.
    ///
    /// A pattern has nothing to subtract from, so a `-` here is the number's
    /// sign. Reading it as anything else is why `match t { -5..=5 => .. }`
    /// used to be a syntax error in a language whose `Int` is signed.
    fn signed_int_width(&self, n: usize) -> usize {
        match (self.nth(n), self.nth(n + 1)) {
            (T::Int, _) => 1,
            (T::Minus, T::Int) => 2,
            _ => 0,
        }
    }

    fn signed_int(&mut self) {
        self.eat(T::Minus);
        self.expect(T::Int);
    }

    fn pattern_inner(&mut self) -> MarkClosed {
        let lhs = self.pat_atom();
        if self.at(T::Pipe) {
            let m = self.open_before(lhs);
            while self.eat(T::Pipe) {
                self.skip_newlines();
                self.pat_atom();
            }
            return self.close(m, OrPat);
        }
        lhs
    }

    fn pat_atom(&mut self) -> MarkClosed {
        match self.nth(0) {
            _ if self.signed_int_width(0) > 0 => {
                let m = self.open();
                let after = self.signed_int_width(0);
                let ranged = matches!(self.nth(after), T::DotDot | T::DotDotEq);
                self.signed_int();
                if ranged {
                    self.advance();
                    self.signed_int();
                    return self.close(m, RangePat);
                }
                self.close(m, LiteralPat)
            }
            T::True | T::False => {
                let m = self.open();
                self.advance();
                self.close(m, LiteralPat)
            }
            T::StringOpen => {
                let m = self.open();
                self.string_expr();
                self.close(m, LiteralPat)
            }
            T::LParen => {
                let m = self.open();
                self.advance();
                let saved = self.set_nl(false);
                loop {
                    self.skip_newlines();
                    if self.at(T::RParen) || self.at_eof() {
                        break;
                    }
                    self.pattern();
                    self.skip_newlines();
                    if !self.eat(T::Comma) {
                        break;
                    }
                }
                self.expect(T::RParen);
                self.restore_nl(saved);
                self.close(m, TuplePat)
            }
            T::Ident => {
                let m = self.open();
                self.advance();
                while self.at(T::Dot) {
                    self.advance();
                    self.expect(T::Ident);
                }
                if self.at(T::LParen) {
                    self.pat_arg_list();
                }
                self.close(m, PathPat)
            }
            // A reserved word binds, like the name it plainly is. As an
            // error tree it vanished from the pattern instead, so
            // `for (spec, b) in pairs` destructured a one-element tuple.
            T::Reserved | T::Opaque => {
                let diagnostic = self.reserved_diagnostic();
                self.diagnostics.push(diagnostic);
                let m = self.open();
                self.advance();
                self.close(m, PathPat)
            }
            _ => self.advance_with_error("expected-pattern", "expected a pattern"),
        }
    }

    fn pat_arg_list(&mut self) {
        let m = self.open();
        self.expect(T::LParen);
        let saved = self.set_nl(false);
        loop {
            self.skip_newlines();
            if self.at(T::RParen) || self.at_eof() {
                break;
            }
            if self.at(T::DotDot) {
                let r = self.open();
                self.advance();
                self.close(r, RestPat);
            } else {
                let a = self.open();
                if matches!(self.nth(0), T::Ident | T::Reserved | T::Opaque)
                    && self.nth(1) == T::Colon
                {
                    if matches!(self.nth(0), T::Reserved | T::Opaque) {
                        let diagnostic = self.reserved_diagnostic();
                        self.diagnostics.push(diagnostic);
                    }
                    self.advance();
                    self.advance();
                    self.skip_newlines();
                    self.pattern();
                } else {
                    self.pattern();
                }
                self.close(a, PatArg);
            }
            self.skip_newlines();
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.expect(T::RParen);
        self.restore_nl(saved);
        self.close(m, PatArgList);
    }

    // ---- types ----

    fn type_ref(&mut self) -> MarkClosed {
        self.nested_in(true, Self::type_ref_inner)
    }

    fn type_ref_inner(&mut self) -> MarkClosed {
        let mut ty = match self.nth(0) {
            T::Fn => {
                let m = self.open();
                self.advance();
                self.expect(T::LParen);
                let saved = self.set_nl(false);
                loop {
                    self.skip_newlines();
                    if self.at(T::RParen) || self.at_eof() {
                        break;
                    }
                    self.type_ref();
                    self.skip_newlines();
                    if !self.eat(T::Comma) {
                        break;
                    }
                }
                self.expect(T::RParen);
                self.restore_nl(saved);
                if self.at(T::Arrow) {
                    self.advance();
                    self.type_ref();
                }
                if self.at(T::Uses) {
                    self.type_uses_row();
                }
                self.close(m, FnType)
            }
            T::LParen => {
                let m = self.open();
                self.advance();
                let saved = self.set_nl(false);
                loop {
                    self.skip_newlines();
                    if self.at(T::RParen) || self.at_eof() {
                        break;
                    }
                    self.type_ref();
                    self.skip_newlines();
                    if !self.eat(T::Comma) {
                        break;
                    }
                }
                self.expect(T::RParen);
                self.restore_nl(saved);
                self.close(m, TupleType)
            }
            T::Ident => {
                let m = self.open();
                self.advance();
                while self.at(T::Dot) {
                    self.advance();
                    self.expect(T::Ident);
                }
                if self.at(T::Lt) {
                    self.type_arg_list();
                }
                self.close(m, PathType)
            }
            T::Reserved | T::Opaque => self.reserved_error(),
            _ => self.advance_with_error("expected-type", "expected a type"),
        };
        while self.eat(T::Question) {
            let optional = self.open_before(ty);
            ty = self.close(optional, OptionalType);
        }
        if self.at(T::QuestionQuestion) {
            self.err_here(
                "optional-type-nesting",
                "`??` is the or-else operator, not two optional-type suffixes — write the outer layer as `Option<T?>`",
            );
            self.advance();
        }
        ty
    }

    /// Whether the current `<...>(` is the call suffix rather than comparison.
    ///
    /// The speculative read uses the type parser itself, so expression and type
    /// application cannot grow subtly different grammars. Every parser mutation is
    /// restored before the real parse.
    fn type_application_ahead(&mut self) -> bool {
        if !self.at(T::Lt) {
            return false;
        }
        let pos = self.pos;
        let events = self.events.len();
        let diagnostics = self.diagnostics.len();
        let nl_significant = self.nl_significant;
        let depth = self.depth;
        let depth_refusals = self.depth_refusals;
        let reported_too_deep = self.reported_too_deep;

        self.type_arg_list();
        let valid = self.diagnostics.len() == diagnostics
            && self.depth_refusals == depth_refusals
            && self.at(T::LParen);

        self.pos = pos;
        self.events.truncate(events);
        self.diagnostics.truncate(diagnostics);
        self.nl_significant = nl_significant;
        self.depth = depth;
        self.depth_refusals = depth_refusals;
        self.reported_too_deep = reported_too_deep;
        valid
    }

    fn type_arg_list(&mut self) -> MarkClosed {
        let m = self.open();
        self.expect(T::Lt);
        let saved = self.set_nl(false);
        loop {
            self.skip_newlines();
            if self.at_eof() {
                break;
            }
            // `Foo<>` is one refusal. Reading the `>` as a type consumed it,
            // and then the list had no closer either — two sentences for one
            // mistake. `>` is a closing bracket only here, so the guard is
            // here rather than in `is_closer`, where a comparison would meet
            // it.
            if self.at(T::Gt) {
                break;
            }
            self.type_ref();
            self.skip_newlines();
            if !self.eat(T::Comma) {
                break;
            }
            // A trailing comma is allowed in every other comma-separated list
            // Wizzy has, so it is allowed here too — after a comma, which is
            // what makes it trailing. `Foo<>` is not a list with a trailing
            // comma, and is not Wizzy.
            self.skip_newlines();
            if self.at(T::Gt) {
                break;
            }
        }
        self.expect(T::Gt);
        self.restore_nl(saved);
        self.close(m, TypeArgList)
    }
}

const PREFIX_BP: u8 = 13;
const POSTFIX_BP: u8 = 15;

/// Whether a line ending in this token continues onto the next
/// ([spec/01](../../../../docs/spec/01-lexical.md) rule 2: a binary operator,
/// `=`, `=>` or `,`).
///
/// Public because `wzi repl` has to ask the same question the parser does. A
/// session decides where an entry ends, and deciding it by any rule but this
/// one makes the REPL a second language.
pub fn continues_after(kind: TokenKind) -> bool {
    infix_bp(kind).is_some()
        || matches!(
            kind,
            T::Eq
                | T::FatArrow
                | T::Comma
                | T::Arrow
                | T::PlusEq
                | T::MinusEq
                | T::StarEq
                | T::SlashEq
                | T::PercentEq
                | T::Dot
                | T::QuestionDot
        )
}

/// Whether a line starting with this token continues the one before it
/// ([spec/01](../../../../docs/spec/01-lexical.md) rule 3).
///
/// Every infix operator except `..` and `..=`, which are excluded because `..`
/// can begin something: it is the rest-pattern marker, and a struct pattern
/// separates its fields by newlines ([ADR-0096]). `flush_right` is whether the
/// token touches what follows it, which is what tells negation from
/// subtraction; nothing else in the set has a prefix reading.
pub fn continues_before(kind: TokenKind, flush_right: bool) -> bool {
    if kind == T::Minus {
        return !flush_right;
    }
    matches!(kind, T::Dot | T::QuestionDot)
        || (infix_bp(kind).is_some() && !matches!(kind, T::DotDot | T::DotDotEq))
}

fn infix_bp(kind: TokenKind) -> Option<(u8, u8)> {
    Some(match kind {
        // Loosest, and its right side is parsed at 0 — the bounds of a range
        // are whole expressions, so `a + 1..b * 2` is the range anyone reading
        // it expects.
        T::DotDot | T::DotDotEq => (1, 0),
        T::QuestionQuestion => (1, 2),
        T::PipePipe => (3, 4),
        T::AmpAmp => (5, 6),
        T::EqEq | T::BangEq | T::Lt | T::LtEq | T::Gt | T::GtEq => (7, 8),
        T::Plus | T::Minus => (9, 10),
        T::Star | T::Slash | T::Percent => (11, 12),
        _ => return None,
    })
}

fn is_cmp(kind: TokenKind) -> bool {
    matches!(
        kind,
        T::EqEq | T::BangEq | T::Lt | T::LtEq | T::Gt | T::GtEq
    )
}

fn is_closer(kind: TokenKind) -> bool {
    matches!(
        kind,
        T::RParen
            | T::RBracket
            | T::RBrace
            | T::Comma
            | T::Newline
            | T::FatArrow
            | T::Colon
            | T::HoleClose
            | T::StringClose
    )
}

fn token_name(kind: TokenKind) -> &'static str {
    match kind {
        T::Ident => "an identifier",
        T::Int => "an integer",
        T::Newline => "a newline",
        T::Eq => "`=`",
        T::Colon => "`:`",
        T::Comma => "`,`",
        T::Arrow => "`->`",
        T::FatArrow => "`=>`",
        T::LParen => "`(`",
        T::RParen => "`)`",
        T::LBracket => "`[`",
        T::RBracket => "`]`",
        T::LBrace => "`{`",
        T::RBrace => "`}`",
        T::Lt => "`<`",
        T::Gt => "`>`",
        T::In => "`in`",
        T::If => "`if`",
        T::Fn => "`fn`",
        T::For => "`for`",
        T::Let => "`let`",
        T::Import => "`import`",
        T::As => "`as`",
        T::Struct => "`struct`",
        T::Resource => "`resource`",
        T::Opaque => "`opaque`",
        T::Enum => "`enum`",
        T::Match => "`match`",
        T::Test => "`test`",
        T::Uses => "`uses`",
        T::StringOpen => "a string",
        T::StringClose => "the end of the string",
        T::HoleClose => "`}` closing the interpolation hole",
        _ => "a token",
    }
}

fn build_tree(lexed: &Lexed, events: &[Event]) -> SyntaxTree {
    let raw = &lexed.tokens;
    let mut raw_pos = 0usize;
    let mut nodes: Vec<Node> = Vec::new();
    let mut stack: Vec<(NodeKind, Vec<Child>)> = Vec::new();

    let attach_span = |nodes: &Vec<Node>, children: &[Child]| -> Span {
        let mut start = u32::MAX;
        let mut end = 0u32;
        for child in children {
            let span = match child {
                Child::Token(t) => {
                    let token = &raw[*t as usize];
                    if is_trivia(token.kind) || token.kind == TokenKind::Eof {
                        continue;
                    }
                    token.span
                }
                Child::Node(n) => {
                    let s = nodes[n.0 as usize].span;
                    if s.is_empty() {
                        continue;
                    }
                    s
                }
            };
            start = start.min(span.start);
            end = end.max(span.end);
        }
        if start == u32::MAX {
            let at = children
                .first()
                .map(|c| match c {
                    Child::Token(t) => raw[*t as usize].span.start,
                    Child::Node(n) => nodes[n.0 as usize].span.start,
                })
                .unwrap_or(0);
            Span::new(at, at)
        } else {
            Span::new(start, end)
        }
    };

    for event in events {
        match event {
            Event::Open { kind } => stack.push((*kind, Vec::new())),
            Event::Advance => {
                let children = &mut stack.last_mut().expect("open node for advance").1;
                while is_trivia(raw[raw_pos].kind) {
                    children.push(Child::Token(raw_pos as u32));
                    raw_pos += 1;
                }
                children.push(Child::Token(raw_pos as u32));
                raw_pos += 1;
            }
            Event::Close => {
                let (kind, mut children) = stack.pop().expect("open node for close");
                if stack.is_empty() {
                    while raw_pos < raw.len() {
                        children.push(Child::Token(raw_pos as u32));
                        raw_pos += 1;
                    }
                }
                let span = attach_span(&nodes, &children);
                let id = NodeId(nodes.len() as u32);
                nodes.push(Node {
                    kind,
                    span,
                    children,
                });
                if let Some(parent) = stack.last_mut() {
                    parent.1.push(Child::Node(id));
                }
            }
        }
    }

    let root = NodeId(nodes.len() as u32 - 1);
    SyntaxTree { nodes, root }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::lexer::lex;

    fn parse_ok(source: &str) -> Parsed {
        let lexed = lex(source);
        assert_eq!(lexed.diagnostics, vec![], "lex errors for {source:?}");
        let parsed = parse(source, &lexed);
        assert_eq!(parsed.diagnostics, vec![], "parse errors for {source:?}");
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
        parsed
    }

    /// The losslessness contract, for a file that does not parse.
    fn reconstructs(source: &str) {
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source, "lossless");
    }

    #[test]
    fn a_token_nobody_can_read_still_holds_its_place() {
        // It used to be trivia, which meant the tree simply did not have it:
        // `f(1, @)` reached the checker as `f(1)`, and the reader was told
        // about an argument they had written.
        reconstructs("fn main() {\n    let xs = [1, @, 3]\n}\n");
        reconstructs("fn f(a: Int, b: Int) {\n}\n\nfn main() {\n    f(1, @)\n}\n");
        assert_eq!(
            parse_codes("fn main() {\n    let xs = [1, @, 3]\n}\n"),
            Vec::<&str>::new(),
            "the lexer reports the character; the parser does not report it again"
        );
    }

    #[test]
    fn a_right_shift_is_refused_with_the_available_function() {
        let source = "fn f(n: Int) -> Int {\n    n >> 2\n}\n";
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert_eq!(
            parsed.diagnostics.len(),
            1,
            "unexpected diagnostics: {:?}",
            parsed.diagnostics
        );
        let diagnostic = &parsed.diagnostics[0];
        assert_eq!(diagnostic.code, "no-bitwise-operators");
        assert_eq!(
            diagnostic.message,
            "`>>` is permanently unavailable; use the named `Int.shr` function"
        );
        assert!(diagnostic.fixits.is_empty());
        parse_ok("fn f(xs: List<List<Int>>) -> List<List<Int>> {\n    xs\n}\n");
    }

    #[test]
    fn shut_words_teach_the_language_mechanism() {
        assert_eq!(
            parse_codes("fn f<T>(x: T) {\n    defer x\n}\n"),
            vec!["no-defer"]
        );
        assert_eq!(
            parse_codes("struct Query {\n    where: Int\n}\n"),
            vec!["no-where-clause"]
        );
        assert_eq!(
            parse_codes("trait Visible {\n}\nimpl Visible {\n}\nunsafe"),
            vec!["no-user-traits", "no-user-traits", "no-unsafe"]
        );
    }

    #[test]
    fn the_claimed_opaque_word_names_its_migration() {
        let source = include_str!(
            "../../tests/fixtures/embedded/syntax-errors/type-syntax/opaque_keyword_migration-01.wzi"
        );
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert!(!parsed.diagnostics.is_empty());
        assert!(
            parsed
                .diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code == "opaque-keyword"),
            "{:?}",
            parsed.diagnostics
        );
        assert!(parsed.diagnostics.iter().all(|diagnostic| {
            diagnostic
                .message
                .contains("representation-sealing modifier")
                && diagnostic.message.contains("rename this identifier")
        }));
        assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
    }

    #[test]
    fn nesting_is_bounded_and_the_file_survives_it() {
        let deep = format!(
            "fn main() {{\n    let xs = {}1{}\n}}\n\nfn later() {{\n}}\n",
            "[".repeat(300),
            "]".repeat(300)
        );
        assert_eq!(parse_codes(&deep), vec!["nesting-limit"]);
        reconstructs(&deep);
    }

    fn parse_codes(source: &str) -> Vec<&'static str> {
        let lexed = lex(source);
        parse(source, &lexed)
            .diagnostics
            .into_iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn items_parse() {
        let parsed = parse_ok("import std.fs as files\n");
        let import = parsed
            .tree
            .node_of(parsed.tree.root, ImportItem)
            .expect("an import");
        assert!(parsed.tree.node_of(import, ImportBinding).is_some());
        parse_ok("pub struct Point {\n    x: Float\n    y: Float\n}\n");
        parse_ok("enum Shape {\n    Circle(Float)\n    Rect(Float, Float)\n    Empty\n}\n");
        parse_ok("let LIMIT = 100\n");
        parse_ok("fn main() uses io {\n    print(\"hi\")\n}\n");
        parse_ok("test \"adds\" {\n    assert 1 + 1 == 2\n}\n");
    }

    #[test]
    fn an_import_without_as_is_left_for_the_migration_diagnostic() {
        parse_ok("import std.fs\n");
        assert_eq!(parse_codes("import std.fs as\n"), vec!["expected"]);
    }

    /// A line beginning with an operator that cannot begin an expression
    /// continues the one before it ([ADR-0096]). `..` is excluded because it
    /// opens a rest-pattern, and a flush `-` is negation.
    #[test]
    fn a_leading_operator_continues_its_line() {
        for operator in [
            "&&", "||", "??", "==", "!=", "<", "<=", ">", ">=", "+", "*", "/", "%",
        ] {
            parse_ok(&format!(
                "fn f() {{\n    let x = a\n        {operator} b\n}}\n"
            ));
        }
        parse_ok("fn f() {\n    let x = a\n        - b\n}\n");
        // Flush against its operand, `-b` is negation, so the line before it
        // has already ended and the statement is `-b`.
        assert_eq!(
            parse_codes("fn f() {\n    let x = a\n        -b\n}\n"),
            Vec::<&str>::new()
        );
        assert!(
            parse_codes("fn f() {\n    let x = a\n        ..b\n}\n")
                .contains(&"expected-expression"),
            "`..` opens a rest-pattern and must not continue a line"
        );
        // The rest-pattern spelling the exclusion protects.
        parse_ok(
            "fn f(u: User) -> Int {\n    match u {\n        User(id: n,\n            ..) => n\n    }\n}\n",
        );

        let source = "fn f() {\n    let x = a\n        -";
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert_eq!(
            parsed
                .tree
                .nodes
                .iter()
                .filter(|node| node.kind == ExprStmt)
                .count(),
            0,
            "the synthetic EOF is not an operand touching `-`"
        );
    }

    #[test]
    fn fn_signature_forms() {
        parse_ok("fn f(a: Int, b: inout List<Int>, c: Int = 3) -> Int {\n    a\n}\n");
        parse_ok("fn optional(a: Int?, b: List<String?>?) -> Int? {\n    a\n}\n");
        parse_ok(
            "fn load(path: String) -> Result<List<String>, fs.Error>\n    uses fs.read\n{\n    try fs.read_text(path)\n}\n",
        );
        parse_ok("fn swap_pair<A, B>(p: Pair<A, B>) -> Pair<B, A> {\n    p\n}\n");
    }

    #[test]
    fn question_is_specific_to_optional_types() {
        assert_eq!(
            parse_codes("fn f() {\n    let x = a ? b\n}\n"),
            vec!["bare-question"]
        );
        assert_eq!(
            parse_codes("fn f(x: Int??) {\n}\n"),
            vec!["optional-type-nesting"]
        );
    }

    #[test]
    fn statement_termination_and_continuation() {
        parse_ok(
            "fn f() {\n    let total = price +\n        tax\n    let x = raw\n        .trim()\n        .to_lower()\n}\n",
        );
        parse_ok(
            "fn f() {\n    let x = raw.\n        trim().\n        to_lower()\n    let y = user?.\n        address?.\n        city\n    let z = user\n        ?.address\n        ?.city\n}\n",
        );
        parse_ok("fn f() {\n    let p = Point(\n        x: 1.0,\n        y: 2.0,\n    )\n}\n");
    }

    #[test]
    fn one_loop_forms() {
        parse_ok("fn f() {\n    for user in users {\n        print(user)\n    }\n}\n");
        parse_ok(
            "fn f() {\n    for inout user in &users {\n        user.active = true\n    }\n}\n",
        );
        parse_ok("fn f() {\n    for i in 0..10 {\n        print(\"{i}\")\n    }\n}\n");
        parse_ok("fn f() {\n    for count < limit {\n        count += 1\n    }\n}\n");
        parse_ok("fn f() {\n    for {\n        break\n    }\n}\n");
        parse_ok("fn f() {\n    for (k, v) in pairs {\n        continue\n    }\n}\n");
        assert_eq!(
            parse_codes("fn f() {\n    for inout x in xs {\n    }\n}\n"),
            vec!["inout-needs-ref"]
        );
        assert_eq!(
            parse_codes("fn f() {\n    for inout x in & xs {\n    }\n}\n"),
            vec!["amp-spacing"]
        );
    }

    #[test]
    fn an_unclosed_for_head_stops_at_eof() {
        for source in [
            "fn f() {\n    for (x in xs\n}\n",
            "fn f() {\n    for [x in xs\n}\n",
        ] {
            let codes = parse_codes(source);
            assert!(codes.contains(&"expected"), "{codes:?}");
            reconstructs(source);
        }
    }

    #[test]
    fn expressions() {
        parse_ok(
            "fn f() {\n    let a = counts[w] ?? 0\n    let b = user?.nickname ?? \"anon\"\n    let c = (n % 3, n % 5)\n    (a, b) = (b, a)\n    xs[i] = xs[j - 1]\n    heal(&party.members[i])\n    reverse(&xs[2..8])\n}\n",
        );
        parse_ok(
            "fn f() {\n    let evens = numbers.filter(fn(n) { n % 2 == 0 })\n    let inc = fn(n: Int) -> Int { n + 1 }\n}\n",
        );
        parse_ok(
            "fn f() {\n    let m = [\"a\": 1, \"b\": 2]\n    var e = Map<String, Int>()\n    let xs = [1, 2, 3]\n    let empty: List<Int> = []\n}\n",
        );
    }

    #[test]
    fn type_application_is_a_call_suffix_and_not_a_spacing_rule() {
        for source in [
            "fn f() {\n    let _ = identity<Int>(1)\n}\n",
            "fn f() {\n    let _ = identity < List<Int> > ([])\n}\n",
            "fn f() {\n    let _ = Choice.Value<Map<String, Int>>(Map<String, Int>())\n}\n",
            "fn f() {\n    let _ = apply<fn(Int) -> Int>(identity)\n}\n",
        ] {
            parse_ok(source);
        }

        for source in [
            "fn f() {\n    let _ = left < right\n}\n",
            "fn f() {\n    let _ = left < right && high > low\n}\n",
            "fn f() {\n    let _ = (left < right) == (high > low)\n}\n",
        ] {
            parse_ok(source);
        }

        assert!(!parse_codes("fn f() {\n    let _ = identity<Int>\n}\n").is_empty());
    }

    #[test]
    fn match_forms() {
        parse_ok(
            "fn f(n: Int) -> String {\n    match (n % 3, n % 5) {\n        (0, 0) => \"FizzBuzz\"\n        (0, _) => \"Fizz\"\n        _ => \"{n}\"\n    }\n}\n",
        );
        parse_ok(
            "fn f(age: Int) -> Int {\n    match age {\n        0..=4 => 0\n        6 | 7 => 1\n        x if x >= 65 => 6\n        _ => 12\n    }\n}\n",
        );
        parse_ok(
            "fn f(u: User) {\n    match u {\n        User(name, age, ..) => print(name)\n        Shape.Circle(r) => print(\"{r}\")\n        Err(ConfigError.BadPort(raw)) => print(raw)\n    }\n}\n",
        );
    }

    #[test]
    fn strings_with_holes() {
        parse_ok(
            "fn f() {\n    print(\"Hello {user.name}, {count + 1} items at {price:.2}\")\n    print(\"words: {text.split(\", \").len()}\")\n}\n",
        );
    }

    #[test]
    fn while_gets_one_loop_diagnostic() {
        assert!(parse_codes("fn f() {\n    while x < 3 {\n    }\n}\n").contains(&"one-loop"));
    }

    #[test]
    fn comparison_chain_rejected() {
        assert!(parse_codes("fn f() {\n    let x = a < b < c\n}\n").contains(&"comparison-chain"));
    }

    #[test]
    fn ambiguous_minus_rejected() {
        assert!(parse_codes("fn f() {\n    let x = a -c\n}\n").contains(&"ambiguous-minus"));
        assert_eq!(
            parse_codes("fn f() {\n    let x = a - c\n}\n"),
            Vec::<&str>::new()
        );
        assert_eq!(
            parse_codes("fn f() {\n    let x = a-c\n}\n"),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn bare_try_at_line_end_rejected() {
        assert!(
            parse_codes("fn f() {\n    let x = try\n        parse(y)\n}\n")
                .contains(&"try-newline")
        );
    }

    #[test]
    fn deterministic_is_a_keyword_only_after_scope() {
        assert!(parse_codes("fn f() {\n    scope deterministic {\n    }\n}\n").is_empty());
        assert_eq!(
            parse_codes("fn f() {\n    let deterministic = 1\n}\n"),
            vec!["reserved-word"]
        );
        assert!(
            parse_codes("fn f() {\n    scope\n    deterministic {\n    }\n}\n")
                .contains(&"expected")
        );
    }

    #[test]
    fn newline_ends_statement_before_paren() {
        // `f` then `(x)` on the next line is two statements, not a call.
        let source = "fn g() {\n    let a = f\n    (x)\n}\n";
        let lexed = lex(source);
        let parsed = parse(source, &lexed);
        assert_eq!(parsed.diagnostics, vec![]);
        let tree = &parsed.tree;
        let root = tree.root;
        let f = tree.node_of(root, FnItem).unwrap();
        let block = tree.node_of(f, Block).unwrap();
        assert_eq!(tree.child_nodes(block).count(), 2);
    }

    /// A header may wrap before `->`, `uses`, or `{` — the formatter's own
    /// output does, for a signature too long for one line. Nothing inside a
    /// body may, because nothing inside a body has a header to wrap.
    #[test]
    fn only_an_item_header_wraps_before_its_brace() {
        for source in [
            "fn f()\n{\n}\n",
            "fn f()\n    -> Int\n{\n    1\n}\n",
            "fn f() -> Int\n    uses io\n{\n    1\n}\n",
            "test \"t\"\n{\n}\n",
        ] {
            assert_eq!(parse_codes(source), Vec::<&str>::new(), "{source:?}");
        }
        for source in [
            "fn f() {\n    scope\n    {\n    }\n}\n",
            "fn f() {\n    if true\n    {\n    }\n}\n",
            "fn f() {\n    for x in xs\n    {\n    }\n}\n",
            "fn f() {\n    match x\n    {\n    }\n}\n",
        ] {
            assert!(
                parse_codes(source).contains(&"expected"),
                "{source:?} was accepted"
            );
        }
    }
}
