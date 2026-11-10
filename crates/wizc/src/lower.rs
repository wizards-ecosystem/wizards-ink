mod build;
mod derive;
mod finish;
mod items;
mod literals;
mod patterns;
mod public;
mod text;
mod types;
mod walk;

pub use public::{lower, lower_with_request};

use NodeKind as N;
use TokenKind as T;

use crate::ast::{BinOp, ExprId, ExprKind, ItemId, Module, Name, StrPart};
use crate::compiler_control::CompilerError;
use crate::db::phase::{PhaseMeter, scan};
use crate::diagnostics::Diagnostic;
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::{NodeId, SyntaxTree};

use build::push;

#[derive(Debug)]
pub struct Lowered {
    pub module: Module,
    pub diagnostics: Vec<Diagnostic>,
}

struct Lowerer<'source, 'meter, 'db> {
    source: &'source str,
    lexed: &'source Lexed,
    tree: &'source SyntaxTree,
    meter: &'meter PhaseMeter<'db>,
    module: Module,
    diagnostics: Vec<Diagnostic>,
    closure_owner: ItemId,
    next_closure: u32,
    pending: Vec<walk::Step>,
    completed: Vec<walk::Built>,
    imports_json: bool,
    #[cfg(test)]
    copied_children_storage: Option<u64>,
    #[cfg(test)]
    finish_fault: Option<walk::FinishFault>,
    capacity: build::Capacities,
}

impl<'source, 'meter, 'db> Lowerer<'source, 'meter, 'db> {
    fn new(
        source: &'source str,
        lexed: &'source Lexed,
        tree: &'source SyntaxTree,
        meter: &'meter PhaseMeter<'db>,
    ) -> Result<Self, CompilerError> {
        meter.nodes(1)?;
        Ok(Self {
            source,
            lexed,
            tree,
            meter,
            module: Module::default(),
            diagnostics: Vec::new(),
            closure_owner: ItemId::Item(0),
            next_closure: 0,
            pending: Vec::new(),
            completed: Vec::new(),
            imports_json: false,
            #[cfg(test)]
            copied_children_storage: None,
            #[cfg(test)]
            finish_fault: None,
            capacity: build::Capacities::default(),
        })
    }

