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
