use std::collections::{HashMap, HashSet};

use crate::ast;
use std::collections::BTreeSet;

use crate::check::effects::{self, EffectSet, Effects};
use crate::check::traits::{self, Trait};
use crate::check::types::*;
use crate::diagnostics::{Applicability, Diagnostic};
use crate::span::Span;

#[derive(Debug)]
pub struct World {
    pub effects: Effects,
    pub modules: Vec<ModuleInfo>,
    pub structs: Vec<StructInfo>,
    pub enums: Vec<EnumInfo>,
    pub fns: Vec<FnInfo>,
    fn_sites: HashMap<(ModuleId, ast::ItemId), FnId>,
    pub consts: Vec<ConstInfo>,
    pub tests: Vec<TestInfo>,
    pub builtins: Vec<BuiltinSig>,
    pub prelude_values: HashMap<String, ValueDef>,
    /// What the prelude module itself defines, beside the builtins in
    /// `prelude_values`. Two shelves because a `ValueDef` is either builtins or
    /// functions, and a name could one day be both — no name is today, so
    /// merging them would mean inventing a variant for a case that does not
    /// exist.
    pub prelude_fns: HashMap<String, Vec<FnId>>,
    /// The prelude's own module, which is part of every program and part of
    /// nobody's program: tools report on what was written, not on this.
    pub prelude_module: Option<ModuleId>,
    pub range: StructId,
    pub caps: StructId,
    pub option: EnumId,
    pub result: EnumId,
    pub parse_error: EnumId,
    pub fs_error: EnumId,
    pub desc: EnumId,
    resource_shapes: ResourceShapes,
}

#[derive(Clone, Default, PartialEq, Eq, Debug)]
struct ResourceFormula {
    always: bool,
    params: BTreeSet<u32>,
}

impl ResourceFormula {
    fn param(index: u32) -> ResourceFormula {
        ResourceFormula {
            always: false,
            params: BTreeSet::from([index]),
        }
    }

    fn always() -> ResourceFormula {
        ResourceFormula {
            always: true,
            params: BTreeSet::new(),
        }
    }

    fn or(mut self, other: ResourceFormula) -> ResourceFormula {
        self.always |= other.always;
        self.params.extend(other.params);
        self
    }
}

#[derive(Debug, Default)]
struct ResourceShapes {
    structs: Vec<ResourceFormula>,
    enums: Vec<ResourceFormula>,
}

enum ResourceStep<'a> {
    Visit(&'a Ty),
    Merge(usize),
}

impl ResourceShapes {
    fn solve(world: &World) -> ResourceShapes {
        let mut shapes = ResourceShapes {
            structs: vec![ResourceFormula::default(); world.structs.len()],
            enums: vec![ResourceFormula::default(); world.enums.len()],
        };
        loop {
            let mut changed = false;
            for index in 0..shapes.structs.len() {
                let info = &world.structs[index];
                let next = if info.is_resource {
                    ResourceFormula::always()
                } else {
                    info.fields
                        .iter()
                        .fold(ResourceFormula::default(), |result, (_, ty)| {
                            result.or(shapes.of(world, ty))
                        })
                };
                if shapes.structs[index] != next {
                    shapes.structs[index] = next;
                    changed = true;
                }
            }
            for index in 0..shapes.enums.len() {
                let next = world.enums[index]
                    .variants
                    .iter()
                    .flat_map(|(_, payload)| payload)
                    .fold(ResourceFormula::default(), |result, ty| {
                        result.or(shapes.of(world, ty))
                    });
                if shapes.enums[index] != next {
                    shapes.enums[index] = next;
                    changed = true;
                }
            }
            if !changed {
                return shapes;
            }
        }
    }

    fn of(&self, world: &World, ty: &Ty) -> ResourceFormula {
        let mut steps = vec![ResourceStep::Visit(ty)];
        let mut values = Vec::new();
        while let Some(step) = steps.pop() {
            match step {
                ResourceStep::Merge(count) => {
                    let start = values.len() - count;
                    let merged = values
                        .split_off(start)
                        .into_iter()
                        .fold(ResourceFormula::default(), ResourceFormula::or);
                    values.push(merged);
                }
                ResourceStep::Visit(ty) => match ty {
                    Ty::Error
                    | Ty::Never
                    | Ty::Int
                    | Ty::Float
                    | Ty::Bool
                    | Ty::Str
                    | Ty::Var(_) => values.push(ResourceFormula::default()),
                    Ty::Param(index) => values.push(ResourceFormula::param(*index)),
                    Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                        steps.push(ResourceStep::Visit(inner))
                    }
                    Ty::Task(_) | Ty::Chan(_) | Ty::Fn(..) => {
                        values.push(ResourceFormula::default())
                    }
                    Ty::Map(key, value) => {
                        steps.push(ResourceStep::Merge(2));
                        steps.push(ResourceStep::Visit(value));
                        steps.push(ResourceStep::Visit(key));
                    }
                    Ty::Tuple(parts) => {
                        steps.push(ResourceStep::Merge(parts.len()));
                        steps.extend(parts.iter().rev().map(ResourceStep::Visit));
                    }
                    Ty::Struct(id, args) => {
                        if world.struct_info(*id).is_resource {
                            values.push(ResourceFormula::always());
                            continue;
                        }
                        self.expand(&self.structs[id.0 as usize], args, &mut steps, &mut values);
                    }
                    Ty::Enum(id, args) => {
                        self.expand(&self.enums[id.0 as usize], args, &mut steps, &mut values);
                    }
                },
            }
        }
        values.pop().unwrap_or_default()
    }

    fn expand<'a>(
        &self,
        formula: &ResourceFormula,
        args: &'a [Ty],
        steps: &mut Vec<ResourceStep<'a>>,
        values: &mut Vec<ResourceFormula>,
    ) {
        let selected: Vec<&Ty> = formula
            .params
            .iter()
            .filter_map(|index| args.get(*index as usize))
            .collect();
        let direct = usize::from(formula.always);
        steps.push(ResourceStep::Merge(selected.len() + direct));
        steps.extend(selected.into_iter().rev().map(ResourceStep::Visit));
        if formula.always {
            values.push(ResourceFormula::always());
        }
    }
}

#[derive(Debug)]
pub struct ModuleInfo {
    pub name: String,
    pub types: HashMap<String, TypeDef>,
    pub values: HashMap<String, ValueDef>,
    pub variants: HashMap<String, Vec<(EnumId, u32)>>,
    pub imports: HashMap<String, ModuleId>,
    /// Names an invalid import would have bound, kept apart so nothing reading
    /// `imports` can mistake one for a binding ([ADR-0119]).
    pub marked_imports: HashMap<String, Option<ModuleId>>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TypeDef {
    Struct(StructId),
    Enum(EnumId),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ValueDef {
    /// One name, one or more functions — resolved on the first argument's
    /// type ([ADR-0037](../../../../docs/decisions/0037-surface-forks.md) §2).
    Fns(Vec<FnId>),
    Const(ConstId),
    Builtins(Vec<BuiltinId>),
    Variant(EnumId, u32),
}

impl ValueDef {
    /// The function this name means, when it means exactly one.
    ///
    /// A name that carries several is resolved on its first argument, which
    /// only a call site can do — every other caller wants the sole one.
    pub fn sole_fn(&self) -> Option<FnId> {
        match self {
            ValueDef::Fns(set) if set.len() == 1 => Some(set[0]),
            _ => None,
        }
    }

    pub fn fns(&self) -> &[FnId] {
        match self {
            ValueDef::Fns(set) => set,
            _ => &[],
        }
    }
}

#[derive(Debug)]
pub struct StructInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    /// One entry per type parameter: the traits it is bounded by, closed under
    /// implication.
    pub bounds: Vec<BTreeSet<Trait>>,
    pub fields: Vec<(String, Ty)>,
    pub is_pub: bool,
    pub is_opaque: bool,
    /// Declared `resource`: linear, non-copyable, must be consumed
    /// ([crate::check::linear]).
    pub is_resource: bool,
    /// The `close` a resource is abandoned to when a path leaves without
    /// consuming it.
    pub close: Option<FnId>,
    pub span: Span,
}

#[derive(Debug)]
pub struct EnumInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    pub generic_names: Vec<String>,
    pub bounds: Vec<BTreeSet<Trait>>,
    pub variants: Vec<(String, Vec<Ty>)>,
    pub is_pub: bool,
    pub is_opaque: bool,
    pub span: Span,
}

impl EnumInfo {
    pub fn variant(&self, name: &str) -> Option<u32> {
        self.variants
            .iter()
            .position(|(v, _)| v == name)
            .map(|i| i as u32)
    }
}

#[derive(Debug)]
pub struct FnInfo {
    pub module: ModuleId,
    pub site: ast::ItemId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub generics: u32,
    /// What the author called them, in order — the IR uses indices, and a
    /// diagnostic that says `T0` is one the author cannot read.
    pub generic_names: Vec<String>,
    pub bounds: Vec<BTreeSet<Trait>>,
    pub params: Vec<ParamSig>,
    pub ret: Ty,
    /// What the `uses` clause claims, resolved. A bare signature claims nothing.
    pub declared_effects: EffectSet,
    pub uses_span: Option<Span>,
    /// Where a machine-written `uses` clause is inserted or replaced from.
    pub sig_end: u32,
    /// Parameters of function type: bare `fn` in parameter position is
    /// effect-polymorphic, so whatever is passed carries its effects to us.
    pub effect_params: Vec<u32>,
    pub body: ast::ExprId,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Debug)]
pub struct ParamSig {
    pub label: Option<String>,
    pub pattern: ast::PatId,
    pub inout: bool,
    pub ty: Ty,
    pub default: Option<ast::ExprId>,
    pub span: Span,
    /// Whether a closure written here can outlive the call
    /// ([escape](super::escape)). Only a `fn`-typed parameter is ever asked.
    pub nonescaping: bool,
}

#[derive(Debug)]
pub struct ConstInfo {
    pub module: ModuleId,
    pub name: String,
    /// Where the name itself is written, which is where a jump should land.
    pub name_span: Span,
    /// The `///` lines written above it.
    pub docs: String,
    pub annotation: Option<Ty>,
    pub value: ast::ExprId,
    pub is_pub: bool,
    pub span: Span,
}

#[derive(Debug)]
pub struct TestInfo {
    pub module: ModuleId,
    pub name: String,
    pub body: ast::ExprId,
    pub span: Span,
}

#[derive(Debug)]
pub(crate) enum SignatureTypeCheck {
    MapKey {
        key: Ty,
        bounds: Vec<BTreeSet<Trait>>,
        names: Vec<String>,
        span: Span,
    },
    SetElement {
        element: Ty,
        bounds: Vec<BTreeSet<Trait>>,
        names: Vec<String>,
        span: Span,
    },
    Bound {
        arg: Ty,
        wanted: Trait,
        outer: Vec<BTreeSet<Trait>>,
        owner: String,
        span: Span,
    },
}

enum TypeCheckMode<'a> {
    Immediate,
    Deferred(&'a mut Vec<SignatureTypeCheck>),
}

#[derive(Clone, Copy)]
struct TypeLoweringScope<'a> {
    module_id: ModuleId,
    module: &'a ast::Module,
    generics: &'a [String],
    bounds: &'a [BTreeSet<Trait>],
}

#[derive(Clone, Copy)]
struct TypeBoundScope<'a> {
    module_id: ModuleId,
    bounds: &'a [BTreeSet<Trait>],
}

#[derive(Debug)]
pub struct BuiltinSig {
    pub name: &'static str,
    pub generics: u32,
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub first_inout: bool,
    pub kind: Builtin,
}

#[derive(Clone, Debug, Default)]
pub struct UfcsCandidates {
    pub functions: Vec<FnId>,
    pub builtins: Vec<BuiltinId>,
    rejected_functions: Vec<FnId>,
    rejected_builtins: Vec<BuiltinId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReceiverUse {
    Any,
    Read,
    Inout,
}

impl ReceiverUse {
    fn accepts(self, inout: bool) -> bool {
        match self {
            Self::Any => true,
            Self::Read => !inout,
            Self::Inout => inout,
        }
    }
}

impl UfcsCandidates {
    pub fn is_empty(&self) -> bool {
        self.functions.is_empty() && self.builtins.is_empty()
    }

    pub fn for_checking(mut self) -> Self {
        if self.is_empty() {
            self.functions = std::mem::take(&mut self.rejected_functions);
            self.builtins = std::mem::take(&mut self.rejected_builtins);
        }
        self
    }

    pub(super) fn just_function(id: FnId) -> Self {
        Self {
            functions: vec![id],
            ..Self::default()
        }
    }

    pub(super) fn just_builtin(id: BuiltinId) -> Self {
        Self {
            builtins: vec![id],
            ..Self::default()
        }
    }

