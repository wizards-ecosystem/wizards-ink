use crate::ast::*;
use crate::diagnostics::{Applicability, Diagnostic, TextEdit};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::TokenKind;
use crate::syntax::tree::{Child, NodeId, SyntaxTree};

#[derive(Debug)]
pub struct Lowered {
    pub module: Module,
    pub diagnostics: Vec<Diagnostic>,
}

pub fn lower(source: &str, lexed: &Lexed, tree: &SyntaxTree) -> Lowered {
    let mut lowerer = Lowerer {
        source,
        lexed,
        tree,
        module: Module::default(),
        diagnostics: Vec::new(),
        closure_owner: ItemId::Item(0),
        next_closure: 0,
    };
    lowerer.module(tree.root);
    Lowered {
        module: lowerer.module,
        diagnostics: lowerer.diagnostics,
    }
}

struct Lowerer<'s> {
    source: &'s str,
    lexed: &'s Lexed,
    tree: &'s SyntaxTree,
    module: Module,
    diagnostics: Vec<Diagnostic>,
    closure_owner: ItemId,
    next_closure: u32,
}

use NodeKind as N;
use TokenKind as T;

fn is_expr_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        N::NameExpr
            | N::LiteralExpr
            | N::HoleExpr
            | N::StringExpr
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
            | N::Block
            | N::BreakStmt
            | N::ContinueStmt
            | N::ReturnStmt
            // An expression the parser could not read is a mark, not an
            // absence: dropping it turns `[x]` into `[]` and `f(a, x)` into a
            // call with one argument, and the reader is then told about a
            // mistake they did not make
            // ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
            | N::ErrorTree
    )
}

fn is_type_kind(kind: NodeKind) -> bool {
    // A type the parser could not read is still a type argument. Dropping it
    // left `List<...>` looking like it was written with none, so one refusal
    // came back as an arity error about a type nobody wrote.
    matches!(
        kind,
        N::PathType | N::TupleType | N::FnType | N::OptionalType | N::ErrorTree
    )
}

fn is_pat_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        N::PathPat | N::TuplePat | N::LiteralPat | N::RangePat | N::OrPat
        // As for expressions and types: a pattern the parser could not read is
        // still one of the pieces. Dropping it made `(1.5, b)` a one-element
        // tuple pattern, so the author was told their two-element pattern takes
        // one piece apart — a mistake they had not made, on top of the one they
        // had ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
        | N::ErrorTree
    )
}

impl<'s> Lowerer<'s> {
    // ---- small helpers ----

    fn error(&mut self, code: &'static str, span: Span, message: impl Into<String>) {
        self.diagnostics
            .push(Diagnostic::error(code, span, message));
    }

    fn span(&self, node: NodeId) -> Span {
        self.tree.node(node).span
    }

    /// The `///` lines written directly above an item, with the marker and one
    /// leading space removed. A blank line or any other token between them and
    /// the item ends the run — documentation belongs to what it sits on.
    fn docs(&self, node: NodeId) -> String {
        let start = self.span(node).start;
        // Tokens are in source order, so this is a search rather than a scan.
        // It runs once per item and the scan was the length of the file, so a
        // file's items cost their own number squared: 16,000 of them spent 3.6
        // seconds here against 17 milliseconds in the parser.
        let first = self
            .lexed
            .tokens
            .partition_point(|token| token.span.start < start);
        if first >= self.lexed.tokens.len() {
            return String::new();
        }
        let mut lines: Vec<&str> = Vec::new();
        let mut index = first;
        let mut newlines = 0;
        while index > 0 {
            index -= 1;
            match self.lexed.tokens[index].kind {
                T::Whitespace => {}
                T::Newline => {
                    newlines += 1;
                    if newlines > 1 {
                        break;
                    }
                }
                T::DocComment => {
                    newlines = 0;
                    let text = self.lexed.tokens[index].span.text(self.source);
                    let text = text.trim_end_matches(['\r', '\n']);
                    let text = text.strip_prefix("///").unwrap_or(text);
                    lines.push(text.strip_prefix(' ').unwrap_or(text));
                }
                _ => break,
            }
        }
        lines.reverse();
        lines.join("\n")
    }

    /// The names written in a node.
    ///
    /// A reserved word counts: the parser takes one where a name belongs and
    /// reports it there, so the field or label still has the name the author
    /// wrote and the rest of the program elaborates around it. Dropping it
    /// here would turn one reported mistake into several unreported ones.
    fn idents(&self, node: NodeId) -> Vec<Name> {
        self.tree
            .tokens(self.lexed, node)
            .filter(|token| token.kind.is_word())
            .map(|t| Name {
                text: t.span.text(self.source).to_string(),
                span: t.span,
            })
            .collect()
    }

    /// The name of an item, marked when there is none.
    ///
    /// A half-typed item is the common case while someone is typing, and
    /// dropping it took its body with it: `fn (a: Int) { let b = zzz }`
    /// reported only the missing name, and nothing in the body was ever
    /// checked. A marked name is empty, which no identifier is, so the item is
    /// registered and checked and nothing can refer to it
    /// ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
    fn item_name(&self, node: NodeId) -> Name {
        self.item_declaration(node)
            .and_then(|declaration| {
                self.tree
                    .tokens(self.lexed, node)
                    .find(|token| token.span.start >= declaration.span.end && token.kind.is_word())
            })
            .map(|token| Name {
                text: token.span.text(self.source).to_string(),
                span: token.span,
            })
            .unwrap_or_else(|| Name {
                text: String::new(),
                span: Span::new(self.span(node).start, self.span(node).start),
            })
    }

    fn first_ident(&self, node: NodeId) -> Option<Name> {
        self.idents(node).into_iter().next()
    }

    fn member_name(&self, node: NodeId) -> Option<Name> {
        self.tree
            .tokens(self.lexed, node)
            .find(|token| token.kind.is_word())
            .map(|token| Name {
                text: token.span.text(self.source).to_string(),
                span: token.span,
            })
    }

    fn has(&self, node: NodeId, kind: TokenKind) -> bool {
        self.tree.has_token(self.lexed, node, kind)
    }

    fn item_declaration(&self, node: NodeId) -> Option<crate::syntax::token::Token> {
        let kind = self.tree.kind(node);
        self.tree
            .tokens(self.lexed, node)
            .find(|token| match kind {
                N::StructItem => matches!(token.kind, T::Struct | T::Resource),
                N::EnumItem => token.kind == T::Enum,
                N::FnItem => token.kind == T::Fn,
                N::ConstItem => token.kind == T::Let,
                N::EffectItem => token.kind == T::Effect,
                _ => false,
            })
            .copied()
    }

    fn item_has_prefix(&self, node: NodeId, kind: TokenKind) -> bool {
        let Some(declaration) = self.item_declaration(node) else {
            return false;
        };
        self.tree
            .tokens(self.lexed, node)
            .any(|token| token.span.end <= declaration.span.start && token.kind == kind)
    }

    /// The expression written after `marker` among this node's children.
    ///
    /// The value of a `let`, the body of a match arm and the subject of a
    /// `for` are each *the expression after a token*, not "the first
    /// expression-ish child". The difference shows only when something before
    /// it did not parse: `let @ = f()` made the mark the value and dropped
    /// `f()` along with everything wrong inside it, which is the absence this
    /// design is against
    /// ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
    fn expr_after(&self, node: NodeId, marker: TokenKind) -> Option<NodeId> {
        let at = self
            .tree
            .token_of(self.lexed, node, marker)
            .map(|t| t.span.end);
        self.expr_after_offset(node, at)
    }

    /// The first expression child at or after `at`, or — when there is no `at`
    /// at all — the first one there is.
    ///
    /// A missing marker is a missing token, not a missing expression. `let a
    /// zzz` has no `=`, and dropping the whole initialiser with it meant the
    /// name in it was never resolved and the mistake in it never reported:
    /// deleting the line produced exactly the same diagnostics. ADR-0029 says
    /// the tree elaborates, so what survived is lowered where it stands.
    fn expr_after_offset(&self, node: NodeId, at: Option<u32>) -> Option<NodeId> {
        let at = at.unwrap_or(0);
        self.tree
            .child_nodes(node)
            .find(|n| is_expr_kind(self.tree.kind(*n)) && self.span(*n).start >= at)
    }

