//! The bytecode: a register machine whose arithmetic opcodes are chosen from the checked type.

use std::sync::Arc;

use crate::expr::FormatSpec;
use crate::ids::{ClosureId, FnId, MainEntry, ModuleId, StructId};
use crate::numeric::{FixedInt, FloatKind, IntKind, NumKind, RawFloat};
use crate::run_world::{Locations, RunWorld};
use crate::span::Span;

use super::{
    BodyId, BoundCallDecl, Callee, CaptureSrc, CleanupPlan, ConformanceDecl, DictionaryCallDecl,
    FailureMetadata, Frame, Op, OwnershipClass, ParamDecl, ParamMode, Proj, Reg, Tables, Type,
    TypeId, Types, Typing, Writeback, call_window,
};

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
    pub fn product(&self) -> OwnershipClass {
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
    pub ty: TypeId,
}

/// One compiled body: a function, a test, a constant, a default, or a closure.
#[derive(Debug)]
pub struct Body {
    pub failure_metadata: Option<FailureMetadata>,
    pub name: String,
    pub module: ModuleId,
    pub span: Span,
    /// For a closure body, its source-stable site, which survives a REPL recompilation.
    pub site: Option<(ModuleId, ClosureId, u32)>,
    /// How many type parameters its types may name: its scope's, a closure's or default's being its
    /// lexical function's.
    pub generics: u32,
    pub params: Vec<ParamDecl>,
    pub captures: Vec<CaptureDecl>,
    pub registers: u32,
    /// Registers `0..persistent` are a session `main`'s local slots, which the next entry reads
    /// again after this one's liveness has ended them.
    pub persistent: u32,
    /// The type of each parameter register and, in a session `main`, each persistent one; every
    /// other register enters `Void`.
    pub entry: Vec<Type>,
    /// What every `Return` delivers.
    pub result: TypeId,
    pub result_ownership: Vec<OwnershipClass>,
    /// The abnormal-exit plan each instruction names in `Program.cleanups`.
    pub unwind: Vec<u32>,
    /// Maximum dead heap cells this activation may retain for same-frame reuse.
    pub reuse_capacity: u32,
    /// Slots that a non-escaping closure shares, so they live in cells; ascending, for lookup.
    pub cells: Vec<u32>,
    /// Each cell's one type for the frame's whole life, in `cells`' order.
    pub cell_types: Vec<TypeId>,
    pub code: Vec<Op>,
    /// One span per opcode, so a panic points at source.
    pub spans: Vec<Span>,
    /// Per instruction, the instance of a result its operands leave a type variable of unbound.
    pub annotations: Vec<Option<TypeId>>,
    /// The register types where control arrives other than by falling through.
    pub frames: Vec<Frame>,
    /// What the verifier proves of the registers; not part of the image.
    pub typing: Typing,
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
    /// Whether a binding's type holds a channel, so its plans may retire one.
    pub holds_channels: bool,
}

impl Body {
    pub fn param_count(&self) -> u32 {
        self.params.len() as u32
    }

    /// The span at `pc`, and past the last instruction the body's own.
    pub fn span_at(&self, pc: usize) -> Span {
        self.spans.get(pc).copied().unwrap_or(self.span)
    }

    /// A shadow is an optional owner: it holds a copy only when the run-time test filled it.
    pub fn is_shadow(&self, reg: Reg) -> bool {
        (self.shadow_start..self.shadow_end).contains(&reg)
    }

    /// The shadow that keeps `reg`'s binding to its block's end, when it has one.
    pub fn shadow_of(&self, reg: Reg) -> Option<Reg> {
        shadow_in(&self.shadows, reg)
    }

    /// The binding `shadow` keeps to its block's end, when it is a shadow.
    pub fn shadowed_by(&self, shadow: Reg) -> Option<Reg> {
        if !self.is_shadow(shadow) {
            return None;
        }
        let binding = self.shadows.iter().position(|&kept| kept == shadow)?;
        Reg::try_from(binding).ok()
    }

    pub fn has_linear(&self) -> bool {
        self.params.iter().any(|param| param.ownership.is_linear())
            || self
                .captures
                .iter()
                .any(|capture| capture.ownership.is_linear())
            || self.result_ownership.iter().any(|class| class.is_linear())
    }
}

pub fn shadow_in(shadows: &[Reg], reg: Reg) -> Option<Reg> {
    shadows
        .get(reg as usize)
        .copied()
        .filter(|&shadow| shadow != Reg::MAX)
}

