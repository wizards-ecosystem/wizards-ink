#[cfg(debug_assertions)]
pub(super) mod invariants;
mod walk;

use std::collections::HashMap;

use crate::numeric::{Exact, NumOp};
use crate::span::Span;

pub const MAX_FORMAT_COUNT: u32 = u16::MAX as u32;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ExprId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PatId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TypeId(pub u32);

/// A closure's identity in one module, stable while an item or `main` grows by appended source.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct ClosureId {
    owner: ItemId,
    ordinal: u32,
}

impl ClosureId {
    pub(crate) fn new(owner: ItemId, ordinal: u32) -> Self {
        Self { owner, ordinal }
    }

    pub(crate) fn owner(self) -> ItemId {
        self.owner
    }

    pub(crate) fn ordinal(self) -> u32 {
        self.ordinal
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum ItemId {
    Main,
    Item(u32),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

/// Where a module shows its derived source: at the declaration each block came from.
#[derive(Clone, Default, Debug)]
pub struct ShownSpans {
    text_start: Option<u32>,
    blocks: Vec<(Span, Option<Span>)>,
}

impl ShownSpans {
    pub(crate) fn new(text_start: Option<u32>, blocks: Vec<(Span, Option<Span>)>) -> Self {
        Self { text_start, blocks }
    }

    pub(crate) fn text_start(&self) -> Option<u32> {
        self.text_start
    }

    pub(crate) fn blocks(&self) -> &[(Span, Option<Span>)] {
        &self.blocks
    }

    pub fn shown(&self, span: Span) -> Span {
        let Some(start) = self.text_start else {
            return span;
        };
        if span.start < start {
            return span;
        }
        let covering = self
            .blocks
            .iter()
            .find(|(block, _)| block.start <= span.start && span.end <= block.end);
        match covering {
            Some((_, Some(named))) => *named,
            _ => Span::new(start, start),
        }
    }
}

/// What a primitive call in a foreign declaration's wrappers reaches: the declaration's item, its member, and a resource's method.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ForeignCall {
    pub item: u32,
    pub member: u32,
    pub method: Option<u32>,
}

#[derive(Clone, Default, Debug)]
pub struct Module {
    pub items: Vec<Item>,
    pub import_edges: u64,
    /// The JSON codecs derived after the written items ([ADR-0159]).
    pub derived: Option<Derived>,
    /// The generated source of each component declaration, and the name that declaration is shown at.
    pub wrapped: Vec<(Span, Span)>,
    /// Each foreign primitive call the wrappers make, by its span, in source order, and what it reaches.
    pub foreign_calls: Vec<(Span, ForeignCall)>,
    pub exprs: Vec<Expr>,
    pub pats: Vec<Pat>,
    pub types: Vec<TypeRef>,
    closure_ids: HashMap<ExprId, ClosureId>,
    closure_exprs: HashMap<ClosureId, ExprId>,
    /// The value of every expression statement the parser had to cut short.
    cut_short: Vec<ExprId>,
    /// The language level the module was read at, which only the checker consults.
    pub level: crate::level::Level,
}

impl Module {
    pub(crate) fn at(level: crate::level::Level) -> Self {
        Self {
            level,
            ..Self::default()
        }
    }

    pub fn written_items(&self) -> &[Item] {
        match &self.derived {
            Some(derived) => &self.items[..derived.first_item as usize],
            None => &self.items,
        }
    }

    pub fn derived_items(&self) -> &[Item] {
        &self.items[self.written_items().len()..]
    }

    /// Whether `span` is in the derived source, which has no place in the module's text.
    pub fn is_derived_span(&self, span: Span) -> bool {
        self.derived
            .is_some_and(|derived| span.start >= derived.text.start)
    }

    /// Whether `span` is in a component declaration's generated wrappers, whose clauses the compiler wrote.
    pub fn is_wrapped_span(&self, span: Span) -> bool {
        self.wrapped
            .iter()
            .any(|(text, _)| text.start <= span.start && span.end <= text.end)
    }

    /// What the wrappers' primitive call at `span` reaches.
    pub fn foreign_call(&self, span: Span) -> Option<ForeignCall> {
        let at = self
            .foreign_calls
            .binary_search_by_key(&span.start, |(call, _)| call.start)
            .ok()?;
        let (call, reach) = self.foreign_calls[at];
        (call == span).then_some(reach)
    }

    /// Whether the generated resource `name` at `span` belongs to a binding whose contract says `transfer yes` for it ([ADR-0195]).
    pub fn transfers(&self, name: &str, span: Span) -> bool {
        let Some((_, declaration)) = self
            .wrapped
            .iter()
            .find(|(text, _)| text.start <= span.start && span.end <= text.end)
        else {
            return false;
        };
        self.items.iter().any(|item| {
            matches!(item, Item::Foreign(def)
                if def.name.span == *declaration
                    && def
                        .resources()
                        .any(|resource| resource.name == name && resource.transfer))
        })
    }

    /// Where `span` is shown: derived source is shown at the name of the declaration it came from.
    pub fn shown_span(&self, span: Span) -> Span {
        let Some(derived) = &self.derived else {
            return span;
        };
        if span.start < derived.text.start {
            return span;
        }
        if let Some((_, declaration)) = self
            .wrapped
            .iter()
            .find(|(text, _)| text.start <= span.start && span.end <= text.end)
        {
            return *declaration;
        }
        for item in self.derived_items() {
            if let Item::Conform(block) = item
                && block.span.start <= span.start
                && span.end <= block.span.end
                && let Some(named) = self.block_origin(block)
            {
                return named;
            }
        }
        Span::new(derived.text.start, derived.text.start)
    }

    /// `shown_span` for many spans: the blocks and their origins are found once.
    pub fn shown_spans(&self) -> ShownSpans {
        let Some(derived) = &self.derived else {
            return ShownSpans::default();
        };
        let blocks = self
            .derived_items()
            .iter()
            .filter_map(|item| match item {
                Item::Conform(block) => Some((block.span, self.block_origin(block))),
                _ => None,
            })
            .chain(
                self.wrapped
                    .iter()
                    .map(|(text, declaration)| (*text, Some(*declaration))),
            )
            .collect();
        ShownSpans {
            text_start: Some(derived.text.start),
            blocks,
        }
    }

    fn block_origin(&self, block: &ConformDef) -> Option<Span> {
        let target = block.target.first()?;
        self.written_items().iter().find_map(|written| {
            let name = match written {
                Item::Struct(def) => &def.name,
                Item::Enum(def) => &def.name,
                _ => return None,
            };
            (name.text == target.text).then_some(name.span)
        })
    }

    pub fn expr(&self, id: ExprId) -> &Expr {
        &self.exprs[id.0 as usize]
    }

    /// Whether junk after this expression ended its statement early, so its value was never deliberately discarded and `unused-result` stays quiet.
    pub fn cut_short(&self, id: ExprId) -> bool {
        match self.cut_short_with(id, || Ok::<(), std::convert::Infallible>(())) {
            Ok(value) => value,
            Err(error) => match error {},
        }
    }

    pub(super) fn cut_short_in(
        &self,
        budget: &dyn crate::compiler_control::budget::Budget,
        id: ExprId,
    ) -> Result<bool, crate::compiler_control::CompilerError> {
        budget.poll()?;
        self.cut_short_with(id, || budget.work(1))
    }

    pub fn mark_cut_short(&mut self, id: ExprId) {
        self.cut_short.push(id);
    }

    pub fn closure_id(&self, expr: ExprId) -> ClosureId {
        self.closure_ids[&expr]
    }

    pub fn closure_expr(&self, id: ClosureId) -> ExprId {
        self.closure_exprs[&id]
    }

    pub(super) fn record_closure(&mut self, expr: ExprId, id: ClosureId) {
        assert!(
            self.closure_ids.insert(expr, id).is_none(),
            "one closure identity per expression"
        );
        assert!(
            self.closure_exprs.insert(id, expr).is_none(),
            "one expression per closure identity"
        );
    }

    pub(super) fn reserve_closure_metadata(
        &mut self,
        meter: &crate::db::phase::PhaseMeter<'_>,
        capacity: &mut [u64; 2],
    ) -> Result<(), crate::compiler_control::CompilerError> {
        let required = self
            .closure_ids
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        meter.reserve_map(&mut self.closure_ids, &mut capacity[0], required)?;
        meter.reserve_map(&mut self.closure_exprs, &mut capacity[1], required)
    }

    pub(super) fn reserve_cut_short_metadata(
        &mut self,
        meter: &crate::db::phase::PhaseMeter<'_>,
        capacity: &mut u64,
    ) -> Result<(), crate::compiler_control::CompilerError> {
        let required = self
            .cut_short
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        meter.reserve_vec(&mut self.cut_short, capacity, required)
    }

    pub fn pat(&self, id: PatId) -> &Pat {
        &self.pats[id.0 as usize]
    }

    pub fn ty(&self, id: TypeId) -> &TypeRef {
        &self.types[id.0 as usize]
    }

    fn cut_short_with<E>(
        &self,
        id: ExprId,
        mut visit: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, E> {
        for marked in &self.cut_short {
            visit()?;
            if *marked == id {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// Derived items' first index in [`Module::items`] and the span of their generated source, which follows the module's text.
#[derive(Clone, Copy, Debug)]
pub struct Derived {
    pub first_item: u32,
    pub text: Span,
}

#[derive(Clone, Debug)]
pub enum Item {
    Import(Import),
    Struct(StructDef),
    Enum(EnumDef),
    Fn(FnDef),
    Const(ConstDef),
    Test(TestDef),
    Effect(EffectDef),
    Interface(InterfaceDef),
    Conform(ConformDef),
    Foreign(ForeignDef),
}

/// `binding name from "library" { ... }` or `component name from "artifact" { ... }`: one contract, written clause by clause ([ADR-0195], [ADR-0196]).
#[derive(Clone, Debug)]
pub struct ForeignDef {
    pub docs: String,
    pub kind: ForeignKind,
    pub name: Name,
    /// The library or artifact, a plain string.
    pub origin: Name,
    pub clauses: Vec<ForeignClause>,
    pub members: Vec<ForeignMember>,
    pub public: bool,
    pub span: Span,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ForeignKind {
    Binding,
    Component,
}

/// One line: a word, then words and strings. The vocabulary of each word is the contract's, not the grammar's.
#[derive(Clone, Debug)]
pub struct ForeignClause {
    pub key: Name,
    pub words: Vec<ClauseWord>,
    pub span: Span,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ClauseWord {
    pub text: String,
    /// Written as a string, not as a word.
    pub string: bool,
    pub span: Span,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MemberKind {
    Fn,
    Import,
    Resource,
}

/// A function, an import or a resource of a foreign declaration. A binding function keeps its clauses; a component resource keeps its methods.
#[derive(Clone, Debug)]
pub struct ForeignMember {
    pub kind: MemberKind,
    pub name: Name,
    pub params: Vec<Param>,
    pub return_type: Option<TypeId>,
    pub uses: Option<UsesClause>,
    pub clauses: Vec<ForeignClause>,
    pub methods: Vec<Self>,
    pub span: Span,
}

/// `interface Name<Params> { fn requirement(...) }` ([ADR-0133]).
#[derive(Clone, Debug)]
pub struct InterfaceDef {
    pub docs: String,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub requirements: Vec<Requirement>,
    pub public: bool,
    pub span: Span,
}

/// A function signature with no body. `Self` in it names the conforming type.
#[derive(Clone, Debug)]
pub struct Requirement {
    pub docs: String,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub return_type: Option<TypeId>,
    pub uses: Option<UsesClause>,
    pub span: Span,
}

/// `conform Target<Params> to Interface<Args> { fn ... }`. Its functions are `Item::Fn` items that name it in [`FnDef::conformance`].
#[derive(Clone, Debug)]
pub struct ConformDef {
    /// The conforming type's path as written: `Point`, `shapes.Point`, `List`.
    pub target: Vec<Name>,
    /// The type's own parameters, in order, with the bounds the conformance needs.
    pub generics: Vec<GenericParam>,
    /// The interface and its arguments, written as a type.
    pub interface: TypeId,
    pub span: Span,
}

/// `effect ai`: declaring an effect (and, implicitly, every namespace above it).
#[derive(Clone, Debug)]
pub struct EffectDef {
    pub path: Vec<Name>,
    pub public: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct EffectPath {
    pub segments: Vec<Name>,
    pub span: Span,
}

impl EffectPath {
    pub fn text(&self) -> String {
        self.segments
            .iter()
            .map(|segment| segment.text.as_str())
            .collect::<Vec<_>>()
            .join(".")
    }
}

#[derive(Clone, Debug)]
pub struct UsesClause {
    pub effects: Vec<EffectPath>,
    pub span: Span,
}

/// An unbounded parameter supports only what every type supports ([ADR-0012]); each bound is written as a type: `Ord`, `Iterator<Int>`.
#[derive(Clone, Debug)]
pub struct GenericParam {
    pub name: Name,
    pub resource: Option<Span>,
    pub bounds: Vec<TypeId>,
}

#[derive(Clone, Debug)]
pub struct Import {
    pub path: Vec<Name>,
    /// The name written after `as`, when there is one.
    pub binding: Option<Name>,
    pub span: Span,
}

impl Import {
    /// The name this import binds: the one after `as`, or else the last path segment ([ADR-0136]).
    pub fn bound_name(&self) -> Option<&Name> {
        self.binding.as_ref().or(self.path.last())
    }
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub docs: String,
    /// Declared `resource`: linear, non-copyable, must be consumed ([docs/design/resources.md]).
    pub resource: bool,
    /// The representation is visible only in the defining module.
    pub opaque: bool,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<Field>,
    pub public: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Field {
    pub name: Name,
    pub ty: TypeId,
    /// `as "key"`: the name a format such as JSON writes the field under.
    pub external: Option<Name>,
}

#[derive(Clone, Debug)]
pub struct EnumDef {
    pub docs: String,
    /// The representation is visible only in the defining module.
    pub opaque: bool,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<Variant>,
    pub public: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Variant {
    pub name: Name,
    pub payload: Vec<TypeId>,
    /// One label per payload entry for a labeled variant; empty when positional.
    pub labels: Vec<Name>,
    /// Each label's `as "key"`, beside it in `labels`.
    pub externals: Vec<Option<Name>>,
}

#[derive(Clone, Debug)]
pub struct FnDef {
    /// Stable source identity in the module; `FnId` depends on where generated `main` is registered in a recompilation.
    pub site: ItemId,
    pub docs: String,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub return_type: Option<TypeId>,
    pub uses: Option<UsesClause>,
    /// End of the signature proper: where a machine-written `uses` clause goes, and where an existing one is replaced from.
    pub signature_end: u32,
    pub body: ExprId,
    pub public: bool,
    pub span: Span,
    /// The index in [`Module::items`] of the `conform` block that declares it.
    pub conformance: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct RejectedFunction {
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub return_type: Option<TypeId>,
    pub uses: Option<UsesClause>,
    pub signature_end: u32,
    pub body: ExprId,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub pat: PatId,
    pub inout: bool,
    pub read: bool,
    pub ty: TypeId,
    pub default: Option<ExprId>,
}

#[derive(Clone, Debug)]
pub struct ConstDef {
    pub docs: String,
    pub name: Name,
    pub ty: Option<TypeId>,
    pub value: ExprId,
    pub public: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct TestDef {
    pub name: String,
    pub body: ExprId,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

/// `return`, `break` and `continue` have type `Never` ([ADR-0045]), so they unify with whatever the position wants.
#[derive(Clone, Debug)]
pub enum ExprKind {
    Missing(Vec<ExprId>),
    /// `???`, a typed hole ([compiler architecture](../../../docs/design/compiler-architecture.md)).
    Hole,
    Break,
    Continue,
    Return(Option<ExprId>),
    /// An exact integer; its domain comes from context ([ADR-0157]). A `-` written flush against the digits is part of the literal.
    Int(Exact),
    Float(FloatLit),
    Bool(bool),
    Str(Vec<StrPart>),
    Name(String),
    Field {
        base: ExprId,
        name: Name,
        optional: bool,
    },
    MethodCall {
        base: ExprId,
        name: Name,
        type_args: Vec<TypeId>,
        args: Vec<Arg>,
        optional: bool,
        access_span: Option<Span>,
        open_paren_span: Option<Span>,
    },
    Call {
        callee: ExprId,
        type_args: Vec<TypeId>,
        args: Vec<Arg>,
    },
    Index {
        base: ExprId,
        index: ExprId,
    },
    Range {
        start: ExprId,
        end: ExprId,
        inclusive: bool,
    },
    Unary {
        op: UnOp,
        operand: ExprId,
    },
    Binary {
        op: BinOp,
        lhs: ExprId,
        rhs: ExprId,
    },
    /// `a < b <= c`: operands evaluate at most once, left to right, until a comparison fails; `ops[i]` joins `operands[i]` and `operands[i + 1]`; only a refused chain mixes directions or holds `==` and `!=`.
    Chain {
        operands: Vec<ExprId>,
        ops: Vec<BinOp>,
    },
    If {
        condition: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
    },
    Match {
        scrutinee: ExprId,
        arms: Vec<MatchArm>,
        source: MatchSource,
    },
    Block(Block),
    Closure {
        params: Vec<ClosureParam>,
        return_type: Option<TypeId>,
        body: ExprId,
    },
    Try(ExprId),
    /// `spawn e`: the operand is lowered into a no-argument closure, so it captures as any escaping closure does.
    Spawn(ExprId),
    /// Every task spawned inside a scope finishes before it leaves.
    Scope {
        body: ExprId,
    },
    /// `supervise [policy] { body }`: the body is lowered into a no-argument closure that runs as a fault domain's one child task.
    Supervise {
        policy: Option<ExprId>,
        thunk: ExprId,
    },
    List(Vec<ExprId>),
    MapLit(Vec<(ExprId, ExprId)>),
    Tuple(Vec<ExprId>),
}

/// A decimal literal rounded once into each binary width, so `Float32` context gets the nearest binary32 value.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FloatLit {
    pub double: f64,
    /// `None` when binary32 cannot hold it: past its range, or a nonzero value that rounds to zero.
    pub single: Option<f32>,
}

#[derive(Clone, Debug)]
pub enum StrPart {
    Text(String),
    Hole {
        expr: ExprId,
        source_text: String,
        format: Option<FormatSpec>,
    },
}

#[derive(Clone, Debug)]
pub struct Arg {
    pub label: Option<Name>,
    pub value: ExprId,
    pub by_ref: bool,
    /// `..base`: the value a struct update copies its other fields from.
    pub base: bool,
}

/// The surface form of a `match`; `if let` and `while let` end in a compiler-written `_` arm: the `else` branch, `{}` when there is none, or `break`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MatchSource {
    Match,
    IfLet { with_else: bool },
    WhileLet,
}

#[derive(Clone, Debug)]
pub struct MatchArm {
    pub pat: PatId,
    pub guard: Option<ExprId>,
    pub body: ExprId,
}

#[derive(Clone, Debug)]
pub struct Block {
    pub statements: Vec<Stmt>,
    pub tail: Option<ExprId>,
}

#[derive(Clone, Debug)]
pub struct ClosureParam {
    pub pat: PatId,
    pub ty: Option<TypeId>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum UnOp {
    Neg,
    Not,
    BitNot,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
    OrElse,
}

impl BinOp {
    /// How it is written, for a message that shows an expression back.
    pub fn spelling(self) -> &'static str {
        match self {
            Self::Add => "+",
            Self::Sub => "-",
            Self::Mul => "*",
            Self::Div => "/",
            Self::Rem => "%",
            Self::BitAnd => "&",
            Self::BitOr => "|",
            Self::BitXor => "^",
            Self::Shl => "<<",
            Self::Shr => ">>",
            Self::Eq => "==",
            Self::Ne => "!=",
            Self::Lt => "<",
            Self::Le => "<=",
            Self::Gt => ">",
            Self::Ge => ">=",
            Self::And => "&&",
            Self::Or => "||",
            Self::OrElse => "??",
        }
    }

    pub fn numeric(self) -> Option<NumOp> {
        Some(match self {
            Self::Add => NumOp::Add,
            Self::Sub => NumOp::Sub,
            Self::Mul => NumOp::Mul,
            Self::Div => NumOp::Div,
            Self::Rem => NumOp::Rem,
            Self::BitAnd => NumOp::BitAnd,
            Self::BitOr => NumOp::BitOr,
            Self::BitXor => NumOp::BitXor,
            Self::Shl => NumOp::Shl,
            Self::Shr => NumOp::Shr,
            _ => return None,
        })
    }

    /// Whether it compares two values, and so has two sides worth showing when an `assert` on it fails.
    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Eq | Self::Ne | Self::Lt | Self::Le | Self::Gt | Self::Ge
        )
    }
}

#[derive(Clone, Debug)]
pub struct Stmt {
    pub kind: StmtKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum StmtKind {
    RejectedFunction(RejectedFunction),
    Let {
        mutable: bool,
        target: PatId,
        ty: Option<TypeId>,
        value: ExprId,
    },
    Assign {
        target: ExprId,
        op: Option<BinOp>,
        value: ExprId,
    },
    Expr(ExprId),
    Loop(LoopKind),
    Assert {
        condition: ExprId,
        message: Option<ExprId>,
    },
}

#[derive(Clone, Debug)]
pub enum LoopKind {
    Iter {
        pat: PatId,
        iterable: ExprId,
        body: ExprId,
    },
    While {
        condition: ExprId,
        body: ExprId,
    },
    Infinite {
        body: ExprId,
    },
}

#[derive(Clone, Debug)]
pub struct Pat {
    pub kind: PatKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum PatKind {
    Missing(Vec<ExprId>),
    /// `_` with the arguments it does not take: lowering refuses them, and keeping them lets their names still bind ([ADR-0029]).
    Wildcard(Vec<PatId>),
    Path {
        segments: Vec<Name>,
        args: Option<PatArgs>,
    },
    Tuple(Vec<PatId>),
    LitInt(Exact),
    LitBool(bool),
    LitStr(String),
    Range {
        lo: Exact,
        hi: Exact,
        inclusive: bool,
    },
    Or(Vec<PatId>),
}

#[derive(Clone, Debug)]
pub struct PatArgs {
    pub args: Vec<PatArg>,
    pub rest: bool,
}

#[derive(Clone, Debug)]
pub struct PatArg {
    pub label: Option<Name>,
    pub pat: PatId,
}

#[derive(Clone, Debug)]
pub struct TypeRef {
    pub kind: TypeRefKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeRefKind {
    Missing,
    Path {
        segments: Vec<Name>,
        args: Vec<TypeId>,
    },
    Tuple(Vec<TypeId>),
    Optional(TypeId),
    Fn {
        params: Vec<TypeId>,
        return_type: Option<TypeId>,
        /// A written effect row: bare in parameter position means effect-polymorphic, anywhere else authority-free.
        uses: Option<UsesClause>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct FormatSpec {
    pub align: Option<Align>,
    pub plus: bool,
    pub zero: bool,
    pub width: Option<u32>,
    pub comma: bool,
    pub precision: Option<u32>,
    pub kind: Option<FmtKind>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Align {
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FmtKind {
    HexLower,
    HexUpper,
    Binary,
    Scientific,
    Percent,
}