    fn has_receiver_match(&self) -> bool {
        !self.functions.is_empty()
            || !self.builtins.is_empty()
            || !self.rejected_functions.is_empty()
            || !self.rejected_builtins.is_empty()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiverViability {
    Mismatch,
    MissingBound,
    Viable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReceiverCandidateScope {
    Direct,
    Dot,
}

fn remap_inference_vars(ty: &Ty, probe: &mut Unifier, remapped: &mut HashMap<u32, Ty>) -> Ty {
    match ty {
        Ty::Var(var) => remapped
            .entry(*var)
            .or_insert_with(|| probe.fresh())
            .clone(),
        Ty::Tuple(parts) => Ty::Tuple(
            parts
                .iter()
                .map(|part| remap_inference_vars(part, probe, remapped))
                .collect(),
        ),
        Ty::List(inner) => Ty::List(Box::new(remap_inference_vars(inner, probe, remapped))),
        Ty::Map(key, value) => Ty::Map(
            Box::new(remap_inference_vars(key, probe, remapped)),
            Box::new(remap_inference_vars(value, probe, remapped)),
        ),
        Ty::Set(inner) => Ty::Set(Box::new(remap_inference_vars(inner, probe, remapped))),
        Ty::Deque(inner) => Ty::Deque(Box::new(remap_inference_vars(inner, probe, remapped))),
        Ty::Heap(inner) => Ty::Heap(Box::new(remap_inference_vars(inner, probe, remapped))),
        Ty::Fn(params, result) => Ty::Fn(
            params
                .iter()
                .map(|param| remap_inference_vars(param, probe, remapped))
                .collect(),
            Box::new(remap_inference_vars(result, probe, remapped)),
        ),
        Ty::Task(inner) => Ty::Task(Box::new(remap_inference_vars(inner, probe, remapped))),
        Ty::Chan(inner) => Ty::Chan(Box::new(remap_inference_vars(inner, probe, remapped))),
        Ty::Struct(id, args) => Ty::Struct(
            *id,
            args.iter()
                .map(|arg| remap_inference_vars(arg, probe, remapped))
                .collect(),
        ),
        Ty::Enum(id, args) => Ty::Enum(
            *id,
            args.iter()
                .map(|arg| remap_inference_vars(arg, probe, remapped))
                .collect(),
        ),
        Ty::Int | Ty::Float | Ty::Bool | Ty::Str | Ty::Never | Ty::Error | Ty::Param(_) => {
            ty.clone()
        }
    }
}

/// Interpreter dispatch tag — one per builtin implementation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Builtin {
    ListNew,
    MapNew,
    SetNew,
    DequeNew,
    Print,
    Panic,
    Sqrt,
    AbsInt,
    AbsFloat,
    MinInt,
    MinFloat,
    MaxInt,
    MaxFloat,
    FloatOf,
    IntOf,
    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    Shl,
    Shr,
    CheckedAddInt,
    CheckedAddFloat,
    CheckedSubInt,
    CheckedSubFloat,
    CheckedMulInt,
    CheckedMulFloat,
    CheckedDivInt,
    CheckedDivFloat,
    CheckedRemInt,
    CheckedRemFloat,
    CheckedNegInt,
    CheckedAbsInt,
    CheckedShl,
    CheckedShr,
    CheckedSqrt,
    CheckedIntOf,
    ListPush,
    ListPop,
    ListLen,
    ListContains,
    ListSwap,
    ListSort,
    ListGet,
    ListJoin,
    ListConcat,
    ListIndexOf,
    ListInsertionPoint,
    ListSorted,
    ListMin,
    ListMax,
    MapLen,
    MapContainsKey,
    MapRemove,
    MapKeys,
    MapValues,
    MapFirst,
    SetAdd,
    SetRemove,
    SetLen,
    SetContains,
    SetUnion,
    SetIntersect,
    SetDifference,
    DequePushFront,
    DequePushBack,
    DequePopFront,
    DequePopBack,
    DequeFront,
    DequeBack,
    DequeLen,
    HeapNew,
    HeapPush,
    HeapPop,
    HeapPeek,
    HeapLen,
    StrLen,
    StrByteCount,
    StrSlice,
    StrByteSlice,
    StrChars,
    StrLines,
    StrSplit,
    StrTrim,
    StrContains,
    StrStartsWith,
    StrEndsWith,
    StrReplace,
    StrToUpper,
    StrToLower,
    StrParseInt,
    StrParseFloat,
    StrCodePoint,
    IntCharacter,
    StrRepeat,
    StrIsAsciiDigit,
    StrIsAsciiAlpha,
    StrIsAsciiAlphanumeric,
    StrIsAsciiSpace,
    OptUnwrap,
    OptUnwrapOr,
    OptIsSome,
    OptIsNone,
    ResUnwrap,
    ResUnwrapOr,
    ResIsOk,
    ResIsErr,
    FsReadText,
    FsWriteText,
    FsExists,
    FsListDir,
    EnvArgs,
    EnvVar,
    IoReadLine,
    IoEprint,
    TimeNowMs,
    TimeSleepMs,
    RandomInt,
    RandomFloat,
    Exit,
    TaskJoin,
    ChanNew,
    ChanSend,
    ChanReceive,
    ChanClose,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct BuiltinBehavior {
    pub state: bool,
    pub suspend: bool,
    pub nondeterministic: bool,
    pub terminate: bool,
    pub nonportable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DeterminismRequirement {
    Allowed,
    OneDriverOwner,
    OneChannelSender,
    OneChannelReceiver,
    Forbidden,
}

#[derive(Clone, Copy)]
struct BuiltinMetadata {
    behavior: BuiltinBehavior,
    determinism: DeterminismRequirement,
    crosses_driver: bool,
    effects: &'static [&'static str],
    bounds: &'static [(u32, Trait)],
    cleanup_params: &'static [u32],
    normal_cleanup_params: &'static [u32],
}

fn builtin_metadata(kind: Builtin) -> BuiltinMetadata {
    use Builtin as B;
    use DeterminismRequirement as D;

    let pure = |bounds| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params: &[],
        normal_cleanup_params: &[],
    };
    let pure_cleanup = |bounds, cleanup_params| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params,
        normal_cleanup_params: cleanup_params,
    };
    let pure_panic_cleanup = |bounds, cleanup_params| BuiltinMetadata {
        behavior: BuiltinBehavior::default(),
        determinism: D::Allowed,
        crosses_driver: false,
        effects: &[],
        bounds,
        cleanup_params,
        normal_cleanup_params: &[],
    };
    let driver = |effects, behavior, determinism| BuiltinMetadata {
        behavior,
        determinism,
        crosses_driver: true,
        effects,
        bounds: &[],
        cleanup_params: &[],
        normal_cleanup_params: &[],
    };
    let state = BuiltinBehavior {
        state: true,
        ..BuiltinBehavior::default()
    };
    let state_suspend = BuiltinBehavior {
        state: true,
        suspend: true,
        ..BuiltinBehavior::default()
    };
    let state_nonportable = BuiltinBehavior {
        state: true,
        nonportable: true,
        ..BuiltinBehavior::default()
    };

    match kind {
        B::Print => driver(&["io"], state, D::OneDriverOwner),
        B::FsReadText | B::FsExists | B::FsListDir => {
            driver(&["fs.read"], state_nonportable, D::OneDriverOwner)
        }
        B::FsWriteText => driver(&["fs.write"], state_nonportable, D::OneDriverOwner),
        B::EnvArgs | B::EnvVar => driver(&["env"], state_nonportable, D::OneDriverOwner),
        B::IoReadLine => driver(&["io"], state_suspend, D::OneDriverOwner),
        B::IoEprint => driver(&["io"], state, D::OneDriverOwner),
        B::TimeNowMs => driver(&["time"], state, D::Forbidden),
        B::TimeSleepMs => driver(&["time"], state_suspend, D::Forbidden),
        B::RandomInt | B::RandomFloat => driver(
            &["random"],
            BuiltinBehavior {
                state: true,
                nondeterministic: true,
                ..BuiltinBehavior::default()
            },
            D::Forbidden,
        ),
        B::Exit => driver(
            &["proc"],
            BuiltinBehavior {
                terminate: true,
                ..BuiltinBehavior::default()
            },
            D::Forbidden,
        ),
        B::TaskJoin => BuiltinMetadata {
            behavior: BuiltinBehavior {
                suspend: true,
                ..BuiltinBehavior::default()
            },
            determinism: D::Allowed,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanNew => BuiltinMetadata {
            behavior: state,
            determinism: D::Allowed,
            crosses_driver: false,
            effects: &[],
            bounds: &[(0, Trait::Data)],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanSend => BuiltinMetadata {
            behavior: state_suspend,
            determinism: D::OneChannelSender,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanReceive => BuiltinMetadata {
            behavior: state_suspend,
            determinism: D::OneChannelReceiver,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ChanClose => BuiltinMetadata {
            behavior: state,
            determinism: D::OneChannelSender,
            crosses_driver: false,
            effects: &[],
            bounds: &[],
            cleanup_params: &[],
            normal_cleanup_params: &[],
        },
        B::ListSort => pure(&[(0, Trait::Ord)]),
        B::HeapPeek => pure(&[(0, Trait::Ord), (0, Trait::Copy)]),
        B::HeapNew | B::HeapPush | B::HeapPop => pure(&[(0, Trait::Ord)]),
        B::ListGet | B::DequeFront | B::DequeBack => pure(&[(0, Trait::Copy)]),
        B::ListMin | B::ListMax => pure(&[(0, Trait::Ord), (0, Trait::Copy)]),
        B::ListSorted | B::ListInsertionPoint => pure(&[(0, Trait::Ord)]),
        B::ListContains | B::ListIndexOf => pure(&[(0, Trait::Eq)]),
        B::MapNew | B::MapRemove => pure(&[(0, Trait::Hash), (0, Trait::Copy)]),
        B::MapLen | B::MapContainsKey | B::MapKeys => {
            pure_cleanup(&[(0, Trait::Hash), (0, Trait::Copy)], &[1])
        }
        B::MapValues | B::MapFirst => pure(&[(0, Trait::Hash), (0, Trait::Copy), (1, Trait::Copy)]),
        B::SetNew
        | B::SetAdd
        | B::SetRemove
        | B::SetLen
        | B::SetContains
        | B::SetUnion
        | B::SetIntersect
        | B::SetDifference => pure(&[(0, Trait::Hash), (0, Trait::Copy)]),
        B::ListNew
        | B::DequeNew
        | B::Panic
        | B::Sqrt
        | B::AbsInt
        | B::AbsFloat
        | B::MinInt
        | B::MinFloat
        | B::MaxInt
        | B::MaxFloat
        | B::FloatOf
        | B::IntOf
        | B::BitAnd
        | B::BitOr
        | B::BitXor
        | B::BitNot
        | B::Shl
        | B::Shr
        | B::CheckedAddInt
        | B::CheckedAddFloat
        | B::CheckedSubInt
        | B::CheckedSubFloat
        | B::CheckedMulInt
        | B::CheckedMulFloat
        | B::CheckedDivInt
        | B::CheckedDivFloat
        | B::CheckedRemInt
        | B::CheckedRemFloat
        | B::CheckedNegInt
        | B::CheckedAbsInt
        | B::CheckedShl
        | B::CheckedShr
        | B::CheckedSqrt
        | B::CheckedIntOf
        | B::ListPush
        | B::ListPop
        | B::ListSwap
        | B::ListJoin
        | B::ListConcat
        | B::StrRepeat
        | B::StrIsAsciiDigit
        | B::StrIsAsciiAlpha
        | B::StrIsAsciiAlphanumeric
        | B::StrIsAsciiSpace
        | B::DequePushFront
        | B::DequePushBack
        | B::DequePopFront
        | B::DequePopBack
        | B::StrLen
        | B::StrByteCount
        | B::StrSlice
        | B::StrByteSlice
        | B::StrChars
        | B::StrLines
        | B::StrSplit
        | B::StrTrim
        | B::StrContains
        | B::StrStartsWith
        | B::StrEndsWith
        | B::StrReplace
        | B::StrToUpper
        | B::StrToLower
        | B::StrParseInt
        | B::StrParseFloat
        | B::StrCodePoint
        | B::IntCharacter
        | B::OptUnwrap => pure(&[]),
        B::ListLen | B::DequeLen | B::HeapLen | B::OptUnwrapOr | B::OptIsSome | B::OptIsNone => {
            pure_cleanup(&[], &[0])
        }
        B::ResUnwrap => pure_panic_cleanup(&[], &[1]),
        B::ResUnwrapOr | B::ResIsOk | B::ResIsErr => pure_cleanup(&[], &[0, 1]),
    }
}

pub fn builtin_behavior(kind: Builtin) -> BuiltinBehavior {
    builtin_metadata(kind).behavior
}

pub fn builtin_determinism(kind: Builtin) -> DeterminismRequirement {
    builtin_metadata(kind).determinism
}

pub fn builtin_crosses_driver(kind: Builtin) -> bool {
    builtin_metadata(kind).crosses_driver
}

/// The primitive effects a builtin performs. Standard modules own these names.
pub fn builtin_effects(kind: Builtin) -> &'static [&'static str] {
    builtin_metadata(kind).effects
}

pub fn builtin_cleanup_params(kind: Builtin) -> &'static [u32] {
    builtin_metadata(kind).cleanup_params
}

pub fn builtin_normal_cleanup_params(kind: Builtin) -> &'static [u32] {
    builtin_metadata(kind).normal_cleanup_params
}

/// Every effect some primitive can actually perform.
///
/// An effect reaches a function through a builtin and nowhere else, so an
/// effect no builtin carries cannot be performed by any Wizzy program —
/// a `uses` clause naming one is not a mistake about the body, it is a clause
/// waiting on something the language does not have yet.
impl World {
    /// Whether an effect belongs to a builtin deterministic scopes forbid.
    pub fn deterministically_forbidden(&self, path: &str) -> bool {
        self.builtins.iter().any(|sig| {
            builtin_determinism(sig.kind) == DeterminismRequirement::Forbidden
                && builtin_effects(sig.kind).iter().any(|owned| {
                    path == *owned
                        || path
                            .strip_prefix(owned)
                            .is_some_and(|rest| rest.starts_with('.'))
                })
        })
    }

    pub fn carriable_effects(&self) -> Vec<&'static str> {
        let mut out: Vec<&'static str> = self
            .builtins
            .iter()
            .flat_map(|sig| builtin_effects(sig.kind))
            .copied()
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// Bounds a builtin's type parameters carry: `sort` needs an order, `contains`
/// needs equality. Everything else is what every type supports.
pub fn builtin_bounds(kind: Builtin) -> &'static [(u32, Trait)] {
    builtin_metadata(kind).bounds
}

/// Every effect the standard library declares, so that a program that imports
/// nothing still sees a complete effect forest.
pub const STD_EFFECTS: &[&str] = &["env", "fs.read", "fs.write", "io", "proc", "random", "time"];

/// `std`, then one entry per std module. User modules are numbered after these.
pub const STD_MODULES: usize = 6;

/// The compiler-owned enums, which lead `World::enums`. Program enums are
/// numbered after these.
pub const PRELUDE_ENUMS: usize = 5;

pub const RESERVED_TYPE_NAMES: &[&str] = &[
    "Int",
    "Float",
    "Bool",
    "String",
    "List",
    "Map",
    "Set",
    "Deque",
    "Heap",
    "Option",
    "Result",
    "ParseError",
    "Desc",
    "Task",
    "Channel",
    "Range",
    "Caps",
    "Never",
];

pub const PRELUDE_TYPE_NAMES: &[&str] = &[
    "Int",
    "Float",
    "Bool",
    "String",
    "Range",
    "List",
    "Map",
    "Set",
    "Deque",
    "Heap",
    "Option",
    "Result",
    "ParseError",
    "Desc",
    "Task",
    "Channel",
    "Caps",
];

impl TypeNames for World {
    fn struct_name(&self, id: StructId) -> &str {
        &self.structs[id.0 as usize].name
    }

    fn enum_name(&self, id: EnumId) -> &str {
        &self.enums[id.0 as usize].name
    }
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    pub(crate) fn refresh_resource_shapes(&mut self) {
        self.resource_shapes = ResourceShapes::solve(self);
    }

    /// Whether this type is a resource: linear, non-copyable, must be
    /// consumed ([crate::check::linear]).
    pub fn is_resource(&self, ty: &Ty) -> bool {
        self.resource_of(ty).is_some()
    }

    /// The resource this type *is*, if it is one.
    pub fn resource_of(&self, ty: &Ty) -> Option<StructId> {
        match ty {
            Ty::Struct(id, _) if self.struct_info(*id).is_resource => Some(*id),
            _ => None,
        }
    }

    /// Whether a nominal resource may occur anywhere in this type.
    pub fn holds_resource(&self, ty: &Ty) -> bool {
        self.resource_shapes.of(self, ty) != ResourceFormula::default()
    }

    pub fn is_linear(&self, from: ModuleId, ty: &Ty, bounds: &[BTreeSet<Trait>]) -> bool {
        !traits::holds_from(self, from, ty, Trait::Copy, bounds)
    }

    /// Every nominal resource leaf a value of this type may contain.
    pub fn cleanup_fns(&self, ty: &Ty) -> Vec<FnId> {
        let mut found = BTreeSet::new();
        let mut seen_structs = HashSet::new();
        let mut seen_enums = HashSet::new();
        let mut work = vec![ty.clone()];
        while let Some(ty) = work.pop() {
            match ty {
                Ty::Tuple(parts) => work.extend(parts),
                Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                    work.push(*inner)
                }
                Ty::Map(key, value) => {
                    work.push(*key);
                    work.push(*value);
                }
                Ty::Struct(id, args) => {
                    work.extend(args.iter().cloned());
                    let info = self.struct_info(id);
                    if info.is_resource {
                        if let Some(close) = info.close {
                            found.insert(close);
                        }
                    } else if seen_structs.insert(id) {
                        work.extend(info.fields.iter().map(|(_, ty)| ty.instantiate(&args)));
                    }
                }
                Ty::Enum(id, args) => {
                    work.extend(args.iter().cloned());
                    if seen_enums.insert(id) {
                        work.extend(
                            self.enum_info(id)
                                .variants
                                .iter()
                                .flat_map(|(_, payload)| payload)
                                .map(|ty| ty.instantiate(&args)),
                        );
                    }
                }
                Ty::Int
                | Ty::Float
                | Ty::Bool
                | Ty::Str
                | Ty::Never
                | Ty::Error
                | Ty::Fn(..)
                | Ty::Task(_)
                | Ty::Chan(_)
                | Ty::Param(_)
                | Ty::Var(_) => {}
            }
        }
        found.into_iter().collect()
    }

    pub fn cleanup_params(&self, ty: &Ty) -> BTreeSet<u32> {
        self.resource_shapes.of(self, ty).params
    }

    pub fn struct_info(&self, id: StructId) -> &StructInfo {
        &self.structs[id.0 as usize]
    }

    pub fn enum_info(&self, id: EnumId) -> &EnumInfo {
        &self.enums[id.0 as usize]
    }

    pub fn struct_value_type(&self, id: StructId, args: &[Ty]) -> Ty {
        let info = self.struct_info(id);
        let fields = info
            .fields
            .iter()
            .map(|(_, ty)| ty.instantiate(args))
            .collect();
        Ty::Fn(fields, Box::new(Ty::Struct(id, args.to_vec())))
    }

    pub fn variant_value_type(&self, id: EnumId, variant: u32, args: &[Ty]) -> Ty {
        let info = self.enum_info(id);
        let result = Ty::Enum(id, args.to_vec());
        let payload: Vec<_> = info.variants[variant as usize]
            .1
            .iter()
            .map(|ty| ty.instantiate(args))
            .collect();
        if payload.is_empty() {
            result
        } else {
            Ty::Fn(payload, Box::new(result))
        }
    }

    pub fn fn_info(&self, id: FnId) -> &FnInfo {
        &self.fns[id.0 as usize]
    }

    pub fn fn_id(&self, module: ModuleId, site: ast::ItemId) -> FnId {
        self.fn_sites[&(module, site)]
    }

    pub fn const_info(&self, id: ConstId) -> &ConstInfo {
        &self.consts[id.0 as usize]
    }

    pub fn builtin(&self, id: BuiltinId) -> &BuiltinSig {
        &self.builtins[id.0 as usize]
    }

    pub fn module(&self, id: ModuleId) -> &ModuleInfo {
        &self.modules[id.0 as usize]
    }

    pub fn declared_type(&self, module: ModuleId, name: &str) -> Option<TypeDef> {
        let def = self.module(module).types.get(name).copied()?;
        let owner = match def {
            TypeDef::Struct(id) => self.struct_info(id).module,
            TypeDef::Enum(id) => self.enum_info(id).module,
        };
        (owner == module).then_some(def)
    }

    /// Searches only the compiler-owned block: this answers on every
    /// `Name.member`. `fs.Error` is in that block but belongs to `fs`.
    pub fn prelude_enum(&self, name: &str) -> Option<EnumId> {
        self.enums[..PRELUDE_ENUMS]
            .iter()
            .position(|info| info.module == ModuleId(0) && info.name == name)
            .map(|index| EnumId(index as u32))
    }

    pub fn field_type_qualifier(&self, module: ModuleId, name: &str) -> Option<TypeDef> {
        let module = self.module(module);
        if let Some(def) = module.types.get(name) {
            return Some(*def);
        }
        if module.values.contains_key(name) || module.imports.contains_key(name) {
            return None;
        }
        self.prelude_enum(name).map(TypeDef::Enum)
    }

    pub fn field_type_qualifier_for_member(
        &self,
        module: ModuleId,
        type_name: &str,
        member: &str,
    ) -> Option<TypeDef> {
        let def = self.field_type_qualifier(module, type_name)?;
        let TypeDef::Enum(id) = def else {
            return None;
        };
        if self.enum_info(id).variant(member).is_some() {
            return Some(def);
        }
        self.bare_variants(module, type_name)
            .is_empty()
            .then_some(def)
    }

    /// The callable a dot-call or first-argument overload can reach.
    ///
    /// A fitting definition in the current module shadows the receiver type's
    /// public home-module definitions and the prelude. Functions shadow
    /// builtins only when one actually fits.
    pub fn ufcs_candidates(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[BTreeSet<Trait>],
    ) -> UfcsCandidates {
        self.receiver_candidates(
            module,
            name,
            receiver,
            caller_bounds,
            ReceiverCandidateScope::Dot,
        )
    }

    pub fn direct_receiver_candidates(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[BTreeSet<Trait>],
    ) -> UfcsCandidates {
        self.receiver_candidates(
            module,
            name,
            receiver,
            caller_bounds,
            ReceiverCandidateScope::Direct,
        )
    }

    fn receiver_candidates(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[BTreeSet<Trait>],
        scope: ReceiverCandidateScope,
    ) -> UfcsCandidates {
        self.receiver_candidate_tiers(module, name, receiver, caller_bounds, scope)
            .into_iter()
            .find(UfcsCandidates::has_receiver_match)
            .unwrap_or_default()
    }

    /// Every tier a receiver sees, nearest first: this module, then the receiver
    /// type's home module together with the prelude's functions, then the
    /// prelude's builtins. Shadowing takes the nearest tier that matches the
    /// receiver, and [`Self::shadowed_receiver_candidates`] hands the rest to a
    /// call the winner turns out not to fit.
    fn receiver_candidate_tiers(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[BTreeSet<Trait>],
        scope: ReceiverCandidateScope,
    ) -> Vec<UfcsCandidates> {
        if matches!(receiver, Ty::Error) {
            return Vec::new();
        }
        let local = self
            .module(module)
            .values
            .get(name)
            .map(ValueDef::fns)
            .map(|set| self.function_candidates(module, set, receiver, caller_bounds))
            .unwrap_or_default();

        let mut outer = if scope == ReceiverCandidateScope::Dot {
            self.receiver_home_module(receiver)
                .filter(|home| *home != module)
                .and_then(|home| self.module(home).values.get(name))
                .map(ValueDef::fns)
                .unwrap_or_default()
                .iter()
                .copied()
                .filter(|id| self.fn_info(*id).is_pub)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        if let Some(prelude) = self.prelude_fns.get(name) {
            for id in prelude {
                if !outer.contains(id) {
                    outer.push(*id);
                }
            }
        }
        let outer = self.function_candidates(module, &outer, receiver, caller_bounds);

        let mut builtins = UfcsCandidates::default();
        if let Some(ValueDef::Builtins(set)) = self.prelude_values.get(name) {
            for id in set.iter().copied() {
                let sig = self.builtin(id);
                let Some(first) = sig.params.first() else {
                    continue;
                };
                match self.receiver_viability(
                    module,
                    receiver,
                    first,
                    &self.builtin_param_bounds(id),
                    caller_bounds,
                ) {
                    ReceiverViability::Mismatch => {}
                    ReceiverViability::MissingBound => builtins.rejected_builtins.push(id),
                    ReceiverViability::Viable => builtins.builtins.push(id),
                }
            }
        }
        vec![local, outer, builtins]
    }

    /// The tiers a nearer one shadowed. [ADR-0092] gives the name to a *fitting*
    /// local function, so a call the winning tier cannot accept falls through to
    /// these rather than failing against a signature nobody meant.
    pub fn shadowed_dot_candidates(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        receiver_use: ReceiverUse,
        caller_bounds: &[BTreeSet<Trait>],
    ) -> UfcsCandidates {
        self.shadowed_candidates(
            module,
            name,
            receiver,
            receiver_use,
            caller_bounds,
            ReceiverCandidateScope::Dot,
        )
    }

    pub fn shadowed_direct_candidates(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        caller_bounds: &[BTreeSet<Trait>],
    ) -> UfcsCandidates {
        self.shadowed_candidates(
            module,
            name,
            receiver,
            ReceiverUse::Any,
            caller_bounds,
            ReceiverCandidateScope::Direct,
        )
    }

    fn shadowed_candidates(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        receiver_use: ReceiverUse,
        caller_bounds: &[BTreeSet<Trait>],
        scope: ReceiverCandidateScope,
    ) -> UfcsCandidates {
        let tiers = self.receiver_candidate_tiers(module, name, receiver, caller_bounds, scope);
        let mut winner: Option<UfcsCandidates> = None;
        let mut shadowed = UfcsCandidates::default();
        for tier in tiers {
            let matched = tier.has_receiver_match();
            match (&winner, matched) {
                (None, true) => winner = Some(tier),
                (Some(_), _) => {
                    shadowed.functions.extend(tier.functions);
                    shadowed.builtins.extend(tier.builtins);
                    shadowed.rejected_functions.extend(tier.rejected_functions);
                    shadowed.rejected_builtins.extend(tier.rejected_builtins);
                }
                (None, false) => {}
            }
        }
        // A tier that won on a bound-rejected candidate keeps the name: the author
        // wrote that function for this receiver, so `missing-bound` is the answer
        // rather than a silent fall-through to something that satisfies the bound.
        winner
            .filter(|tier| !tier.is_empty())
            .map(|_| self.restrict_to_use(shadowed, receiver_use))
            .unwrap_or_default()
    }

    pub fn ufcs_candidates_for_use(
        &self,
        module: ModuleId,
        name: &str,
        receiver: &Ty,
        receiver_use: ReceiverUse,
        caller_bounds: &[BTreeSet<Trait>],
    ) -> UfcsCandidates {
        let found = self.ufcs_candidates(module, name, receiver, caller_bounds);
        self.restrict_to_use(found, receiver_use)
    }

    fn restrict_to_use(
        &self,
        mut found: UfcsCandidates,
        receiver_use: ReceiverUse,
    ) -> UfcsCandidates {
        let takes_place = |id: &FnId| {
            receiver_use.accepts(
                self.fn_info(*id)
                    .params
                    .first()
                    .is_some_and(|param| param.inout),
            )
        };
        found.functions.retain(takes_place);
        found.rejected_functions.retain(takes_place);
        found
            .builtins
            .retain(|id| receiver_use.accepts(self.builtin(*id).first_inout));
        found
            .rejected_builtins
            .retain(|id| receiver_use.accepts(self.builtin(*id).first_inout));
        found
    }

    pub fn ufcs_candidate_pool(&self, module: ModuleId, name: &str) -> UfcsCandidates {
        let mut found = UfcsCandidates::default();
        for info in &self.modules {
            let Some(definition) = info.values.get(name) else {
                continue;
            };
            for id in definition.fns() {
                let function = self.fn_info(*id);
                if (function.module == module || function.is_pub) && !found.functions.contains(id) {
                    found.functions.push(*id);
                }
            }
        }
        if let Some(prelude) = self.prelude_fns.get(name) {
            for id in prelude {
                if !found.functions.contains(id) {
                    found.functions.push(*id);
                }
            }
        }
        if let Some(ValueDef::Builtins(builtins)) = self.prelude_values.get(name) {
            found.builtins.extend(builtins.iter().copied());
        }
        found
    }

    pub fn function_candidates(
        &self,
        module: ModuleId,
        set: &[FnId],
        receiver: &Ty,
        caller_bounds: &[BTreeSet<Trait>],
    ) -> UfcsCandidates {
        let mut out = UfcsCandidates::default();
        if matches!(receiver, Ty::Error) {
            return out;
        }
        for id in set.iter().copied() {
            let info = self.fn_info(id);
            let Some(first) = info.params.first() else {
                continue;
            };
            match self.receiver_viability(module, receiver, &first.ty, &info.bounds, caller_bounds)
            {
                ReceiverViability::Mismatch => {}
                ReceiverViability::MissingBound if !out.rejected_functions.contains(&id) => {
                    out.rejected_functions.push(id);
                }
                ReceiverViability::Viable if !out.functions.contains(&id) => {
                    out.functions.push(id);
                }
                ReceiverViability::MissingBound | ReceiverViability::Viable => {}
            }
        }
        out
    }

    fn receiver_viability(
        &self,
        module: ModuleId,
        receiver: &Ty,
        candidate: &Ty,
        bounds: &[BTreeSet<Trait>],
        caller_bounds: &[BTreeSet<Trait>],
    ) -> ReceiverViability {
        let mut probe = Unifier::default();
        let args = probe.fresh_many(bounds.len());
        let receiver = remap_inference_vars(receiver, &mut probe, &mut HashMap::new());
        if probe
            .unify(&receiver, &candidate.instantiate(&args))
            .is_err()
        {
            return ReceiverViability::Mismatch;
        }
        for (arg, wanted) in args.iter().zip(bounds) {
            let arg = probe.known(arg);
            if wanted
                .iter()
                .any(|wanted| !traits::holds_from(self, module, &arg, *wanted, caller_bounds))
            {
                return ReceiverViability::MissingBound;
            }
        }
        ReceiverViability::Viable
    }

    pub fn builtin_param_bounds(&self, id: BuiltinId) -> Vec<BTreeSet<Trait>> {
        let sig = self.builtin(id);
        let mut out = vec![BTreeSet::new(); sig.generics as usize];
        for &(index, wanted) in builtin_bounds(sig.kind) {
            if let Some(slot) = out.get_mut(index as usize) {
                slot.extend(traits::close([wanted]));
            }
        }
        out
    }

    pub fn ufcs_names(&self, module: ModuleId, receiver: &Ty) -> BTreeSet<String> {
        let mut names = BTreeSet::new();
        names.extend(
            self.module(module)
                .values
                .iter()
                .filter(|(_, def)| !def.fns().is_empty())
                .map(|(name, _)| name.clone()),
        );
        if let Some(home) = self.receiver_home_module(receiver)
            && home != module
        {
            names.extend(
                self.module(home)
                    .values
                    .iter()
                    .filter(|(_, def)| def.fns().iter().any(|id| self.fn_info(*id).is_pub))
                    .map(|(name, _)| name.clone()),
            );
        }
        names.extend(self.prelude_fns.keys().cloned());
        names.extend(
            self.prelude_values
                .iter()
                .filter(|(_, def)| matches!(def, ValueDef::Builtins(set) if !set.is_empty()))
                .map(|(name, _)| name.clone()),
        );
        names
    }

    fn receiver_home_module(&self, receiver: &Ty) -> Option<ModuleId> {
        match receiver {
            Ty::Struct(id, _) => Some(self.struct_info(*id).module),
            Ty::Enum(id, _) => Some(self.enum_info(*id).module),
            _ => None,
        }
    }

    /// Whether a type may be named outside the module that declares it.
    pub fn type_is_pub(&self, def: TypeDef) -> bool {
        match def {
            TypeDef::Struct(id) => self.struct_info(id).is_pub,
            TypeDef::Enum(id) => self.enum_info(id).is_pub,
        }
    }

    pub fn bare_variants(&self, module: ModuleId, name: &str) -> Vec<(EnumId, u32)> {
        let mut found = self.modules[module.0 as usize]
            .variants
            .get(name)
            .cloned()
            .unwrap_or_default();
        // An enum imported by name is in scope the way a local one is
        // ([ADR-0093]); its own module's variants are already above.
        for def in self.modules[module.0 as usize].types.values() {
            let TypeDef::Enum(id) = def else { continue };
            let info = self.enum_info(*id);
            if info.module == module || info.is_opaque {
                continue;
            }
            if let Some(index) = info.variants.iter().position(|(n, _)| n == name) {
                found.push((*id, index as u32));
            }
        }
        if let Some(ValueDef::Variant(enm, variant)) = self.prelude_values.get(name) {
            let info = self.enum_info(*enm);
            if !info.is_opaque || info.module == module {
                found.push((*enm, *variant));
            }
        }
        found.sort_by(|(left_enum, left_variant), (right_enum, right_variant)| {
            self.enum_info(*left_enum)
                .name
                .cmp(&self.enum_info(*right_enum).name)
                .then_with(|| left_variant.cmp(right_variant))
        });
        found.dedup();
        found
    }

    pub fn option_of(&self, ty: Ty) -> Ty {
        Ty::Enum(self.option, vec![ty])
    }

    pub fn result_of(&self, ok: Ty, err: Ty) -> Ty {
        Ty::Enum(self.result, vec![ok, err])
    }

    pub fn new() -> World {
        use Builtin as B;
        use Ty::{Bool, Float, Int, Param, Str};

        let list = |t: Ty| Ty::List(Box::new(t));
        let map = |k: Ty, v: Ty| Ty::Map(Box::new(k), Box::new(v));
        let set = |t: Ty| Ty::Set(Box::new(t));
        let deque = |t: Ty| Ty::Deque(Box::new(t));
        let heap = |t: Ty| Ty::Heap(Box::new(t));
        let unit = Ty::unit();

        let option = EnumId(0);
        let result = EnumId(1);
        let parse_error = EnumId(2);
        let fs_error = EnumId(3);
        let desc = EnumId(4);
        let range = StructId(0);
        let caps = StructId(1);
        let opt = |t: Ty| Ty::Enum(option, vec![t]);
        let task = |t: Ty| Ty::Task(Box::new(t));
        let chan = |t: Ty| Ty::Chan(Box::new(t));
        let res = |t: Ty, e: Ty| Ty::Enum(result, vec![t, e]);

        let structs = vec![
            StructInfo {
                module: ModuleId(0),
                name: "Range".into(),
                name_span: Span::new(0, 0),
                docs: "An Int range produced by `a..b` or `a..=b`.".into(),
                generics: 0,
                generic_names: Vec::new(),
                bounds: Vec::new(),
                fields: vec![
                    ("start".into(), Int),
                    ("end".into(), Int),
                    ("inclusive".into(), Bool),
                ],
                is_pub: true,
                is_opaque: false,
                is_resource: false,
                close: None,
                span: Span::new(0, 0),
            },
            StructInfo {
                module: ModuleId(0),
                name: "Caps".into(),
                name_span: Span::new(0, 0),
                docs: "The root capability a launch hands to `fn main(caps: Caps)`.".into(),
                generics: 0,
                generic_names: Vec::new(),
                bounds: Vec::new(),
                fields: vec![("granted".into(), list(Str))],
                is_pub: true,
                is_opaque: true,
                is_resource: false,
                close: None,
                span: Span::new(0, 0),
            },
        ];

        let enums = vec![
            EnumInfo {
                module: ModuleId(0),
                name: "Option".into(),
                name_span: Span::new(0, 0),
                docs: "A value that may be absent. `Some(v)` or `None`.".into(),
                generics: 1,
                generic_names: vec!["T".into()],
                bounds: vec![BTreeSet::new()],
                span: Span::new(0, 0),
                variants: vec![("Some".into(), vec![Param(0)]), ("None".into(), vec![])],
                is_pub: true,
                is_opaque: false,
            },
            EnumInfo {
                module: ModuleId(0),
                name: "Result".into(),
                name_span: Span::new(0, 0),
                docs: "A value or a failure. `Ok(v)` or `Err(e)`.".into(),
                generics: 2,
                generic_names: vec!["T".into(), "E".into()],
                bounds: vec![BTreeSet::new(), BTreeSet::new()],
                span: Span::new(0, 0),
                variants: vec![
                    ("Ok".into(), vec![Param(0)]),
                    ("Err".into(), vec![Param(1)]),
                ],
                is_pub: true,
                is_opaque: false,
            },
            EnumInfo {
                module: ModuleId(0),
                name: "ParseError".into(),
                name_span: Span::new(0, 0),
                docs: "Why a `parse_int` or `parse_float` did not work.".into(),
                generics: 0,
                generic_names: Vec::new(),
                bounds: Vec::new(),
                span: Span::new(0, 0),
                variants: vec![("Invalid".into(), vec![Str])],
                is_pub: true,
                is_opaque: false,
            },
            EnumInfo {
                module: ModuleId(1),
                name: "Error".into(),
                name_span: Span::new(0, 0),
                docs: "Why a filesystem call did not work.".into(),
                generics: 0,
                generic_names: Vec::new(),
                bounds: Vec::new(),
                span: Span::new(0, 0),
                variants: vec![
                    ("NotFound".into(), vec![Str]),
                    ("PermissionDenied".into(), vec![Str]),
                    ("Other".into(), vec![Str]),
                ],
                is_pub: true,
                is_opaque: false,
            },
            EnumInfo {
                module: ModuleId(0),
                name: "Desc".into(),
                name_span: Span::new(0, 0),
                docs: "An ordering key whose derived order is reversed.".into(),
                generics: 1,
                generic_names: vec!["T".into()],
                bounds: vec![BTreeSet::new()],
                span: Span::new(0, 0),
                variants: vec![("Desc".into(), vec![Param(0)])],
                is_pub: true,
                is_opaque: false,
            },
        ];

        let sig =
            |name: &'static str, generics: u32, params: Vec<Ty>, ret: Ty, kind: B| BuiltinSig {
                name,
                generics,
                params,
                ret,
                first_inout: false,
                kind,
            };
        let sig_inout =
            |name: &'static str, generics: u32, params: Vec<Ty>, ret: Ty, kind: B| BuiltinSig {
                name,
                generics,
                params,
                ret,
                first_inout: true,
                kind,
            };

        let builtins = vec![
            sig("List", 1, vec![], list(Param(0)), B::ListNew),
            sig("Map", 2, vec![], map(Param(0), Param(1)), B::MapNew),
            sig("Set", 1, vec![], set(Param(0)), B::SetNew),
            sig("Deque", 1, vec![], deque(Param(0)), B::DequeNew),
            sig("print", 0, vec![Str], unit.clone(), B::Print),
            sig("panic", 0, vec![Str], Ty::Never, B::Panic),
            sig("sqrt", 0, vec![Float], Float, B::Sqrt),
            sig("abs", 0, vec![Int], Int, B::AbsInt),
            sig("abs", 0, vec![Float], Float, B::AbsFloat),
            sig("min", 0, vec![Int, Int], Int, B::MinInt),
            sig("min", 0, vec![Float, Float], Float, B::MinFloat),
            sig("max", 0, vec![Int, Int], Int, B::MaxInt),
            sig("max", 0, vec![Float, Float], Float, B::MaxFloat),
            sig("Float", 0, vec![Int], Float, B::FloatOf),
            sig("Int", 0, vec![Float], Int, B::IntOf),
            sig("bit_and", 0, vec![Int, Int], Int, B::BitAnd),
            sig("bit_or", 0, vec![Int, Int], Int, B::BitOr),
            sig("bit_xor", 0, vec![Int, Int], Int, B::BitXor),
            sig("bit_not", 0, vec![Int], Int, B::BitNot),
            sig("shl", 0, vec![Int, Int], Int, B::Shl),
            sig("shr", 0, vec![Int, Int], Int, B::Shr),
            sig("checked_add", 0, vec![Int, Int], opt(Int), B::CheckedAddInt),
            sig(
                "checked_add",
                0,
                vec![Float, Float],
                opt(Float),
                B::CheckedAddFloat,
            ),
            sig("checked_sub", 0, vec![Int, Int], opt(Int), B::CheckedSubInt),
            sig(
                "checked_sub",
                0,
                vec![Float, Float],
                opt(Float),
                B::CheckedSubFloat,
            ),
            sig("checked_mul", 0, vec![Int, Int], opt(Int), B::CheckedMulInt),
            sig(
                "checked_mul",
                0,
                vec![Float, Float],
                opt(Float),
                B::CheckedMulFloat,
            ),
            sig("checked_div", 0, vec![Int, Int], opt(Int), B::CheckedDivInt),
            sig(
                "checked_div",
                0,
                vec![Float, Float],
                opt(Float),
                B::CheckedDivFloat,
            ),
            sig("checked_rem", 0, vec![Int, Int], opt(Int), B::CheckedRemInt),
            sig(
                "checked_rem",
                0,
                vec![Float, Float],
                opt(Float),
                B::CheckedRemFloat,
            ),
            sig("checked_neg", 0, vec![Int], opt(Int), B::CheckedNegInt),
            sig("checked_abs", 0, vec![Int], opt(Int), B::CheckedAbsInt),
            sig("checked_shl", 0, vec![Int, Int], opt(Int), B::CheckedShl),
            sig("checked_shr", 0, vec![Int, Int], opt(Int), B::CheckedShr),
            sig("checked_sqrt", 0, vec![Float], opt(Float), B::CheckedSqrt),
            sig("checked_int", 0, vec![Float], opt(Int), B::CheckedIntOf),
            sig_inout(
                "push",
                1,
                vec![list(Param(0)), Param(0)],
                unit.clone(),
                B::ListPush,
            ),
            sig_inout("pop", 1, vec![list(Param(0))], opt(Param(0)), B::ListPop),
            sig("len", 1, vec![list(Param(0))], Int, B::ListLen),
            sig(
                "contains",
                1,
                vec![list(Param(0)), Param(0)],
                Bool,
                B::ListContains,
            ),
            sig_inout(
                "swap",
                1,
                vec![list(Param(0)), Int, Int],
                unit.clone(),
                B::ListSwap,
            ),
            sig(
                "get",
                1,
                vec![list(Param(0)), Int],
                opt(Param(0)),
                B::ListGet,
            ),
            sig_inout("sort", 1, vec![list(Param(0))], unit.clone(), B::ListSort),
            sig("join", 0, vec![list(Str), Str], Str, B::ListJoin),
            sig(
                "concat",
                1,
                vec![list(Param(0)), list(Param(0))],
                list(Param(0)),
                B::ListConcat,
            ),
            sig(
                "index_of",
                1,
                vec![list(Param(0)), Param(0)],
                opt(Int),
                B::ListIndexOf,
            ),
            sig(
                "insertion_point",
                1,
                vec![list(Param(0)), Param(0)],
                Int,
                B::ListInsertionPoint,
            ),
            sig(
                "sorted",
                1,
                vec![list(Param(0))],
                list(Param(0)),
                B::ListSorted,
            ),
            sig("min", 1, vec![list(Param(0))], opt(Param(0)), B::ListMin),
            sig("max", 1, vec![list(Param(0))], opt(Param(0)), B::ListMax),
            sig("len", 2, vec![map(Param(0), Param(1))], Int, B::MapLen),
            sig(
                "contains_key",
                2,
                vec![map(Param(0), Param(1)), Param(0)],
                Bool,
                B::MapContainsKey,
            ),
            sig_inout(
                "remove",
                2,
                vec![map(Param(0), Param(1)), Param(0)],
                opt(Param(1)),
                B::MapRemove,
            ),
            sig(
                "keys",
                2,
                vec![map(Param(0), Param(1))],
                list(Param(0)),
                B::MapKeys,
            ),
            sig(
                "values",
                2,
                vec![map(Param(0), Param(1))],
                list(Param(1)),
                B::MapValues,
            ),
            sig(
                "first_entry",
                2,
                vec![map(Param(0), Param(1))],
                opt(Ty::Tuple(vec![Param(0), Param(1)])),
                B::MapFirst,
            ),
            sig_inout(
                "add",
                1,
                vec![set(Param(0)), Param(0)],
                unit.clone(),
                B::SetAdd,
            ),
            sig_inout(
                "remove",
                1,
                vec![set(Param(0)), Param(0)],
                Bool,
                B::SetRemove,
            ),
            sig("len", 1, vec![set(Param(0))], Int, B::SetLen),
            sig(
                "contains",
                1,
                vec![set(Param(0)), Param(0)],
                Bool,
                B::SetContains,
            ),
            sig(
                "union",
                1,
                vec![set(Param(0)), set(Param(0))],
                set(Param(0)),
                B::SetUnion,
            ),
            sig(
                "intersect",
                1,
                vec![set(Param(0)), set(Param(0))],
                set(Param(0)),
                B::SetIntersect,
            ),
            sig(
                "difference",
                1,
                vec![set(Param(0)), set(Param(0))],
                set(Param(0)),
                B::SetDifference,
            ),
            sig_inout(
                "push_front",
                1,
                vec![deque(Param(0)), Param(0)],
                unit.clone(),
                B::DequePushFront,
            ),
            sig_inout(
                "push_back",
                1,
                vec![deque(Param(0)), Param(0)],
                unit.clone(),
                B::DequePushBack,
            ),
            sig_inout(
                "pop_front",
                1,
                vec![deque(Param(0))],
                opt(Param(0)),
                B::DequePopFront,
            ),
            sig_inout(
                "pop_back",
                1,
                vec![deque(Param(0))],
                opt(Param(0)),
                B::DequePopBack,
            ),
            sig(
                "front",
                1,
                vec![deque(Param(0))],
                opt(Param(0)),
                B::DequeFront,
            ),
            sig(
                "back",
                1,
                vec![deque(Param(0))],
                opt(Param(0)),
                B::DequeBack,
            ),
            sig("len", 1, vec![deque(Param(0))], Int, B::DequeLen),
            sig("Heap", 1, vec![], heap(Param(0)), B::HeapNew),
            sig_inout(
                "push",
                1,
                vec![heap(Param(0)), Param(0)],
                unit.clone(),
                B::HeapPush,
            ),
            sig_inout("pop", 1, vec![heap(Param(0))], opt(Param(0)), B::HeapPop),
            sig("peek", 1, vec![heap(Param(0))], opt(Param(0)), B::HeapPeek),
            sig("len", 1, vec![heap(Param(0))], Int, B::HeapLen),
            sig("len", 0, vec![Str], Int, B::StrLen),
            sig("byte_count", 0, vec![Str], Int, B::StrByteCount),
            sig(
                "slice",
                0,
                vec![Str, Ty::Struct(range, Vec::new())],
                Str,
                B::StrSlice,
            ),
            sig(
                "byte_slice",
                0,
                vec![Str, Ty::Struct(range, Vec::new())],
                Str,
                B::StrByteSlice,
            ),
            sig("chars", 0, vec![Str], list(Str), B::StrChars),
            sig("code_point", 0, vec![Str], Int, B::StrCodePoint),
            sig("character", 0, vec![Int], opt(Str), B::IntCharacter),
            sig("repeat", 0, vec![Str, Int], Str, B::StrRepeat),
            sig("is_ascii_digit", 0, vec![Str], Bool, B::StrIsAsciiDigit),
            sig("is_ascii_alpha", 0, vec![Str], Bool, B::StrIsAsciiAlpha),
            sig(
                "is_ascii_alphanumeric",
                0,
                vec![Str],
                Bool,
                B::StrIsAsciiAlphanumeric,
            ),
            sig("is_ascii_space", 0, vec![Str], Bool, B::StrIsAsciiSpace),
            sig("lines", 0, vec![Str], list(Str), B::StrLines),
            sig("split", 0, vec![Str, Str], list(Str), B::StrSplit),
            sig("trim", 0, vec![Str], Str, B::StrTrim),
            sig("contains", 0, vec![Str, Str], Bool, B::StrContains),
            sig("starts_with", 0, vec![Str, Str], Bool, B::StrStartsWith),
            sig("ends_with", 0, vec![Str, Str], Bool, B::StrEndsWith),
            sig("replace", 0, vec![Str, Str, Str], Str, B::StrReplace),
            sig("to_upper", 0, vec![Str], Str, B::StrToUpper),
            sig("to_lower", 0, vec![Str], Str, B::StrToLower),
            sig(
                "parse_int",
                0,
                vec![Str],
                res(Int, Ty::Enum(parse_error, vec![])),
                B::StrParseInt,
            ),
            sig(
                "parse_float",
                0,
                vec![Str],
                res(Float, Ty::Enum(parse_error, vec![])),
                B::StrParseFloat,
            ),
            sig("unwrap", 1, vec![opt(Param(0))], Param(0), B::OptUnwrap),
            sig(
                "unwrap_or",
                1,
                vec![opt(Param(0)), Param(0)],
                Param(0),
                B::OptUnwrapOr,
            ),
            sig("is_some", 1, vec![opt(Param(0))], Bool, B::OptIsSome),
            sig("is_none", 1, vec![opt(Param(0))], Bool, B::OptIsNone),
            sig(
                "unwrap",
                2,
                vec![res(Param(0), Param(1))],
                Param(0),
                B::ResUnwrap,
            ),
            sig(
                "unwrap_or",
                2,
                vec![res(Param(0), Param(1)), Param(0)],
                Param(0),
                B::ResUnwrapOr,
            ),
            sig("is_ok", 2, vec![res(Param(0), Param(1))], Bool, B::ResIsOk),
            sig(
                "is_err",
                2,
                vec![res(Param(0), Param(1))],
                Bool,
                B::ResIsErr,
            ),
            sig(
                "read_text",
                0,
                vec![Str],
                res(Str, Ty::Enum(fs_error, vec![])),
                B::FsReadText,
            ),
            sig(
                "write_text",
                0,
                vec![Str, Str],
                res(unit.clone(), Ty::Enum(fs_error, vec![])),
                B::FsWriteText,
            ),
            sig("exists", 0, vec![Str], Bool, B::FsExists),
            sig(
                "list_dir",
                0,
                vec![Str],
                res(list(Str), Ty::Enum(fs_error, vec![])),
                B::FsListDir,
            ),
            sig("args", 0, vec![], list(Str), B::EnvArgs),
            sig("var", 0, vec![Str], opt(Str), B::EnvVar),
            sig("read_line", 0, vec![], opt(Str), B::IoReadLine),
            sig("eprint", 0, vec![Str], unit.clone(), B::IoEprint),
            sig("now_ms", 0, vec![], Int, B::TimeNowMs),
            sig("sleep_ms", 0, vec![Int], unit.clone(), B::TimeSleepMs),
            sig("int", 0, vec![Int, Int], Int, B::RandomInt),
            sig("float", 0, vec![], Float, B::RandomFloat),
            sig("exit", 0, vec![Int], Ty::Never, B::Exit),
            sig("join", 1, vec![task(Param(0))], Param(0), B::TaskJoin),
            sig("channel", 1, vec![Int], chan(Param(0)), B::ChanNew),
            sig(
                "send",
                1,
                vec![chan(Param(0)), Param(0)],
                unit.clone(),
                B::ChanSend,
            ),
            sig(
                "receive",
                1,
                vec![chan(Param(0))],
                opt(Param(0)),
                B::ChanReceive,
            ),
            sig("close", 1, vec![chan(Param(0))], unit.clone(), B::ChanClose),
        ];

        let id_of = |kind: B| {
            BuiltinId(
                builtins
                    .iter()
                    .position(|b| b.kind == kind)
                    .expect("builtin registered") as u32,
            )
        };
        let ids_of = |name: &str, in_std: bool| {
            builtins
                .iter()
                .enumerate()
                .filter(|(_, b)| b.name == name && is_std_builtin(b.kind) == in_std)
                .map(|(i, _)| BuiltinId(i as u32))
                .collect::<Vec<_>>()
        };

        let mut prelude_values: HashMap<String, ValueDef> = HashMap::new();
        for name in [
            "print",
            "List",
            "Map",
            "Set",
            "Deque",
            "panic",
            "sqrt",
            "abs",
            "min",
            "max",
            "Float",
            "Int",
            "bit_and",
            "bit_or",
            "bit_xor",
            "bit_not",
            "shl",
            "shr",
            "checked_add",
            "checked_sub",
            "checked_mul",
            "checked_div",
            "checked_rem",
            "checked_neg",
            "checked_abs",
            "checked_shl",
            "checked_shr",
            "checked_sqrt",
            "checked_int",
            "push",
            "pop",
            "len",
            "contains",
            "map",
            "filter",
            "swap",
            "sort",
            "get",
            "join",
            "contains_key",
            "remove",
            "keys",
            "values",
            "add",
            "union",
            "intersect",
            "difference",
            "push_front",
            "push_back",
            "pop_front",
            "pop_back",
            "front",
            "back",
            "Heap",
            "peek",
            "first_entry",
            "byte_count",
            "slice",
            "byte_slice",
            "chars",
            "code_point",
            "character",
            "concat",
            "index_of",
            "insertion_point",
            "sorted",
            "min",
            "max",
            "repeat",
            "is_ascii_digit",
            "is_ascii_alpha",
            "is_ascii_alphanumeric",
            "is_ascii_space",
            "lines",
            "split",
            "trim",
            "starts_with",
            "ends_with",
            "replace",
            "to_upper",
            "to_lower",
            "parse_int",
            "parse_float",
            "unwrap",
            "unwrap_or",
            "is_some",
            "is_none",
            "is_ok",
            "is_err",
            "channel",
            "send",
            "receive",
            "close",
            "exit",
        ] {
            // A name whose builtins have all moved into the Wizzy prelude is
            // not a builtin name any more.
            let ids = ids_of(name, false);
            if !ids.is_empty() {
                prelude_values.insert(name.to_string(), ValueDef::Builtins(ids));
            }
        }
        prelude_values.insert("Some".to_string(), ValueDef::Variant(option, 0));
        prelude_values.insert("None".to_string(), ValueDef::Variant(option, 1));
        prelude_values.insert("Ok".to_string(), ValueDef::Variant(result, 0));
        prelude_values.insert("Err".to_string(), ValueDef::Variant(result, 1));
        prelude_values.insert("Desc".to_string(), ValueDef::Variant(desc, 0));

        let std_module = |name: &str, fns: &[B], types: &[(&str, TypeDef)]| ModuleInfo {
            name: name.to_string(),
            types: types.iter().map(|(n, d)| (n.to_string(), *d)).collect(),
            values: fns
                .iter()
                .map(|k| {
                    let id = id_of(*k);
                    (
                        builtins[id.0 as usize].name.to_string(),
                        ValueDef::Builtins(vec![id]),
                    )
                })
                .collect(),
            variants: HashMap::new(),
            imports: HashMap::new(),
            marked_imports: HashMap::new(),
        };

        let modules = vec![
            ModuleInfo {
                name: "std".into(),
                types: HashMap::new(),
                values: HashMap::new(),
                variants: HashMap::new(),
                imports: HashMap::new(),
                marked_imports: HashMap::new(),
            },
            std_module(
                "fs",
                &[B::FsReadText, B::FsWriteText, B::FsExists, B::FsListDir],
                &[("Error", TypeDef::Enum(fs_error))],
            ),
            std_module("env", &[B::EnvArgs, B::EnvVar], &[]),
            std_module("io", &[B::IoReadLine, B::IoEprint], &[]),
            std_module("time", &[B::TimeNowMs, B::TimeSleepMs], &[]),
            std_module("random", &[B::RandomInt, B::RandomFloat], &[]),
        ];
        debug_assert_eq!(modules.len(), STD_MODULES);
        // `prelude_enum` slices this block, in release too.
        assert_eq!(enums.len(), PRELUDE_ENUMS);

        let mut effects = Effects::default();
        for path in STD_EFFECTS {
            effects.declare(path);
        }

        let mut world = World {
            effects,
            modules,
            structs,
            enums,
            fns: Vec::new(),
            fn_sites: HashMap::new(),
            consts: Vec::new(),
            tests: Vec::new(),
            builtins,
            prelude_values,
            prelude_fns: HashMap::new(),
            prelude_module: None,
            range,
            caps,
            option,
            result,
            parse_error,
            fs_error,
            desc,
            resource_shapes: ResourceShapes::default(),
        };
        world.refresh_resource_shapes();
        world
    }