    /// Where the loop keyword ends, whichever word was written.
    ///
    /// `while` and `loop` are parsed as `for`, with the diagnostic already
    /// given, so the keyword token is a reserved word rather than `T::For`.
    /// Looking only for `T::For` found nothing and dropped the condition — so
    /// `while tick() { .. }` became an infinite loop over no condition at all,
    /// and `wzi effects` and `wzi capabilities` answered about a program that
    /// was not the one on disk. `wzi check` then offered to delete the `uses`
    /// clause the condition needed.
    fn loop_keyword_end(&self, node: NodeId) -> Option<u32> {
        self.tree
            .tokens(self.lexed, node)
            .find(|t| {
                t.kind == T::For
                    || (t.kind == T::Reserved
                        && matches!(t.span.text(self.source), "while" | "loop"))
            })
            .map(|t| t.span.end)
    }

    fn expr_children(&self, node: NodeId) -> Vec<NodeId> {
        self.tree
            .child_nodes(node)
            .filter(|n| is_expr_kind(self.tree.kind(*n)))
            .collect()
    }

    fn type_child(&self, node: NodeId) -> Option<NodeId> {
        self.tree
            .child_nodes(node)
            .find(|n| is_type_kind(self.tree.kind(*n)))
    }

    fn pat_child(&self, node: NodeId) -> Option<NodeId> {
        self.tree
            .child_nodes(node)
            .find(|n| is_pat_kind(self.tree.kind(*n)))
    }

    fn alloc_expr(&mut self, kind: ExprKind, span: Span) -> ExprId {
        let closure = matches!(kind, ExprKind::Closure { .. });
        self.module.exprs.push(Expr { kind, span });
        let expr = ExprId(self.module.exprs.len() as u32 - 1);
        if closure {
            let id = ClosureId::new(self.closure_owner, self.next_closure);
            self.next_closure += 1;
            self.module.record_closure(expr, id);
        }
        expr
    }

    fn alloc_pat(&mut self, kind: PatKind, span: Span) -> PatId {
        self.module.pats.push(Pat { kind, span });
        PatId(self.module.pats.len() as u32 - 1)
    }

    fn alloc_type(&mut self, kind: TypeRefKind, span: Span) -> TypeId {
        self.module.types.push(TypeRef { kind, span });
        TypeId(self.module.types.len() as u32 - 1)
    }

    fn missing_expr(&mut self, span: Span) -> ExprId {
        self.alloc_expr(ExprKind::Missing, span)
    }

    fn lower_expr_opt(&mut self, node: Option<NodeId>, fallback: Span) -> ExprId {
        match node {
            Some(n) => self.lower_expr(n),
            None => self.missing_expr(fallback),
        }
    }

    // ---- items ----

    fn module(&mut self, root: NodeId) {
        let mut next_item = 0u32;
        let mut saw_main = false;
        for child in self.tree.child_nodes(root).collect::<Vec<_>>() {
            let kind = self.tree.kind(child);
            if !matches!(
                kind,
                N::ImportItem
                    | N::StructItem
                    | N::EnumItem
                    | N::FnItem
                    | N::ConstItem
                    | N::TestItem
                    | N::EffectItem
            ) {
                continue;
            }
            let is_main = kind == N::FnItem && !saw_main && self.item_name(child).text == "main";
            self.closure_owner = if is_main {
                saw_main = true;
                ItemId::Main
            } else {
                let owner = ItemId::Item(next_item);
                next_item += 1;
                owner
            };
            self.next_closure = 0;

            match kind {
                N::ImportItem => self.import_item(child),
                N::StructItem => self.struct_item(child),
                N::EnumItem => self.enum_item(child),
                N::FnItem => self.fn_item(child),
                N::ConstItem => self.const_item(child),
                N::TestItem => self.test_item(child),
                N::EffectItem => self.effect_item(child),
                _ => unreachable!("only item nodes reach item lowering"),
            }
        }
    }

    fn import_item(&mut self, node: NodeId) {
        let binding_node = self.tree.node_of(node, N::ImportBinding);
        let binding = binding_node.and_then(|binding| {
            let marker_end = self
                .tree
                .token_of(self.lexed, binding, T::As)
                .map(|token| token.span.end)?;
            self.tree
                .tokens(self.lexed, binding)
                .find(|token| token.span.start >= marker_end && token.kind.is_word())
                .map(|token| Name {
                    text: token.span.text(self.source).to_string(),
                    span: token.span,
                })
        });
        let declaration_end = self
            .tree
            .token_of(self.lexed, node, T::Import)
            .map(|token| token.span.end)
            .unwrap_or(self.span(node).start);
        let path = self
            .tree
            .tokens(self.lexed, node)
            .filter(|token| token.kind.is_word() && token.span.start >= declaration_end)
            .map(|token| Name {
                text: token.span.text(self.source).to_string(),
                span: token.span,
            })
            .collect::<Vec<_>>();
        let span = self.span(node);
        if binding_node.is_none()
            && let Some(last) = path.last()
            && last.span.end == span.end
        {
            self.diagnostics.push(
                Diagnostic::error(
                    "missing-import-alias",
                    span,
                    format!("every import names its binding — write `as {}`", last.text),
                )
                .with_fixit(
                    format!("bind this module as `{}`", last.text),
                    vec![TextEdit {
                        span: Span::new(last.span.end, last.span.end),
                        replacement: format!(" as {}", last.text),
                    }],
                    Applicability::MachineApplicable,
                ),
            );
        }
        self.module.items.push(Item::Import(Import {
            path,
            binding,
            span,
        }));
    }

    fn generics(&self, node: NodeId) -> Vec<GenericParam> {
        let Some(list) = self.tree.node_of(node, N::GenericParamList) else {
            return Vec::new();
        };
        self.tree
            .nodes_of(list, N::GenericParam)
            .filter_map(|param| {
                let mut names = self.idents(param).into_iter();
                // A half-typed `fn a<in` reaches here with nothing named yet.
                let name = names.next()?;
                Some(GenericParam {
                    name,
                    bounds: names.collect(),
                })
            })
            .collect()
    }

    fn struct_item(&mut self, node: NodeId) {
        let is_pub = self.item_has_prefix(node, T::Pub);
        let name = self.item_name(node);
        let generics = self.generics(node);
        let mut fields = Vec::new();
        for field in self.tree.nodes_of(node, N::FieldDef).collect::<Vec<_>>() {
            let Some(field_name) = self.first_ident(field) else {
                continue;
            };
            let ty = self.lower_type_opt(self.type_child(field), self.span(field));
            fields.push(Field {
                name: field_name,
                ty,
            });
        }
        let span = self.span(node);
        self.module.items.push(Item::Struct(StructDef {
            docs: self.docs(node),
            is_resource: self
                .item_declaration(node)
                .is_some_and(|token| token.kind == T::Resource),
            is_opaque: self.item_has_prefix(node, T::Opaque),
            name,
            generics,
            fields,
            is_pub,
            span,
        }));
    }