#[derive(Debug)]
pub struct Program {
    pub types: Types,
    pub bodies: Vec<Body>,
    pub decompositions: Vec<Decomposition>,
    pub dictionary_calls: Vec<DictionaryCallDecl>,
    pub bound_calls: Vec<BoundCallDecl>,
    pub conformances: Vec<ConformanceDecl>,
    /// Each conformance's position among its interface's conformances, the index of its arm.
    pub conformance_slots: Vec<u32>,
    pub fns: Vec<BodyId>,
    pub tests: Vec<BodyId>,
    pub consts: Vec<BodyId>,
    pub strings: Vec<String>,
    pub numbers: Vec<Number>,
    pub specs: Vec<FormatSpec>,
    pub paths: Vec<Vec<Proj>>,
    pub captures: Vec<Vec<CaptureSrc>>,
    pub writebacks: Vec<Vec<Writeback>>,
    pub cleanups: Vec<CleanupPlan>,
    /// Closure site to body, so calling a closure value finds its code.
    pub closure_bodies: std::collections::HashMap<(u32, ClosureId, u32), BodyId>,
    pub checked_identity: Option<Arc<()>>,
    pub world: RunWorld,
    pub main: Option<MainEntry>,
    /// The component declarations of every module, by module and item.
    #[cfg(not(target_family = "wasm"))]
    pub components: Vec<ComponentSite>,
    /// The binding declarations of every module, by module and item.
    #[cfg(not(target_family = "wasm"))]
    pub bindings: Vec<BindingSite>,
    pub locations: Locations,
    #[cfg(not(target_family = "wasm"))]
    pub identity: Arc<()>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ComponentSite {
    pub module: ModuleId,
    pub item: u32,
    pub declaration: Arc<crate::foreign::declaration::Declaration>,
}

#[cfg(not(target_family = "wasm"))]
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BindingSite {
    pub module: ModuleId,
    pub item: u32,
    pub binding: Arc<crate::foreign::binding::Binding>,
}

impl Program {
    /// No frame keeps a dead cell for reuse, which must not change what the program does.
    pub fn without_frame_reuse(&mut self) {
        for body in &mut self.bodies {
            body.reuse_capacity = 0;
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub fn validate_enum_variant_arities(&self) -> Result<(), crate::verify::InvalidBytecode> {
        crate::verify::verify_enum_variant_arities(self)
    }

    pub fn enum_variant_arity(&self, id: crate::ids::EnumId, variant: u32) -> Option<u32> {
        let payload = self
            .world
            .enums
            .get(id.0 as usize)?
            .payloads
            .get(variant as usize)?;
        Some(payload.len() as u32)
    }

    pub fn function(&self, callee: Callee) -> Option<FnId> {
        match callee {
            Callee::Fn(id) => Some(id),
            Callee::Dictionary(index) => self
                .dictionary_calls
                .get(index as usize)
                .map(|declaration| declaration.function),
            _ => None,
        }
    }

    pub fn tables(&self) -> Tables<'_> {
        Tables {
            paths: &self.paths,
            captures: &self.captures,
            cleanups: &self.cleanups,
            writebacks: &self.writebacks,
            bound_calls: &self.bound_calls,
            dictionary_calls: &self.dictionary_calls,
        }
    }

    pub fn call_window(&self, callee: Callee, count: u32) -> u32 {
        call_window(&self.bound_calls, &self.dictionary_calls, callee, count)
    }

    pub fn call_params(&self, callee: Callee) -> Option<&[ParamDecl]> {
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
    pub fn reads_param(&self, callee: Callee, param: usize) -> bool {
        match callee {
            Callee::Builtin(id) => param == 0 && self.world.builtins[id.0 as usize].row.first_read,
            _ => self
                .call_params(callee)
                .and_then(|params| params.get(param))
                .is_some_and(|param| param.mode == ParamMode::Read),
        }
    }

    pub fn resolve_callee(&self, callee: Callee) -> Callee {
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

    pub fn main_fn(&self) -> Option<FnId> {
        self.main.map(|entry| entry.function)
    }

    pub fn fn_body(&self, id: FnId) -> Option<BodyId> {
        self.fns.get(id.0 as usize).copied()
    }

    /// The body a closure value of `site` in `module` runs.
    pub fn closure_target(&self, module: ModuleId, site: ClosureId, instance: u32) -> BodyId {
        *self
            .closure_bodies
            .get(&(module.0, site, instance))
            .expect("a closure value's site has a body")
    }

    /// The body a named or dictionary call enters.
    pub fn callee_body(&self, callee: Callee) -> Option<BodyId> {
        self.fns.get(self.function(callee)?.0 as usize).copied()
    }

    pub fn body(&self, id: BodyId) -> &Body {
        &self.bodies[id.0 as usize]
    }

    /// A suspended call has handed its arguments to a callee. Evaluating a default
    /// or a constant still leaves the surrounding call's pending arguments here.
    pub fn suspended_plan(&self, caller: BodyId, pc: u32) -> u32 {
        let body = self.body(caller);
        let plan = body.unwind[pc as usize];
        match body.code[pc as usize] {
            Op::Call(..) | Op::Cleanup(..) | Op::MapLit(..) => {
                super::resume_plan(&self.cleanups, plan)
            }
            // Default evaluation, constant lookup and scope retirement keep the caller's owners.
            _ => plan,
        }
    }

    pub fn intern_string(&mut self, text: &str) -> u32 {
        if let Some(index) = self.strings.iter().position(|string| string == text) {
            return index as u32;
        }
        self.strings.push(text.to_string());
        self.strings.len() as u32 - 1
    }

    pub fn intern_number(&mut self, number: Number) -> u32 {
        if let Some(index) = self.numbers.iter().position(|pooled| *pooled == number) {
            return index as u32;
        }
        self.numbers.push(number);
        self.numbers.len() as u32 - 1
    }

    pub fn intern_spec(&mut self, spec: FormatSpec) -> u32 {
        if let Some(index) = self.specs.iter().position(|pooled| *pooled == spec) {
            return index as u32;
        }
        self.specs.push(spec);
        self.specs.len() as u32 - 1
    }

    pub fn push_captures(&mut self, captures: Vec<CaptureSrc>) -> u32 {
        self.captures.push(captures);
        self.captures.len() as u32 - 1
    }

    pub fn push_writebacks(&mut self, writebacks: Vec<Writeback>) -> u32 {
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
            types: Types::default(),
            bodies: Vec::new(),
            decompositions: Vec::new(),
            dictionary_calls: Vec::new(),
            bound_calls: Vec::new(),
            conformances: Vec::new(),
            conformance_slots: Vec::new(),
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
            world: RunWorld::default(),
            main: None,
            locations: Locations::default(),
            #[cfg(not(target_family = "wasm"))]
            components: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            bindings: Vec::new(),
            #[cfg(not(target_family = "wasm"))]
            identity: Arc::new(()),
        }
    }
}
