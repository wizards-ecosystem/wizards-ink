//! The bytecode: a register machine whose arithmetic opcodes are chosen from the checked type.

mod failures;

pub use failures::{
    FailureDeclaration, FailureMetadata, FailureProbe, FailureProbePhase, FailureSiteId,
    FailureSiteKind,
};
pub(super) use failures::{
    can_raise_host_error, can_reach_resource_limit, cleanup_boundaries, is_panic_boundary,
};
pub(crate) use wizir::code::{Access, Effects, Need, Tables, call_window};
pub use wizir::code::{
    BodyId, BoundCallDecl, Callee, CaptureSrc, CleanupDrop, CleanupPlan, DictionaryCallDecl, Mode,
    Numeric, Op, Operand, OwnershipClass, ParamDecl, ParamMode, Place, PlanKind, Proj, Reg, Root,
    Writeback,
};
pub(crate) use wizir::{
    binary, constant, instructions, local_operand, local_place, operand, unary,
};

use std::sync::Arc;

use crate::ast::{ClosureId, FormatSpec};
use crate::check::types::{FnId, ModuleId, StructId};
pub(crate) use crate::interp::BuiltinDeclaration;
use crate::numeric::{FixedInt, FloatKind, IntKind, NumKind, RawFloat};
use crate::span::Span;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScalarType {
    Int,
    Float,
    /// An integer domain of at most 64 bits other than `Int`; a 128-bit value is not a scalar slot.
    Fixed(IntKind),
    Raw(FloatKind),
    Bool,
    Unit,
}

impl ScalarType {
    /// The slot representation of a numeric domain, when it has one.
    pub fn of(kind: NumKind) -> Option<Self> {
        match kind {
            NumKind::Int(IntKind::I64) => Some(Self::Int),
            NumKind::Int(kind) if kind.bits() <= 64 => Some(Self::Fixed(kind)),
            NumKind::Int(_) => None,
            NumKind::Raw(kind) => Some(Self::Raw(kind)),
        }
    }
}

impl From<&crate::check::linear::Drop> for CleanupDrop {
    fn from(drop: &crate::check::linear::Drop) -> Self {
        Self {
            slot: drop.slot,
            moved: drop.moved.clone(),
            holds_resource: drop.holds_resource,
        }
    }
}

/// A fixed-width integer or raw float constant, pooled because a 128-bit value would widen `Op`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Number {
    Fixed(FixedInt),
    Raw(RawFloat),
}