    /// The same lowering over another text: the module, its diagnostics and their reserved storage carry over.
    fn resume<'text>(
        self,
        source: &'text str,
        lexed: &'text Lexed,
        tree: &'text SyntaxTree,
    ) -> Lowerer<'text, 'meter, 'db> {
        Lowerer {
            source,
            lexed,
            tree,
            meter: self.meter,
            module: self.module,
            diagnostics: self.diagnostics,
            closure_owner: self.closure_owner,
            next_closure: self.next_closure,
            pending: self.pending,
            completed: self.completed,
            imports_json: self.imports_json,
            #[cfg(test)]
            copied_children_storage: self.copied_children_storage,
            #[cfg(test)]
            finish_fault: self.finish_fault,
            capacity: self.capacity,
        }
    }

    fn span(&self, node: NodeId) -> Result<Span, CompilerError> {
        self.meter.work(1)?;
        Ok(self.tree.node(node).span)
    }

    fn docs(&self, node: NodeId) -> Result<String, CompilerError> {
        let first = self.first_token_at(self.span(node)?.start)?;
        if first >= self.lexed.tokens.len() {
            return Ok(String::new());
        }
        let mut lines = Vec::new();
        let mut capacity = 0;
        let mut index = first;
        let mut newlines = 0;
        while index > 0 {
            index -= 1;
            self.meter.work(1)?;
            let token = self.lexed.tokens[index];
            match token.kind {
                T::Whitespace => {}
                T::Newline => {
                    newlines += 1;
                    if newlines > 1 {
                        break;
                    }
                }
                T::DocComment => {
                    newlines = 0;
                    let text = self.doc_line(token)?;
                    push(self.meter, &mut lines, &mut capacity, text)?;
                }
                _ => break,
            }
        }
        let mut doc_text = String::new();
        let mut doc_text_capacity = 0;
        for (index, line) in lines.into_iter().rev().enumerate() {
            self.meter.work(1)?;
            if index != 0 {
                self.meter
                    .append_text(&mut doc_text, &mut doc_text_capacity, "\n")?;
            }
            self.meter
                .append_text(&mut doc_text, &mut doc_text_capacity, line)?;
        }
        Ok(doc_text)
    }

    fn first_token_at(&self, start: u32) -> Result<usize, CompilerError> {
        let mut left = 0;
        let mut right = self.lexed.tokens.len();
        while left < right {
            self.meter.work(1)?;
            let middle = left + (right - left) / 2;
            if self.lexed.tokens[middle].span.start < start {
                left = middle + 1;
            } else {
                right = middle;
            }
        }
        Ok(left)
    }

    fn doc_line(&self, token: Token) -> Result<&'source str, CompilerError> {
        let mut text = token.span.text(self.source);
        while !text.is_empty() {
            self.meter.work(1)?;
            if !matches!(text.as_bytes()[text.len() - 1], b'\r' | b'\n') {
                break;
            }
            text = &text[..text.len() - 1];
        }
        if scan::starts_with(self.meter, text, "///")? {
            text = &text[3..];
        }
        if scan::starts_with(self.meter, text, " ")? {
            text = &text[1..];
        }
        Ok(text)
    }

    fn spelled(&self, text: &str, word: &str) -> Result<bool, CompilerError> {
        Ok(text.len() == word.len() && scan::starts_with(self.meter, text, word)?)
    }

    fn string_child(&self, node: NodeId) -> Result<Option<NodeId>, CompilerError> {
        Ok(self
            .nodes(node, |kind| {
                matches!(kind, N::StringExpr | N::RejectedStringExpr)
            })?
            .first()
            .copied())
    }

    fn name(&self, token: Token) -> Result<Name, CompilerError> {
        self.meter.nodes(1)?;
        Ok(Name {
            text: self.meter.copy_text(token.span.text(self.source))?,
            span: token.span,
        })
    }

    fn idents(&self, node: NodeId) -> Result<Vec<Name>, CompilerError> {
        let mut children = self.children(node)?;
        let mut names = Vec::new();
        let mut capacity = 0;
        while let Some(token) = children.next_token()? {
            if token.kind.is_word() {
                push(self.meter, &mut names, &mut capacity, self.name(token)?)?;
            }
        }
        Ok(names)
    }

    fn item_name(&self, node: NodeId) -> Result<Name, CompilerError> {
        if let Some(declaration) = self.item_declaration(node)?
            && let Some(token) = self.find_token(node, |token| {
                token.span.start >= declaration.span.end && token.kind.is_word()
            })?
        {
            return self.name(token);
        }
        self.meter.nodes(1)?;
        let start = self.span(node)?.start;
        Ok(Name {
            text: String::new(),
            span: Span::new(start, start),
        })
    }

    fn first_ident(&self, node: NodeId) -> Result<Option<Name>, CompilerError> {
        Ok(self.idents(node)?.into_iter().next())
    }

    fn member_name(&self, node: NodeId) -> Result<Option<Name>, CompilerError> {
        self.find_token(node, |token| token.kind.is_word())?
            .map(|token| self.name(token))
            .transpose()
    }

    fn has(&self, node: NodeId, kind: TokenKind) -> Result<bool, CompilerError> {
        Ok(self.token_of(node, kind)?.is_some())
    }

    fn item_declaration(&self, node: NodeId) -> Result<Option<Token>, CompilerError> {
        let kind = self.kind(node)?;
        self.find_token(node, |token| match kind {
            N::StructItem => matches!(token.kind, T::Struct | T::Resource),
            N::EnumItem => token.kind == T::Enum,
            N::FnItem | N::RequirementItem | N::RejectedFunction => token.kind == T::Fn,
            N::ConstItem => token.kind == T::Let,
            N::EffectItem => token.kind == T::Effect,
            N::InterfaceItem => token.kind == T::Interface,
            N::ConformItem => token.kind == T::Conform,
            N::ForeignItem => matches!(token.kind, T::Ident | T::Reserved),
            N::ForeignMember => matches!(token.kind, T::Fn | T::Import | T::Resource),
            _ => false,
        })
    }

    fn item_has_prefix(&self, node: NodeId, kind: TokenKind) -> Result<bool, CompilerError> {
        let Some(declaration) = self.item_declaration(node)? else {
            return Ok(false);
        };
        Ok(self
            .find_token(node, |token| {
                token.span.end <= declaration.span.start && token.kind == kind
            })?
            .is_some())
    }

    fn expr_after(&self, node: NodeId, marker: TokenKind) -> Result<Option<NodeId>, CompilerError> {
        let at = self
            .token_of(node, marker)?
            .map_or(0, |token| token.span.end);
        let mut children = self.children(node)?;
        while let Some(child) = children.next_node()? {
            if is_expr_kind(self.kind(child)?) && self.span(child)?.start >= at {
                return Ok(Some(child));
            }
        }
        Ok(None)
    }

    fn expr_children(&self, node: NodeId) -> Result<Vec<NodeId>, CompilerError> {
        self.nodes(node, is_expr_kind)
    }

    fn type_child(&self, node: NodeId) -> Result<Option<NodeId>, CompilerError> {
        self.first_node(node, is_type_kind)
    }

    fn pat_child(&self, node: NodeId) -> Result<Option<NodeId>, CompilerError> {
        self.first_node(node, is_pat_kind)
    }

    fn missing_expr(&mut self, span: Span) -> Result<ExprId, CompilerError> {
        self.alloc_expr(ExprKind::Missing(Vec::new()), span)
    }
    fn lower_expr_opt(
        &mut self,
        node: Option<NodeId>,
        fallback: Span,
    ) -> Result<ExprId, CompilerError> {
        match node {
            Some(node) => self.lower_expr(node),
            None => self.missing_expr(fallback),
        }
    }

    fn lower_expr(&mut self, node: NodeId) -> Result<ExprId, CompilerError> {
        Ok(self.walk_node(walk::Role::Expr, node)?.expr())
    }

    fn string_parts(&mut self, node: NodeId) -> Result<Vec<StrPart>, CompilerError> {
        Ok(self.walk_node(walk::Role::StringParts, node)?.parts())
    }

    fn multiline_string_indent(&self, node: NodeId) -> Result<Option<String>, CompilerError> {
        let Some(close) = self.token_of(node, T::StringClose)? else {
            return Ok(None);
        };
        let start = scan::line_start(self.meter, self.source, close.span.start as usize)?;
        Ok(Some(self.meter.copy_text(
            &self.source[start..close.span.start as usize],
        )?))
    }
}

