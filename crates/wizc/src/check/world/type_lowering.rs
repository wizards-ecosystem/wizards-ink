use std::fmt;

use crate::ast;
use crate::check::traits::{self, Trait, TraitSet};
use crate::check::transaction::copy::BeforeImage;
use crate::check::transaction::retire::{self, Transferred, TransferredVec};
use crate::check::types::materialize::{Controlled, Materializer, Producer};
use crate::check::types::{EffectRow, ModuleId, Row, Ty, WithParams, display};
use crate::compiler_control::CompilerError;
use crate::compiler_control::materialize::{Budget, RetirementPermit, text_eq};
use crate::diagnostics::{Diagnostic, Severity};
use crate::numeric::{FloatKind, IntKind};
use crate::span::Span;

use super::bootstrap;
use super::bootstrap::materialize::{function, leaf, nominal, tuple, vector};
use super::conformances::{BoundWitness, InterfaceBounds};
use super::{
    RejectedSignature, SignatureTypeCheck, TypeDef, World, copy_bounds_for_world,
    copy_names_for_world, copy_ty_for_world, declarations, prepare_ty_vector_drop, with_display_in,
};

enum Step {
    Enter(ast::TypeId),
    Finish(ast::TypeId, usize),
    Unit,
}

impl Step {
    fn retirement_work(&self) -> usize {
        match self {
            Self::Enter(_) | Self::Unit => 1,
            Self::Finish(_, _) => 3,
        }
    }
}

struct Lowering {
    pending: Vec<Step>,
    pending_capacity: u64,
    values: Vec<Ty>,
    value_capacity: u64,
}

impl Lowering {
    fn new<M: Producer>(meter: &M, ty: ast::TypeId) -> Result<Self, M::Error> {
        let mut lowering = Self {
            pending: vector(meter)?,
            pending_capacity: 0,
            values: vector(meter)?,
            value_capacity: 0,
        };
        lowering.step(meter, Step::Enter(ty))?;
        Ok(lowering)
    }

    fn step<M: Producer>(&mut self, meter: &M, step: Step) -> Result<(), M::Error> {
        meter.grow(&mut self.pending, &mut self.pending_capacity, 1)?;
        meter.prepay_retirement(step.retirement_work())?;
        self.pending.push(step);
        Ok(())
    }

    fn value<M: Producer>(&mut self, meter: &M, value: Ty) -> Result<(), M::Error> {
        meter.grow(&mut self.values, &mut self.value_capacity, 1)?;
        self.values.push(value);
        Ok(())
    }

    fn tail<M: Producer>(&mut self, meter: &M, start: usize) -> Result<Vec<Ty>, M::Error> {
        let mut values = vector(meter)?;
        meter.grow(&mut values, &mut 0, self.values.len() - start)?;
        values.extend(self.values.drain(start..));
        Ok(values)
    }

    fn one<M: Producer>(&mut self, meter: &M, value: Ty) -> Result<Vec<Ty>, M::Error> {
        let mut values = vector(meter)?;
        meter.grow(&mut values, &mut 0, 1)?;
        values.push(value);
        Ok(values)
    }

    fn finish<M: Materializer>(mut self, meter: &M) -> Result<Ty, M::Error> {
        meter.work(2)?;
        meter.poll()?;
        assert!(
            self.pending.is_empty(),
            "a finished lowering has no pending step"
        );
        assert_eq!(self.values.len(), 1);
        Ok(self.values.pop().expect("a lowered type"))
    }
}

#[derive(Clone, Copy)]
pub(super) enum HashablePosition {
    MapKey,
    SetElement,
}

impl HashablePosition {
    fn diagnostic(
        self,
        budget: &dyn Budget,
        span: Span,
        shown: &str,
        blamed: &str,
        culprit: &Ty,
        missing: Trait,
    ) -> Result<Transferred<Diagnostic>, CompilerError> {
        match self {
            Self::MapKey => match culprit {
                Ty::Param(_) => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "map-key-type",
                    span,
                    format_args!(
                        "`{shown}` cannot be a map key: `{blamed}` needs a `{}` bound",
                        missing.name()
                    ),
                ),
                Ty::Float => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "map-key-type",
                    span,
                    format_args!(
                        "`{shown}` cannot be a map key: `Float` is deliberately not hashable; \
                         choose an Int or String key"
                    ),
                ),
                _ => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "map-key-type",
                    span,
                    format_args!("`{shown}` cannot be a map key: `{blamed}` has no hash"),
                ),
            },
            Self::SetElement => match culprit {
                Ty::Param(_) => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "set-element-type",
                    span,
                    format_args!(
                        "`{shown}` cannot be a set element; `{blamed}` needs a `{}` bound",
                        missing.name()
                    ),
                ),
                Ty::Float => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "set-element-type",
                    span,
                    format_args!(
                        "`{shown}` cannot be a set element; `Float` is deliberately not \
                         hashable; choose an Int or String element"
                    ),
                ),
                _ => retire::diagnostic(
                    budget,
                    Severity::Error,
                    "set-element-type",
                    span,
                    format_args!("`{shown}` cannot be a set element; `{blamed}` has no hash"),
                ),
            },
        }
    }
}