    pub fn std_module_id(&self, name: &str) -> Option<ModuleId> {
        self.modules[..STD_MODULES]
            .iter()
            .position(|m| m.name == name && name != "std")
            .map(|i| ModuleId(i as u32))
    }

    /// Registers one user module's item names (pass 1: types and value names).
    pub fn register_module(
        &mut self,
        name: &str,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> ModuleId {
        let module_id = ModuleId(self.modules.len() as u32);
        let mut info = ModuleInfo {
            name: name.to_string(),
            types: HashMap::new(),
            values: HashMap::new(),
            variants: HashMap::new(),
            imports: HashMap::new(),
            marked_imports: HashMap::new(),
        };

        for item in &module.items {
            match item {
                ast::Item::Struct(def) => {
                    if !self.check_type_name(&def.name, &info, diagnostics) {
                        continue;
                    }
                    let id = StructId(self.structs.len() as u32);
                    self.structs.push(StructInfo {
                        module: module_id,
                        name: def.name.text.clone(),
                        name_span: def.name.span,
                        docs: def.docs.clone(),
                        generics: def.generics.len() as u32,
                        generic_names: def.generics.iter().map(|g| g.name.text.clone()).collect(),
                        bounds: resolve_bounds(&def.generics, diagnostics),
                        fields: Vec::new(),
                        is_pub: def.is_pub,
                        is_opaque: def.is_opaque,
                        is_resource: def.is_resource,
                        close: None,
                        span: def.span,
                    });
                    info.types.insert(key_of(&def.name), TypeDef::Struct(id));
                }
                ast::Item::Enum(def) => {
                    if !self.check_type_name(&def.name, &info, diagnostics) {
                        continue;
                    }
                    let id = EnumId(self.enums.len() as u32);
                    self.enums.push(EnumInfo {
                        module: module_id,
                        name: def.name.text.clone(),
                        name_span: def.name.span,
                        docs: def.docs.clone(),
                        generics: def.generics.len() as u32,
                        generic_names: def.generics.iter().map(|g| g.name.text.clone()).collect(),
                        bounds: resolve_bounds(&def.generics, diagnostics),
                        variants: Vec::new(),
                        is_pub: def.is_pub,
                        is_opaque: def.is_opaque,
                        span: def.span,
                    });
                    info.types.insert(key_of(&def.name), TypeDef::Enum(id));
                }
                ast::Item::Fn(def) => {
                    // A name may carry several functions; whether they can be
                    // told apart is a question about their first parameters,
                    // and those are not lowered yet. `check_overloads` asks it
                    // once signatures exist.
                    if info
                        .values
                        .get(&key_of(&def.name))
                        .is_some_and(|def| !matches!(def, ValueDef::Fns(_)))
                    {
                        diagnostics.push(Diagnostic::error(
                            "duplicate-name",
                            def.name.span,
                            format!(
                                "`{}` is already defined in this module, and not as a function",
                                def.name.text
                            ),
                        ));
                        continue;
                    }
                    let id = FnId(self.fns.len() as u32);
                    self.fns.push(FnInfo {
                        module: module_id,
                        site: def.site,
                        name: def.name.text.clone(),
                        name_span: def.name.span,
                        docs: def.docs.clone(),
                        generics: def.generics.len() as u32,
                        generic_names: def.generics.iter().map(|g| g.name.text.clone()).collect(),
                        bounds: resolve_bounds(&def.generics, diagnostics),
                        params: Vec::new(),
                        ret: Ty::unit(),
                        declared_effects: EffectSet::new(),
                        uses_span: def.uses.as_ref().map(|clause| clause.span),
                        sig_end: def.sig_end,
                        effect_params: Vec::new(),
                        body: def.body,
                        is_pub: def.is_pub,
                        span: def.span,
                    });
                    assert!(self.fn_sites.insert((module_id, def.site), id).is_none());
                    match info.values.get_mut(&key_of(&def.name)) {
                        Some(ValueDef::Fns(set)) => set.push(id),
                        _ => {
                            info.values
                                .insert(key_of(&def.name), ValueDef::Fns(vec![id]));
                        }
                    }
                }
                ast::Item::Const(def) => {
                    if info.values.contains_key(&key_of(&def.name)) {
                        diagnostics.push(Diagnostic::error(
                            "duplicate-name",
                            def.name.span,
                            format!("`{}` is already defined in this module", def.name.text),
                        ));
                        continue;
                    }
                    let id = ConstId(self.consts.len() as u32);
                    self.consts.push(ConstInfo {
                        module: module_id,
                        name: def.name.text.clone(),
                        name_span: def.name.span,
                        docs: def.docs.clone(),
                        annotation: None,
                        value: def.value,
                        is_pub: def.is_pub,
                        span: def.span,
                    });
                    info.values.insert(key_of(&def.name), ValueDef::Const(id));
                }
                ast::Item::Effect(def) => {
                    let path: Vec<&str> = def.path.iter().map(|n| n.text.as_str()).collect();
                    if path.is_empty() {
                        continue;
                    }
                    let path = path.join(".");
                    if let Err(problem) = self.effects.declare_in(&path, module_id, def.is_pub) {
                        let message = match problem {
                            effects::DeclareError::Duplicate => {
                                format!("effect `{path}` is already declared")
                            }
                        };
                        diagnostics.push(Diagnostic::error("duplicate-effect", def.span, message));
                    }
                }
                ast::Item::Test(def) => {
                    self.tests.push(TestInfo {
                        module: module_id,
                        name: def.name.clone(),
                        body: def.body,
                        span: def.span,
                    });
                }
                ast::Item::Import(_) => {}
            }
        }

        self.modules.push(info);
        module_id
    }

    fn check_type_name(
        &self,
        name: &ast::Name,
        info: &ModuleInfo,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> bool {
        if RESERVED_TYPE_NAMES.contains(&name.text.as_str()) {
            diagnostics.push(Diagnostic::error(
                "reserved-type-name",
                name.span,
                format!("`{}` is a built-in type name", name.text),
            ));
            return false;
        }
        if info.types.contains_key(&name.text) {
            diagnostics.push(Diagnostic::error(
                "duplicate-name",
                name.span,
                format!("type `{}` is already defined in this module", name.text),
            ));
            return false;
        }
        true
    }

    /// Resolves one module's imports (pass 2).
    pub fn resolve_imports(
        &mut self,
        module_id: ModuleId,
        module: &ast::Module,
        user_modules: &HashMap<String, ModuleId>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let mut declared = HashSet::new();
        for item in &module.items {
            let ast::Item::Import(import) = item else {
                continue;
            };
            // A rejected import answers under the name its fix-it would insert,
            // and binds nothing ([ADR-0119]).
            let marked = import.bound_name().is_none();
            let Some(binding) = import.bound_name().or_else(|| import.recovered_name()) else {
                continue;
            };
            let alias = binding.text.clone();
            if marked {
            } else if !declared.insert(alias.clone()) {
                diagnostics.push(Diagnostic::error(
                    "duplicate-name",
                    binding.span,
                    format!("import binding `{alias}` is already declared in this module"),
                ));
                continue;
            }
            let module_info = &self.modules[module_id.0 as usize];
            let taken =
                module_info.values.contains_key(&alias) || module_info.types.contains_key(&alias);
            if taken && !marked {
                diagnostics.push(Diagnostic::error(
                    "duplicate-name",
                    binding.span,
                    format!("`{alias}` is already defined in this module"),
                ));
                continue;
            }
            if taken {
                continue;
            }
            let segments: Vec<&str> = import.path.iter().map(|n| n.text.as_str()).collect();
            // A path may name a module or a `pub` type inside one ([ADR-0093]).
            let (module_path, type_name) = match segments.split_last() {
                Some((last, prefix))
                    if !prefix.is_empty()
                        && crate::naming::is_canonical(
                            last,
                            crate::naming::NameClass::UpperCamel,
                        ) =>
                {
                    (prefix.to_vec(), Some(*last))
                }
                _ => (segments.clone(), None),
            };
            let resolved = match module_path.as_slice() {
                ["std", name] => match self.std_module_id(name) {
                    Some(id) => Some(id),
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "unknown-module",
                            import.span,
                            format!(
                                "`std.{name}` does not exist yet — std has fs, env, io, time, random"
                            ),
                        ));
                        None
                    }
                },
                [name] => match user_modules.get(*name) {
                    Some(id) => Some(*id),
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "unknown-module",
                            import.span,
                            format!("cannot find module `{name}` — expected `{name}.wzi` in this project"),
                        ));
                        None
                    }
                },
                _ => {
                    diagnostics.push(Diagnostic::error(
                        "unknown-module",
                        import.span,
                        "imports are `import std.<module> as <name>`, `import <project_module> as <name>`, or either followed by `.<Type>`",
                    ));
                    None
                }
            };
            let Some(id) = resolved else {
                self.modules[module_id.0 as usize]
                    .marked_imports
                    .insert(alias, None);
                continue;
            };
            let Some(type_name) = type_name else {
                if marked {
                    self.modules[module_id.0 as usize]
                        .marked_imports
                        .insert(alias, Some(id));
                } else {
                    assert!(
                        self.modules[module_id.0 as usize]
                            .imports
                            .insert(alias, id)
                            .is_none(),
                        "an import binding was overwritten"
                    );
                }
                continue;
            };
            let found = self.declared_type(id, type_name);
            let Some(def) = found.filter(|def| self.type_is_pub(*def)) else {
                let module_name = self.modules[id.0 as usize].name.clone();
                diagnostics.push(Diagnostic::error(
                    "unknown-type",
                    import.span,
                    match found {
                        Some(_) => format!("`{type_name}` is not `pub` in `{module_name}`"),
                        None => format!("`{module_name}` has no type `{type_name}`"),
                    },
                ));
                self.modules[module_id.0 as usize]
                    .marked_imports
                    .insert(alias, None);
                continue;
            };
            if marked {
                self.modules[module_id.0 as usize]
                    .marked_imports
                    .insert(alias, None);
                continue;
            }
            self.modules[module_id.0 as usize].types.insert(alias, def);
        }
    }

    /// Lowers signatures (pass 3): field types, variant payloads, fn params and returns.
    /// Every resource needs a `close(r: T)` in the module that declares it:
    /// it is what a `return`, a failing `try`, or a `break` abandons the value
    /// to, and there is no sensible default for a thing the world holds once.
    ///
    /// One name is one function per module, so `close` also means one resource
    /// per module. That is a real restriction, and the diagnostic says so
    /// rather than suggesting a definition the language would reject.
    pub fn resolve_resource_cleanups(&mut self, diagnostics: &mut [Vec<Diagnostic>]) {
        for index in 0..self.structs.len() {
            if !self.structs[index].is_resource {
                continue;
            }
            let id = StructId(index as u32);
            let info = &self.structs[index];
            let (module, span, name, is_pub) =
                (info.module, info.span, info.name.clone(), info.is_pub);
            // A module may declare several resources, so `close` is several
            // functions; this resource's is the one that takes it by value.
            let named = self
                .module(module)
                .values
                .get("close")
                .map(|def| def.fns())
                .unwrap_or_default()
                .iter()
                .copied()
                .find(|fn_id| {
                    let info = self.fn_info(*fn_id);
                    info.params.len() == 1
                        && !info.params[0].inout
                        && matches!(info.params[0].ty, Ty::Struct(got, _) if got == id)
                });
            let takes_it = named.is_some();
            if takes_it {
                self.structs[index].close = named;
                if is_pub && !self.fn_info(named.expect("a close")).is_pub {
                    let slot = module.0 as usize - STD_MODULES;
                    diagnostics[slot].push(
                        Diagnostic::error(
                            "resource-close-private",
                            self.fn_info(named.expect("a close")).span,
                            format!("`{name}` is `pub`, so its `close` has to be too"),
                        )
                        .with_fixit(
                            "another module can hold this resource, and needs a way to end it",
                            Vec::new(),
                            Applicability::MaybeIncorrect,
                        ),
                    );
                }
                continue;
            }

            let slot = module.0 as usize - STD_MODULES;
            // A module may hold as many resources as it likes; what this
            // one lacks is a `close` that takes *it*.
            let others = self
                .module(module)
                .values
                .get("close")
                .map(|def| def.fns().len())
                .unwrap_or(0);
            let (message, help) = if others > 0 {
                (
                    format!("no `close` in this module takes a `{name}`"),
                    format!(
                        "write `fn close(r: {name})` — one parameter, by value; a name carries one `close` per resource"
                    ),
                )
            } else {
                (
                    format!("`{name}` is a resource, so this module needs a `close`"),
                    format!(
                        "write `fn close(r: {name})` — a `return` or a failing `try` abandons the value to it"
                    ),
                )
            };
            diagnostics[slot].push(
                Diagnostic::error("resource-without-close", span, message).with_fixit(
                    help,
                    Vec::new(),
                    Applicability::MaybeIncorrect,
                ),
            );
        }
    }

    /// An ordinary opaque type publicly promises `Copy` without exposing its
    /// representation. Make that promise true where the representation is
    /// known instead of letting opacity hide a linear component.
    pub fn validate_opaque_copy_contracts(&self, diagnostics: &mut [Vec<Diagnostic>]) {
        let mut report = |module: ModuleId, span: Span, name: &str| {
            diagnostics[module.0 as usize - STD_MODULES].push(
                Diagnostic::error(
                    "opaque-copy-contract",
                    span,
                    format!(
                        "ordinary opaque type `{name}` promises `Copy`, but its hidden representation is not copyable"
                    ),
                )
                .with_fixit(
                    "represent linear state with an `opaque resource` and public operations",
                    Vec::new(),
                    Applicability::MaybeIncorrect,
                ),
            );
        };

        for (index, info) in self.structs.iter().enumerate() {
            if !info.is_pub || !info.is_opaque || info.is_resource {
                continue;
            }
            let args = (0..info.generics).map(Ty::Param).collect();
            let ty = Ty::Struct(StructId(index as u32), args);
            if !traits::holds_from(self, info.module, &ty, Trait::Copy, &info.bounds) {
                report(info.module, info.name_span, &info.name);
            }
        }
        for (index, info) in self.enums.iter().enumerate() {
            if !info.is_pub || !info.is_opaque {
                continue;
            }
            let args = (0..info.generics).map(Ty::Param).collect();
            let ty = Ty::Enum(EnumId(index as u32), args);
            if !traits::holds_from(self, info.module, &ty, Trait::Copy, &info.bounds) {
                report(info.module, info.name_span, &info.name);
            }
        }
    }

    /// Whether two functions may share a name in one module.
    ///
    /// A dot-call resolves among in-scope functions whose *first parameter*
    /// matches ([spec/05](../../../../docs/spec/05-functions.md)), so two of them
    /// are distinguishable exactly when no single argument could match both.
    /// A function with no parameters has nothing to resolve on, so it is
    /// always alone under its name — which is also why `main` can never be
    /// overloaded.
    /// A `pub` item may not name a private type in its signature.
    ///
    /// Otherwise `pub` means nothing: `pub fn make() -> Closed` hands a private
    /// `Closed` to a module that is refused the name, and every field of it is
    /// readable there. Privacy that a single public function undoes is not
    /// privacy, and the author who wrote `struct` rather than `pub struct` is
    /// the one who should hear about it — at the signature, not at the use.
    pub fn check_public_signatures(&self, module_id: ModuleId, diagnostics: &mut Vec<Diagnostic>) {
        let module = self.module(module_id);
        let mut report = |ty: &Ty, span: Span, what: &str| {
            let mut hidden = Vec::new();
            self.private_types_in(module_id, ty, &mut hidden);
            for name in hidden {
                diagnostics.push(Diagnostic::error(
                    "private-in-public",
                    span,
                    format!(
                        "`{name}` is private to this module, so it cannot appear in {what} — \
                         mark `{name}` `pub`, or keep this out of the module's surface"
                    ),
                ));
            }
        };
        for def in module.values.values() {
            match def {
                ValueDef::Fns(ids) => {
                    for &id in ids {
                        let info = self.fn_info(id);
                        if !info.is_pub {
                            continue;
                        }
                        let what = format!("the signature of `pub fn {}`", info.name);
                        for param in &info.params {
                            report(&param.ty, param.span, &what);
                        }
                        report(&info.ret, info.span, &what);
                    }
                }
                ValueDef::Const(id) => {
                    let info = self.const_info(*id);
                    if let (true, Some(ty)) = (info.is_pub, info.annotation.as_ref()) {
                        report(
                            ty,
                            info.span,
                            &format!("the type of `pub let {}`", info.name),
                        );
                    }
                }
                _ => {}
            }
        }
        for def in module.types.values() {
            match *def {
                TypeDef::Struct(id) => {
                    let info = self.struct_info(id);
                    if !info.is_pub || info.is_opaque {
                        continue;
                    }
                    let what = format!("the fields of `pub struct {}`", info.name);
                    for (_, ty) in &info.fields {
                        report(ty, info.span, &what);
                    }
                }
                TypeDef::Enum(id) => {
                    let info = self.enum_info(id);
                    if !info.is_pub || info.is_opaque {
                        continue;
                    }
                    let what = format!("the payloads of `pub enum {}`", info.name);
                    for (_, payload) in &info.variants {
                        for ty in payload {
                            report(ty, info.span, &what);
                        }
                    }
                }
            }
        }
    }

    /// Names of this module's private types mentioned anywhere in `ty`.
    fn private_types_in(&self, module_id: ModuleId, ty: &Ty, out: &mut Vec<String>) {
        match ty {
            Ty::Struct(id, args) => {
                let info = self.struct_info(*id);
                if info.module == module_id && !info.is_pub && !out.contains(&info.name) {
                    out.push(info.name.clone());
                }
                for arg in args {
                    self.private_types_in(module_id, arg, out);
                }
            }
            Ty::Enum(id, args) => {
                let info = self.enum_info(*id);
                if info.module == module_id && !info.is_pub && !out.contains(&info.name) {
                    out.push(info.name.clone());
                }
                for arg in args {
                    self.private_types_in(module_id, arg, out);
                }
            }
            Ty::List(inner) | Ty::Set(inner) | Ty::Deque(inner) | Ty::Heap(inner) => {
                self.private_types_in(module_id, inner, out)
            }
            Ty::Map(key, value) => {
                self.private_types_in(module_id, key, out);
                self.private_types_in(module_id, value, out);
            }
            Ty::Tuple(parts) => {
                for part in parts {
                    self.private_types_in(module_id, part, out);
                }
            }
            Ty::Fn(params, ret) => {
                for param in params {
                    self.private_types_in(module_id, param, out);
                }
                self.private_types_in(module_id, ret, out);
            }
            _ => {}
        }
    }

    pub fn check_overloads(&self, module_id: ModuleId, diagnostics: &mut Vec<Diagnostic>) {
        for def in self.module(module_id).values.values() {
            let set = def.fns();
            if set.len() < 2 {
                continue;
            }
            for (at, later) in set.iter().enumerate().skip(1) {
                for earlier in &set[..at] {
                    let (a, b) = (&self.fns[earlier.0 as usize], &self.fns[later.0 as usize]);
                    let clash = match (a.params.first(), b.params.first()) {
                        (Some(x), Some(y)) => overlaps(&x.ty, &y.ty),
                        _ => true,
                    };
                    if !clash {
                        continue;
                    }
                    let (why, other) = match (a.params.first(), b.params.first()) {
                        (Some(x), Some(y)) => (
                            format!(
                                "`{}` already takes a first parameter this one could also match",
                                b.name
                            ),
                            {
                                let shown = |ty: &Ty, names: &[String]| {
                                    display(
                                        ty,
                                        &crate::check::types::WithParams {
                                            names: self,
                                            params: names,
                                        },
                                    )
                                };
                                let mine = shown(&x.ty, &a.generic_names);
                                let theirs = shown(&y.ty, &b.generic_names);
                                if mine == theirs {
                                    format!("this one takes {mine} too")
                                } else {
                                    format!("this one takes {mine}, which {theirs} also matches")
                                }
                            },
                        ),
                        _ => (
                            format!("`{}` is already defined, and takes no parameters", b.name),
                            "this one — a name carries several functions only when a first parameter tells them apart".to_string(),
                        ),
                    };
                    let mut diagnostic = Diagnostic::error("duplicate-name", b.name_span, why)
                        .with_fixit(
                            "two functions share a name only when no single argument fits both",
                            Vec::new(),
                            crate::diagnostics::Applicability::MaybeIncorrect,
                        );
                    diagnostic.labels.push(crate::diagnostics::Label {
                        span: a.name_span,
                        message: other,
                    });
                    diagnostics.push(diagnostic);
                }
            }
        }
    }

    /// Publishes the prelude module's public functions, so they are in scope
    /// everywhere without an import — the same standing as `Some` or `print`.
    pub fn is_prelude(&self, module: ModuleId) -> bool {
        self.prelude_module == Some(module)
    }

    pub fn publish_prelude(&mut self, module_id: ModuleId) {
        self.prelude_module = Some(module_id);
        let published: Vec<(String, ValueDef)> = self
            .module(module_id)
            .values
            .iter()
            .filter(|(_, def)| {
                matches!(def, ValueDef::Fns(set) if set.iter().any(|id| self.fn_info(*id).is_pub))
            })
            .map(|(name, def)| (name.clone(), def.clone()))
            .collect();
        for (name, def) in published {
            if let ValueDef::Fns(set) = def {
                self.prelude_fns.insert(name, set);
            }
        }
    }

    pub(crate) fn lower_signatures(
        &mut self,
        module_id: ModuleId,
        module: &ast::Module,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Vec<SignatureTypeCheck> {
        let mut checks = Vec::new();
        for item in &module.items {
            match item {
                ast::Item::Struct(def) => {
                    let Some(TypeDef::Struct(id)) = self.modules[module_id.0 as usize]
                        .types
                        .get(&key_of(&def.name))
                        .copied()
                    else {
                        continue;
                    };
                    if self.structs[id.0 as usize].span != def.span {
                        continue;
                    }
                    let generics: Vec<String> =
                        def.generics.iter().map(|g| g.name.text.clone()).collect();
                    let bounds = self.structs[id.0 as usize].bounds.clone();
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &generics,
                        bounds: &bounds,
                    };
                    let mut fields = Vec::new();
                    for field in &def.fields {
                        if fields.iter().any(|(n, _)| n == &field.name.text) {
                            diagnostics.push(Diagnostic::error(
                                "duplicate-field",
                                field.name.span,
                                format!("field `{}` appears twice", field.name.text),
                            ));
                            continue;
                        }
                        let ty =
                            self.lower_signature_type(scope, field.ty, diagnostics, &mut checks);
                        fields.push((field.name.text.clone(), ty));
                    }
                    self.structs[id.0 as usize].fields = fields;
                }
                ast::Item::Enum(def) => {
                    let Some(TypeDef::Enum(id)) = self.modules[module_id.0 as usize]
                        .types
                        .get(&key_of(&def.name))
                        .copied()
                    else {
                        continue;
                    };
                    if self.enums[id.0 as usize].span != def.span {
                        continue;
                    }
                    let generics: Vec<String> =
                        def.generics.iter().map(|g| g.name.text.clone()).collect();
                    let bounds = self.enums[id.0 as usize].bounds.clone();
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &generics,
                        bounds: &bounds,
                    };
                    let mut variants = Vec::new();
                    for variant in &def.variants {
                        if variants
                            .iter()
                            .any(|(n, _): &(String, _)| n == &variant.name.text)
                        {
                            diagnostics.push(Diagnostic::error(
                                "duplicate-variant",
                                variant.name.span,
                                format!("variant `{}` appears twice", variant.name.text),
                            ));
                            continue;
                        }
                        let payload = variant
                            .payload
                            .iter()
                            .map(|&t| self.lower_signature_type(scope, t, diagnostics, &mut checks))
                            .collect();
                        variants.push((variant.name.text.clone(), payload));
                    }
                    for (index, (name, _)) in variants.iter().enumerate() {
                        self.modules[module_id.0 as usize]
                            .variants
                            .entry(name.clone())
                            .or_default()
                            .push((id, index as u32));
                    }
                    self.enums[id.0 as usize].variants = variants;
                }
                ast::Item::Fn(def) => {
                    let Some(ValueDef::Fns(set)) = self.modules[module_id.0 as usize]
                        .values
                        .get(&key_of(&def.name))
                        .cloned()
                    else {
                        continue;
                    };
                    let Some(id) = set
                        .into_iter()
                        .find(|id| self.fns[id.0 as usize].body == def.body)
                    else {
                        continue;
                    };
                    let generics: Vec<String> =
                        def.generics.iter().map(|g| g.name.text.clone()).collect();
                    let bounds = self.fns[id.0 as usize].bounds.clone();
                    let scope = TypeLoweringScope {
                        module_id,
                        module,
                        generics: &generics,
                        bounds: &bounds,
                    };
                    let nonescaping = super::escape::nonescaping_params(module, def);
                    let mut params = Vec::new();
                    for (index, param) in def.params.iter().enumerate() {
                        let ty =
                            self.lower_signature_type(scope, param.ty, diagnostics, &mut checks);
                        let pattern = module.pat(param.pattern);
                        let label = match &pattern.kind {
                            ast::PatKind::Path {
                                segments,
                                args: None,
                            } if segments.len() == 1 => Some(segments[0].text.clone()),
                            _ => None,
                        };
                        params.push(ParamSig {
                            label,
                            pattern: param.pattern,
                            inout: param.inout,
                            ty,
                            default: param.default,
                            span: pattern.span,
                            nonescaping: nonescaping[index],
                        });
                    }
                    let ret = match def.ret {
                        Some(t) => self.lower_signature_type(scope, t, diagnostics, &mut checks),
                        None => Ty::unit(),
                    };
                    let declared_effects =
                        self.resolve_uses(module_id, def.uses.as_ref(), diagnostics);
                    let effect_params = params
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| matches!(p.ty, Ty::Fn(..)))
                        .map(|(i, _)| i as u32)
                        .collect();
                    let info = &mut self.fns[id.0 as usize];
                    info.params = params;
                    info.ret = ret;
                    info.declared_effects = declared_effects;
                    info.effect_params = effect_params;
                }
                ast::Item::Const(def) => {
                    let Some(ValueDef::Const(id)) = self.modules[module_id.0 as usize]
                        .values
                        .get(&key_of(&def.name))
                        .cloned()
                    else {
                        continue;
                    };
                    if self.consts[id.0 as usize].value != def.value {
                        continue;
                    }
                    let annotation = def.ty.map(|t| {
                        self.lower_signature_type(
                            TypeLoweringScope {
                                module_id,
                                module,
                                generics: &[],
                                bounds: &[],
                            },
                            t,
                            diagnostics,
                            &mut checks,
                        )
                    });
                    self.consts[id.0 as usize].annotation = annotation;
                }
                _ => {}
            }
        }
        checks
    }

    pub(crate) fn validate_signature_types(
        &self,
        module_id: ModuleId,
        checks: Vec<SignatureTypeCheck>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        for check in checks {
            match check {
                SignatureTypeCheck::MapKey {
                    key,
                    bounds,
                    names,
                    span,
                } => self.require_hashable_key(module_id, &key, &bounds, &names, span, diagnostics),
                SignatureTypeCheck::SetElement {
                    element,
                    bounds,
                    names,
                    span,
                } => self.require_hashable_set_element(
                    module_id,
                    &element,
                    &bounds,
                    &names,
                    span,
                    diagnostics,
                ),
                SignatureTypeCheck::Bound {
                    arg,
                    wanted,
                    outer,
                    owner,
                    span,
                } => self.require_type_bound(
                    TypeBoundScope {
                        module_id,
                        bounds: &outer,
                    },
                    &arg,
                    wanted,
                    &owner,
                    span,
                    diagnostics,
                ),
            }
        }
    }

    /// A map key must hash; ADR-0024 excludes `Float` and anything holding one.
    pub fn require_hashable_key(
        &self,
        from: ModuleId,
        key: &Ty,
        bounds: &[BTreeSet<Trait>],
        names: &[String],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let missing = [Trait::Hash, Trait::Copy]
            .into_iter()
            .find(|wanted| !traits::holds_from(self, from, key, *wanted, bounds));
        let Some(missing) = missing else {
            return;
        };
        let culprit =
            traits::blame_from(self, from, key, missing, bounds).unwrap_or_else(|| key.clone());
        // A type parameter is an index in the IR and a name in the source; the
        // author has to be able to recognise the one being complained about.
        let named = crate::check::types::WithParams {
            names: self,
            params: names,
        };
        let shown = display(key, &named);
        let blamed = display(&culprit, &named);
        let detail = if matches!(culprit, Ty::Param(_)) {
            format!("`{blamed}` needs a `{}` bound", missing.name())
        } else if matches!(culprit, Ty::Float) {
            "`Float` is deliberately not hashable; choose an Int or String key".to_string()
        } else {
            format!("`{blamed}` has no hash")
        };
        diagnostics.push(Diagnostic::error(
            "map-key-type",
            span,
            format!("`{shown}` cannot be a map key — {detail}"),
        ));
    }

    pub fn require_hashable_set_element(
        &self,
        from: ModuleId,
        element: &Ty,
        bounds: &[BTreeSet<Trait>],
        names: &[String],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let missing = [Trait::Hash, Trait::Copy]
            .into_iter()
            .find(|wanted| !traits::holds_from(self, from, element, *wanted, bounds));
        let Some(missing) = missing else {
            return;
        };
        let culprit = traits::blame_from(self, from, element, missing, bounds)
            .unwrap_or_else(|| element.clone());
        let named = crate::check::types::WithParams {
            names: self,
            params: names,
        };
        let shown = display(element, &named);
        let blamed = display(&culprit, &named);
        let detail = if matches!(culprit, Ty::Param(_)) {
            format!("`{blamed}` needs a `{}` bound", missing.name())
        } else if matches!(culprit, Ty::Float) {
            "`Float` is deliberately not hashable; choose an Int or String element".to_string()
        } else {
            format!("`{blamed}` has no hash")
        };
        diagnostics.push(Diagnostic::error(
            "set-element-type",
            span,
            format!("`{shown}` cannot be a set element; {detail}"),
        ));
    }

    /// Resolves a written `uses` clause against the declared effect forest.
    fn resolve_uses(
        &self,
        module_id: ModuleId,
        clause: Option<&ast::UsesClause>,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> EffectSet {
        let mut set = EffectSet::new();
        let Some(clause) = clause else { return set };
        for path in &clause.effects {
            let text = path.text();
            let segments: Vec<String> = path
                .segments
                .iter()
                .map(|segment| segment.text.clone())
                .collect();
            match self.resolve_effect(module_id, &segments) {
                Some(id) if !self.effects.visible_to(id, module_id) => {
                    let owner = self
                        .effects
                        .owner(id)
                        .map(|m| self.module(m).name.clone())
                        .unwrap_or_default();
                    let declared_path = self.effects.path(id);
                    diagnostics.push(Diagnostic::error(
                        "private-effect",
                        path.span,
                        format!(
                            "effect `{text}` is private to module `{owner}` — mark it \
                             `pub effect {declared_path}` there to use it here"
                        ),
                    ));
                }
                Some(id) => {
                    set.insert(id);
                }
                None => diagnostics.push(Diagnostic::error(
                    "unknown-effect",
                    path.span,
                    format!(
                        "no effect `{text}` is declared — an effect is declared by the module \
                         that owns its primitives, with `effect {text}`"
                    ),
                )),
            }
        }
        set
    }

    pub fn resolve_effect(
        &self,
        module: ModuleId,
        segments: &[String],
    ) -> Option<effects::EffectId> {
        let text = segments.join(".");
        if let Some(local) = self.effects.lookup_in(module, &text) {
            return Some(local);
        }
        if let Some((binding, rest)) = segments.split_first()
            && !rest.is_empty()
            && let Some(target) = self.module(module).imports.get(binding)
        {
            if target.0 < STD_MODULES as u32 {
                let std_path = format!("{}.{}", self.module(*target).name, rest.join("."));
                if let Some(effect) = self.effects.lookup(&std_path) {
                    return Some(effect);
                }
            } else if let Some(effect) = self.effects.lookup_in(*target, &rest.join(".")) {
                return Some(effect);
            }
        }
        self.effects.lookup(&text)
    }

    /// TypeRef to Ty within a module and a generic scope.
    pub fn lower_type(
        &self,
        module_id: ModuleId,
        module: &ast::Module,
        generics: &[String],
        bounds: &[BTreeSet<Trait>],
        ty: ast::TypeId,
        diagnostics: &mut Vec<Diagnostic>,
    ) -> Ty {
        self.lower_type_with(
            TypeLoweringScope {
                module_id,
                module,
                generics,
                bounds,
            },
            ty,
            diagnostics,
            &mut TypeCheckMode::Immediate,
        )
    }

    fn lower_signature_type(
        &self,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        diagnostics: &mut Vec<Diagnostic>,
        checks: &mut Vec<SignatureTypeCheck>,
    ) -> Ty {
        self.lower_type_with(scope, ty, diagnostics, &mut TypeCheckMode::Deferred(checks))
    }

    fn lower_type_with(
        &self,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        diagnostics: &mut Vec<Diagnostic>,
        checks: &mut TypeCheckMode<'_>,
    ) -> Ty {
        let type_ref = scope.module.ty(ty);
        match &type_ref.kind {
            ast::TypeRefKind::Missing => Ty::Error,
            ast::TypeRefKind::Tuple(elems) => Ty::Tuple(
                elems
                    .iter()
                    .map(|&t| self.lower_type_with(scope, t, diagnostics, checks))
                    .collect(),
            ),
            ast::TypeRefKind::Optional(inner) => {
                self.option_of(self.lower_type_with(scope, *inner, diagnostics, checks))
            }
            ast::TypeRefKind::Fn { params, ret, uses } => {
                if let Some(clause) = uses {
                    diagnostics.push(Diagnostic::error(
                        "effect-in-type",
                        clause.span,
                        "a function type cannot carry an effect row yet — effect-typed \
                         function values arrive with the capability runtime in v0.3",
                    ));
                }
                Ty::Fn(
                    params
                        .iter()
                        .map(|&t| self.lower_type_with(scope, t, diagnostics, checks))
                        .collect(),
                    Box::new(match ret {
                        Some(r) => self.lower_type_with(scope, *r, diagnostics, checks),
                        None => Ty::unit(),
                    }),
                )
            }
            ast::TypeRefKind::Path { segments, args } => {
                let args: Vec<Ty> = args
                    .iter()
                    .map(|&t| self.lower_type_with(scope, t, diagnostics, checks))
                    .collect();
                self.lower_path_type(scope, segments, args, type_ref.span, diagnostics, checks)
            }
        }
    }

    fn lower_path_type(
        &self,
        scope: TypeLoweringScope<'_>,
        segments: &[ast::Name],
        args: Vec<Ty>,
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
        checks: &mut TypeCheckMode<'_>,
    ) -> Ty {
        let TypeLoweringScope {
            module_id,
            generics,
            bounds,
            ..
        } = scope;
        let arity = |expected: usize, name: &str, diagnostics: &mut Vec<Diagnostic>| {
            if args.len() != expected {
                diagnostics.push(Diagnostic::error(
                    "type-arity",
                    span,
                    format!(
                        "`{name}` takes {expected} type argument{}, found {}",
                        if expected == 1 { "" } else { "s" },
                        args.len()
                    ),
                ));
                return false;
            }
            true
        };

        match segments {
            [single] => {
                let name = single.text.as_str();
                if let Some(i) = generics.iter().position(|g| g == name) {
                    if !args.is_empty() {
                        diagnostics.push(Diagnostic::error(
                            "type-arity",
                            span,
                            format!("type parameter `{name}` takes no arguments"),
                        ));
                    }
                    return Ty::Param(i as u32);
                }
                match name {
                    "Int" => return Ty::Int,
                    "Float" => return Ty::Float,
                    "Bool" => return Ty::Bool,
                    "String" => return Ty::Str,
                    "Range" => {
                        if !arity(0, "Range", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Struct(self.range, Vec::new());
                    }
                    "Caps" => {
                        if !arity(0, "Caps", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Struct(self.caps, Vec::new());
                    }
                    "List" => {
                        if !arity(1, "List", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::List(Box::new(args.into_iter().next().unwrap()));
                    }
                    "Map" => {
                        if !arity(2, "Map", diagnostics) {
                            return Ty::Error;
                        }
                        let mut it = args.into_iter();
                        let key = it.next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_hashable_key(
                                module_id,
                                &key,
                                bounds,
                                generics,
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::MapKey {
                                    key: key.clone(),
                                    bounds: bounds.to_vec(),
                                    names: generics.to_vec(),
                                    span,
                                });
                            }
                        }
                        return Ty::Map(Box::new(key), Box::new(it.next().unwrap()));
                    }
                    "Set" => {
                        if !arity(1, "Set", diagnostics) {
                            return Ty::Error;
                        }
                        let elem = args.into_iter().next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_hashable_set_element(
                                module_id,
                                &elem,
                                bounds,
                                generics,
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::SetElement {
                                    element: elem.clone(),
                                    bounds: bounds.to_vec(),
                                    names: generics.to_vec(),
                                    span,
                                });
                            }
                        }
                        return Ty::Set(Box::new(elem));
                    }
                    "Deque" => {
                        if !arity(1, "Deque", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Deque(Box::new(args.into_iter().next().unwrap()));
                    }
                    "Heap" => {
                        if !arity(1, "Heap", diagnostics) {
                            return Ty::Error;
                        }
                        let elem = args.into_iter().next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_type_bound(
                                TypeBoundScope { module_id, bounds },
                                &elem,
                                Trait::Ord,
                                "Heap",
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::Bound {
                                    arg: elem.clone(),
                                    wanted: Trait::Ord,
                                    outer: bounds.to_vec(),
                                    owner: "Heap".to_string(),
                                    span,
                                });
                            }
                        }
                        return Ty::Heap(Box::new(elem));
                    }
                    "Option" => {
                        if !arity(1, "Option", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Enum(self.option, args);
                    }
                    "Result" => {
                        if !arity(2, "Result", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Enum(self.result, args);
                    }
                    "ParseError" => {
                        if !arity(0, "ParseError", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Enum(self.parse_error, vec![]);
                    }
                    "Desc" => {
                        if !arity(1, "Desc", diagnostics) {
                            return Ty::Error;
                        }
                        return Ty::Enum(self.desc, args);
                    }
                    "Task" => {
                        if !arity(1, "Task", diagnostics) {
                            return Ty::Error;
                        }
                        let payload = args.into_iter().next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_type_bound(
                                TypeBoundScope { module_id, bounds },
                                &payload,
                                Trait::Data,
                                "Task",
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::Bound {
                                    arg: payload.clone(),
                                    wanted: Trait::Data,
                                    outer: bounds.to_vec(),
                                    owner: "Task".to_string(),
                                    span,
                                });
                            }
                        }
                        return Ty::Task(Box::new(payload));
                    }
                    "Channel" => {
                        if !arity(1, "Channel", diagnostics) {
                            return Ty::Error;
                        }
                        let payload = args.into_iter().next().unwrap();
                        match checks {
                            TypeCheckMode::Immediate => self.require_type_bound(
                                TypeBoundScope { module_id, bounds },
                                &payload,
                                Trait::Data,
                                "Channel",
                                span,
                                diagnostics,
                            ),
                            TypeCheckMode::Deferred(checks) => {
                                checks.push(SignatureTypeCheck::Bound {
                                    arg: payload.clone(),
                                    wanted: Trait::Data,
                                    outer: bounds.to_vec(),
                                    owner: "Channel".to_string(),
                                    span,
                                });
                            }
                        }
                        return Ty::Chan(Box::new(payload));
                    }
                    _ => {}
                }
                match self.module(module_id).types.get(name) {
                    Some(def) => self.check_def_arity(
                        TypeBoundScope { module_id, bounds },
                        *def,
                        args,
                        span,
                        diagnostics,
                        checks,
                    ),
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "unknown-type",
                            span,
                            format!("cannot find type `{name}`"),
                        ));
                        Ty::Error
                    }
                }
            }
            [alias, type_name] => {
                let Some(&target) = self.module(module_id).imports.get(&alias.text) else {
                    diagnostics.push(Diagnostic::error(
                        "unknown-module",
                        span,
                        format!("`{}` is not an imported module", alias.text),
                    ));
                    return Ty::Error;
                };
                match self.declared_type(target, &type_name.text) {
                    Some(def) => {
                        let visible = match def {
                            TypeDef::Struct(id) => self.struct_info(id).is_pub,
                            TypeDef::Enum(id) => self.enum_info(id).is_pub,
                        };
                        if !visible {
                            diagnostics.push(Diagnostic::error(
                                "private-item",
                                span,
                                format!(
                                    "`{}.{}` is private — mark it `pub` to use it here",
                                    alias.text, type_name.text
                                ),
                            ));
                        }
                        self.check_def_arity(
                            TypeBoundScope { module_id, bounds },
                            def,
                            args,
                            span,
                            diagnostics,
                            checks,
                        )
                    }
                    None => {
                        diagnostics.push(Diagnostic::error(
                            "unknown-type",
                            span,
                            format!("no type `{}` in module `{}`", type_name.text, alias.text),
                        ));
                        Ty::Error
                    }
                }
            }
            _ => {
                diagnostics.push(Diagnostic::error(
                    "unknown-type",
                    span,
                    "types are `Name` or `module.Name`",
                ));
                Ty::Error
            }
        }
    }

    fn check_def_arity(
        &self,
        scope: TypeBoundScope<'_>,
        def: TypeDef,
        args: Vec<Ty>,
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
        checks: &mut TypeCheckMode<'_>,
    ) -> Ty {
        let (expected, name, bounds) = match def {
            TypeDef::Struct(id) => {
                let info = self.struct_info(id);
                (info.generics as usize, info.name.clone(), &info.bounds)
            }
            TypeDef::Enum(id) => {
                let info = self.enum_info(id);
                (info.generics as usize, info.name.clone(), &info.bounds)
            }
        };
        for (arg, wanted) in args.iter().zip(bounds) {
            for &t in wanted {
                match checks {
                    TypeCheckMode::Immediate => {
                        self.require_type_bound(scope, arg, t, &name, span, diagnostics);
                    }
                    TypeCheckMode::Deferred(checks) => {
                        checks.push(SignatureTypeCheck::Bound {
                            arg: arg.clone(),
                            wanted: t,
                            outer: scope.bounds.to_vec(),
                            owner: name.clone(),
                            span,
                        });
                    }
                }
            }
        }
        if args.len() != expected {
            diagnostics.push(Diagnostic::error(
                "type-arity",
                span,
                format!(
                    "`{name}` takes {expected} type argument{}, found {}",
                    if expected == 1 { "" } else { "s" },
                    args.len()
                ),
            ));
            return Ty::Error;
        }
        match def {
            TypeDef::Struct(id) => Ty::Struct(id, args),
            TypeDef::Enum(id) => Ty::Enum(id, args),
        }
    }

    fn require_type_bound(
        &self,
        scope: TypeBoundScope<'_>,
        arg: &Ty,
        wanted: Trait,
        owner: &str,
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        if traits::holds_from(self, scope.module_id, arg, wanted, scope.bounds) {
            return;
        }
        let shown = display(arg, self);
        diagnostics.push(Diagnostic::error(
            "missing-bound",
            span,
            format!(
                "`{shown}` must {} here — `{owner}` needs it — but it does not",
                wanted.requirement()
            ),
        ));
    }
}

