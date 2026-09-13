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
    pub(super) fn lower_type_with<M: BootstrapProducer, D: TypeLoweringDiagnostics<M>>(
        &self,
        meter: &M,
        scope: TypeLoweringScope<'_>,
        ty: ast::TypeId,
        diagnostics: &mut D,
        checks: &mut TypeCheckMode<'_>,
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
                        ast::TypeRefKind::Fn { params, ret, uses } => {
                            if let Some(clause) = uses {
                                diagnostics.error(
                                    meter,
                                    "effect-in-type",
                                    clause.span,
                                    format_args!(
                                        "a function type cannot carry an effect row yet: \
                                         effect-typed function values arrive with the capability \
                                         runtime in v0.3"
                                    ),
                                )?;
                            }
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
                        ast::TypeRefKind::Fn { .. } => {
                            let ret = lowering.values.pop().expect("function return type");
                            function(meter, lowering.tail(meter, start)?, ret)?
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