pub(super) enum TypeCheckMode<'checks> {
    Immediate,
    Deferred {
        checks: &'checks mut Vec<SignatureTypeCheck>,
        capacity: &'checks mut u64,
    },
}

#[derive(Clone, Copy)]
pub(super) struct TypeLoweringScope<'module> {
    pub(super) module_id: ModuleId,
    pub(super) module: &'module ast::Module,
    pub(super) generics: &'module [String],
    pub(super) bounds: &'module [TraitSet],
}

impl<'module> TypeLoweringScope<'module> {
    pub(super) fn bound_scope(&self) -> TypeBoundScope<'module> {
        TypeBoundScope {
            module_id: self.module_id,
            bounds: self.bounds,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct TypeBoundScope<'bounds> {
    pub(super) module_id: ModuleId,
    pub(super) bounds: &'bounds [TraitSet],
}

#[derive(Clone, Copy)]
pub(super) struct BoundRequirement<'scope> {
    pub(super) scope: TypeBoundScope<'scope>,
    pub(super) arg: &'scope Ty,
    pub(super) wanted: Trait,
    pub(super) owner: &'scope str,
    pub(super) span: Span,
}

#[derive(Clone, Copy)]
pub(super) struct HashableRequirement<'ty> {
    pub(super) from: ModuleId,
    pub(super) ty: &'ty Ty,
    pub(super) bounds: &'ty [TraitSet],
    pub(super) names: &'ty [String],
    pub(super) span: Span,
    pub(super) position: HashablePosition,
}

pub(super) struct LoweredTypePath<'segments> {
    pub(super) segments: &'segments [ast::Name],
    pub(super) args: Vec<Ty>,
    pub(super) span: Span,
}

struct TypeApplication {
    def: TypeDef,
    args: Vec<Ty>,
    span: Span,
}

pub(super) struct TypeLoweringOutput<'output> {
    pub(super) diagnostics: &'output mut TransferredVec<Diagnostic>,
    pub(super) checks: TypeCheckMode<'output>,
}

impl TypeLoweringOutput<'_> {
    pub(super) fn require_bound(
        &mut self,
        meter: &Controlled<'_>,
        world: &World,
        requirement: BoundRequirement<'_>,
    ) -> Result<(), CompilerError> {
        match &mut self.checks {
            TypeCheckMode::Immediate => {
                world.report_missing_bound(meter, requirement, self.diagnostics)
            }
            TypeCheckMode::Deferred { checks, capacity } => {
                push_bound_check(meter, checks, capacity, requirement)
            }
        }
    }

    fn require_hashable(
        &mut self,
        meter: &Controlled<'_>,
        world: &World,
        requirement: HashableRequirement<'_>,
    ) -> Result<(), CompilerError> {
        match &mut self.checks {
            TypeCheckMode::Immediate => {
                world.report_unhashable(meter, requirement, self.diagnostics)
            }
            TypeCheckMode::Deferred { checks, capacity } => {
                push_hashable_check(meter, checks, capacity, requirement)
            }
        }
    }
}