pub(super) fn lower_with(
    source: &str,
    lexed: &Lexed,
    tree: &SyntaxTree,
    meter: &PhaseMeter<'_>,
) -> Result<Lowered, CompilerError> {
    let mut lowerer = Lowerer::new(source, lexed, tree, meter)?;
    let next_item = lowerer.module_from(tree.root, 0)?;
    #[cfg(debug_assertions)]
    assert!(
        crate::ast::invariants::check(source, &lowerer.module, meter)?,
        "arena AST invariant"
    );
    let (module, diagnostics) = derive::codecs(lowerer, next_item)?;
    meter.nodes(1)?;
    meter.poll()?;
    Ok(Lowered {
        module,
        diagnostics,
    })
}

// An error tree stays one of the pieces: dropping it turns `f(a, x)` into a call with one argument ([ADR-0029]).
fn is_expr_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        N::NameExpr
            | N::LiteralExpr
            | N::HoleExpr
            | N::StringExpr
            | N::RejectedStringExpr
            | N::ParenExpr
            | N::TupleExpr
            | N::ListExpr
            | N::MapExpr
            | N::UnaryExpr
            | N::BinaryExpr
            | N::CallExpr
            | N::FieldExpr
            | N::IndexExpr
            | N::RangeExpr
            | N::IfExpr
            | N::MatchExpr
            | N::ClosureExpr
            | N::TryExpr
            | N::SpawnExpr
            | N::ScopeExpr
            | N::SuperviseExpr
            | N::Block
            | N::BreakStmt
            | N::ContinueStmt
            | N::ReturnStmt
            | N::ErrorTree
    )
}

// As in `is_expr_kind`: `List<...>` keeps its unreadable type argument, so it reports no arity error.
fn is_type_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        N::PathType | N::TupleType | N::FnType | N::OptionalType | N::ErrorTree
    )
}

// As in `is_expr_kind`: `(1.5, b)` stays a two-element tuple pattern.
fn is_pat_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        N::PathPat | N::TuplePat | N::LiteralPat | N::RangePat | N::OrPat | N::ErrorTree
    )
}

fn token_binop(kind: TokenKind) -> Option<BinOp> {
    Some(match kind {
        T::Plus => BinOp::Add,
        T::Minus => BinOp::Sub,
        T::Star => BinOp::Mul,
        T::Slash => BinOp::Div,
        T::Percent => BinOp::Rem,
        T::Amp => BinOp::BitAnd,
        T::Pipe => BinOp::BitOr,
        T::Caret => BinOp::BitXor,
        T::LtLt => BinOp::Shl,
        T::EqEq => BinOp::Eq,
        T::BangEq => BinOp::Ne,
        T::Lt => BinOp::Lt,
        T::LtEq => BinOp::Le,
        T::Gt => BinOp::Gt,
        T::GtEq => BinOp::Ge,
        T::AmpAmp => BinOp::And,
        T::PipePipe => BinOp::Or,
        T::QuestionQuestion => BinOp::OrElse,
        _ => return None,
    })
}

#[cfg(test)]
mod tests;