    fn enum_item(&mut self, node: NodeId) {
        let is_pub = self.item_has_prefix(node, T::Pub);
        let name = self.item_name(node);
        let generics = self.generics(node);
        let mut variants = Vec::new();
        for variant in self.tree.nodes_of(node, N::VariantDef).collect::<Vec<_>>() {
            let Some(variant_name) = self.first_ident(variant) else {
                continue;
            };
            let payload = self
                .tree
                .child_nodes(variant)
                .filter(|n| is_type_kind(self.tree.kind(*n)))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|t| self.lower_type(t))
                .collect();
            variants.push(Variant {
                name: variant_name,
                payload,
            });
        }
        let span = self.span(node);
        self.module.items.push(Item::Enum(EnumDef {
            docs: self.docs(node),
            is_opaque: self.item_has_prefix(node, T::Opaque),
            name,
            generics,
            variants,
            is_pub,
            span,
        }));
    }

    fn fn_item(&mut self, node: NodeId) {
        let is_pub = self.item_has_prefix(node, T::Pub);
        let name = self.item_name(node);
        let generics = self.generics(node);
        let params = self
            .tree
            .node_of(node, N::ParamList)
            .map(|list| self.fn_params(list))
            .unwrap_or_default();
        let ret_node = self.type_child(node);
        let ret = ret_node.map(|t| self.lower_type(t));
        let uses = self
            .tree
            .node_of(node, N::UsesClause)
            .map(|clause| self.uses_clause(clause));
        let sig_end = ret_node
            .map(|t| self.span(t).end)
            .or_else(|| {
                self.tree
                    .node_of(node, N::ParamList)
                    .map(|p| self.span(p).end)
            })
            .unwrap_or(name.span.end);
        let body = match self.tree.node_of(node, N::Block) {
            Some(block) => self.lower_expr(block),
            None => self.missing_expr(self.span(node)),
        };
        let span = self.span(node);
        self.module.items.push(Item::Fn(FnDef {
            site: self.closure_owner,
            docs: self.docs(node),
            name,
            generics,
            params,
            ret,
            uses,
            sig_end,
            body,
            is_pub,
            span,
        }));
    }

    fn uses_clause(&mut self, node: NodeId) -> UsesClause {
        let effects = self
            .tree
            .nodes_of(node, N::EffectPath)
            .collect::<Vec<_>>()
            .into_iter()
            .map(|path| EffectPath {
                segments: self.idents(path),
                span: self.span(path),
            })
            .collect();
        UsesClause {
            effects,
            span: self.span(node),
        }
    }

    fn effect_item(&mut self, node: NodeId) {
        let is_pub = self.item_has_prefix(node, T::Pub);
        let Some(path) = self.tree.node_of(node, N::EffectPath) else {
            return;
        };
        let span = self.span(node);
        self.module.items.push(Item::Effect(EffectDef {
            path: self.idents(path),
            is_pub,
            span,
        }));
    }

    fn fn_params(&mut self, list: NodeId) -> Vec<Param> {
        let mut params = Vec::new();
        for param in self.tree.nodes_of(list, N::Param).collect::<Vec<_>>() {
            let pattern = self
                .pat_child(param)
                .map(|pat| self.lower_pat(pat))
                .unwrap_or_else(|| self.alloc_pat(PatKind::Missing, self.span(param)));
            let inout = self.has(param, T::Inout);
            let ty = self.lower_type_opt(self.type_child(param), self.span(param));
            let default = self
                .expr_children(param)
                .first()
                .map(|&e| self.lower_expr(e));
            params.push(Param {
                pattern,
                inout,
                ty,
                default,
            });
        }
        params
    }

    fn const_item(&mut self, node: NodeId) {
        let is_pub = self.item_has_prefix(node, T::Pub);
        let name = self.item_name(node);
        let ty = self.type_child(node).map(|t| self.lower_type(t));
        let value = self.lower_expr_opt(self.expr_after(node, T::Eq), self.span(node));
        let span = self.span(node);
        self.module.items.push(Item::Const(ConstDef {
            docs: self.docs(node),
            name,
            ty,
            value,
            is_pub,
            span,
        }));
    }

    fn test_item(&mut self, node: NodeId) {
        let span = self.span(node);
        let name = match self.tree.node_of(node, N::StringExpr) {
            Some(string) => {
                let parts = self.string_parts(string);
                let mut name = String::new();
                for part in parts {
                    match part {
                        StrPart::Text(text) => name.push_str(&text),
                        StrPart::Hole { .. } => {
                            self.error(
                                "test-name-hole",
                                self.span(string),
                                "test names are plain strings — no `{}` holes",
                            );
                        }
                    }
                }
                name
            }
            None => String::new(),
        };
        let body = match self.tree.node_of(node, N::Block) {
            Some(block) => self.lower_expr(block),
            None => self.missing_expr(span),
        };
        self.module
            .items
            .push(Item::Test(TestDef { name, body, span }));
    }

    // ---- statements ----

    fn lower_block(&mut self, node: NodeId) -> Block {
        let mut stmts = Vec::new();
        let children = self.tree.child_nodes(node).collect::<Vec<_>>();
        for (position, &child) in children.iter().enumerate() {
            let span = self.span(child);
            let kind = match self.tree.kind(child) {
                N::LetStmt => self.let_stmt(child),
                N::AssignStmt => self.assign_stmt(child),
                N::ExprStmt => {
                    let expr =
                        self.lower_expr_opt(self.expr_children(child).first().copied(), span);
                    // Junk right after it is where the parser gave up reading
                    // this statement, so its value was never deliberately
                    // discarded — which is what `unused-result` would say.
                    if children
                        .get(position + 1)
                        .is_some_and(|&next| self.tree.kind(next) == N::ErrorTree)
                    {
                        self.module.mark_cut_short(expr);
                    }
                    Some(StmtKind::Expr(expr))
                }
                N::ForStmt => self.for_stmt(child),
                // A jump in statement position is an expression statement,
                // because a jump is an expression
                // ([ADR-0045](../../../docs/decisions/0045-never-expressions.md)).
                N::BreakStmt | N::ContinueStmt | N::ReturnStmt => {
                    Some(StmtKind::Expr(self.lower_expr(child)))
                }
                N::AssertStmt => {
                    let exprs = self.expr_children(child);
                    let cond = self.lower_expr_opt(exprs.first().copied(), span);
                    let message = exprs.get(1).map(|&e| self.lower_expr(e));
                    Some(StmtKind::Assert { cond, message })
                }
                _ => None,
            };
            if let Some(kind) = kind {
                stmts.push(Stmt { kind, span });
            }
        }
        let tail = match stmts.last() {
            Some(Stmt {
                kind: StmtKind::Expr(id),
                ..
            }) => {
                let id = *id;
                stmts.pop();
                Some(id)
            }
            _ => None,
        };
        Block { stmts, tail }
    }

    fn let_stmt(&mut self, node: NodeId) -> Option<StmtKind> {
        let mutable = self.has(node, T::Var);
        let span = self.span(node);
        let target = match self.pat_child(node) {
            Some(p) => self.lower_pat(p),
            None => self.alloc_pat(PatKind::Missing, span),
        };
        let ty = self.type_child(node).map(|t| self.lower_type(t));
        let value = self.lower_expr_opt(self.expr_after(node, T::Eq), span);
        Some(StmtKind::Let {
            mutable,
            target,
            ty,
            value,
        })
    }

    fn assign_stmt(&mut self, node: NodeId) -> Option<StmtKind> {
        let span = self.span(node);
        let exprs = self.expr_children(node);
        let target = self.lower_expr_opt(exprs.first().copied(), span);
        let value = self.lower_expr_opt(exprs.get(1).copied(), span);
        let op = self
            .tree
            .tokens(self.lexed, node)
            .find_map(|t| match t.kind {
                T::PlusEq => Some(BinOp::Add),
                T::MinusEq => Some(BinOp::Sub),
                T::StarEq => Some(BinOp::Mul),
                T::SlashEq => Some(BinOp::Div),
                T::PercentEq => Some(BinOp::Rem),
                _ => None,
            });
        self.require_assign_target(target, op.is_some());
        Some(StmtKind::Assign { target, op, value })
    }

    fn require_assign_target(&mut self, target: ExprId, compound: bool) {
        let (kind, span) = {
            let e = self.module.expr(target);
            (e.kind.clone(), e.span)
        };
        match kind {
            ExprKind::Name(_) | ExprKind::Missing => {}
            ExprKind::Field {
                base,
                optional: false,
                ..
            } => self.require_assign_target(base, false),
            ExprKind::Index { base, .. } => self.require_assign_target(base, false),
            ExprKind::Tuple(elems) if !compound && !elems.is_empty() => {
                for elem in elems {
                    self.require_assign_target(elem, false);
                }
            }
            _ => self.error(
                "invalid-assign-target",
                span,
                "only a variable, a field path, an index, or a tuple of those can be assigned",
            ),
        }
    }

    fn for_stmt(&mut self, node: NodeId) -> Option<StmtKind> {
        let span = self.span(node);
        let body = match self.tree.node_of(node, N::Block) {
            Some(block) => self.lower_expr(block),
            None => self.missing_expr(span),
        };
        if self.has(node, T::In) {
            let inout = self.has(node, T::Inout);
            let pat = match self.pat_child(node) {
                Some(p) => self.lower_pat(p),
                None => self.alloc_pat(PatKind::Missing, span),
            };
            let iterable = self.lower_expr_opt(self.expr_after(node, T::In), span);
            return Some(StmtKind::For(ForLoop::Iter {
                inout,
                pat,
                iterable,
                body,
            }));
        }
        let cond = self
            .expr_after_offset(node, self.loop_keyword_end(node))
            .filter(|n| self.tree.kind(*n) != N::Block);
        match cond {
            Some(c) => {
                let cond = self.lower_expr(c);
                Some(StmtKind::For(ForLoop::While { cond, body }))
            }
            None => Some(StmtKind::For(ForLoop::Infinite { body })),
        }
    }

    // ---- expressions ----

    fn lower_expr(&mut self, node: NodeId) -> ExprId {
        let span = self.span(node);
        let kind = match self.tree.kind(node) {
            N::NameExpr => match self.first_ident(node) {
                Some(name) => ExprKind::Name(name.text),
                None => ExprKind::Missing,
            },
            N::LiteralExpr => self.literal(node),
            N::HoleExpr => ExprKind::Hole,
            N::StringExpr => ExprKind::Str(self.string_parts(node)),
            N::ParenExpr => {
                return self.lower_expr_opt(self.expr_children(node).first().copied(), span);
            }
            N::TupleExpr => {
                let elems: Vec<_> = self
                    .expr_children(node)
                    .into_iter()
                    .map(|e| self.lower_expr(e))
                    .collect();
                if elems.len() == 1 {
                    self.error(
                        "one-tuple",
                        span,
                        "a one-element tuple does not exist — remove the comma",
                    );
                    return elems[0];
                }
                ExprKind::Tuple(elems)
            }
            N::ListExpr => ExprKind::List(
                self.expr_children(node)
                    .into_iter()
                    .map(|e| self.lower_expr(e))
                    .collect(),
            ),
            N::MapExpr => {
                let mut entries = Vec::new();
                for entry in self.tree.nodes_of(node, N::MapEntry).collect::<Vec<_>>() {
                    let exprs = self.expr_children(entry);
                    let key = self.lower_expr_opt(exprs.first().copied(), self.span(entry));
                    let value = self.lower_expr_opt(exprs.get(1).copied(), self.span(entry));
                    entries.push((key, value));
                }
                ExprKind::MapLit(entries)
            }
            N::UnaryExpr => {
                let op = if self.has(node, T::Bang) {
                    UnOp::Not
                } else {
                    UnOp::Neg
                };
                let child = self.expr_children(node).first().copied();
                // A negated integer literal is one literal, sign and all. It
                // was a negation applied to a magnitude, and the one value that
                // needs this spelling — `Int.MIN`, whose magnitude is one past
                // `Int.MAX` — was refused as out of range. `pattern_ints`
                // already carried the sign in for exactly this reason.
                if op == UnOp::Neg
                    && let Some(child) = child
                    && self.tree.kind(child) == N::LiteralExpr
                    && let Some(negated) = self.negated_int(child)
                {
                    return self.alloc_expr(negated, span);
                }
                let operand = self.lower_expr_opt(child, span);
                ExprKind::Unary { op, operand }
            }
            N::BinaryExpr => {
                let exprs = self.expr_children(node);
                let lhs = self.lower_expr_opt(exprs.first().copied(), span);
                let rhs = self.lower_expr_opt(exprs.get(1).copied(), span);
                let op = self
                    .tree
                    .tokens(self.lexed, node)
                    .find_map(|t| binop(t.kind));
                match op {
                    Some(op) => ExprKind::Binary { op, lhs, rhs },
                    None => ExprKind::Missing,
                }
            }
            N::FieldExpr => {
                let base = self.lower_expr_opt(self.expr_children(node).first().copied(), span);
                let optional = self.has(node, T::QuestionDot);
                match self.member_name(node) {
                    Some(name) => ExprKind::Field {
                        base,
                        name,
                        optional,
                    },
                    None => ExprKind::Missing,
                }
            }
            N::CallExpr => {
                let callee_node = self.expr_children(node).first().copied();
                let type_args = self
                    .tree
                    .node_of(node, N::TypeArgList)
                    .into_iter()
                    .flat_map(|args| self.tree.child_nodes(args))
                    .filter(|child| is_type_kind(self.tree.kind(*child)))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|ty| self.lower_type(ty))
                    .collect();
                let arg_list = self.tree.node_of(node, N::ArgList);
                let args = arg_list
                    .map(|list| self.lower_args(list))
                    .unwrap_or_default();
                match callee_node {
                    Some(callee) if self.tree.kind(callee) == N::FieldExpr => {
                        let base =
                            self.lower_expr_opt(self.expr_children(callee).first().copied(), span);
                        let optional = self.has(callee, T::QuestionDot);
                        let access_span = self
                            .tree
                            .token_of(
                                self.lexed,
                                callee,
                                if optional { T::QuestionDot } else { T::Dot },
                            )
                            .map(|token| token.span);
                        let open_paren_span = arg_list
                            .and_then(|list| self.tree.token_of(self.lexed, list, T::LParen))
                            .map(|token| token.span);
                        match self.member_name(callee) {
                            Some(name) => ExprKind::MethodCall {
                                base,
                                name,
                                type_args,
                                args,
                                optional,
                                access_span,
                                open_paren_span,
                            },
                            None => ExprKind::Missing,
                        }
                    }
                    _ => {
                        let callee = self.lower_expr_opt(callee_node, span);
                        ExprKind::Call {
                            callee,
                            type_args,
                            args,
                        }
                    }
                }
            }
            N::IndexExpr => {
                let exprs = self.expr_children(node);
                let base = self.lower_expr_opt(exprs.first().copied(), span);
                let index_node = self
                    .tree
                    .child_nodes(node)
                    .filter(|n| {
                        is_expr_kind(self.tree.kind(*n)) || self.tree.kind(*n) == N::RangeExpr
                    })
                    .nth(1);
                let index = self.lower_expr_opt(index_node, span);
                ExprKind::Index { base, index }
            }
            N::RangeExpr => {
                let exprs = self.expr_children(node);
                let start = self.lower_expr_opt(exprs.first().copied(), span);
                let end = self.lower_expr_opt(exprs.get(1).copied(), span);
                let inclusive = self.has(node, T::DotDotEq);
                ExprKind::Range {
                    start,
                    end,
                    inclusive,
                }
            }
            N::IfExpr => {
                let children: Vec<_> = self
                    .tree
                    .child_nodes(node)
                    .filter(|n| is_expr_kind(self.tree.kind(*n)))
                    .collect();
                let cond = self.lower_expr_opt(children.first().copied(), span);
                let then_branch = self.lower_expr_opt(children.get(1).copied(), span);
                let else_branch = children.get(2).map(|&e| self.lower_expr(e));
                ExprKind::If {
                    cond,
                    then_branch,
                    else_branch,
                }
            }
            N::MatchExpr => {
                let scrutinee =
                    self.lower_expr_opt(self.expr_children(node).first().copied(), span);
                let mut arms = Vec::new();
                for arm in self.tree.nodes_of(node, N::MatchArm).collect::<Vec<_>>() {
                    let pat = match self.pat_child(arm) {
                        Some(p) => self.lower_pat(p),
                        None => self.alloc_pat(PatKind::Missing, self.span(arm)),
                    };
                    let guard = self
                        .tree
                        .node_of(arm, N::MatchGuard)
                        .and_then(|g| self.expr_children(g).first().copied())
                        .map(|e| self.lower_expr(e));
                    let body =
                        self.lower_expr_opt(self.expr_after(arm, T::FatArrow), self.span(arm));
                    arms.push(MatchArm { pat, guard, body });
                }
                ExprKind::Match { scrutinee, arms }
            }
            N::SpawnExpr => {
                // `spawn e` is `fn() { e }` started on its own thread: the
                // desugaring is what gives it escaping-capture semantics for
                // free (spec/05).
                let inner = self.lower_expr_opt(self.expr_children(node).first().copied(), span);
                let block = self.alloc_expr(
                    ExprKind::Block(Block {
                        stmts: Vec::new(),
                        tail: Some(inner),
                    }),
                    span,
                );
                let closure = self.alloc_expr(
                    ExprKind::Closure {
                        params: Vec::new(),
                        ret: None,
                        body: block,
                    },
                    span,
                );
                ExprKind::Spawn(closure)
            }
            N::ScopeExpr => {
                let body = self.lower_expr_opt(self.expr_children(node).first().copied(), span);
                let deterministic = self
                    .tree
                    .tokens(self.lexed, node)
                    .any(|token| token.span.text(self.source) == "deterministic");
                ExprKind::Scope {
                    body,
                    deterministic,
                }
            }
            N::ClosureExpr => {
                let params = self
                    .tree
                    .node_of(node, N::ParamList)
                    .map(|list| self.closure_params(list))
                    .unwrap_or_default();
                let ret = self.type_child(node).map(|t| self.lower_type(t));
                let body = match self.tree.node_of(node, N::Block) {
                    Some(block) => self.lower_expr(block),
                    None => self.missing_expr(span),
                };
                ExprKind::Closure { params, ret, body }
            }
            N::TryExpr => {
                let inner = self.lower_expr_opt(self.expr_children(node).first().copied(), span);
                ExprKind::Try(inner)
            }
            N::BreakStmt => ExprKind::Break,
            N::ContinueStmt => ExprKind::Continue,
            N::ReturnStmt => ExprKind::Return(
                self.expr_children(node)
                    .first()
                    .map(|&value| self.lower_expr(value)),
            ),
            N::Block => ExprKind::Block(self.lower_block(node)),
            _ => ExprKind::Missing,
        };
        self.alloc_expr(kind, span)
    }

    /// `-` applied to an integer literal, parsed with the sign attached.
    ///
    /// `None` when the token is not an integer literal — a negated float or
    /// name is an ordinary negation.
    fn negated_int(&mut self, node: NodeId) -> Option<ExprKind> {
        let token = self.tree.tokens(self.lexed, node).next().copied()?;
        if token.kind != T::Int {
            return None;
        }
        let digits: String = token
            .span
            .text(self.source)
            .chars()
            .filter(|c| *c != '_')
            .collect();
        match format!("-{digits}").parse::<i64>() {
            Ok(n) => Some(ExprKind::Int(n)),
            Err(_) => {
                self.error(
                    "int-literal-range",
                    token.span,
                    "integer literal does not fit in Int (64-bit signed)",
                );
                Some(ExprKind::Missing)
            }
        }
    }

    fn literal(&mut self, node: NodeId) -> ExprKind {
        let Some(token) = self.tree.tokens(self.lexed, node).next().copied() else {
            return ExprKind::Missing;
        };
        let text = token.span.text(self.source);
        match token.kind {
            T::Int => {
                let digits: String = text.chars().filter(|c| *c != '_').collect();
                match digits.parse::<i64>() {
                    Ok(n) => ExprKind::Int(n),
                    Err(_) => {
                        self.error(
                            "int-literal-range",
                            token.span,
                            "integer literal does not fit in Int (64-bit signed)",
                        );
                        ExprKind::Missing
                    }
                }
            }
            T::Float => {
                let digits: String = text.chars().filter(|c| *c != '_').collect();
                // A literal too large to hold rounds to infinity, and silently
                // reading it as 0.0 — which is what the fallback used to do —
                // is the furthest possible thing from what was written. Too
                // small rounds to zero, which is the same mistake pointing the
                // other way: `1e-400` was read as `0` with nothing said.
                let underflowed = |n: f64| {
                    n == 0.0
                        && digits
                            .split(['e', 'E'])
                            .next()
                            .is_some_and(|mantissa| mantissa.contains(|c| ('1'..='9').contains(&c)))
                };
                match digits.parse::<f64>() {
                    Ok(n) if n.is_finite() && !underflowed(n) => ExprKind::Float(n),
                    _ => {
                        self.error(
                            "float-literal-range",
                            token.span,
                            "this literal is outside what Float can hold (64-bit IEEE 754)",
                        );
                        ExprKind::Missing
                    }
                }
            }
            T::True => ExprKind::Bool(true),
            T::False => ExprKind::Bool(false),
            _ => ExprKind::Missing,
        }
    }

    fn lower_args(&mut self, list: NodeId) -> Vec<Arg> {
        let mut args = Vec::new();
        for arg in self.tree.nodes_of(list, N::Arg).collect::<Vec<_>>() {
            let label = if self.has(arg, T::Colon) {
                self.first_ident(arg)
            } else {
                None
            };
            let (value, is_ref) = match self.tree.node_of(arg, N::RefExpr) {
                Some(r) => (
                    self.lower_expr_opt(self.expr_children(r).first().copied(), self.span(r)),
                    true,
                ),
                None => (
                    self.lower_expr_opt(self.expr_children(arg).first().copied(), self.span(arg)),
                    false,
                ),
            };
            args.push(Arg {
                label,
                value,
                is_ref,
            });
        }
        args
    }

    fn closure_params(&mut self, list: NodeId) -> Vec<ClosureParam> {
        let mut params = Vec::new();
        for param in self.tree.nodes_of(list, N::Param).collect::<Vec<_>>() {
            let pattern = self
                .pat_child(param)
                .map(|pat| self.lower_pat(pat))
                .unwrap_or_else(|| self.alloc_pat(PatKind::Missing, self.span(param)));
            let ty = self.type_child(param).map(|t| self.lower_type(t));
            params.push(ClosureParam { pattern, ty });
        }
        params
    }

    fn string_parts(&mut self, node: NodeId) -> Vec<StrPart> {
        let mut parts = Vec::new();
        let open = self
            .tree
            .token_of(self.lexed, node, T::StringOpen)
            .map(|token| token.span.text(self.source));
        let multiline = open.is_some_and(|text| text.ends_with("\"\"\""));
        let raw = open.is_some_and(|text| text.starts_with("raw"));
        let indent = multiline
            .then(|| self.multiline_string_indent(node))
            .flatten()
            .unwrap_or_default();
        let mut first_text = true;
        let mut at_line_start = multiline;
        for child in self.tree.node(node).children.clone() {
            match child {
                Child::Token(t) => {
                    let token = self.lexed.tokens[t as usize];
                    if token.kind == T::StringText {
                        let content = token.span.text(self.source);
                        let text = if multiline {
                            let content = if first_text {
                                strip_first_line_ending(content)
                            } else {
                                content
                            };
                            let stripped =
                                strip_multiline_indent(content, &indent, &mut at_line_start);
                            if raw { stripped } else { unescape(&stripped) }
                        } else if raw {
                            content.to_string()
                        } else {
                            unescape(content)
                        };
                        first_text = false;
                        parts.push(StrPart::Text(text));
                    }
                }
                Child::Node(hole) if self.tree.kind(hole) == N::StringHole => {
                    at_line_start = false;
                    let expr_node = self.expr_children(hole).first().copied();
                    let source_text = expr_node
                        .map(|n| self.span(n).text(self.source).to_string())
                        .unwrap_or_default();
                    let expr = self.lower_expr_opt(expr_node, self.span(hole));
                    let format = self
                        .tree
                        .token_of(self.lexed, hole, T::FormatSpec)
                        .and_then(|t| {
                            let text = t.span.text(self.source);
                            match parse_format_spec(&text[1..]) {
                                Ok(spec) => Some(spec),
                                Err(message) => {
                                    self.error("bad-format-spec", t.span, message);
                                    None
                                }
                            }
                        });
                    parts.push(StrPart::Hole {
                        expr,
                        source_text,
                        format,
                    });
                }
                Child::Node(_) => {}
            }
        }
        parts
    }

    fn multiline_string_indent(&self, node: NodeId) -> Option<String> {
        let close = self.tree.token_of(self.lexed, node, T::StringClose)?;
        let before = &self.source[..close.span.start as usize];
        let line_start = before.rfind(['\n', '\r']).map_or(0, |index| index + 1);
        Some(self.source[line_start..close.span.start as usize].to_string())
    }

    // ---- patterns ----

    fn lower_pat(&mut self, node: NodeId) -> PatId {
        let span = self.span(node);
        let kind = match self.tree.kind(node) {
            N::PathPat => {
                let segments = self.idents(node);
                let args = self.tree.node_of(node, N::PatArgList).map(|list| {
                    let has_rest = self.tree.node_of(list, N::RestPat).is_some();
                    let mut args = Vec::new();
                    for arg in self.tree.nodes_of(list, N::PatArg).collect::<Vec<_>>() {
                        let label = if self.has(arg, T::Colon) {
                            self.first_ident(arg)
                        } else {
                            None
                        };
                        let pat = match self.pat_child(arg) {
                            Some(p) => self.lower_pat(p),
                            None => self.alloc_pat(PatKind::Missing, self.span(arg)),
                        };
                        args.push(PatArg { label, pat });
                    }
                    PatArgs { args, has_rest }
                });
                if segments.len() == 1 && segments[0].text == "_" {
                    let refused = match args {
                        Some(args) => {
                            self.error("wildcard-args", span, "`_` takes no arguments");
                            args.args.into_iter().map(|arg| arg.pat).collect()
                        }
                        None => Vec::new(),
                    };
                    PatKind::Wildcard(refused)
                } else {
                    PatKind::Path { segments, args }
                }
            }
            N::TuplePat => {
                let elems = self
                    .tree
                    .child_nodes(node)
                    .filter(|n| is_pat_kind(self.tree.kind(*n)))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|p| self.lower_pat(p))
                    .collect();
                PatKind::Tuple(elems)
            }
            N::LiteralPat => self.literal_pat(node),
            N::RangePat => match self.pattern_ints(node) {
                None => PatKind::Missing,
                Some(ints) => {
                    let inclusive = self.has(node, T::DotDotEq);
                    let lo = ints.first().copied().unwrap_or(0);
                    let hi = ints.get(1).copied().unwrap_or(lo);
                    let empty = if inclusive { lo > hi } else { lo >= hi };
                    if empty {
                        self.error("empty-range-pattern", span, "this range matches nothing");
                    }
                    PatKind::Range { lo, hi, inclusive }
                }
            },
            N::OrPat => {
                let alts = self
                    .tree
                    .child_nodes(node)
                    .filter(|n| is_pat_kind(self.tree.kind(*n)))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|p| self.lower_pat(p))
                    .collect();
                PatKind::Or(alts)
            }
            _ => PatKind::Missing,
        };
        self.alloc_pat(kind, span)
    }

    /// The signed integer literals a pattern writes, in order, or `None` if
    /// one of them is not an `Int`.
    ///
    /// The sign belongs to the number: `-9223372036854775808` is an `Int` and
    /// `9223372036854775808` is not, so parsing the digits and negating
    /// afterwards would reject the one value only this spelling can reach. A
    /// literal that really does not fit is reported where it is written —
    /// reading it as 0 instead, which is what this used to do, made
    /// `99999999999999999999..=100` silently mean `0..=100`.
    fn pattern_ints(&mut self, node: NodeId) -> Option<Vec<i64>> {
        let tokens: Vec<crate::syntax::token::Token> =
            self.tree.tokens(self.lexed, node).copied().collect();
        let mut out = Vec::new();
        let mut negative = false;
        let mut whole = true;
        for token in tokens {
            match token.kind {
                T::Minus => negative = true,
                T::Int => {
                    let digits: String = token
                        .span
                        .text(self.source)
                        .chars()
                        .filter(|c| *c != '_')
                        .collect();
                    let text = if negative {
                        format!("-{digits}")
                    } else {
                        digits
                    };
                    match text.parse::<i64>() {
                        Ok(n) => out.push(n),
                        Err(_) => {
                            self.error(
                                "int-literal-range",
                                token.span,
                                "integer literal does not fit in Int (64-bit signed)",
                            );
                            whole = false;
                        }
                    }
                    negative = false;
                }
                _ => {}
            }
        }
        whole.then_some(out)
    }

    fn literal_pat(&mut self, node: NodeId) -> PatKind {
        if let Some(string) = self.tree.node_of(node, N::StringExpr) {
            let parts = self.string_parts(string);
            let mut text = String::new();
            for part in parts {
                match part {
                    StrPart::Text(t) => text.push_str(&t),
                    StrPart::Hole { .. } => {
                        self.error(
                            "pattern-string-hole",
                            self.span(string),
                            "string patterns are literal — no `{}` holes",
                        );
                    }
                }
            }
            return PatKind::LitStr(text);
        }
        let Some(token) = self.tree.tokens(self.lexed, node).next().copied() else {
            return PatKind::Missing;
        };
        match token.kind {
            T::Int | T::Minus => match self.pattern_ints(node).as_deref() {
                Some([n]) => PatKind::LitInt(*n),
                _ => PatKind::Missing,
            },
            T::True => PatKind::LitBool(true),
            T::False => PatKind::LitBool(false),
            _ => PatKind::Missing,
        }
    }

    // ---- types ----

    fn lower_type_opt(&mut self, node: Option<NodeId>, fallback: Span) -> TypeId {
        match node {
            Some(n) => self.lower_type(n),
            None => self.alloc_type(TypeRefKind::Missing, fallback),
        }
    }

    fn lower_type(&mut self, node: NodeId) -> TypeId {
        let span = self.span(node);
        let kind = match self.tree.kind(node) {
            N::PathType => {
                let segments = self.idents(node);
                let args = self
                    .tree
                    .node_of(node, N::TypeArgList)
                    .map(|list| {
                        self.tree
                            .child_nodes(list)
                            .filter(|n| is_type_kind(self.tree.kind(*n)))
                            .collect::<Vec<_>>()
                            .into_iter()
                            .map(|t| self.lower_type(t))
                            .collect()
                    })
                    .unwrap_or_default();
                TypeRefKind::Path { segments, args }
            }
            N::TupleType => {
                let elems = self
                    .tree
                    .child_nodes(node)
                    .filter(|n| is_type_kind(self.tree.kind(*n)))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|t| self.lower_type(t))
                    .collect();
                TypeRefKind::Tuple(elems)
            }
            N::OptionalType => {
                let inner = self
                    .tree
                    .child_nodes(node)
                    .find(|n| is_type_kind(self.tree.kind(*n)));
                TypeRefKind::Optional(self.lower_type_opt(inner, span))
            }
            N::FnType => {
                let mut types: Vec<TypeId> = self
                    .tree
                    .child_nodes(node)
                    .filter(|n| is_type_kind(self.tree.kind(*n)))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .map(|t| self.lower_type(t))
                    .collect();
                let ret = if self.has(node, T::Arrow) {
                    types.pop()
                } else {
                    None
                };
                let uses = self
                    .tree
                    .node_of(node, N::UsesClause)
                    .map(|clause| self.uses_clause(clause));
                TypeRefKind::Fn {
                    params: types,
                    ret,
                    uses,
                }
            }
            _ => TypeRefKind::Missing,
        };
        self.alloc_type(kind, span)
    }
}