fn is_std_builtin(kind: Builtin) -> bool {
    matches!(
        kind,
        Builtin::FsReadText
            | Builtin::FsWriteText
            | Builtin::FsExists
            | Builtin::FsListDir
            | Builtin::EnvArgs
            | Builtin::IoReadLine
            | Builtin::IoEprint
    )
}

/// `<T: Ord, K: Hash>` — the traits a type parameter is bounded by, closed
/// under implication so `T: Ord` never needs `+ Eq` beside it.
/// Whether one argument could match both types.
///
/// This is unifiability with each side's type parameters as its own variables:
/// `(Int, String)` and `(T, T)` do *not* overlap, because no argument is both
/// — a parameter is one variable, not a wildcard at every position it appears.
/// The two signatures have separate parameter spaces, so a binding remembers
/// which side it came from.
fn overlaps(a: &Ty, b: &Ty) -> bool {
    let mut bound: HashMap<(bool, u32), (bool, Ty)> = HashMap::new();
    unifiable(a, true, b, false, &mut bound, 0)
}

/// Follows a parameter's bindings to whatever it stands for.
fn settle(ty: &Ty, side: bool, bound: &HashMap<(bool, u32), (bool, Ty)>) -> (Ty, bool) {
    let mut here = (ty.clone(), side);
    let mut steps = 0;
    while let Ty::Param(index) = here.0 {
        match bound.get(&(here.1, index)) {
            Some((from, ty)) => here = (ty.clone(), *from),
            None => break,
        }
        steps += 1;
        if steps > 64 {
            break;
        }
    }
    here
}