impl World {
    /// A map key must hash; ADR-0024 excludes `Float` and anything holding one.
    pub fn require_hashable_key(
        &self,
        from: ModuleId,
        key: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let missing = [Trait::Hash, Trait::Copy]
            .into_iter()
            .find(|wanted| !traits::holds_from_ordinary(self, from, key, *wanted, bounds));
        let Some(missing) = missing else {
            return;
        };
        let culprit = traits::blame_from_ordinary(self, from, key, missing, bounds)
            .unwrap_or_else(|| key.clone());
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
            format!("`{shown}` cannot be a map key: {detail}"),
        ));
    }

    pub fn require_hashable_set_element(
        &self,
        from: ModuleId,
        element: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let missing = [Trait::Hash, Trait::Copy]
            .into_iter()
            .find(|wanted| !traits::holds_from_ordinary(self, from, element, *wanted, bounds));
        let Some(missing) = missing else {
            return;
        };
        let culprit = traits::blame_from_ordinary(self, from, element, missing, bounds)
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

    pub(in crate::check) fn require_hashable_key_in(
        &self,
        budget: &dyn Budget,
        from: ModuleId,
        key: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        self.require_hashable_in(
            budget,
            HashableRequirement {
                from,
                ty: key,
                bounds,
                names,
                span,
                position: HashablePosition::MapKey,
            },
        )
    }

    pub(in crate::check) fn require_hashable_set_element_in(
        &self,
        budget: &dyn Budget,
        from: ModuleId,
        element: &Ty,
        bounds: &[TraitSet],
        names: &[String],
        span: Span,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        self.require_hashable_in(
            budget,
            HashableRequirement {
                from,
                ty: element,
                bounds,
                names,
                span,
                position: HashablePosition::SetElement,
            },
        )
    }

    #[expect(clippy::too_many_arguments)]
    pub(in crate::check) fn lower_rejected_signature(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        leading_names: &[String],
        leading_bounds: &[TraitSet],
        leading_witnesses: &[BoundWitness],
        function: &ast::RejectedFunction,
    ) -> Result<(RejectedSignature, Transferred<Vec<Diagnostic>>), CompilerError> {
        let meter = Controlled(budget);
        let mut diagnostics = TransferredVec::new(budget)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let signature = owner.try_create(|| {
            let names = rejected_generic_names(&meter, leading_names, &function.generics)?;
            let bounds = declarations::resolve_bounds_after_with(
                &meter,
                module,
                leading_bounds,
                &function.generics,
            )?;
            let scope = TypeLoweringScope {
                module_id,
                module,
                generics: &names,
                bounds: &bounds,
            };
            let mut checks = bootstrap::materialize::vector(&meter)?;
            let mut check_capacity = 0;
            let mut output = TypeLoweringOutput {
                diagnostics: &mut diagnostics,
                checks: TypeCheckMode::Deferred {
                    checks: &mut checks,
                    capacity: &mut check_capacity,
                },
            };
            let witnesses = self.rejected_witnesses(
                &meter,
                scope,
                leading_witnesses,
                &function.generics,
                &mut output,
            )?;
            let mut params = bootstrap::materialize::vector(&meter)?;
            let mut param_capacity = 0;
            for param in &function.params {
                meter.work(1)?;
                let ty =
                    self.lower_parameter_type(&meter, scope, param.ty, param.inout, &mut output)?;
                meter.grow(&mut params, &mut param_capacity, 1)?;
                params.push(ty);
            }
            let ret = self.lower_return_type(&meter, scope, function.ret, &mut output)?;
            let uses = self.resolve_uses_with(
                &meter,
                module_id,
                function.uses.as_ref(),
                &mut diagnostics,
            )?;
            uses.retire_in(budget)?;
            self.validate_signature_types_with(&meter, module_id, checks, &mut diagnostics)?;
            meter.nodes(1)?;
            meter.poll()?;
            Ok::<_, CompilerError>(RejectedSignature {
                names,
                bounds,
                witnesses,
                params,
                ret,
            })
        })?;
        Ok((signature.into_inner(), diagnostics.finish()))
    }

    /// `bare_row` is the row of a function type written without one.
    #[expect(clippy::too_many_arguments)]
    pub(in crate::check) fn lower_type(
        &self,
        budget: &dyn Budget,
        module_id: ModuleId,
        module: &ast::Module,
        generics: &[String],
        bounds: &[TraitSet],
        ty: ast::TypeId,
        bare_row: &mut dyn FnMut() -> Result<Row, CompilerError>,
    ) -> Result<(Ty, Transferred<Vec<Diagnostic>>), CompilerError> {
        let meter = Controlled(budget);
        let mut diagnostics = TransferredVec::new(budget)?;
        let lowered = self.lower_type_with(
            &meter,
            TypeLoweringScope {
                module_id,
                module,
                generics,
                bounds,
            },
            ty,
            &mut TypeLoweringOutput {
                diagnostics: &mut diagnostics,
                checks: TypeCheckMode::Immediate,
            },
            bare_row,
        );
        match lowered {
            Ok(lowered) => {
                budget.poll()?;
                Ok((lowered, diagnostics.finish()))
            }
            Err(error) => {
                let stopped = budget.poll();
                drop(diagnostics);
                stopped?;
                Err(error)
            }
        }
    }

    pub(super) fn lower_signature_type(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        self.lower_type_with(meter, scope, ty, output, &mut || Ok(Row::free()))
    }

    pub(super) fn lower_return_type(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        ret: Option<ast::TypeId>,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        match ret {
            Some(ty) => self.lower_signature_type(meter, scope, ty, output),
            None => tuple(meter, vector(meter)?),
        }
    }

    /// A bare function type at the top of a parameter forwards what the argument does; an `inout` parameter's row is fixed like any stored one.
    pub(super) fn lower_parameter_type(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        inout: bool,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        let mut lowered = self.lower_signature_type(meter, scope, ty, output)?;
        meter.work(1)?;
        if let (false, ast::TypeRefKind::Fn { uses: None, .. }, Ty::Fn(_, _, row)) =
            (inout, &scope.module.ty(ty).kind, &mut lowered)
        {
            *row = Row::Forwarded;
        }
        Ok(lowered)
    }

    pub(super) fn lower_path_type_with(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        path: LoweredTypePath<'_>,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        let LoweredTypePath {
            segments,
            args,
            span,
        } = path;
        match segments {
            [single] => {
                self.lower_bare_type(meter, scope, single.text.as_str(), args, span, output)
            }
            _ => self.lower_qualified_type(
                meter,
                scope,
                LoweredTypePath {
                    segments,
                    args,
                    span,
                },
                output,
            ),
        }
    }

    pub(super) fn report_missing_bound(
        &self,
        meter: &Controlled<'_>,
        requirement: BoundRequirement<'_>,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        if let Some(diagnostic) = self.require_type_bound_in(meter.0, requirement)? {
            diagnostics.push(meter.0, diagnostic)?;
        }
        Ok(())
    }

    pub(super) fn report_unhashable(
        &self,
        meter: &Controlled<'_>,
        requirement: HashableRequirement<'_>,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<(), CompilerError> {
        if let Some(diagnostic) = self.require_hashable_in(meter.0, requirement)? {
            diagnostics.push(meter.0, diagnostic)?;
        }
        Ok(())
    }

    fn require_hashable_in(
        &self,
        budget: &dyn Budget,
        requirement: HashableRequirement<'_>,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        let HashableRequirement {
            from,
            ty,
            bounds,
            names,
            span,
            position,
        } = requirement;
        let missing = if !traits::holds_from_in(budget, self, from, ty, Trait::Hash, bounds)? {
            Some(Trait::Hash)
        } else if !traits::holds_from_in(budget, self, from, ty, Trait::Copy, bounds)? {
            Some(Trait::Copy)
        } else {
            None
        };
        let Some(missing) = missing else {
            return Ok(None);
        };
        let culprit = match traits::blame_from_in(budget, self, from, ty, missing, bounds)? {
            Some(culprit) => culprit,
            None => ty.copy_in(budget)?,
        };
        let named = WithParams {
            names: self,
            params: names,
        };
        with_display_in(ty, &named, budget, |shown| {
            with_display_in(&culprit, &named, budget, |blamed| {
                position
                    .diagnostic(budget, span, shown, blamed, &culprit, missing)
                    .map(Some)
            })
        })
    }

    fn rejected_witnesses(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        leading: &[BoundWitness],
        generics: &[ast::GenericParam],
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Vec<BoundWitness>, CompilerError> {
        let mut witnesses = bootstrap::materialize::vector(meter)?;
        let mut witness_capacity = 0;
        for witness in leading {
            meter.work(1)?;
            let witness = witness.copy_in(meter.0)?;
            meter.grow(&mut witnesses, &mut witness_capacity, 1)?;
            witnesses.push(witness);
        }
        let own = self.interface_bounds(
            meter,
            scope,
            meter.index(scope.generics.len() - generics.len())?,
            generics,
            InterfaceBounds::Allowed,
            output,
        )?;
        for witness in own {
            meter.work(1)?;
            meter.grow(&mut witnesses, &mut witness_capacity, 1)?;
            witnesses.push(witness);
        }
        Ok(witnesses)
    }

    fn lower_type_with(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        output: &mut TypeLoweringOutput<'_>,
        bare_row: &mut dyn FnMut() -> Result<Row, CompilerError>,
    ) -> Result<Ty, CompilerError> {
        let mut lowering = Lowering::new(meter, ty)?;
        while !lowering.pending.is_empty() {
            meter.work(1)?;
            let step = lowering.pending.pop().expect("a pending type");
            meter.work(step.retirement_work())?;
            match step {
                Step::Enter(id) => {
                    let type_ref = scope.module.ty(id);
                    match &type_ref.kind {
                        ast::TypeRefKind::Missing => {
                            let value = leaf(meter, || Ty::Error)?;
                            lowering.value(meter, value)?;
                        }
                        ast::TypeRefKind::Tuple(elements) => {
                            let start = lowering.values.len();
                            lowering.step(meter, Step::Finish(id, start))?;
                            for element in elements.iter().rev() {
                                lowering.step(meter, Step::Enter(*element))?;
                            }
                        }
                        ast::TypeRefKind::Optional(inner) => {
                            let start = lowering.values.len();
                            lowering.step(meter, Step::Finish(id, start))?;
                            lowering.step(meter, Step::Enter(*inner))?;
                        }
                        ast::TypeRefKind::Fn { params, ret, .. } => {
                            let start = lowering.values.len();
                            lowering.step(meter, Step::Finish(id, start))?;
                            lowering.step(meter, ret.map_or(Step::Unit, Step::Enter))?;
                            for param in params.iter().rev() {
                                lowering.step(meter, Step::Enter(*param))?;
                            }
                        }
                        ast::TypeRefKind::Path { args, .. } => {
                            let start = lowering.values.len();
                            lowering.step(meter, Step::Finish(id, start))?;
                            for arg in args.iter().rev() {
                                lowering.step(meter, Step::Enter(*arg))?;
                            }
                        }
                    }
                }
                Step::Finish(id, start) => {
                    let type_ref = scope.module.ty(id);
                    let value = match &type_ref.kind {
                        ast::TypeRefKind::Tuple(_) => tuple(meter, lowering.tail(meter, start)?)?,
                        ast::TypeRefKind::Optional(_) => {
                            let inner = lowering.values.pop().expect("optional inner type");
                            nominal(meter, self.option, lowering.one(meter, inner)?, Ty::Enum)?
                        }
                        ast::TypeRefKind::Fn { uses, .. } => {
                            let ret = lowering.values.pop().expect("function return type");
                            let row = match uses {
                                None => bare_row()?,
                                Some(clause) => Row::Uses(self.lower_row_with(
                                    meter,
                                    scope.module_id,
                                    clause,
                                    output.diagnostics,
                                )?),
                            };
                            function(meter, lowering.tail(meter, start)?, ret, row)?
                        }
                        ast::TypeRefKind::Path { segments, .. } => self.lower_path_type_with(
                            meter,
                            scope,
                            LoweredTypePath {
                                segments,
                                args: lowering.tail(meter, start)?,
                                span: type_ref.span,
                            },
                            output,
                        )?,
                        ast::TypeRefKind::Missing => unreachable!("missing types finish on entry"),
                    };
                    lowering.value(meter, value)?;
                }
                Step::Unit => {
                    let value = tuple(meter, vector(meter)?)?;
                    lowering.value(meter, value)?;
                }
            }
        }
        lowering.finish(meter)
    }

    fn lower_bare_type(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        name: &str,
        args: Vec<Ty>,
        span: Span,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        let generics = scope.generics;
        if let Some(index) = generics.iter().position(|generic| generic == name) {
            if !args.is_empty() {
                report_error(
                    meter,
                    output.diagnostics,
                    "type-arity",
                    span,
                    format_args!("type parameter `{name}` takes no arguments"),
                )?;
            }
            prepare_ty_vector_drop(&args, meter)?;
            return bootstrap::materialize::leaf(meter, || Ty::Param(index as u32));
        }
        let leaf = match name {
            "Float" => Some(Ty::Float),
            "Bool" => Some(Ty::Bool),
            "String" => Some(Ty::Str),
            "Bytes" => Some(Ty::Bytes),
            _ => IntKind::named(name)
                .map(Ty::integer)
                .or_else(|| FloatKind::named(name).map(Ty::Raw)),
        };
        if let Some(ty) = leaf {
            prepare_ty_vector_drop(&args, meter)?;
            return bootstrap::materialize::leaf(meter, || ty);
        }
        match name {
            "Range" | "Caps" | "Utf8Error" => {
                self.lower_standard_struct(meter, name, args, span, output.diagnostics)
            }
            "List" | "Set" | "Deque" | "Heap" | "Task" | "Channel" => {
                self.lower_container_type(meter, scope, name, args, span, output)
            }
            "Map" => self.lower_map_type(meter, scope, args, span, output),
            "Option" | "Result" | "Desc" | "ParseError" => {
                self.lower_standard_enum(meter, name, args, span, output.diagnostics)
            }
            _ => self.lower_declared_type(meter, scope, name, args, span, output),
        }
    }

    fn lower_qualified_type(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        path: LoweredTypePath<'_>,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        let LoweredTypePath {
            segments,
            args,
            span,
        } = path;
        let [alias, type_name] = segments else {
            report_error(
                meter,
                output.diagnostics,
                "unknown-type",
                span,
                format_args!("types are `Name` or `module.Name`"),
            )?;
            return invalid_type(meter, args);
        };
        let module_id = scope.module_id;
        let Some(&target) = self.module(module_id).imports.get(&alias.text) else {
            meter.work(meter.add(1, alias.text.len())?)?;
            if self.module(module_id).marked_imports.contains(&alias.text) {
                return invalid_type(meter, args);
            }
            report_error(
                meter,
                output.diagnostics,
                "unknown-module",
                span,
                format_args!("`{}` is not an imported module", alias.text),
            )?;
            return invalid_type(meter, args);
        };
        match self.declared_type(target, &type_name.text) {
            Some(def) => {
                let visible = match def {
                    TypeDef::Struct(id) => self.struct_info(id).public,
                    TypeDef::Enum(id) => self.enum_info(id).public,
                };
                if !visible {
                    report_error(
                        meter,
                        output.diagnostics,
                        "private-item",
                        span,
                        format_args!(
                            "`{}.{}` is private: mark it `pub` to use it here",
                            alias.text, type_name.text
                        ),
                    )?;
                }
                self.check_def_arity_with(
                    meter,
                    scope.bound_scope(),
                    TypeApplication { def, args, span },
                    output,
                )
            }
            None => {
                meter.work(meter.add(1, type_name.text.len())?)?;
                if self
                    .module(target)
                    .interfaces
                    .get(&type_name.text)
                    .is_some_and(|id| self.interface_info(*id).module == target)
                {
                    report_error(
                        meter,
                        output.diagnostics,
                        "interface-as-type",
                        span,
                        format_args!(
                            "`{}.{}` is an interface, not a type: a value of any conforming type is taken through a bounded type parameter",
                            alias.text, type_name.text
                        ),
                    )?;
                } else {
                    report_error(
                        meter,
                        output.diagnostics,
                        "unknown-type",
                        span,
                        format_args!("no type `{}` in module `{}`", type_name.text, alias.text),
                    )?;
                }
                invalid_type(meter, args)
            }
        }
    }

    fn require_type_bound_in(
        &self,
        budget: &dyn Budget,
        requirement: BoundRequirement<'_>,
    ) -> Result<Option<Transferred<Diagnostic>>, CompilerError> {
        let BoundRequirement {
            scope,
            arg,
            wanted,
            owner,
            span,
        } = requirement;
        if traits::holds_from_in(budget, self, scope.module_id, arg, wanted, scope.bounds)? {
            return Ok(None);
        }
        with_display_in(arg, self, budget, |shown| {
            retire::diagnostic(
                budget,
                Severity::Error,
                "missing-bound",
                span,
                format_args!(
                    "`{shown}` must {} here: `{owner}` needs it, but it does not",
                    wanted.requirement()
                ),
            )
            .map(Some)
        })
    }

    /// A function type's written row, held to the one canonical spelling a `uses` clause has.
    fn lower_row_with(
        &self,
        meter: &Controlled<'_>,
        module_id: ModuleId,
        clause: &ast::UsesClause,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<EffectRow, CompilerError> {
        let set = self.resolve_uses_with(meter, module_id, Some(clause), diagnostics)?;
        let canonical = self.effects.canonical_for(meter, &set)?;
        let spelled = self.effects.render_for(meter, &canonical, false)?;
        let mut written = String::new();
        let mut capacity = 0;
        for (index, path) in clause.effects.iter().enumerate() {
            for (part, segment) in path.segments.iter().enumerate() {
                meter.work(1)?;
                if index != 0 && part == 0 {
                    meter.append(&mut written, &mut capacity, ", ")?;
                }
                if part != 0 {
                    meter.append(&mut written, &mut capacity, ".")?;
                }
                meter.append(&mut written, &mut capacity, &segment.text)?;
            }
        }
        meter.work(written.len().max(spelled.len()))?;
        if written != spelled && canonical.iter().len() != 0 {
            let shown = if canonical.iter().len() > 1 {
                format!("uses ({spelled})")
            } else {
                format!("uses {spelled}")
            };
            report_error(
                meter,
                diagnostics,
                "uncanonical-effects",
                clause.span,
                format_args!("a row has one spelling, sorted and rolled up: write `{shown}`"),
            )?;
        }
        meter.nodes(1)?;
        let ids: Vec<crate::check::effects::EffectId> = canonical.iter().collect();
        meter.work(ids.len())?;
        canonical.prepare_drop(meter)?;
        set.prepare_drop(meter)?;
        Ok(EffectRow::of(&ids))
    }

    fn lower_standard_struct(
        &self,
        meter: &Controlled<'_>,
        name: &str,
        args: Vec<Ty>,
        span: Span,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<Ty, CompilerError> {
        if !type_arity(meter, args.len(), 0, name, span, diagnostics)? {
            return invalid_type(meter, args);
        }
        let id = match name {
            "Range" => self.range,
            "Caps" => self.caps,
            _ => self.utf8_error,
        };
        nominal(meter, id, args, Ty::Struct)
    }

    fn lower_container_type(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        name: &str,
        args: Vec<Ty>,
        span: Span,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        if !type_arity(meter, args.len(), 1, name, span, output.diagnostics)? {
            return invalid_type(meter, args);
        }
        meter.work(1)?;
        let value = args.into_iter().next().expect("one type argument");
        let wanted = match name {
            "Heap" => Some(Trait::Ord),
            "Task" | "Channel" => Some(Trait::Transfer),
            _ => None,
        };
        if let Some(wanted) = wanted {
            output.require_bound(
                meter,
                self,
                BoundRequirement {
                    scope: scope.bound_scope(),
                    arg: &value,
                    wanted,
                    owner: name,
                    span,
                },
            )?;
        } else if name == "Set" {
            output.require_hashable(
                meter,
                self,
                HashableRequirement {
                    from: scope.module_id,
                    ty: &value,
                    bounds: scope.bounds,
                    names: scope.generics,
                    span,
                    position: HashablePosition::SetElement,
                },
            )?;
        }
        let make = match name {
            "List" => Ty::List,
            "Set" => Ty::Set,
            "Deque" => Ty::Deque,
            "Heap" => Ty::Heap,
            "Task" => Ty::Task,
            "Channel" => Ty::Chan,
            _ => unreachable!("a container type name"),
        };
        bootstrap::materialize::unary(meter, value, make)
    }

    fn lower_map_type(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        args: Vec<Ty>,
        span: Span,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        if !type_arity(meter, args.len(), 2, "Map", span, output.diagnostics)? {
            return invalid_type(meter, args);
        }
        meter.work(1)?;
        let mut values = args.into_iter();
        let key = values.next().expect("a map key");
        let value = values.next().expect("a map value");
        output.require_hashable(
            meter,
            self,
            HashableRequirement {
                from: scope.module_id,
                ty: &key,
                bounds: scope.bounds,
                names: scope.generics,
                span,
                position: HashablePosition::MapKey,
            },
        )?;
        bootstrap::materialize::map(meter, key, value)
    }

    fn lower_standard_enum(
        &self,
        meter: &Controlled<'_>,
        name: &str,
        args: Vec<Ty>,
        span: Span,
        diagnostics: &mut TransferredVec<Diagnostic>,
    ) -> Result<Ty, CompilerError> {
        let (expected, id) = match name {
            "Option" => (1, self.option),
            "Desc" => (1, self.desc),
            "Result" => (2, self.result),
            "ParseError" => (0, self.parse_error),
            _ => unreachable!("a standard enum name"),
        };
        if !type_arity(meter, args.len(), expected, name, span, diagnostics)? {
            return invalid_type(meter, args);
        }
        nominal(meter, id, args, Ty::Enum)
    }

    fn lower_declared_type(
        &self,
        meter: &Controlled<'_>,
        scope: TypeLoweringScope<'_>,
        name: &str,
        args: Vec<Ty>,
        span: Span,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        let module_id = scope.module_id;
        match self.module(module_id).types.get(name) {
            Some(def) => self.check_def_arity_with(
                meter,
                scope.bound_scope(),
                TypeApplication {
                    def: *def,
                    args,
                    span,
                },
                output,
            ),
            None => {
                meter.work(meter.add(1, name.len())?)?;
                if self.module(module_id).marked_imports.contains(name) {
                    return invalid_type(meter, args);
                }
                meter.work(meter.add(1, name.len())?)?;
                let interface = self.module(module_id).interfaces.contains_key(name)
                    || self.prelude_module.is_some_and(|prelude| {
                        self.module(prelude)
                            .interfaces
                            .get(name)
                            .is_some_and(|id| self.interface_info(*id).public)
                    });
                if interface {
                    report_error(
                        meter,
                        output.diagnostics,
                        "interface-as-type",
                        span,
                        format_args!(
                            "`{name}` is an interface, not a type: a value of any conforming type is taken through a bounded type parameter, as in `fn show<T: {name}>(value: T)`"
                        ),
                    )?;
                } else {
                    report_error(
                        meter,
                        output.diagnostics,
                        "unknown-type",
                        span,
                        format_args!("cannot find type `{name}`"),
                    )?;
                }
                invalid_type(meter, args)
            }
        }
    }

    fn check_def_arity_with(
        &self,
        meter: &Controlled<'_>,
        scope: TypeBoundScope<'_>,
        application: TypeApplication,
        output: &mut TypeLoweringOutput<'_>,
    ) -> Result<Ty, CompilerError> {
        let TypeApplication { def, args, span } = application;
        let (expected, name, bounds) = match def {
            TypeDef::Struct(id) => {
                let info = self.struct_info(id);
                (info.generics as usize, info.name.as_str(), &info.bounds)
            }
            TypeDef::Enum(id) => {
                let info = self.enum_info(id);
                (info.generics as usize, info.name.as_str(), &info.bounds)
            }
        };
        for (arg, wanted) in args.iter().zip(bounds) {
            for &trait_ in wanted {
                output.require_bound(
                    meter,
                    self,
                    BoundRequirement {
                        scope,
                        arg,
                        wanted: trait_,
                        owner: name,
                        span,
                    },
                )?;
            }
        }
        if args.len() != expected {
            report_error(
                meter,
                output.diagnostics,
                "type-arity",
                span,
                format_args!(
                    "`{name}` takes {expected} type argument{}, found {}",
                    if expected == 1 { "" } else { "s" },
                    args.len()
                ),
            )?;
            return invalid_type(meter, args);
        }
        match def {
            TypeDef::Struct(id) => bootstrap::materialize::nominal(meter, id, args, Ty::Struct),
            TypeDef::Enum(id) => bootstrap::materialize::nominal(meter, id, args, Ty::Enum),
        }
    }
}

pub(super) fn type_arity(
    meter: &Controlled<'_>,
    actual: usize,
    expected: usize,
    name: &str,
    span: Span,
    diagnostics: &mut TransferredVec<Diagnostic>,
) -> Result<bool, CompilerError> {
    if actual == expected {
        return Ok(true);
    }
    report_error(
        meter,
        diagnostics,
        "type-arity",
        span,
        format_args!(
            "`{name}` takes {expected} type argument{}, found {actual}",
            if expected == 1 { "" } else { "s" },
        ),
    )?;
    Ok(false)
}

pub(super) fn report_error(
    meter: &Controlled<'_>,
    diagnostics: &mut TransferredVec<Diagnostic>,
    code: &'static str,
    span: Span,
    message: fmt::Arguments<'_>,
) -> Result<(), CompilerError> {
    let diagnostic = retire::diagnostic(meter.0, Severity::Error, code, span, message)?;
    diagnostics.push(meter.0, diagnostic)
}

fn push_bound_check(
    meter: &Controlled<'_>,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    requirement: BoundRequirement<'_>,
) -> Result<(), CompilerError> {
    let BoundRequirement {
        scope,
        arg,
        wanted,
        owner,
        span,
    } = requirement;
    let check = bootstrap::materialize::record(meter, || {
        Ok(SignatureTypeCheck::Bound {
            arg: copy_ty_for_world(arg, meter)?,
            wanted,
            outer: copy_bounds_for_world(scope.bounds, meter)?,
            owner: bootstrap::materialize::text(meter, owner)?,
            span,
        })
    })?;
    push_signature_check(meter, checks, capacity, check)
}

fn push_hashable_check(
    meter: &Controlled<'_>,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    requirement: HashableRequirement<'_>,
) -> Result<(), CompilerError> {
    let HashableRequirement {
        ty,
        bounds,
        names,
        span,
        position,
        ..
    } = requirement;
    let check = bootstrap::materialize::record(meter, || {
        let ty = copy_ty_for_world(ty, meter)?;
        let bounds = copy_bounds_for_world(bounds, meter)?;
        let names = copy_names_for_world(names, meter)?;
        Ok(match position {
            HashablePosition::MapKey => SignatureTypeCheck::MapKey {
                key: ty,
                bounds,
                names,
                span,
            },
            HashablePosition::SetElement => SignatureTypeCheck::SetElement {
                element: ty,
                bounds,
                names,
                span,
            },
        })
    })?;
    push_signature_check(meter, checks, capacity, check)
}

fn rejected_generic_names(
    meter: &Controlled<'_>,
    leading_names: &[String],
    generics: &[ast::GenericParam],
) -> Result<Vec<String>, CompilerError> {
    let mut names = bootstrap::materialize::vector(meter)?;
    let mut name_capacity = 0;
    for name in leading_names {
        meter.work(1)?;
        let name = bootstrap::materialize::text_record(meter, name)?;
        meter.grow(&mut names, &mut name_capacity, 1)?;
        names.push(name);
    }
    for generic in generics {
        meter.work(1)?;
        for name in names.iter_mut().take(leading_names.len()) {
            if text_eq(meter.0, name, &generic.name.text)? {
                meter.work(1)?;
                name.clear();
            }
        }
        let name = bootstrap::materialize::text_record(meter, &generic.name.text)?;
        meter.grow(&mut names, &mut name_capacity, 1)?;
        names.push(name);
    }
    Ok(names)
}

fn invalid_type(meter: &Controlled<'_>, args: Vec<Ty>) -> Result<Ty, CompilerError> {
    prepare_ty_vector_drop(&args, meter)?;
    drop(args);
    bootstrap::materialize::leaf(meter, || Ty::Error)
}

fn push_signature_check(
    meter: &Controlled<'_>,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    check: SignatureTypeCheck,
) -> Result<(), CompilerError> {
    meter.grow(checks, capacity, 1)?;
    checks.push(check);
    Ok(())
}
