use crate::ast::*;
use crate::compiler_control::CompilerError;
use crate::db::phase::{PhaseMeter, scan};
use crate::diagnostics::Diagnostic;
use crate::numeric::{Exact, LiteralFault};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::{Child, NodeId, SyntaxTree};

mod build;
mod derive;
mod finish;
mod items;
mod patterns;
mod public;
pub use public::{lower, lower_with_request};
mod text;
mod types;
mod walk;

#[cfg(test)]
mod metering_tests;

use NodeKind as N;
use TokenKind as T;
use build::{collect, push};

#[derive(Debug)]
pub struct Lowered {
    pub module: Module,
    pub diagnostics: Vec<Diagnostic>,
}

pub(crate) fn lower_with_meter(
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

struct Lowerer<'s, 'm, 'db> {
    source: &'s str,
    lexed: &'s Lexed,
    tree: &'s SyntaxTree,
    meter: &'m PhaseMeter<'db>,
    module: Module,
    diagnostics: Vec<Diagnostic>,
    closure_owner: ItemId,
    next_closure: u32,
    pending: Vec<walk::Step>,
    completed: Vec<walk::Built>,
    /// Whether the module imports `std.json`, so its types derive codecs.
    imports_json: bool,
    #[cfg(test)]
    copied_children_storage: Option<u64>,
    #[cfg(test)]
    finish_fault: Option<walk::FinishFault>,
    capacity: build::Capacities,
}