fn unifiable(
    a: &Ty,
    sa: bool,
    b: &Ty,
    sb: bool,
    bound: &mut HashMap<(bool, u32), (bool, Ty)>,
    depth: u32,
) -> bool {
    // A signature is finite, so this is a guard against a pathological one
    // rather than a real recursion bound — and it errs toward "they overlap",
    // which refuses the pair rather than admitting an ambiguous call.
    if depth > 64 {
        return true;
    }
    let (a, sa) = settle(a, sa, bound);
    let (b, sb) = settle(b, sb, bound);
    let next = depth + 1;
    match (&a, &b) {
        (Ty::Param(i), Ty::Param(j)) if sa == sb && i == j => true,
        (Ty::Param(i), _) => {
            bound.insert((sa, *i), (sb, b.clone()));
            true
        }
        (_, Ty::Param(j)) => {
            bound.insert((sb, *j), (sa, a.clone()));
            true
        }
        // A type that already produced a diagnostic must not produce a second.
        (Ty::Error, _) | (_, Ty::Error) => true,
        (Ty::List(x), Ty::List(y)) => unifiable(x, sa, y, sb, bound, next),
        (Ty::Set(x), Ty::Set(y)) | (Ty::Deque(x), Ty::Deque(y)) => {
            unifiable(x, sa, y, sb, bound, next)
        }
        (Ty::Task(x), Ty::Task(y)) => unifiable(x, sa, y, sb, bound, next),
        (Ty::Chan(x), Ty::Chan(y)) => unifiable(x, sa, y, sb, bound, next),
        (Ty::Map(k1, v1), Ty::Map(k2, v2)) => {
            unifiable(k1, sa, k2, sb, bound, next) && unifiable(v1, sa, v2, sb, bound, next)
        }
        (Ty::Tuple(x), Ty::Tuple(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|(x, y)| unifiable(x, sa, y, sb, bound, next))
        }
        (Ty::Fn(p1, r1), Ty::Fn(p2, r2)) => {
            p1.len() == p2.len()
                && p1
                    .iter()
                    .zip(p2)
                    .all(|(x, y)| unifiable(x, sa, y, sb, bound, next))
                && unifiable(r1, sa, r2, sb, bound, next)
        }
        (Ty::Struct(i, x), Ty::Struct(j, y)) => {
            i == j
                && x.iter()
                    .zip(y)
                    .all(|(x, y)| unifiable(x, sa, y, sb, bound, next))
        }
        (Ty::Enum(i, x), Ty::Enum(j, y)) => {
            i == j
                && x.iter()
                    .zip(y)
                    .all(|(x, y)| unifiable(x, sa, y, sb, bound, next))
        }
        _ => a == b,
    }
}

