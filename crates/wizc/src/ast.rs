#[cfg(debug_assertions)]
pub(crate) mod invariants;
mod walk;

use crate::numeric::{Exact, NumOp};
use crate::span::Span;

use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ExprId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PatId(pub u32);

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct TypeId(pub u32);

/// A closure's identity within one module, stable while an item or `main`
/// grows by appending source after what was already there.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ClosureId {
    owner: ItemId,
    ordinal: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ItemId {
    Main,
    Item(u32),
}

impl ClosureId {
    pub(crate) fn new(owner: ItemId, ordinal: u32) -> ClosureId {
        ClosureId { owner, ordinal }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Name {
    pub text: String,
    pub span: Span,
}

#[derive(Clone, Debug, Default)]
pub struct Module {
    pub items: Vec<Item>,
    /// The items the compiler derived after the written ones: the JSON codec
    /// of each struct and enum ([ADR-0159]).
    ///
    /// [ADR-0159]: ../../../docs/decisions/0159-json-preserves-optional-states.md
    pub derived: Option<Derived>,
    pub exprs: Vec<Expr>,
    pub pats: Vec<Pat>,
    pub types: Vec<TypeRef>,
    closure_ids: HashMap<ExprId, ClosureId>,
    closure_exprs: HashMap<ClosureId, ExprId>,
    /// The value of every expression statement the parser had to cut short.
    /// Empty for a program that parses.
    truncated: Vec<ExprId>,
}

impl Module {
    /// The items written in the source, without the derived ones.
    pub fn written_items(&self) -> &[Item] {
        match &self.derived {
            Some(derived) => &self.items[..derived.first_item as usize],
            None => &self.items,
        }
    }

    /// The items the compiler derived from the written ones.
    pub fn derived_items(&self) -> &[Item] {
        &self.items[self.written_items().len()..]
    }

    /// Whether `span` is in the derived source, which has no place in the
    /// module's text.
    pub fn is_derived_span(&self, span: Span) -> bool {
        self.derived
            .is_some_and(|derived| span.start >= derived.text.start)
    }

    /// Where `span` is shown: a span in derived source is shown at the name
    /// of the declaration it was derived from, since that text is not the
    /// program's.
    pub fn shown_span(&self, span: Span) -> Span {
        let Some(derived) = &self.derived else {
            return span;
        };
        if span.start < derived.text.start {
            return span;
        }
        for item in self.derived_items() {
            let Item::Conform(block) = item else {
                continue;
            };
            if block.span.start > span.start || span.end > block.span.end {
                continue;
            }
            let Some(target) = block.target.first() else {
                break;
            };
            for written in self.written_items() {
                let name = match written {
                    Item::Struct(def) => &def.name,
                    Item::Enum(def) => &def.name,
                    _ => continue,
                };
                if name.text == target.text {
                    return name.span;
                }
            }
            break;
        }
        Span::new(derived.text.start, derived.text.start)
    }

    pub fn expr(&self, id: ExprId) -> &Expr {
        &self.exprs[id.0 as usize]
    }

    /// Whether junk after this expression ended its statement early. Such a
    /// value was never deliberately discarded, so `unused-result` about it
    /// would be the vaguer of two diagnostics for one mistake: the rule
    /// [`Parser::err_here`](syntax/parser.rs) already follows.
    pub fn cut_short(&self, id: ExprId) -> bool {
        match self.cut_short_with(id, || Ok::<(), std::convert::Infallible>(())) {
            Ok(value) => value,
            Err(error) => match error {},
        }
    }

    pub(crate) fn cut_short_in(
        &self,
        budget: &dyn crate::compiler_control::materialize::Budget,
        id: ExprId,
    ) -> Result<bool, crate::compiler_control::CompilerError> {
        budget.poll()?;
        self.cut_short_with(id, || budget.work(1))
    }

    fn cut_short_with<E>(
        &self,
        id: ExprId,
        mut visit: impl FnMut() -> Result<(), E>,
    ) -> Result<bool, E> {
        for truncated in &self.truncated {
            visit()?;
            if *truncated == id {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn mark_cut_short(&mut self, id: ExprId) {
        self.truncated.push(id);
    }

    pub fn closure_id(&self, expr: ExprId) -> ClosureId {
        self.closure_ids[&expr]
    }

    pub fn closure_expr(&self, id: ClosureId) -> ExprId {
        self.closure_exprs[&id]
    }

    pub(crate) fn record_closure(&mut self, expr: ExprId, id: ClosureId) {
        assert!(self.closure_ids.insert(expr, id).is_none());
        assert!(self.closure_exprs.insert(id, expr).is_none());
    }

    pub(crate) fn reserve_closure_metadata(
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

    pub(crate) fn reserve_cut_short_metadata(
        &mut self,
        meter: &crate::db::phase::PhaseMeter<'_>,
        capacity: &mut u64,
    ) -> Result<(), crate::compiler_control::CompilerError> {
        let required = self
            .truncated
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        meter.reserve_vec(&mut self.truncated, capacity, required)
    }

    pub fn pat(&self, id: PatId) -> &Pat {
        &self.pats[id.0 as usize]
    }

    pub fn ty(&self, id: TypeId) -> &TypeRef {
        &self.types[id.0 as usize]
    }
}

/// Where derived items sit: their first index in [`Module::items`], and the
/// span of the generated source they were lowered from, which follows the
/// module's text.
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
}

/// `interface Name<Params> { fn requirement(...) }`: signatures a type meets
/// only where a `conform` block supplies them
/// ([ADR-0133](../../../docs/decisions/0133-an-interface-is-conformed-to-explicitly.md)).
#[derive(Clone, Debug)]
pub struct InterfaceDef {
    /// The `///` lines written above it.
    pub docs: String,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub requirements: Vec<Requirement>,
    pub is_pub: bool,
    pub span: Span,
}

/// A function signature with no body. `Self` in it names the conforming type.
#[derive(Clone, Debug)]
pub struct Requirement {
    /// The `///` lines written above it.
    pub docs: String,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeId>,
    pub uses: Option<UsesClause>,
    pub span: Span,
}

/// `conform Target<Params> to Interface<Args> { fn ... }`. Its functions are
/// ordinary `Item::Fn` items that name it in [`FnDef::conformance`].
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
    pub is_pub: bool,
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
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join(".")
    }
}

#[derive(Clone, Debug)]
pub struct UsesClause {
    pub effects: Vec<EffectPath>,
    pub span: Span,
}

/// A type parameter and what it is bounded by. An unbounded parameter
/// supports only what every type supports (ADR-0012). Each bound is written
/// as a type: `Ord`, `Iterator<Int>`, `shapes.Describe`.
#[derive(Clone, Debug)]
pub struct GenericParam {
    pub name: Name,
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
    /// The name this import binds: the one after `as`, or else the last path
    /// segment ([ADR-0136]).
    pub fn bound_name(&self) -> Option<&Name> {
        self.binding.as_ref().or(self.path.last())
    }
}

#[derive(Clone, Debug)]
pub struct StructDef {
    /// The `///` lines written above it.
    pub docs: String,
    /// Declared `resource`: linear, non-copyable, must be consumed
    /// ([docs/design/resources.md]).
    pub is_resource: bool,
    /// The representation is visible only in the defining module.
    pub is_opaque: bool,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub fields: Vec<Field>,
    pub is_pub: bool,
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
    /// The `///` lines written above it.
    pub docs: String,
    /// The representation is visible only in the defining module.
    pub is_opaque: bool,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub variants: Vec<Variant>,
    pub is_pub: bool,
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
    /// Stable source identity within the module. Unlike `FnId`, this does not
    /// depend on where generated `main` is registered in a recompilation.
    pub site: ItemId,
    /// The `///` lines written above it.
    pub docs: String,
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeId>,
    pub uses: Option<UsesClause>,
    /// End of the signature proper: where a machine-written `uses` clause
    /// goes, and where an existing one is replaced from.
    pub sig_end: u32,
    pub body: ExprId,
    pub is_pub: bool,
    pub span: Span,
    /// The index in [`Module::items`] of the `conform` block that declares it.
    pub conformance: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct RejectedFunction {
    pub name: Name,
    pub generics: Vec<GenericParam>,
    pub params: Vec<Param>,
    pub ret: Option<TypeId>,
    pub uses: Option<UsesClause>,
    pub sig_end: u32,
    pub body: ExprId,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub pattern: PatId,
    pub inout: bool,
    pub read: bool,
    pub ty: TypeId,
    pub default: Option<ExprId>,
}

#[derive(Clone, Debug)]
pub struct ConstDef {
    /// The `///` lines written above it.
    pub docs: String,
    pub name: Name,
    pub ty: Option<TypeId>,
    pub value: ExprId,
    pub is_pub: bool,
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

#[derive(Clone, Debug)]
pub enum ExprKind {
    Missing(Vec<ExprId>),
    /// `???`, a typed hole: the compiler knows what belongs here, and says
    /// so ([docs/design/compiler-architecture.md]).
    Hole,
    /// `return`, `break` and `continue` are expressions of type `Never`
    /// ([ADR-0045](../../../docs/decisions/0045-never-expressions.md)). They
    /// produce no value, so they unify with whatever the position wants.
    Break,
    Continue,
    Return(Option<ExprId>),
    /// An exact integer; its domain comes from context ([ADR-0157]). A `-`
    /// written flush against the digits is part of the literal.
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
    /// `a < b <= c`: each operand evaluated at most once, left to right,
    /// stopping at the first comparison that fails. `ops[i]` joins
    /// `operands[i]` and `operands[i + 1]`; only a refused chain mixes
    /// directions or holds `==` and `!=`.
    Chain {
        operands: Vec<ExprId>,
        ops: Vec<BinOp>,
    },
    If {
        cond: ExprId,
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
        ret: Option<TypeId>,
        body: ExprId,
    },
    Try(ExprId),
    /// `spawn e`: the operand is lowered into a no-argument closure, so it
    /// captures exactly the way any escaping closure does.
    Spawn(ExprId),
    /// Every task spawned inside a scope finishes before it leaves.
    Scope {
        body: ExprId,
        deterministic: bool,
    },
    List(Vec<ExprId>),
    MapLit(Vec<(ExprId, ExprId)>),
    Tuple(Vec<ExprId>),
}

/// A decimal literal rounded once into each binary width, so `Float32`
/// context gets the nearest binary32 value rather than a rounded binary64.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct FloatLit {
    pub double: f64,
    /// `None` when binary32 cannot hold it: past its range, or a nonzero
    /// value that rounds to zero.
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
    pub is_ref: bool,
    /// `..base`: the value a struct update copies its other fields from.
    pub is_base: bool,
}

/// The surface form a `match` was written as. `if let` and `while let` lower
/// to a `match` whose second and last arm is a `_` the compiler wrote: the
/// `else` branch, `{}` when there is none, or `break`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MatchSource {
    Match,
    IfLet { has_else: bool },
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
    pub stmts: Vec<Stmt>,
    pub tail: Option<ExprId>,
}

#[derive(Clone, Debug)]
pub struct ClosureParam {
    pub pattern: PatId,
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
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Rem => "%",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::And => "&&",
            BinOp::Or => "||",
            BinOp::OrElse => "??",
        }
    }

    /// The operation an arithmetic or bit operator denotes.
    pub fn numeric(self) -> Option<NumOp> {
        Some(match self {
            BinOp::Add => NumOp::Add,
            BinOp::Sub => NumOp::Sub,
            BinOp::Mul => NumOp::Mul,
            BinOp::Div => NumOp::Div,
            BinOp::Rem => NumOp::Rem,
            BinOp::BitAnd => NumOp::BitAnd,
            BinOp::BitOr => NumOp::BitOr,
            BinOp::BitXor => NumOp::BitXor,
            BinOp::Shl => NumOp::Shl,
            BinOp::Shr => NumOp::Shr,
            _ => return None,
        })
    }

    pub fn is_bitwise(self) -> bool {
        matches!(
            self,
            BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr
        )
    }

    /// Whether it compares two values, and so has two sides worth showing when
    /// an `assert` on it fails.
    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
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
        cond: ExprId,
        message: Option<ExprId>,
    },
}

#[derive(Clone, Debug)]
pub enum LoopKind {
    Iter {
        inout: bool,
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
    /// `_`, carrying the arguments it does not take. Lowering refuses those,
    /// and keeping them is what lets their names still bind: a body told
    /// `cannot find x` about a name the author did write is a cascade rather
    /// than a diagnosis ([ADR-0029](../../../docs/decisions/0029-marked-core.md)).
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
    pub has_rest: bool,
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
        ret: Option<TypeId>,
        /// A written effect row. Bare in parameter position means
        /// effect-polymorphic; bare anywhere else means authority-free.
        uses: Option<UsesClause>,
    },
}

/// A validated `{expr:spec}` format spec: `[align][sign][0][width][,][.prec][type]`.
pub const MAX_FORMAT_COUNT: u32 = u16::MAX as u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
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