impl Number {
    pub fn kind(self) -> NumKind {
        match self {
            Self::Fixed(value) => NumKind::Int(value.kind()),
            Self::Raw(value) => NumKind::Raw(value.kind()),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Decomposition {
    pub nominal: StructId,
    pub fields: Vec<OwnershipClass>,
}

impl Decomposition {
    pub(crate) fn product(&self) -> OwnershipClass {
        self.fields
            .iter()
            .copied()
            .fold(OwnershipClass::Counted, OwnershipClass::max)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureStorage {
    Cell,
    Snapshot,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CaptureDecl {
    pub storage: CaptureStorage,
    pub ownership: OwnershipClass,
}

/// One compiled body: a function, a test, a constant, a default, or a closure.
#[derive(Debug)]
pub struct Body {
    pub failure_metadata: Option<FailureMetadata>,
    pub name: String,
    pub module: ModuleId,
    pub span: Span,
    /// For a closure body, its source-stable site, which survives a REPL recompilation.
    pub site: Option<(ModuleId, ClosureId)>,
    pub params: Vec<ParamDecl>,
    pub captures: Vec<CaptureDecl>,
    pub registers: u32,
    /// Registers `0..persistent` are a session `main`'s local slots, which the next entry reads
    /// again after this one's liveness has ended them.
    pub persistent: u32,
    /// Registers proven to contain only immediate scalar values.
    pub scalar: Vec<bool>,
    /// The one scalar representation a register ever has; a temporary reused across types is `None`.
    pub scalar_types: Vec<Option<ScalarType>>,
    /// Exact scalar representation written by each instruction, when any.
    pub scalar_results: Vec<Option<ScalarType>>,
    /// Per instruction, whether it loads a field whose type is a struct, enum or tuple: a block.
    pub block_fields: Vec<bool>,
    pub result_scalar: Option<ScalarType>,
    pub result_ownership: Vec<OwnershipClass>,
    /// The abnormal-exit plan each instruction names in `Program.cleanups`.
    pub unwind: Vec<u32>,
    /// Maximum dead heap cells this activation may retain for same-frame reuse.
    pub reuse_capacity: u32,
    /// Slots that a non-escaping closure shares, so they live in cells; ascending, for lookup.
    pub cells: Vec<u32>,
    pub code: Vec<Op>,
    /// One span per opcode, so a panic points at source.
    pub spans: Vec<Span>,
    /// A resource's own `close`: once it starts, no cleanup plan hands its argument back to it.
    pub retires_argument: bool,
    /// Per register, the shadow that keeps its value to the block's end when it reaches a
    /// channel at its last use ([ADR-0209]); `Reg::MAX` for none, empty when no register has one.
    pub shadows: Vec<Reg>,
    /// The registers below `shadow_start` are the checker's slots; the shadows are the registers
    /// `shadow_start..shadow_end`.
    pub shadow_start: Reg,
    pub shadow_end: Reg,
    /// The cleanup plans whose every owner is a shadow: nothing to release while none is filled.
    pub shadow_cleanups: Vec<u32>,
    /// Whether a cleanup plan names a copyable owner kept to its block's end ([ADR-0209]).
    pub holds_copies: bool,
    /// Whether a binding's type holds a channel, so its plans may retire one.
    pub holds_channels: bool,
}

impl Body {
    pub(crate) fn param_count(&self) -> u32 {
        self.params.len() as u32
    }

    /// A shadow is an optional owner: it holds a copy only when the run-time test filled it.
    pub(crate) fn is_shadow(&self, reg: Reg) -> bool {
        (self.shadow_start..self.shadow_end).contains(&reg)
    }

    /// The shadow that keeps `reg`'s binding to its block's end, when it has one.
    pub(crate) fn shadow_of(&self, reg: Reg) -> Option<Reg> {
        shadow_in(&self.shadows, reg)
    }

    pub(crate) fn has_linear(&self) -> bool {
        self.params.iter().any(|param| param.ownership.is_linear())
            || self
                .captures
                .iter()
                .any(|capture| capture.ownership.is_linear())
            || self.result_ownership.iter().any(|class| class.is_linear())
    }
}

pub(crate) fn shadow_in(shadows: &[Reg], reg: Reg) -> Option<Reg> {
    shadows
        .get(reg as usize)
        .copied()
        .filter(|&shadow| shadow != Reg::MAX)
}

#[derive(Debug)]
pub struct Program {
    pub(crate) bodies: Vec<Body>,
    pub(crate) decompositions: Vec<Decomposition>,
    pub(crate) dictionary_calls: Vec<DictionaryCallDecl>,
    pub(crate) bound_calls: Vec<BoundCallDecl>,
    /// Each conformance's position among its interface's conformances, the index of its arm.
    pub(crate) conformance_slots: Vec<u32>,
    pub(crate) enum_variant_arities: Vec<Vec<u32>>,
    pub(crate) fns: Vec<BodyId>,
    pub(crate) tests: Vec<BodyId>,
    pub(crate) consts: Vec<BodyId>,
    pub(crate) strings: Vec<String>,
    pub(crate) numbers: Vec<Number>,
    pub(crate) specs: Vec<FormatSpec>,
    pub(crate) paths: Vec<Vec<Proj>>,
    pub(crate) captures: Vec<Vec<CaptureSrc>>,
    pub(crate) writebacks: Vec<Vec<Writeback>>,
    pub(crate) cleanups: Vec<CleanupPlan>,
    /// Closure site to body, so calling a closure value finds its code.
    pub(crate) closure_bodies: std::collections::HashMap<(u32, ClosureId), BodyId>,
    pub(crate) checked_identity: Option<Arc<()>>,
    pub(crate) world: crate::interp::RunWorld,
    pub(crate) main: Option<crate::check::MainEntry>,
    /// What the entry needs, so a launch with no narrowing flags is made from the program alone.
    pub(crate) entry_effects: Vec<String>,
    /// The component declarations of every module, by module and item.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) components: Vec<ComponentSite>,
    /// The binding declarations of every module, by module and item.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) bindings: Vec<BindingSite>,
    pub(crate) locations: crate::interp::Locations,
    #[cfg(not(target_family = "wasm"))]
    pub(crate) identity: Arc<()>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
pub(crate) struct ComponentSite {
    pub(crate) module: ModuleId,
    pub(crate) item: u32,
    pub(crate) declaration: Arc<crate::foreign::declaration::Declaration>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Debug)]
pub(crate) struct BindingSite {
    pub(crate) module: ModuleId,
    pub(crate) item: u32,
    pub(crate) binding: Arc<crate::foreign::binding::Binding>,
}

impl Program {
    /// No frame keeps a dead cell for reuse, which must not change what the program does.
    pub fn without_frame_reuse(&mut self) {
        for body in &mut self.bodies {
            body.reuse_capacity = 0;
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn validate_enum_variant_arities(
        &self,
    ) -> Result<(), crate::interp::ExecutionError> {
        super::verify::verify_enum_variant_arities(self)
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn enum_variant_arity(
        &self,
        id: crate::check::types::EnumId,
        variant: u32,
    ) -> Option<u32> {
        self.enum_variant_arities
            .get(id.0 as usize)?
            .get(variant as usize)
            .copied()
    }

    pub(crate) fn function(&self, callee: Callee) -> Option<FnId> {
        match callee {
            Callee::Fn(id) => Some(id),
            Callee::Dictionary(index) => self
                .dictionary_calls
                .get(index as usize)
                .map(|declaration| declaration.function),
            _ => None,
        }
    }

    pub(crate) fn tables(&self) -> Tables<'_> {
        Tables {
            paths: &self.paths,
            captures: &self.captures,
            cleanups: &self.cleanups,
            writebacks: &self.writebacks,
            bound_calls: &self.bound_calls,
            dictionary_calls: &self.dictionary_calls,
        }
    }

    pub(crate) fn call_window(&self, callee: Callee, count: u32) -> u32 {
        call_window(&self.bound_calls, &self.dictionary_calls, callee, count)
    }

    pub(crate) fn call_params(&self, callee: Callee) -> Option<&[ParamDecl]> {
        match callee {
            Callee::Fn(id) => self
                .fn_body(id)
                .map(|body| self.body(body).params.as_slice()),
            Callee::Dictionary(index) => self
                .dictionary_calls
                .get(index as usize)
                .map(|declaration| declaration.params.as_slice()),
            Callee::Bound(_, index) => self
                .bound_calls
                .get(index as usize)
                .map(|declaration| declaration.params.as_slice()),
            _ => None,
        }
    }

    /// Whether a call's parameter is `read`, so its argument may be borrowed.
    pub(super) fn reads_param(&self, callee: Callee, param: usize) -> bool {
        match callee {
            Callee::Builtin(id) => param == 0 && self.world.builtins[id.0 as usize].row.first_read,
            _ => self
                .call_params(callee)
                .and_then(|params| params.get(param))
                .is_some_and(|param| param.mode == ParamMode::Read),
        }
    }

    pub(super) fn resolve_callee(&self, callee: Callee) -> Callee {
        match callee {
            Callee::Dictionary(_) => {
                Callee::Fn(self.function(callee).expect("a verified dictionary target"))
            }
            _ => callee,
        }
    }

    pub fn bodies(&self) -> &[Body] {
        &self.bodies
    }

    pub fn fn_body(&self, id: FnId) -> Option<BodyId> {
        self.fns.get(id.0 as usize).copied()
    }

    /// The body a closure value runs.
    pub(super) fn closure_target(&self, closure: &crate::interp::value::ClosureValue) -> BodyId {
        *self
            .closure_bodies
            .get(&(closure.module.0, closure.site))
            .expect("a closure value's site has a body")
    }

    /// The body the call at `pc` of `caller` enters, for a named or dictionary callee.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn callee_body(&self, callee: Callee) -> Option<BodyId> {
        self.fns.get(self.function(callee)?.0 as usize).copied()
    }

    pub(super) fn belongs_to(&self, checked: &crate::check::Checked) -> bool {
        self.checked_identity
            .as_ref()
            .is_some_and(|identity| Arc::ptr_eq(identity, checked.execution_identity()))
    }

    pub fn body(&self, id: BodyId) -> &Body {
        &self.bodies[id.0 as usize]
    }

    pub(super) fn intern_string(&mut self, text: &str) -> u32 {
        if let Some(index) = self.strings.iter().position(|string| string == text) {
            return index as u32;
        }
        self.strings.push(text.to_string());
        self.strings.len() as u32 - 1
    }

    pub(super) fn intern_number(&mut self, number: Number) -> u32 {
        if let Some(index) = self.numbers.iter().position(|pooled| *pooled == number) {
            return index as u32;
        }
        self.numbers.push(number);
        self.numbers.len() as u32 - 1
    }

    pub(super) fn intern_spec(&mut self, spec: FormatSpec) -> u32 {
        if let Some(index) = self.specs.iter().position(|pooled| *pooled == spec) {
            return index as u32;
        }
        self.specs.push(spec);
        self.specs.len() as u32 - 1
    }

    pub(super) fn push_captures(&mut self, captures: Vec<CaptureSrc>) -> u32 {
        self.captures.push(captures);
        self.captures.len() as u32 - 1
    }

    pub(super) fn push_writebacks(&mut self, writebacks: Vec<Writeback>) -> u32 {
        if writebacks.is_empty() {
            return 0;
        }
        self.writebacks.push(writebacks);
        self.writebacks.len() as u32 - 1
    }
}

/// Path, writeback and plan entry zero are the shared empty entries.
impl Default for Program {
    fn default() -> Self {
        Self {
            bodies: Vec::new(),
            decompositions: Vec::new(),
            dictionary_calls: Vec::new(),
            bound_calls: Vec::new(),
            conformance_slots: Vec::new(),
            enum_variant_arities: Vec::new(),
            fns: Vec::new(),
            tests: Vec::new(),
            consts: Vec::new(),
            strings: Vec::new(),
            numbers: Vec::new(),
            specs: Vec::new(),
            paths: vec![Vec::new()],
            captures: Vec::new(),
            writebacks: vec![Vec::new()],
            cleanups: vec![CleanupPlan::EMPTY_SCOPE],
            closure_bodies: std::collections::HashMap::new(),
            checked_identity: None,
            world: crate::interp::RunWorld::default(),
            main: None,
            entry_effects: Vec::new(),
            locations: crate::interp::Locations::default(),
            #[cfg(not(target_family = "wasm"))]
            components: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            bindings: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            identity: Arc::new(()),
        }
    }
}

/// A scope plan is its own resume plan.
pub(super) fn resume_plan(cleanups: &[CleanupPlan], plan: u32) -> u32 {
    match cleanups[plan as usize].kind {
        PlanKind::Scope => plan,
        PlanKind::PendingCall { resume } => resume,
    }
}
