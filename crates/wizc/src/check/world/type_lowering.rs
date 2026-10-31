use super::bootstrap::materialize::{BootstrapProducer, function, leaf, nominal, tuple, vector};
use super::*;

enum Step {
    Enter(ast::TypeId),
    Finish(ast::TypeId, usize),
    Unit,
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
        assert!(self.pending.is_empty());
        assert_eq!(self.values.len(), 1);
        Ok(self.values.pop().expect("a lowered type"))
    }
}

impl Step {
    fn retirement_work(&self) -> usize {
        match self {
            Self::Enter(_) | Self::Unit => 1,
            Self::Finish(_, _) => 3,
        }
    }
}

impl World {
    /// A function type's written row, held to the one canonical spelling a
    /// `uses` clause has.
    fn lower_row_with<M: BootstrapProducer, D: TypeLoweringDiagnostics<M>>(
        &self,
        meter: &M,
        module_id: ModuleId,
        clause: &ast::UsesClause,
        diagnostics: &mut D,
    ) -> Result<EffectRow, M::Error> {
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
            diagnostics.error(
                meter,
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

    pub(super) fn lower_type_with<M: BootstrapProducer, D: TypeLoweringDiagnostics<M>>(
        &self,
        meter: &M,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        diagnostics: &mut D,
        checks: &mut TypeCheckMode<'_>,
        bare_row: &mut dyn FnMut() -> Result<Row, M::Error>,
    ) -> Result<Ty, M::Error> {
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
                        ast::TypeRefKind::Tuple(elems) => {
                            let start = lowering.values.len();
                            lowering.step(meter, Step::Finish(id, start))?;
                            for elem in elems.iter().rev() {
                                lowering.step(meter, Step::Enter(*elem))?;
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
                                    diagnostics,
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
                            diagnostics,
                            checks,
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

pub(super) trait TypeLoweringDiagnostics<M: Producer> {
    fn error(
        &mut self,
        meter: &M,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), M::Error>;

    fn require_bound(
        &mut self,
        meter: &M,
        world: &World,
        requirement: BoundRequirement<'_>,
    ) -> Result<(), M::Error>;

    fn require_hashable(
        &mut self,
        meter: &M,
        world: &World,
        requirement: HashableRequirement<'_>,
    ) -> Result<(), M::Error>;
}

impl<M: Producer> TypeLoweringDiagnostics<M> for Vec<Diagnostic> {
    fn error(
        &mut self,
        _meter: &M,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), M::Error> {
        self.push(Diagnostic::error(code, span, message.to_string()));
        Ok(())
    }

    fn require_bound(
        &mut self,
        _meter: &M,
        world: &World,
        requirement: BoundRequirement<'_>,
    ) -> Result<(), M::Error> {
        world.require_type_bound(requirement, self);
        Ok(())
    }

    fn require_hashable(
        &mut self,
        _meter: &M,
        world: &World,
        requirement: HashableRequirement<'_>,
    ) -> Result<(), M::Error> {
        match requirement.position {
            HashablePosition::MapKey => world.require_hashable_key(
                requirement.from,
                requirement.ty,
                requirement.bounds,
                requirement.names,
                requirement.span,
                self,
            ),
            HashablePosition::SetElement => world.require_hashable_set_element(
                requirement.from,
                requirement.ty,
                requirement.bounds,
                requirement.names,
                requirement.span,
                self,
            ),
        }
        Ok(())
    }
}

impl TypeLoweringDiagnostics<Controlled<'_>> for TransferredVec<Diagnostic> {
    fn error(
        &mut self,
        meter: &Controlled<'_>,
        code: &'static str,
        span: Span,
        message: std::fmt::Arguments<'_>,
    ) -> Result<(), CompilerError> {
        let diagnostic = retire::diagnostic(meter.0, Severity::Error, code, span, message)?;
        self.push(meter.0, diagnostic)
    }

    fn require_bound(
        &mut self,
        meter: &Controlled<'_>,
        world: &World,
        requirement: BoundRequirement<'_>,
    ) -> Result<(), CompilerError> {
        if let Some(diagnostic) = world.require_type_bound_in(meter.0, requirement)? {
            self.push(meter.0, diagnostic)?;
        }
        Ok(())
    }

    fn require_hashable(
        &mut self,
        meter: &Controlled<'_>,
        world: &World,
        requirement: HashableRequirement<'_>,
    ) -> Result<(), CompilerError> {
        if let Some(diagnostic) = world.require_hashable_in(meter.0, requirement)? {
            self.push(meter.0, diagnostic)?;
        }
        Ok(())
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
        use crate::check::transaction::copy::BeforeImage;
        use crate::compiler_control::materialize::{RetirementPermit, text_eq};

        let meter = Controlled(budget);
        let mut diagnostics = TransferredVec::new(budget)?;
        let owner = RetirementPermit::new(budget, 1)?;
        let signature = owner.try_create(|| {
            let mut names = bootstrap::materialize::vector(&meter)?;
            let mut name_capacity = 0;
            for name in leading_names {
                meter.work(1)?;
                let name = bootstrap::materialize::text_record(&meter, name)?;
                meter.grow(&mut names, &mut name_capacity, 1)?;
                names.push(name);
            }
            for generic in &function.generics {
                meter.work(1)?;
                for name in names.iter_mut().take(leading_names.len()) {
                    if text_eq(budget, name, &generic.name.text)? {
                        meter.work(1)?;
                        name.clear();
                    }
                }
                let name = bootstrap::materialize::text_record(&meter, &generic.name.text)?;
                meter.grow(&mut names, &mut name_capacity, 1)?;
                names.push(name);
            }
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
            let mut witnesses = bootstrap::materialize::vector(&meter)?;
            let mut witness_capacity = 0;
            for witness in leading_witnesses {
                meter.work(1)?;
                let witness = witness.copy_in(budget)?;
                meter.grow(&mut witnesses, &mut witness_capacity, 1)?;
                witnesses.push(witness);
            }
            let own = self.interface_bounds(
                &meter,
                scope,
                meter.index(leading_names.len())?,
                &function.generics,
                true,
                &mut diagnostics,
                &mut checks,
                &mut check_capacity,
            )?;
            for witness in own {
                meter.work(1)?;
                meter.grow(&mut witnesses, &mut witness_capacity, 1)?;
                witnesses.push(witness);
            }
            let mut params = bootstrap::materialize::vector(&meter)?;
            let mut param_capacity = 0;
            for param in &function.params {
                meter.work(1)?;
                let ty = self.lower_parameter_type(
                    &meter,
                    scope,
                    param.ty,
                    param.inout,
                    &mut diagnostics,
                    &mut checks,
                    &mut check_capacity,
                )?;
                meter.grow(&mut params, &mut param_capacity, 1)?;
                params.push(ty);
            }
            let ret = match function.ret {
                Some(ty) => self.lower_signature_type(
                    &meter,
                    scope,
                    ty,
                    &mut diagnostics,
                    &mut checks,
                    &mut check_capacity,
                )?,
                None => {
                    bootstrap::materialize::tuple(&meter, bootstrap::materialize::vector(&meter)?)?
                }
            };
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

    /// TypeRef to Ty within a module and a generic scope; `bare_row` is the
    /// row of a function type written without one.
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
            &mut diagnostics,
            &mut TypeCheckMode::Immediate,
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

    pub(super) fn lower_signature_type<
        M: bootstrap::materialize::BootstrapProducer,
        D: TypeLoweringDiagnostics<M>,
    >(
        &self,
        meter: &M,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        diagnostics: &mut D,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<Ty, M::Error> {
        self.lower_type_with(
            meter,
            scope,
            ty,
            diagnostics,
            &mut TypeCheckMode::Deferred {
                checks,
                capacity: check_capacity,
            },
            &mut || Ok(Row::free()),
        )
    }

    /// A declared parameter's type: a bare function type at its top
    /// forwards whatever the argument does. An `inout` parameter's is a
    /// place the caller keeps, so its row is fixed like any stored one.
    #[expect(clippy::too_many_arguments)]
    pub(super) fn lower_parameter_type<
        M: bootstrap::materialize::BootstrapProducer,
        D: TypeLoweringDiagnostics<M>,
    >(
        &self,
        meter: &M,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        inout: bool,
        diagnostics: &mut D,
        checks: &mut Vec<SignatureTypeCheck>,
        check_capacity: &mut u64,
    ) -> Result<Ty, M::Error> {
        let mut lowered =
            self.lower_signature_type(meter, scope, ty, diagnostics, checks, check_capacity)?;
        meter.work(1)?;
        if let (false, ast::TypeRefKind::Fn { uses: None, .. }, Ty::Fn(_, _, row)) =
            (inout, &scope.module.ty(ty).kind, &mut lowered)
        {
            *row = Row::Forwarded;
        }
        Ok(lowered)
    }

    pub(super) fn lower_path_type_with<
        M: bootstrap::materialize::BootstrapProducer,
        D: TypeLoweringDiagnostics<M>,
    >(
        &self,
        meter: &M,
        scope: TypeLoweringScope<'_>,
        path: LoweredTypePath<'_>,
        diagnostics: &mut D,
        checks: &mut TypeCheckMode<'_>,
    ) -> Result<Ty, M::Error> {
        let LoweredTypePath {
            segments,
            args,
            span,
        } = path;
        let TypeLoweringScope {
            module_id,
            generics,
            bounds,
            ..
        } = scope;
        match segments {
            [single] => {
                let name = single.text.as_str();
                if let Some(index) = generics.iter().position(|generic| generic == name) {
                    if !args.is_empty() {
                        diagnostics.error(
                            meter,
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
                        if !type_arity(meter, args.len(), 0, name, span, diagnostics)? {
                            return invalid_type(meter, args);
                        }
                        let id = match name {
                            "Range" => self.range,
                            "Caps" => self.caps,
                            _ => self.utf8_error,
                        };
                        return bootstrap::materialize::nominal(meter, id, args, Ty::Struct);
                    }
                    "List" | "Set" | "Deque" | "Heap" | "Task" | "Channel" => {
                        if !type_arity(meter, args.len(), 1, name, span, diagnostics)? {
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
                            match checks {
                                TypeCheckMode::Immediate => diagnostics.require_bound(
                                    meter,
                                    self,
                                    BoundRequirement {
                                        scope: TypeBoundScope { module_id, bounds },
                                        arg: &value,
                                        wanted,
                                        owner: name,
                                        span,
                                    },
                                )?,
                                TypeCheckMode::Deferred { checks, capacity } => {
                                    push_bound_check(
                                        meter,
                                        checks,
                                        capacity,
                                        BoundRequirement {
                                            scope: TypeBoundScope { module_id, bounds },
                                            arg: &value,
                                            wanted,
                                            owner: name,
                                            span,
                                        },
                                    )?;
                                }
                            }
                        } else if name == "Set" {
                            match checks {
                                TypeCheckMode::Immediate => diagnostics.require_hashable(
                                    meter,
                                    self,
                                    HashableRequirement {
                                        from: module_id,
                                        ty: &value,
                                        bounds,
                                        names: generics,
                                        span,
                                        position: HashablePosition::SetElement,
                                    },
                                )?,
                                TypeCheckMode::Deferred { checks, capacity } => {
                                    push_set_check(
                                        meter, checks, capacity, &value, bounds, generics, span,
                                    )?;
                                }
                            }
                        }
                        let make = match name {
                            "List" => Ty::List,
                            "Set" => Ty::Set,
                            "Deque" => Ty::Deque,
                            "Heap" => Ty::Heap,
                            "Task" => Ty::Task,
                            "Channel" => Ty::Chan,
                            _ => unreachable!(),
                        };
                        return bootstrap::materialize::unary(meter, value, make);
                    }
                    "Map" => {
                        if !type_arity(meter, args.len(), 2, "Map", span, diagnostics)? {
                            return invalid_type(meter, args);
                        }
                        meter.work(1)?;
                        let mut values = args.into_iter();
                        let key = values.next().expect("a map key");
                        let value = values.next().expect("a map value");
                        match checks {
                            TypeCheckMode::Immediate => diagnostics.require_hashable(
                                meter,
                                self,
                                HashableRequirement {
                                    from: module_id,
                                    ty: &key,
                                    bounds,
                                    names: generics,
                                    span,
                                    position: HashablePosition::MapKey,
                                },
                            )?,
                            TypeCheckMode::Deferred { checks, capacity } => {
                                push_map_check(
                                    meter, checks, capacity, &key, bounds, generics, span,
                                )?;
                            }
                        }
                        return bootstrap::materialize::map(meter, key, value);
                    }
                    "Option" | "Result" | "Desc" | "ParseError" => {
                        let expected = match name {
                            "Option" | "Desc" => 1,
                            "Result" => 2,
                            "ParseError" => 0,
                            _ => unreachable!(),
                        };
                        if !type_arity(meter, args.len(), expected, name, span, diagnostics)? {
                            return invalid_type(meter, args);
                        }
                        let id = match name {
                            "Option" => self.option,
                            "Result" => self.result,
                            "Desc" => self.desc,
                            "ParseError" => self.parse_error,
                            _ => unreachable!(),
                        };
                        return bootstrap::materialize::nominal(meter, id, args, Ty::Enum);
                    }
                    _ => {}
                }
                match self.module(module_id).types.get(name) {
                    Some(def) => self.check_def_arity_with(
                        meter,
                        TypeBoundScope { module_id, bounds },
                        TypeApplication {
                            def: *def,
                            args,
                            span,
                        },
                        diagnostics,
                        checks,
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
                                    .is_some_and(|id| self.interface_info(*id).is_pub)
                            });
                        if interface {
                            diagnostics.error(
                                meter,
                                "interface-as-type",
                                span,
                                format_args!(
                                    "`{name}` is an interface, not a type: a value of any conforming type is taken through a bounded type parameter, as in `fn show<T: {name}>(value: T)`"
                                ),
                            )?;
                        } else {
                            diagnostics.error(
                                meter,
                                "unknown-type",
                                span,
                                format_args!("cannot find type `{name}`"),
                            )?;
                        }
                        invalid_type(meter, args)
                    }
                }
            }
            [alias, type_name] => {
                let Some(&target) = self.module(module_id).imports.get(&alias.text) else {
                    meter.work(meter.add(1, alias.text.len())?)?;
                    if self.module(module_id).marked_imports.contains(&alias.text) {
                        return invalid_type(meter, args);
                    }
                    diagnostics.error(
                        meter,
                        "unknown-module",
                        span,
                        format_args!("`{}` is not an imported module", alias.text),
                    )?;
                    return invalid_type(meter, args);
                };
                match self.declared_type(target, &type_name.text) {
                    Some(def) => {
                        let visible = match def {
                            TypeDef::Struct(id) => self.struct_info(id).is_pub,
                            TypeDef::Enum(id) => self.enum_info(id).is_pub,
                        };
                        if !visible {
                            diagnostics.error(
                                meter,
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
                            TypeBoundScope { module_id, bounds },
                            TypeApplication { def, args, span },
                            diagnostics,
                            checks,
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
                            diagnostics.error(
                                meter,
                                "interface-as-type",
                                span,
                                format_args!(
                                    "`{}.{}` is an interface, not a type: a value of any conforming type is taken through a bounded type parameter",
                                    alias.text, type_name.text
                                ),
                            )?;
                        } else {
                            diagnostics.error(
                                meter,
                                "unknown-type",
                                span,
                                format_args!(
                                    "no type `{}` in module `{}`",
                                    type_name.text, alias.text
                                ),
                            )?;
                        }
                        invalid_type(meter, args)
                    }
                }
            }
            _ => {
                diagnostics.error(
                    meter,
                    "unknown-type",
                    span,
                    format_args!("types are `Name` or `module.Name`"),
                )?;
                invalid_type(meter, args)
            }
        }
    }

    fn check_def_arity_with<
        M: bootstrap::materialize::BootstrapProducer,
        D: TypeLoweringDiagnostics<M>,
    >(
        &self,
        meter: &M,
        scope: TypeBoundScope<'_>,
        application: TypeApplication,
        diagnostics: &mut D,
        checks: &mut TypeCheckMode<'_>,
    ) -> Result<Ty, M::Error> {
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
                match checks {
                    TypeCheckMode::Immediate => diagnostics.require_bound(
                        meter,
                        self,
                        BoundRequirement {
                            scope,
                            arg,
                            wanted: trait_,
                            owner: name,
                            span,
                        },
                    )?,
                    TypeCheckMode::Deferred { checks, capacity } => {
                        push_bound_check(
                            meter,
                            checks,
                            capacity,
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
            }
        }
        if args.len() != expected {
            diagnostics.error(
                meter,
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

    fn require_type_bound(
        &self,
        requirement: BoundRequirement<'_>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let BoundRequirement {
            scope,
            arg,
            wanted,
            owner,
            span,
        } = requirement;
        if traits::holds_from_ordinary(self, scope.module_id, arg, wanted, scope.bounds) {
            return;
        }
        let shown = display(arg, self);
        diagnostics.push(Diagnostic::error(
            "missing-bound",
            span,
            format!(
                "`{shown}` must {} here: `{owner}` needs it, but it does not",
                wanted.requirement()
            ),
        ));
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
}

fn invalid_type<M: Producer>(meter: &M, args: Vec<Ty>) -> Result<Ty, M::Error> {
    prepare_ty_vector_drop(&args, meter)?;
    drop(args);
    bootstrap::materialize::leaf(meter, || Ty::Error)
}

pub(super) fn type_arity<M: Producer, D: TypeLoweringDiagnostics<M>>(
    meter: &M,
    actual: usize,
    expected: usize,
    name: &str,
    span: Span,
    diagnostics: &mut D,
) -> Result<bool, M::Error> {
    if actual == expected {
        return Ok(true);
    }
    diagnostics.error(
        meter,
        "type-arity",
        span,
        format_args!(
            "`{name}` takes {expected} type argument{}, found {actual}",
            if expected == 1 { "" } else { "s" },
        ),
    )?;
    Ok(false)
}

fn push_signature_check<M: Producer>(
    meter: &M,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    check: SignatureTypeCheck,
) -> Result<(), M::Error> {
    meter.grow(checks, capacity, 1)?;
    checks.push(check);
    Ok(())
}

fn push_map_check<M: bootstrap::materialize::BootstrapProducer>(
    meter: &M,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    key: &Ty,
    bounds: &[TraitSet],
    names: &[String],
    span: Span,
) -> Result<(), M::Error> {
    let check = bootstrap::materialize::record(meter, || {
        Ok(SignatureTypeCheck::MapKey {
            key: copy_ty_for_world(key, meter)?,
            bounds: copy_bounds_for_world(bounds, meter)?,
            names: copy_names_for_world(names, meter)?,
            span,
        })
    })?;
    push_signature_check(meter, checks, capacity, check)
}

fn push_set_check<M: bootstrap::materialize::BootstrapProducer>(
    meter: &M,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    element: &Ty,
    bounds: &[TraitSet],
    names: &[String],
    span: Span,
) -> Result<(), M::Error> {
    let check = bootstrap::materialize::record(meter, || {
        Ok(SignatureTypeCheck::SetElement {
            element: copy_ty_for_world(element, meter)?,
            bounds: copy_bounds_for_world(bounds, meter)?,
            names: copy_names_for_world(names, meter)?,
            span,
        })
    })?;
    push_signature_check(meter, checks, capacity, check)
}

pub(super) fn push_bound_check<M: bootstrap::materialize::BootstrapProducer>(
    meter: &M,
    checks: &mut Vec<SignatureTypeCheck>,
    capacity: &mut u64,
    requirement: BoundRequirement<'_>,
) -> Result<(), M::Error> {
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