fn resolve_bounds(
    generics: &[ast::GenericParam],
    diagnostics: &mut Vec<Diagnostic>,
) -> Vec<BTreeSet<Trait>> {
    generics
        .iter()
        .map(|param| {
            let mut named = Vec::new();
            for bound in &param.bounds {
                match Trait::parse(&bound.text) {
                    Some(t) => named.push(t),
                    None => diagnostics.push(Diagnostic::error(
                        "unknown-trait",
                        bound.span,
                        format!(
                            "no trait `{}` — v0.2 derives Show, Eq, Ord, Hash, and Data structurally",
                            bound.text
                        ),
                    )),
                }
            }
            traits::close(named)
        })
        .collect()
}

/// The key an item is registered under.
///
/// Normally its name. An item whose name the parser could not read still has a
/// body, and that body still has mistakes in it worth reporting — ADR-0029 says
/// the tree elaborates — so it is registered too, under a key no identifier can
/// spell. Nothing resolves to it, and two of them are not duplicates of each
/// other, because the key is where the missing name would have been.
///
/// Dropping the item instead meant `fn (a: Int) { let b = zzz }` reported only
/// the missing name: the body was never checked at all, which is the common
/// case while someone is typing.
pub fn key_of(name: &ast::Name) -> String {
    if name.text.is_empty() {
        format!("\0{}", name.span.start)
    } else {
        name.text.clone()
    }
}

/// Whether a key is one [key_of] invented, rather than one somebody wrote.
pub fn is_anonymous(key: &str) -> bool {
    key.starts_with('\0')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deeply_nested_linear_shapes_fit_a_small_host_stack() {
        std::thread::Builder::new()
            .stack_size(1024 * 1024)
            .spawn(|| {
                let mut world = World::new();
                world.structs[world.range.0 as usize].is_resource = true;
                world.refresh_resource_shapes();
                let resource = Ty::Struct(world.range, Vec::new());

                let mut wrapped = resource.clone();
                for _ in 0..100_000 {
                    wrapped = Ty::Enum(world.option, vec![wrapped]);
                }
                assert!(world.holds_resource(&wrapped));
                while let Ty::Enum(_, mut args) = wrapped {
                    wrapped = args.pop().expect("the test builds unary Options");
                }

                let mut buried = resource;
                for _ in 0..100_000 {
                    buried = Ty::List(Box::new(buried));
                }
                assert!(world.holds_resource(&buried));
                while let Ty::List(inner) = buried {
                    buried = *inner;
                }
            })
            .expect("small-stack resource worker starts")
            .join()
            .expect("resource shape checks stay off the host stack");
    }
}