impl<'s, 'm, 'db> Lowerer<'s, 'm, 'db> {
    fn new(
        source: &'s str,
        lexed: &'s Lexed,
        tree: &'s SyntaxTree,
        meter: &'m PhaseMeter<'db>,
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

    /// The same lowering, continued over another text: the module, its
    /// diagnostics and what their storage has reserved carry over.
    fn resume<'t>(
        self,
        source: &'t str,
        lexed: &'t Lexed,
        tree: &'t SyntaxTree,
    ) -> Lowerer<'t, 'm, 'db> {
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
        let start = self.span(node)?.start;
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
        if left >= self.lexed.tokens.len() {
            return Ok(String::new());
        }
        let mut lines = Vec::new();
        let mut capacity = 0;
        let mut index = left;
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
                    push(self.meter, &mut lines, &mut capacity, text)?;
                }
                _ => break,
            }
        }
        let mut output = String::new();
        let mut output_capacity = 0;
        for (index, line) in lines.into_iter().rev().enumerate() {
            self.meter.work(1)?;
            if index != 0 {
                self.meter
                    .append_text(&mut output, &mut output_capacity, "\n")?;
            }
            self.meter
                .append_text(&mut output, &mut output_capacity, line)?;
        }
        Ok(output)
    }

    fn name(&self, token: crate::syntax::token::Token) -> Result<Name, CompilerError> {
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

    fn item_declaration(
        &self,
        node: NodeId,
    ) -> Result<Option<crate::syntax::token::Token>, CompilerError> {
        let kind = self.kind(node)?;
        self.find_token(node, |token| match kind {
            N::StructItem => matches!(token.kind, T::Struct | T::Resource),
            N::EnumItem => token.kind == T::Enum,
            N::FnItem | N::RequirementItem | N::RejectedFunction => token.kind == T::Fn,
            N::ConstItem => token.kind == T::Let,
            N::EffectItem => token.kind == T::Effect,
            N::InterfaceItem => token.kind == T::Interface,
            N::ConformItem => token.kind == T::Conform,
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
        self.expr_after_offset(
            node,
            self.token_of(node, marker)?.map(|token| token.span.end),
        )
    }

    fn expr_after_offset(
        &self,
        node: NodeId,
        at: Option<u32>,
    ) -> Result<Option<NodeId>, CompilerError> {
        let at = at.unwrap_or(0);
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
        let mut children = self.children(node)?;
        while let Some(child) = children.next_node()? {
            if is_type_kind(self.kind(child)?) {
                return Ok(Some(child));
            }
        }
        Ok(None)
    }

    fn pat_child(&self, node: NodeId) -> Result<Option<NodeId>, CompilerError> {
        let mut children = self.children(node)?;
        while let Some(child) = children.next_node()? {
            if is_pat_kind(self.kind(child)?) {
                return Ok(Some(child));
            }
        }
        Ok(None)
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
        Ok(self
            .walk(walk::Input::new(
                self.meter,
                walk::Role::Expr,
                Some(node),
                self.span(node)?,
            )?)?
            .expr())
    }

    #[cfg(test)]
    fn lower_pat(&mut self, node: NodeId) -> Result<PatId, CompilerError> {
        Ok(self
            .walk(walk::Input::new(
                self.meter,
                walk::Role::Pat,
                Some(node),
                self.span(node)?,
            )?)?
            .pat())
    }

    fn string_parts(&mut self, node: NodeId) -> Result<Vec<StrPart>, CompilerError> {
        Ok(self
            .walk(walk::Input::new(
                self.meter,
                walk::Role::StringParts,
                Some(node),
                self.span(node)?,
            )?)?
            .parts())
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
        // one piece apart: a mistake they had not made, on top of the one they
        // had ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
        | N::ErrorTree
    )
}

fn binop(kind: TokenKind) -> Option<BinOp> {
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
mod tests {
    use super::*;
    use crate::syntax::tree::Node;
    use std::collections::HashSet;

    fn lower(source: &str, lexed: &Lexed, tree: &SyntaxTree) -> Lowered {
        crate::db::phase::with_test_meter(Default::default(), source, |meter, _| {
            lower_with_meter(source, lexed, tree, meter)
        })
        .0
        .unwrap()
    }

    fn with_lowerer<T>(
        source: &str,
        lexed: &Lexed,
        tree: &SyntaxTree,
        work: impl FnOnce(&mut Lowerer<'_, '_, '_>) -> T,
    ) -> T {
        crate::db::phase::with_test_meter(Default::default(), source, |meter, _| {
            let mut lowerer = Lowerer::new(source, lexed, tree, meter)?;
            lowerer.closure_owner = ItemId::Main;
            Ok(work(&mut lowerer))
        })
        .0
        .unwrap()
    }

    fn parse_format_spec(spec: &str) -> Result<FormatSpec, String> {
        crate::db::phase::with_test_meter(Default::default(), spec, |meter, _| {
            text::parse_format_spec(meter, spec)
        })
        .0
        .unwrap()
    }

    fn unescape(text: &str) -> String {
        crate::db::phase::with_test_meter(Default::default(), text, |meter, _| {
            text::unescape(meter, text)
        })
        .0
        .unwrap()
    }

    fn lower_ok(source: &str) -> Module {
        let lexed = crate::syntax::lex(source).unwrap();
        assert_eq!(lexed.diagnostics, vec![]);
        let parsed = crate::syntax::parse(source).unwrap();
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
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        lower(source, &lexed, &parsed.tree)
            .diagnostics
            .into_iter()
            .map(|d| d.code)
            .collect()
    }

    #[test]
    fn type_and_pattern_arenas_lower_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            const DEPTH: usize = 20_000;
            let source = "Item";
            let lexed = crate::syntax::lex(source).unwrap();
            let span = lexed.tokens[0].span;
            for (leaf, branch) in [(N::PathType, N::OptionalType), (N::PathPat, N::TuplePat)] {
                let mut nodes = vec![Node {
                    kind: leaf,
                    span,
                    children: vec![Child::Token(0)],
                }];
                for index in 1..=DEPTH {
                    nodes.push(Node {
                        kind: branch,
                        span,
                        children: vec![Child::Node(NodeId(index as u32 - 1))],
                    });
                }
                let tree = SyntaxTree {
                    nodes,
                    root: NodeId(DEPTH as u32),
                };
                with_lowerer(source, &lexed, &tree, |lowerer| {
                    if branch == N::OptionalType {
                        let mut id = lowerer.lower_type(tree.root).unwrap();
                        for _ in 0..DEPTH {
                            let TypeRefKind::Optional(inner) = lowerer.module.ty(id).kind else {
                                panic!("an optional layer was lost");
                            };
                            id = inner;
                        }
                        assert!(matches!(
                            &lowerer.module.ty(id).kind,
                            TypeRefKind::Path { segments, args }
                                if segments[0].text == "Item" && args.is_empty()
                        ));
                    } else {
                        let mut id = lowerer.lower_pat(tree.root).unwrap();
                        for _ in 0..DEPTH {
                            let PatKind::Tuple(children) = &lowerer.module.pat(id).kind else {
                                panic!("a tuple pattern layer was lost");
                            };
                            assert_eq!(children.len(), 1);
                            id = children[0];
                        }
                        assert!(matches!(
                            &lowerer.module.pat(id).kind,
                            PatKind::Path { segments, args }
                                if segments[0].text == "Item" && args.is_none()
                        ));
                    }
                    assert!(lowerer.diagnostics.is_empty());
                });
            }
        })
        .join()
        .expect("type and pattern lowering fits the ordinary thread stack");
    }

    #[test]
    fn assignment_paths_keep_diagnostic_order_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            let lexed = crate::syntax::lex("").unwrap();
            let tree = crate::syntax::parse("").unwrap().tree.clone();
            with_lowerer("", &lexed, &tree, |lowerer| {
                let first = Span { start: 1, end: 2 };
                let second = Span { start: 3, end: 4 };
                let bad = lowerer
                    .alloc_expr(ExprKind::Int(crate::numeric::Exact::from_i64(1)), first)
                    .unwrap();
                let mut path = bad;
                for _ in 0..20_000 {
                    path = lowerer
                        .alloc_expr(
                            ExprKind::Field {
                                base: path,
                                name: Name {
                                    text: "field".into(),
                                    span: first,
                                },
                                optional: false,
                            },
                            first,
                        )
                        .unwrap();
                }
                let other = lowerer
                    .alloc_expr(ExprKind::Int(crate::numeric::Exact::from_i64(2)), second)
                    .unwrap();
                let tuple = lowerer
                    .alloc_expr(ExprKind::Tuple(vec![path, other]), first)
                    .unwrap();
                lowerer.require_assign_target(tuple, false).unwrap();
                assert_eq!(
                    lowerer
                        .diagnostics
                        .iter()
                        .map(|d| (d.code, d.span))
                        .collect::<Vec<_>>(),
                    vec![
                        ("invalid-assign-target", first),
                        ("invalid-assign-target", second)
                    ]
                );
            });
        })
        .join()
        .expect("assignment validation fits the ordinary thread stack");
    }

    #[test]
    fn items_lower() {
        let module = lower_ok(
            "import std.fs as files\n\nstruct Point {\n    x: Float\n    y: Float\n}\n\nenum Shape {\n    Circle(Float)\n    Empty\n}\n\nlet LIMIT = 100\n\nfn main() uses io {\n    print(\"hi\")\n}\n\ntest \"t\" {\n    assert true\n}\n",
        );
        assert_eq!(module.written_items().len(), 6);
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
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        assert_eq!(
            parsed
                .diagnostics
                .iter()
                .map(|diagnostic| diagnostic.code)
                .collect::<Vec<_>>(),
            ["keyword-name", "keyword-name"]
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
            let lexed = crate::syntax::lex(source).unwrap();
            let parsed = crate::syntax::parse(source).unwrap();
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

        let Item::Interface(item) = recovered_item("interface pub {}\n") else {
            panic!("expected an interface")
        };
        assert_eq!(item.name.text, "pub");
        assert!(!item.is_pub);
    }

    #[test]
    fn item_modifiers_are_recognized_only_before_the_declaration_keyword() {
        fn recovered_item(source: &str) -> Item {
            let lexed = crate::syntax::lex(source).unwrap();
            let parsed = crate::syntax::parse(source).unwrap();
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

        let Item::Interface(item) = recovered_item("pub interface interface {}\n") else {
            panic!("expected an interface")
        };
        assert_eq!(item.name.text, "interface");
        assert!(item.is_pub);
    }

    /// `read` before a parameter's type is its mode; anywhere else it is a name,
    /// including a parameter, a function, and a type spelled `read`.
    #[test]
    fn read_is_a_parameter_mode_only_before_a_type() {
        let module = lower_ok(
            "fn read(read: read List<Int>, other: read, path: read.Path, last: Int) -> Int {\n    read.len()\n}\n",
        );
        let [Item::Fn(function)] = module.items.as_slice() else {
            panic!("unexpected items: {:?}", module.items)
        };
        assert_eq!(function.name.text, "read");
        let modes: Vec<_> = function
            .params
            .iter()
            .map(|param| (param.read, param.inout))
            .collect();
        assert_eq!(
            modes,
            [
                (true, false),
                (false, false),
                (false, false),
                (false, false)
            ]
        );
    }

    /// A conformance's functions follow it as ordinary function items that
    /// name it, each with its own site, and every bound is a type.
    #[test]
    fn interfaces_and_conformances_lower_to_their_items() {
        let module = lower_ok(
            "pub interface Sink<Item: Show> {\n    /// Takes one item.\n    fn take(sink: inout Self, item: Item) uses io\n    fn count(sink: Self) -> Int\n}\n\nconform shapes.Buffer<T: Show + Iterator<Int>> to Sink<T> {\n    fn take(buffer: inout Buffer<T>, item: T) uses io {\n        print(\"{item}\")\n    }\n\n    fn count(buffer: Buffer<T>) -> Int {\n        0\n    }\n}\n\nfn after() {\n}\n",
        );
        let [
            Item::Interface(interface),
            Item::Conform(conform),
            Item::Fn(take),
            Item::Fn(count),
            Item::Fn(after),
        ] = module.items.as_slice()
        else {
            panic!("unexpected items: {:?}", module.items)
        };
        assert_eq!(interface.name.text, "Sink");
        assert!(interface.is_pub);
        let [item] = interface.generics.as_slice() else {
            panic!("one interface parameter")
        };
        assert_eq!(item.bounds.len(), 1);
        let [first, second] = interface.requirements.as_slice() else {
            panic!("two requirements")
        };
        assert_eq!(first.name.text, "take");
        assert_eq!(first.docs, "Takes one item.");
        assert_eq!(first.params.len(), 2);
        assert!(first.params[0].inout);
        assert!(first.ret.is_none());
        assert!(first.uses.is_some());
        assert_eq!(second.name.text, "count");
        assert!(second.ret.is_some());

        let target: Vec<_> = conform
            .target
            .iter()
            .map(|name| name.text.as_str())
            .collect();
        assert_eq!(target, ["shapes", "Buffer"]);
        let [parameter] = conform.generics.as_slice() else {
            panic!("one conformance parameter")
        };
        let bounds: Vec<_> = parameter
            .bounds
            .iter()
            .map(|bound| match &module.ty(*bound).kind {
                TypeRefKind::Path { segments, args } => (segments[0].text.as_str(), args.len()),
                other => panic!("a bound lowered as {other:?}"),
            })
            .collect();
        assert_eq!(bounds, [("Show", 0), ("Iterator", 1)]);
        let TypeRefKind::Path { segments, args } = &module.ty(conform.interface).kind else {
            panic!("the interface is a path type")
        };
        assert_eq!(segments[0].text, "Sink");
        assert_eq!(args.len(), 1);

        assert_eq!(take.conformance, Some(1));
        assert_eq!(count.conformance, Some(1));
        assert_eq!(after.conformance, None);
        assert_eq!(
            [take.site, count.site, after.site],
            [ItemId::Item(2), ItemId::Item(3), ItemId::Item(4)]
        );
    }

    /// A requirement's refused body is not read as its return type.
    #[test]
    fn a_requirement_with_a_refused_body_returns_nothing() {
        let source = "interface Describe {\n    fn describe(value: Self) {\n        1\n    }\n}\n";
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        let codes: Vec<_> = parsed.diagnostics.iter().map(|d| d.code).collect();
        assert_eq!(codes, ["requirement-body"]);
        let lowered = lower(source, &lexed, &parsed.tree);
        let [Item::Interface(interface)] = lowered.module.items.as_slice() else {
            panic!("one interface")
        };
        assert!(interface.requirements[0].ret.is_none());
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
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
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
    fn a_bare_import_binds_its_last_segment() {
        for source in [
            "import std.fs\n",
            "import std.fs",
            "import std.fs  // keep\r\n",
            "import lexer.TokenKind\r\n",
        ] {
            let lexed = crate::syntax::lex(source).unwrap();
            let parsed = crate::syntax::parse(source).unwrap();
            assert!(parsed.diagnostics.is_empty(), "{source:?}");
            let lowered = lower(source, &lexed, &parsed.tree);
            assert!(lowered.diagnostics.is_empty(), "{source:?}");
            let Item::Import(import) = &lowered.module.items[0] else {
                panic!("expected an import")
            };
            assert!(import.binding.is_none());
            let bound = import
                .bound_name()
                .expect("the last segment is the binding");
            let last = import.path.last().expect("a path");
            assert_eq!(bound.span, last.span, "{source:?}");
            assert!(source.starts_with("import ") && source.contains(bound.text.as_str()));
        }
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
    fn lowering_preserves_argument_loop_and_closure_allocation_order() {
        let module = lower_ok(
            "fn main() {\n    let indirect = maker(fn() { 11 })(fn() { 12 })\n    let method = maker(fn() { 21 }).take(fn() { 22 })\n    for entry in maker(fn() { 31 }) { let local = fn() { 32 } }\n    while maker(fn() { 41 }) { let local = fn() { 42 } }\n    let spawned = spawn fn() { 51 }\n}\n",
        );
        let ints: Vec<_> = module
            .exprs
            .iter()
            .filter_map(|expr| match expr.kind {
                ExprKind::Int(value) => value.as_i64(),
                _ => None,
            })
            .collect();
        assert_eq!(ints, [12, 11, 22, 21, 32, 31, 42, 41, 51]);
        let closures: Vec<_> = module
            .exprs
            .iter()
            .enumerate()
            .filter(|(_, expr)| matches!(expr.kind, ExprKind::Closure { .. }))
            .map(|(index, _)| module.closure_id(ExprId(index as u32)))
            .collect();
        assert_eq!(
            closures,
            (0..10)
                .map(|ordinal| ClosureId::new(ItemId::Main, ordinal))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn expression_continuations_lower_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            const DEPTH: usize = 20_000;
            let source = "0";
            let lexed = crate::syntax::lex(source).unwrap();
            let span = lexed.tokens[0].span;
            let mut nodes = vec![Node {
                kind: N::LiteralExpr,
                span,
                children: vec![Child::Token(0)],
            }];
            let mut root = NodeId(0);
            for _ in 0..DEPTH {
                let statement = NodeId(nodes.len() as u32);
                nodes.push(Node {
                    kind: N::ExprStmt,
                    span,
                    children: vec![Child::Node(root)],
                });
                let block = NodeId(nodes.len() as u32);
                nodes.push(Node {
                    kind: N::Block,
                    span,
                    children: vec![Child::Node(statement)],
                });
                root = NodeId(nodes.len() as u32);
                nodes.push(Node {
                    kind: N::ClosureExpr,
                    span,
                    children: vec![Child::Node(block)],
                });
            }
            let tree = SyntaxTree { nodes, root };
            with_lowerer(source, &lexed, &tree, |lowerer| {
                let mut expr = lowerer.lower_expr(root).unwrap();
                assert!(lowerer.diagnostics.is_empty());
                assert_eq!(lowerer.module.exprs.len(), 2 * DEPTH + 1);
                for ordinal in (0..DEPTH).rev() {
                    assert_eq!(
                        lowerer.module.closure_id(expr),
                        ClosureId::new(ItemId::Main, ordinal as u32)
                    );
                    let ExprKind::Closure { body, .. } = lowerer.module.expr(expr).kind else {
                        panic!("a closure")
                    };
                    let ExprKind::Block(block) = &lowerer.module.expr(body).kind else {
                        panic!("a closure body")
                    };
                    assert!(block.stmts.is_empty());
                    expr = block.tail.expect("the nested closure or literal");
                }
                assert!(matches!(lowerer.module.expr(expr).kind, ExprKind::Int(value) if value == crate::numeric::Exact::from_i64(0)));
            });
        })
        .join()
        .expect("expression lowering fits the ordinary thread stack");
    }

    #[test]
    fn pattern_string_holes_share_the_expression_continuations() {
        std::thread::spawn(|| {
            const DEPTH: usize = 60;
            let mut inner = "0".to_string();
            for _ in 0..DEPTH {
                inner = format!("match 0 {{ \"{{{inner}}}\" => 0 }}");
            }
            let source = format!("fn main() {{\n    {inner}\n}}\n");
            let lexed = crate::syntax::lex(&source).unwrap();
            let parsed = crate::syntax::parse(&source).unwrap();
            assert!(lexed.diagnostics.is_empty());
            assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
            let lowered = lower(&source, &lexed, &parsed.tree);
            assert_eq!(lowered.diagnostics.len(), DEPTH);
            assert!(
                lowered
                    .diagnostics
                    .iter()
                    .all(|diagnostic| diagnostic.code == "pattern-string-hole")
            );
            assert!(
                lowered
                    .diagnostics
                    .windows(2)
                    .all(|pair| pair[0].span.start > pair[1].span.start)
            );
        })
        .join()
        .expect("mixed pattern and expression lowering fits the ordinary thread stack");
    }

    #[test]
    fn rejected_functions_keep_signature_children_without_item_or_closure_identity() {
        let source = "fn main() {\nfn helper<T: Copy>(x: read T, y: inout Int, z: Int = unknown) -> T uses io { x }\nhelper(1)\n}\n";
        let lexed = crate::syntax::lex(source).unwrap();
        let parsed = crate::syntax::parse(source).unwrap();
        assert_eq!(
            parsed
                .diagnostics
                .iter()
                .map(|d| d.code)
                .collect::<Vec<_>>(),
            ["local-named-function"]
        );
        let lowered = lower(source, &lexed, &parsed.tree);
        assert!(lowered.diagnostics.is_empty());
        let module = lowered.module;
        assert_eq!(module.items.len(), 1);
        assert!(
            !module
                .exprs
                .iter()
                .any(|expr| matches!(expr.kind, ExprKind::Closure { .. }))
        );
        let Item::Fn(main) = &module.items[0] else {
            panic!("main")
        };
        let ExprKind::Block(block) = &module.expr(main.body).kind else {
            panic!("body")
        };
        let StmtKind::RejectedFunction(function) = &block.stmts[0].kind else {
            panic!("rejected function")
        };
        assert_eq!(function.name.text, "helper");
        assert_eq!(function.generics.len(), 1);
        assert_eq!(function.generics[0].bounds.len(), 1);
        assert_eq!(function.params.len(), 3);
        assert!(function.params[0].read && !function.params[0].inout);
        assert!(function.params[1].inout && !function.params[1].read);
        assert!(
            matches!(&module.expr(function.params[2].default.unwrap()).kind, ExprKind::Name(name) if name == "unknown")
        );
        assert!(function.ret.is_some());
        assert_eq!(
            function.uses.as_ref().unwrap().effects[0].segments[0].text,
            "io"
        );
        assert!(matches!(
            module.expr(function.body).kind,
            ExprKind::Block(_)
        ));
        assert!(matches!(
            module.expr(block.tail.unwrap()).kind,
            ExprKind::Call { .. }
        ));
    }

    #[test]
    fn rejected_string_patterns_keep_holes_as_marks_and_preserve_real_arm_bodies() {
        for source in [
            "fn main() {\nmatch text {\n\"{\" => \"}\"\n_ => missing\n}\n}\n",
            "fn main() {\nmatch text {\n\"{unknown}\" => bad_body\n_ => missing\n}\n}\n",
        ] {
            let lexed = crate::syntax::lex(source).unwrap();
            let parsed = crate::syntax::parse(source).unwrap();
            let lowered = lower(source, &lexed, &parsed.tree);
            assert_eq!(
                lowered
                    .diagnostics
                    .iter()
                    .filter(|d| d.code == "pattern-string-hole")
                    .count(),
                1
            );
            let module = lowered.module;
            let arms = module
                .exprs
                .iter()
                .find_map(|expr| match &expr.kind {
                    ExprKind::Match { arms, .. } => Some(arms),
                    _ => None,
                })
                .unwrap();
            assert_eq!(arms.len(), 2);
            let PatKind::Missing(children) = &module.pat(arms[0].pat).kind else {
                panic!("marked pattern")
            };
            assert_eq!(children.len(), 1);
            assert!(
                matches!(&module.expr(arms[1].body).kind, ExprKind::Name(name) if name == "missing")
            );
            if source.contains("bad_body") {
                assert!(
                    matches!(&module.expr(arms[0].body).kind, ExprKind::Name(name) if name == "bad_body")
                );
            } else {
                assert!(
                    matches!(&module.expr(arms[0].body).kind, ExprKind::Missing(children) if children.is_empty())
                );
            }
        }
    }

    #[test]
    fn nested_lowering_diagnostics_keep_their_original_order() {
        assert_eq!(
            lower_codes(
                "fn main() {\n    match 0 { \"{9999999999999999999999999999999999999999:q}\" => (0,) }\n}\n"
            ),
            [
                "int-literal-range",
                "bad-format-spec",
                "pattern-string-hole",
                "one-tuple"
            ]
        );
    }

    #[test]
    fn loop_forms_lower_to_one_neutral_model() {
        let module = lower_ok(
            "fn f() {\n    for x in xs {\n    }\n    for inout x in &xs {\n    }\n    while i < 3 {\n    }\n    loop {\n        break\n    }\n}\n",
        );
        let Item::Fn(f) = &module.items[0] else {
            panic!()
        };
        let ExprKind::Block(block) = &module.expr(f.body).kind else {
            panic!()
        };
        assert!(matches!(
            &block.stmts[0].kind,
            StmtKind::Loop(LoopKind::Iter { inout: false, .. })
        ));
        assert!(matches!(
            &block.stmts[1].kind,
            StmtKind::Loop(LoopKind::Iter { inout: true, .. })
        ));
        assert!(matches!(
            &block.stmts[2].kind,
            StmtKind::Loop(LoopKind::While { .. })
        ));
        assert!(matches!(
            &block.stmts[3].kind,
            StmtKind::Loop(LoopKind::Infinite { .. })
        ));
    }

    #[test]
    fn conditional_patterns_lower_onto_match_and_loop() {
        let source = "fn f() {\n    if let Some(x) = y {\n        g(x)\n    }\n    while let Some(top) = q.pop() {\n        g(top)\n    }\n}\n";
        let module = lower_ok(source);
        let Item::Fn(f) = &module.items[0] else {
            panic!()
        };
        let ExprKind::Block(block) = &module.expr(f.body).kind else {
            panic!()
        };
        let StmtKind::Expr(test) = block.stmts[0].kind else {
            panic!("{:?}", block.stmts[0].kind)
        };
        let ExprKind::Match {
            arms, source: kind, ..
        } = &module.expr(test).kind
        else {
            panic!()
        };
        assert_eq!(*kind, MatchSource::IfLet { has_else: false });
        assert!(matches!(module.pat(arms[1].pat).kind, PatKind::Wildcard(_)));
        assert!(module.pat(arms[1].pat).span.is_empty());
        assert!(matches!(
            &module.expr(arms[1].body).kind,
            ExprKind::Block(Block { stmts, tail: None }) if stmts.is_empty()
        ));

        let StmtKind::Loop(LoopKind::Infinite { body }) = &block.stmts[1].kind else {
            panic!("{:?}", block.stmts[1].kind)
        };
        let ExprKind::Block(Block {
            tail: Some(test), ..
        }) = &module.expr(*body).kind
        else {
            panic!()
        };
        let ExprKind::Match {
            arms, source: kind, ..
        } = &module.expr(*test).kind
        else {
            panic!()
        };
        assert_eq!(*kind, MatchSource::WhileLet);
        assert!(matches!(module.expr(arms[1].body).kind, ExprKind::Break));
        let spans = [
            block.stmts[1].span,
            module.expr(*body).span,
            module.expr(*test).span,
        ];
        assert!(
            spans[0] != spans[1] && spans[1] != spans[2] && spans[0] != spans[2],
            "cleanup plans are keyed by span: {spans:?}"
        );
    }

    #[test]
    fn adjacent_comparisons_lower_to_one_chain() {
        fn tail(source: &str) -> (Module, ExprId) {
            let lexed = crate::syntax::lex(source).unwrap();
            let parsed = crate::syntax::parse(source).unwrap();
            let module = lower(source, &lexed, &parsed.tree).module;
            let Item::Fn(f) = &module.items[0] else {
                panic!()
            };
            let ExprKind::Block(block) = &module.expr(f.body).kind else {
                panic!()
            };
            let tail = block.tail.expect("a tail expression");
            (module, tail)
        }
        let (module, chain) = tail("fn f() {\n    a < b <= c < d\n}\n");
        let ExprKind::Chain { operands, ops } = &module.expr(chain).kind else {
            panic!("{:?}", module.expr(chain).kind)
        };
        let names: Vec<_> = operands
            .iter()
            .map(|operand| match &module.expr(*operand).kind {
                ExprKind::Name(name) => name.as_str(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(names, ["a", "b", "c", "d"]);
        assert_eq!(ops, &[BinOp::Lt, BinOp::Le, BinOp::Lt]);

        let (module, grouped) = tail("fn f() {\n    (a < b) <= c\n}\n");
        assert!(matches!(
            module.expr(grouped).kind,
            ExprKind::Binary { op: BinOp::Le, .. }
        ));

        let (module, refused) = tail("fn f() {\n    a < b > c\n}\n");
        assert!(matches!(
            &module.expr(refused).kind,
            ExprKind::Chain { ops, .. } if ops == &[BinOp::Lt, BinOp::Gt]
        ));

        let (module, joined) = tail("fn f() {\n    a < b && b < c\n}\n");
        assert!(matches!(
            module.expr(joined).kind,
            ExprKind::Binary { op: BinOp::And, .. }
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