fn binop(kind: TokenKind) -> Option<BinOp> {
    Some(match kind {
        T::Plus => BinOp::Add,
        T::Minus => BinOp::Sub,
        T::Star => BinOp::Mul,
        T::Slash => BinOp::Div,
        T::Percent => BinOp::Rem,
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

fn strip_first_line_ending(text: &str) -> &str {
    text.strip_prefix("\r\n")
        .or_else(|| text.strip_prefix(['\r', '\n']))
        .unwrap_or(text)
}

fn strip_multiline_indent(text: &str, indent: &str, at_line_start: &mut bool) -> String {
    let mut output = String::with_capacity(text.len());
    let mut offset = 0;
    while offset < text.len() {
        let rest = &text[offset..];
        if *at_line_start {
            let leading = rest
                .char_indices()
                .take_while(|(_, c)| matches!(c, ' ' | '\t'))
                .map(|(index, c)| index + c.len_utf8())
                .last()
                .unwrap_or(0);
            let after = &rest[leading..];
            if leading > 0 && after.starts_with(['\r', '\n']) {
                offset += leading;
                continue;
            }
            if rest.starts_with(indent) {
                offset += indent.len();
            }
            *at_line_start = false;
            if offset == text.len() {
                break;
            }
        }

        let rest = &text[offset..];
        if rest.starts_with("\r\n") {
            output.push('\n');
            offset += 2;
            *at_line_start = true;
        } else if rest.starts_with(['\r', '\n']) {
            output.push('\n');
            offset += 1;
            *at_line_start = true;
        } else {
            let c = rest.chars().next().expect("text remains");
            output.push(c);
            offset += c.len_utf8();
        }
    }
    output
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('0') => out.push('\0'),
                Some('\\') => out.push('\\'),
                Some('"') => out.push('"'),
                Some('u') => {
                    if chars.peek() == Some(&'{') {
                        chars.next();
                        let mut hex = String::new();
                        while let Some(&d) = chars.peek() {
                            if d == '}' {
                                chars.next();
                                break;
                            }
                            hex.push(d);
                            chars.next();
                        }
                        // The lexer refuses an escape that names no character,
                        // so this only runs for a program that already will not
                        // check. Silence here is what let one vanish from the
                        // string instead: the replacement character is what a
                        // reader can see.
                        out.push(
                            u32::from_str_radix(&hex, 16)
                                .ok()
                                .and_then(char::from_u32)
                                .unwrap_or(char::REPLACEMENT_CHARACTER),
                        );
                    }
                }
                Some(other) => out.push(other),
                None => {}
            },
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            _ => out.push(c),
        }
    }
    out
}

fn parse_format_spec(spec: &str) -> Result<FormatSpec, String> {
    let mut out = FormatSpec::default();
    let mut chars = spec.chars().peekable();

    match chars.peek() {
        Some('<') => {
            out.align = Some(Align::Left);
            chars.next();
        }
        Some('>') => {
            out.align = Some(Align::Right);
            chars.next();
        }
        Some('^') => {
            out.align = Some(Align::Center);
            chars.next();
        }
        _ => {}
    }
    if chars.peek() == Some(&'+') {
        out.plus = true;
        chars.next();
    }
    if chars.peek() == Some(&'0') {
        out.zero = true;
        chars.next();
    }
    let mut width = String::new();
    while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
        width.push(chars.next().unwrap());
    }
    if !width.is_empty() {
        let value = width
            .parse()
            .map_err(|_| "width is too large".to_string())?;
        if value > MAX_FORMAT_COUNT {
            return Err(format!("width exceeds the maximum of {MAX_FORMAT_COUNT}"));
        }
        out.width = Some(value);
    } else if out.zero {
        return Err("`0` must be followed by a width, e.g. `{n:08}`".to_string());
    }
    if chars.peek() == Some(&',') {
        out.comma = true;
        chars.next();
    }
    if chars.peek() == Some(&'.') {
        chars.next();
        let mut prec = String::new();
        while chars.peek().is_some_and(|c| c.is_ascii_digit()) {
            prec.push(chars.next().unwrap());
        }
        if prec.is_empty() {
            return Err("`.` must be followed by a precision, e.g. `{price:.2}`".to_string());
        }
        let value = prec
            .parse()
            .map_err(|_| "precision is too large".to_string())?;
        if value > MAX_FORMAT_COUNT {
            return Err(format!(
                "precision exceeds the maximum of {MAX_FORMAT_COUNT}"
            ));
        }
        out.precision = Some(value);
    }
    out.kind = match chars.next() {
        None => None,
        Some('x') => Some(FmtKind::HexLower),
        Some('X') => Some(FmtKind::HexUpper),
        Some('b') => Some(FmtKind::Binary),
        Some('e') => Some(FmtKind::Scientific),
        Some('%') => Some(FmtKind::Percent),
        Some(other) => {
            return Err(format!(
                "`{other}` is not part of a format spec — the grammar is \
                 [align][sign][0][width][,][.prec][type]"
            ));
        }
    };
    if let Some(rest) = chars.next() {
        return Err(format!("unexpected `{rest}` after the format type letter"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{lexer, parser};
    use std::collections::HashSet;

    fn lower_ok(source: &str) -> Module {
        let lexed = lexer::lex(source);
        assert_eq!(lexed.diagnostics, vec![]);
        let parsed = parser::parse(source, &lexed);
        assert_eq!(parsed.diagnostics, vec![]);
        let lowered = lower(source, &lexed, &parsed.tree);
        assert_eq!(
            lowered.diagnostics,
            vec![],
            "lowering errors for {source:?}"
        );
        lowered.module
    }

    fn lower_codes(source: &str) -> Vec<&'static str> {
        let lexed = lexer::lex(source);
        let parsed = parser::parse(source, &lexed);
        lower(source, &lexed, &parsed.tree)
            .diagnostics
            .into_iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn items_lower() {
        let module = lower_ok(
            "import std.fs as files\n\nstruct Point {\n    x: Float\n    y: Float\n}\n\nenum Shape {\n    Circle(Float)\n    Empty\n}\n\nlet LIMIT = 100\n\nfn main() uses io {\n    print(\"hi\")\n}\n\ntest \"t\" {\n    assert true\n}\n",
        );
        assert_eq!(module.items.len(), 6);
        let Item::Struct(s) = &module.items[1] else {
            panic!()
        };
        assert_eq!(s.fields.len(), 2);
        let Item::Enum(e) = &module.items[2] else {
            panic!()
        };
        assert_eq!(e.variants[0].payload.len(), 1);
        assert_eq!(e.variants[1].payload.len(), 0);
        let Item::Test(t) = &module.items[5] else {
            panic!()
        };
        assert_eq!(t.name, "t");
    }

    #[test]
    fn a_recovered_opaque_name_is_not_an_opaque_modifier() {
        let source = concat!(
            "struct opaque {}\n",
            "opaque struct Hidden {}\n",
            "opaque enum Choice {}\n",
            "pub opaque resource opaque {}\n",
        );
        let lexed = lexer::lex(source);
        let parsed = parser::parse(source, &lexed);
        assert_eq!(
            parsed
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code)
                .collect::<Vec<_>>(),
            ["opaque-keyword", "opaque-keyword"]
        );
        let module = lower(source, &lexed, &parsed.tree).module;
        let Item::Struct(recovered) = &module.items[0] else {
            panic!("expected recovered struct")
        };
        assert_eq!(recovered.name.text, "opaque");
        assert!(!recovered.is_opaque);
        let Item::Struct(hidden) = &module.items[1] else {
            panic!("expected opaque struct")
        };
        assert_eq!(hidden.name.text, "Hidden");
        assert!(hidden.is_opaque);
        let Item::Enum(choice) = &module.items[2] else {
            panic!("expected opaque enum")
        };
        assert_eq!(choice.name.text, "Choice");
        assert!(choice.is_opaque);
        let Item::Struct(resource) = &module.items[3] else {
            panic!("expected opaque resource")
        };
        assert_eq!(resource.name.text, "opaque");
        assert!(resource.is_pub);
        assert!(resource.is_opaque);
        assert!(resource.is_resource);
    }

    #[test]
    fn item_keywords_recover_as_names_without_becoming_modifiers() {
        fn recovered_item(source: &str) -> Item {
            let lexed = lexer::lex(source);
            let parsed = parser::parse(source, &lexed);
            assert_eq!(
                parsed
                    .diagnostics
                    .iter()
                    .map(|diagnostic| diagnostic.code)
                    .collect::<Vec<_>>(),
                ["keyword-name"],
                "unexpected recovery for {source:?}"
            );
            assert_eq!(parsed.tree.reconstruct(&lexed, source), source);
            let lowered = lower(source, &lexed, &parsed.tree);
            assert!(
                lowered.diagnostics.is_empty(),
                "lowering diagnostics for {source:?}: {:?}",
                lowered.diagnostics
            );
            assert_eq!(lowered.module.items.len(), 1, "lost item for {source:?}");
            lowered.module.items.into_iter().next().unwrap()
        }

        let Item::Struct(item) = recovered_item("struct pub {}\n") else {
            panic!("expected a struct")
        };
        assert_eq!(item.name.text, "pub");
        assert!(!item.is_pub);
        assert!(!item.is_resource);

        let Item::Struct(item) = recovered_item("struct resource {}\n") else {
            panic!("expected a struct")
        };
        assert_eq!(item.name.text, "resource");
        assert!(!item.is_pub);
        assert!(!item.is_resource);

        let Item::Enum(item) = recovered_item("enum pub {}\n") else {
            panic!("expected an enum")
        };
        assert_eq!(item.name.text, "pub");
        assert!(!item.is_pub);

        let Item::Fn(item) = recovered_item("fn pub() {}\n") else {
            panic!("expected a function")
        };
        assert_eq!(item.name.text, "pub");
        assert!(!item.is_pub);

        let Item::Effect(item) = recovered_item("effect pub\n") else {
            panic!("expected an effect")
        };
        assert_eq!(item.path[0].text, "pub");
        assert!(!item.is_pub);

        let Item::Const(item) = recovered_item("let pub = 1\n") else {
            panic!("expected a constant")
        };
        assert_eq!(item.name.text, "pub");
        assert!(!item.is_pub);
    }

    #[test]
    fn item_modifiers_are_recognized_only_before_the_declaration_keyword() {
        fn recovered_item(source: &str) -> Item {
            let lexed = lexer::lex(source);
            let parsed = parser::parse(source, &lexed);
            assert_eq!(
                parsed
                    .diagnostics
                    .iter()
                    .map(|diagnostic| diagnostic.code)
                    .collect::<Vec<_>>(),
                ["keyword-name"],
                "unexpected recovery for {source:?}"
            );
            let lowered = lower(source, &lexed, &parsed.tree);
            assert!(lowered.diagnostics.is_empty());
            assert_eq!(lowered.module.items.len(), 1, "lost item for {source:?}");
            lowered.module.items.into_iter().next().unwrap()
        }

        let Item::Struct(item) = recovered_item("pub struct pub {}\n") else {
            panic!("expected a struct")
        };
        assert_eq!(item.name.text, "pub");
        assert!(item.is_pub);
        assert!(!item.is_resource);

        let Item::Struct(item) = recovered_item("pub resource resource {}\n") else {
            panic!("expected a resource")
        };
        assert_eq!(item.name.text, "resource");
        assert!(item.is_pub);
        assert!(item.is_resource);

        let Item::Enum(item) = recovered_item("pub enum enum {}\n") else {
            panic!("expected an enum")
        };
        assert_eq!(item.name.text, "enum");
        assert!(item.is_pub);

        let Item::Fn(item) = recovered_item("pub fn fn() {}\n") else {
            panic!("expected a function")
        };
        assert_eq!(item.name.text, "fn");
        assert!(item.is_pub);

        let Item::Effect(item) = recovered_item("pub effect effect\n") else {
            panic!("expected an effect")
        };
        assert_eq!(item.path[0].text, "effect");
        assert!(item.is_pub);

        let Item::Const(item) = recovered_item("pub let pub = 1\n") else {
            panic!("expected a constant")
        };
        assert_eq!(item.name.text, "pub");
        assert!(item.is_pub);
    }

    #[test]
    fn imports_separate_the_loaded_path_from_the_written_binding() {
        let module = lower_ok("import geometry as shapes\n");
        let Item::Import(import) = &module.items[0] else {
            panic!("expected an import")
        };
        assert_eq!(
            import
                .path
                .iter()
                .map(|part| part.text.as_str())
                .collect::<Vec<_>>(),
            ["geometry"]
        );
        assert_eq!(
            import.binding.as_ref().map(|name| name.text.as_str()),
            Some("shapes")
        );
        assert_eq!(
            import.bound_name().map(|name| name.text.as_str()),
            Some("shapes")
        );

        let source = "import as.module as pub\n";
        let lexed = lexer::lex(source);
        let parsed = parser::parse(source, &lexed);
        assert_eq!(
            parsed
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code)
                .collect::<Vec<_>>(),
            ["keyword-name", "keyword-name"]
        );
        let module = lower(source, &lexed, &parsed.tree).module;
        let Item::Import(import) = &module.items[0] else {
            panic!("expected an import")
        };
        assert_eq!(
            import
                .path
                .iter()
                .map(|part| part.text.as_str())
                .collect::<Vec<_>>(),
            ["as", "module"]
        );
        assert_eq!(
            import.binding.as_ref().map(|name| name.text.as_str()),
            Some("pub")
        );
    }

    #[test]
    fn a_bare_import_has_one_exact_insertion_and_a_recovery_binding() {
        let source = include_str!(
            "../tests/fixtures/embedded/templates/imports/a_bare_import_names_its_binding-01.wzi"
        );
        let lexed = lexer::lex(source);
        let parsed = parser::parse(source, &lexed);
        assert!(parsed.diagnostics.is_empty());
        let lowered = lower(source, &lexed, &parsed.tree);
        assert_eq!(lowered.diagnostics.len(), 1);
        let diagnostic = &lowered.diagnostics[0];
        assert_eq!(diagnostic.code, "missing-import-alias");
        assert_eq!(diagnostic.fixits.len(), 1);
        assert_eq!(
            diagnostic.fixits[0].applicability,
            Applicability::MachineApplicable
        );
        assert_eq!(diagnostic.fixits[0].edits[0].replacement, " as fs");
        let Item::Import(import) = &lowered.module.items[0] else {
            panic!("expected an import")
        };
        assert!(import.binding.is_none());
        assert_eq!(
            import.bound_name().map(|name| name.text.as_str()),
            Some("fs")
        );
        assert_eq!(
            crate::diagnostics::apply(source, &diagnostic.fixits[0].edits).as_deref(),
            Some("import std.fs as fs\n")
        );

        let crlf = "import std.fs  // keep\r\n";
        let lexed = lexer::lex(crlf);
        let parsed = parser::parse(crlf, &lexed);
        let lowered = lower(crlf, &lexed, &parsed.tree);
        assert_eq!(
            crate::diagnostics::apply(crlf, &lowered.diagnostics[0].fixits[0].edits).as_deref(),
            Some("import std.fs as fs  // keep\r\n")
        );
    }

    #[test]
    fn method_call_shape() {
        let module = lower_ok("fn f() {\n    let n = xs.map(double).len()\n}\n");
        let has_method_call = module
            .exprs
            .iter()
            .any(|e| matches!(&e.kind, ExprKind::MethodCall { name, .. } if name.text == "len"));
        assert!(has_method_call);
    }

    #[test]
    fn closure_sites_ignore_main_placement_and_later_items() {
        fn sites(module: &Module) -> HashSet<ClosureId> {
            module
                .exprs
                .iter()
                .enumerate()
                .filter(|(_, expr)| matches!(&expr.kind, ExprKind::Closure { .. }))
                .map(|(index, _)| module.closure_id(ExprId(index as u32)))
                .collect()
        }

        let before = lower_ok(
            "fn make() -> fn() -> Int { fn() -> Int { 1 } }\n\nfn main() {\n    let outer = fn() -> fn() -> Int { fn() -> Int { 2 } }\n}\n",
        );
        let after = lower_ok(
            "fn main() {\n    let outer = fn() -> fn() -> Int { fn() -> Int { 2 } }\n}\n\nfn make() -> fn() -> Int { fn() -> Int { 1 } }\n\nfn later() {}\n",
        );
        assert_eq!(sites(&before), sites(&after));
    }

    #[test]
    fn for_forms_lower() {
        let module = lower_ok(
            "fn f() {\n    for x in xs {\n    }\n    for inout x in &xs {\n    }\n    for i < 3 {\n    }\n    for {\n        break\n    }\n}\n",
        );
        let Item::Fn(f) = &module.items[0] else {
            panic!()
        };
        let ExprKind::Block(block) = &module.expr(f.body).kind else {
            panic!()
        };
        assert!(matches!(
            &block.stmts[0].kind,
            StmtKind::For(ForLoop::Iter { inout: false, .. })
        ));
        assert!(matches!(
            &block.stmts[1].kind,
            StmtKind::For(ForLoop::Iter { inout: true, .. })
        ));
        assert!(matches!(
            &block.stmts[2].kind,
            StmtKind::For(ForLoop::While { .. })
        ));
        assert!(matches!(
            &block.stmts[3].kind,
            StmtKind::For(ForLoop::Infinite { .. })
        ));
    }

    #[test]
    fn format_specs_parse() {
        assert_eq!(
            parse_format_spec("<10").unwrap(),
            FormatSpec {
                align: Some(Align::Left),
                width: Some(10),
                ..FormatSpec::default()
            }
        );
        assert_eq!(
            parse_format_spec("08").unwrap(),
            FormatSpec {
                zero: true,
                width: Some(8),
                ..FormatSpec::default()
            }
        );
        assert_eq!(
            parse_format_spec(".2").unwrap(),
            FormatSpec {
                precision: Some(2),
                ..FormatSpec::default()
            }
        );
        assert_eq!(
            parse_format_spec(".1%").unwrap(),
            FormatSpec {
                precision: Some(1),
                kind: Some(FmtKind::Percent),
                ..FormatSpec::default()
            }
        );
        assert!(parse_format_spec("q").is_err());
        assert!(parse_format_spec(".").is_err());
        assert_eq!(
            parse_format_spec("65535").unwrap().width,
            Some(MAX_FORMAT_COUNT)
        );
        assert!(parse_format_spec("65536").is_err());
        assert_eq!(
            parse_format_spec(".65535").unwrap().precision,
            Some(MAX_FORMAT_COUNT)
        );
        assert!(parse_format_spec(".65536").is_err());
    }

    #[test]
    fn bad_targets_rejected() {
        assert!(lower_codes("fn f() {\n    f(x) = 3\n}\n").contains(&"invalid-assign-target"));
    }

    #[test]
    fn string_unescape() {
        assert_eq!(unescape("a\\nb"), "a\nb");
        assert_eq!(unescape("{{x}}"), "{x}");
        assert_eq!(unescape("\\u{41}"), "A");
    }
}
