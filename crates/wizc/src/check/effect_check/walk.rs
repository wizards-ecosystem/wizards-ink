use super::walker::{Position, Walker};
use super::*;
use crate::ast::{ExprId, ExprKind, StmtKind};
use crate::check::{CallTarget, NameRes, PatRes};
use crate::compiler_control::{
    CompilerError,
    materialize::{Budget, reserve_vec},
};
use crate::span::Span;

enum Step<'a> {
    Expr(ExprId, Position),
    Stmt(&'a ast::Stmt),
    Abandon(Span),
    Structural(ExprId, Position),
    FnValue(ExprId),
    CallTarget(ExprId, Option<ExprId>, Option<CallTarget>),
    Closure {
        expr: ExprId,
        position: Option<Position>,
        outer: FnEffects,
    },
    Deterministic {
        expr: ExprId,
        outer: FnEffects,
    },
}

struct Pending<'a> {
    budget: &'a dyn Budget,
    steps: Vec<Step<'a>>,
    capacity: u64,
}

impl<'a> Pending<'a> {
    fn new(budget: &'a dyn Budget) -> Result<Self, CompilerError> {
        budget.work(1)?;
        budget.nodes(1)?;
        Ok(Self {
            budget,
            steps: Vec::new(),
            capacity: 0,
        })
    }

    fn prepare(&mut self) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let required = self
            .steps
            .len()
            .checked_add(1)
            .ok_or_else(|| self.budget.overflow_error())?;
        reserve_vec(self.budget, &mut self.steps, &mut self.capacity, required)
    }

    fn push(&mut self, make: impl FnOnce() -> Step<'a>) -> Result<(), CompilerError> {
        self.prepare()?;
        let step = make();
        self.budget.poll()?;
        self.steps.push(step);
        Ok(())
    }

    fn extend(
        &mut self,
        steps: impl ExactSizeIterator<Item = Step<'a>>,
    ) -> Result<(), CompilerError> {
        let mut steps = steps;
        for _ in 0..steps.len() {
            self.prepare()?;
            self.steps
                .push(steps.next().expect("a scheduled effect step"));
        }
        self.budget.poll()
    }

    fn next(&mut self) -> Result<Option<Step<'a>>, CompilerError> {
        self.budget.work(1)?;
        if self.steps.is_empty() {
            return Ok(None);
        }
        self.budget.work(1)?;
        Ok(self.steps.pop())
    }

    fn finish(self) -> Result<(), CompilerError> {
        assert!(self.steps.is_empty(), "settled effect steps");
        self.budget.work(1)?;
        self.budget.poll()
    }
}

impl<'a> Walker<'a> {
    pub(super) fn expr(&mut self, expr: ExprId, position: Position) -> Result<(), CompilerError> {
        let mut pending = Pending::new(self.budget)?;
        pending.push(|| Step::Expr(expr, position))?;
        while let Some(step) = pending.next()? {
            match step {
                Step::Expr(expr, position) => self.schedule_expr(expr, position, &mut pending)?,
                Step::Stmt(stmt) => self.schedule_stmt(stmt, &mut pending)?,
                Step::Abandon(span) => self.abandon(span)?,
                Step::Structural(expr, position) => self.place_structural_fn(expr, position)?,
                Step::FnValue(expr) => {
                    self.budget.work(1)?;
                    match &self.ast().expr(expr).kind {
                        ExprKind::Closure { body, .. } => {
                            self.schedule_closure(expr, *body, None, &mut pending)?
                        }
                        ExprKind::Name(_) => {
                            let found = self.name_effects(expr)?;
                            self.effects.absorb_in(self.budget, &found)?;
                            self.retire_effects(found)?;
                        }
                        _ => {
                            self.budget.lookup(4)?;
                            if matches!(
                                self.tables.expr_tys.get(&expr),
                                Some(crate::check::types::Ty::Fn(..))
                            ) {
                                self.effects.unknown = true;
                            }
                        }
                    }
                }
                Step::CallTarget(expr, callee, target) => {
                    self.call_target(expr, callee, target, &mut pending)?
                }
                Step::Closure {
                    expr,
                    position,
                    outer,
                } => {
                    self.pop_scope()?;
                    let found = std::mem::replace(&mut self.effects, outer);
                    match position {
                        Some(position) => self.place_fn_value(expr, position, found)?,
                        None => {
                            self.effects.absorb_in(self.budget, &found)?;
                            self.retire_effects(found)?;
                        }
                    }
                }
                Step::Deterministic { expr, outer } => {
                    let found = std::mem::replace(&mut self.effects, outer);
                    self.check_deterministic_scope(expr, &found)?;
                    self.effects.absorb_in(self.budget, &found)?;
                    self.retire_effects(found)?;
                }
            }
        }
        pending.finish()?;
        self.budget.poll()
    }

    fn schedule_closure(
        &mut self,
        expr: ExprId,
        body: ExprId,
        position: Option<Position>,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let captures = self
            .tables
            .closures
            .get(&expr)
            .map(|info| info.captures.as_slice())
            .unwrap_or(&[]);
        let inner = FnEffects::new_in(self.budget)?;
        self.push_scope(Some(expr), captures, None)?;
        let outer = std::mem::replace(&mut self.effects, inner);
        pending.push(|| Step::Closure {
            expr,
            position,
            outer,
        })?;
        pending.push(|| Step::Expr(body, Position::Value))
    }

    fn schedule_expr(
        &mut self,
        expr: ExprId,
        position: Position,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        self.budget.work(1)?;
        let expression = self.ast().expr(expr);
        pending.push(|| Step::Abandon(expression.span))?;
        match &expression.kind {
            ExprKind::Closure { body, .. } => {
                self.schedule_closure(expr, *body, Some(position), pending)?
            }
            ExprKind::Name(_) => {
                let found = self.name_effects(expr)?;
                self.place_fn_value(expr, position, found)?;
            }
            ExprKind::Call { callee, args, .. } => {
                pending.push(|| Step::Structural(expr, position))?;
                self.schedule_call(expr, Some(*callee), args, None, pending)?;
            }
            ExprKind::MethodCall { base, args, .. } => {
                pending.push(|| Step::Structural(expr, position))?;
                self.schedule_call(expr, None, args, Some(*base), pending)?;
            }
            ExprKind::Field { base, .. } => {
                pending.push(|| Step::Structural(expr, position))?;
                pending.push(|| Step::Expr(*base, Position::Value))?;
            }
            ExprKind::Index { base, index } => {
                pending.push(|| Step::Structural(expr, position))?;
                pending.push(|| Step::Expr(*index, Position::Value))?;
                pending.push(|| Step::Expr(*base, Position::Value))?;
            }
            ExprKind::Range { start, end, .. } => {
                pending.push(|| Step::Expr(*end, Position::Value))?;
                pending.push(|| Step::Expr(*start, Position::Value))?;
            }
            ExprKind::Unary { operand, .. } => {
                pending.push(|| Step::Expr(*operand, Position::Value))?
            }
            ExprKind::Binary { lhs, rhs, .. } => {
                pending.push(|| Step::Expr(*rhs, Position::Value))?;
                pending.push(|| Step::Expr(*lhs, Position::Value))?;
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                if let Some(other) = else_branch {
                    pending.push(|| Step::Expr(*other, position))?;
                }
                pending.push(|| Step::Expr(*then_branch, position))?;
                pending.push(|| Step::Expr(*cond, Position::Value))?;
            }
            ExprKind::Match { scrutinee, arms } => {
                for arm in arms.iter().rev() {
                    self.budget.work(1)?;
                    pending.push(|| Step::Expr(arm.body, position))?;
                    if let Some(guard) = arm.guard {
                        pending.push(|| Step::Expr(guard, Position::Value))?;
                    }
                }
                pending.push(|| Step::Expr(*scrutinee, Position::Value))?;
            }
            ExprKind::Block(block) => {
                if let Some(tail) = block.tail {
                    pending.push(|| Step::Expr(tail, position))?;
                }
                pending.extend(block.stmts.iter().rev().map(Step::Stmt))?;
            }
            ExprKind::Hole | ExprKind::Missing => self.effects.unknown = true,
            ExprKind::Break | ExprKind::Continue => {}
            ExprKind::Return(value) => {
                if let Some(value) = value {
                    pending.push(|| Step::Expr(*value, Position::Value))?;
                }
            }
            ExprKind::Try(inner) => pending.push(|| Step::Expr(*inner, position))?,
            ExprKind::Spawn(thunk) => {
                self.budget.work(1)?;
                let ExprKind::Closure { body, .. } = self.ast().expr(*thunk).kind else {
                    unreachable!("a spawn thunk is a closure")
                };
                self.schedule_closure(*thunk, body, None, pending)?;
            }
            ExprKind::Scope {
                body,
                deterministic,
            } => {
                if *deterministic {
                    let inner = FnEffects::new_in(self.budget)?;
                    let outer = std::mem::replace(&mut self.effects, inner);
                    pending.push(|| Step::Deterministic { expr, outer })?;
                }
                pending.push(|| Step::Expr(*body, Position::Value))?;
            }
            ExprKind::List(elems) | ExprKind::Tuple(elems) => {
                pending.extend(
                    elems
                        .iter()
                        .rev()
                        .map(|&elem| Step::Expr(elem, Position::Value)),
                )?;
            }
            ExprKind::MapLit(entries) => {
                for &(key, value) in entries.iter().rev() {
                    self.budget.work(1)?;
                    pending.push(|| Step::Expr(value, Position::Value))?;
                    pending.push(|| Step::Expr(key, Position::Value))?;
                }
            }
            ExprKind::Str(parts) => {
                for part in parts.iter().rev() {
                    self.budget.work(1)?;
                    if let ast::StrPart::Hole { expr, .. } = part {
                        pending.push(|| Step::Expr(*expr, Position::Value))?;
                    }
                }
            }
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => {}
        }
        Ok(())
    }

    fn schedule_stmt(
        &mut self,
        stmt: &'a ast::Stmt,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        pending.push(|| Step::Abandon(stmt.span))?;
        match &stmt.kind {
            StmtKind::Let { target, value, .. } => {
                self.budget.lookup(4)?;
                let position = match self.tables.pat_res.get(target) {
                    Some(PatRes::Binding(slot)) => Position::Bind(self.scopes.len() - 1, *slot),
                    _ => Position::Value,
                };
                pending.push(|| Step::Expr(*value, position))?;
            }
            StmtKind::Assign { target, value, .. } => {
                self.budget.lookup(4)?;
                let slot = match self.tables.name_res.get(target) {
                    Some(NameRes::Local(slot)) => Some((self.scopes.len() - 1, *slot)),
                    Some(NameRes::Capture(index)) => {
                        self.resolve_capture(self.scopes.len() - 1, *index)?
                    }
                    _ => None,
                };
                match slot {
                    Some((scope, slot)) => {
                        pending.push(|| Step::Expr(*value, Position::Bind(scope, slot)))?
                    }
                    None => {
                        pending.push(|| Step::Expr(*value, Position::Value))?;
                        pending.push(|| Step::Expr(*target, Position::Value))?;
                    }
                }
            }
            StmtKind::Expr(expr) => pending.push(|| Step::Expr(*expr, Position::Value))?,
            StmtKind::Loop(kind) => match kind {
                ast::LoopKind::Iter { iterable, body, .. } => {
                    pending.push(|| Step::Expr(*body, Position::Value))?;
                    pending.push(|| Step::Expr(*iterable, Position::Value))?;
                }
                ast::LoopKind::While { condition, body } => {
                    pending.push(|| Step::Expr(*body, Position::Value))?;
                    pending.push(|| Step::Expr(*condition, Position::Value))?;
                }
                ast::LoopKind::Infinite { body } => {
                    pending.push(|| Step::Expr(*body, Position::Value))?
                }
            },
            StmtKind::Assert { cond, message } => {
                if let Some(message) = message {
                    pending.push(|| Step::Expr(*message, Position::Value))?;
                }
                pending.push(|| Step::Expr(*cond, Position::Value))?;
            }
        }
        Ok(())
    }

    fn schedule_call(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        args: &[ast::Arg],
        receiver: Option<ExprId>,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        self.budget.lookup(4)?;
        let resolved = self.tables.call_res.get(&expr);
        if resolved.is_none() {
            self.effects.unknown = true;
        }
        let poly = match resolved.map(|res| res.target) {
            Some(CallTarget::Fn(id)) => {
                self.budget.work(1)?;
                Some(&self.analysis.fns[id.0 as usize].params)
            }
            _ => None,
        };
        pending.push(|| Step::CallTarget(expr, callee, resolved.map(|res| res.target)))?;
        if let (Some(res), Some(poly)) = (resolved, poly) {
            for &param in poly.iter().rev() {
                self.budget.work(2)?;
                if let Some(crate::check::ArgSource::Default(default)) =
                    res.args.get(param as usize)
                {
                    pending.push(|| Step::FnValue(*default))?;
                }
            }
        }
        self.budget.work(1)?;
        self.budget.nodes(1)?;
        let mut poly_args = Vec::new();
        let mut capacity = 0;
        if let (Some(res), Some(poly)) = (resolved, poly) {
            for &param in poly.iter() {
                self.budget.work(2)?;
                if let Some(crate::check::ArgSource::Given(index)) = res.args.get(param as usize) {
                    self.budget.work(1)?;
                    self.budget.nodes(1)?;
                    let required = poly_args
                        .len()
                        .checked_add(1)
                        .ok_or_else(|| self.budget.overflow_error())?;
                    reserve_vec(self.budget, &mut poly_args, &mut capacity, required)?;
                    poly_args.push(*index as usize);
                }
            }
        }
        for (index, arg) in args.iter().enumerate().rev() {
            self.budget.work(1)?;
            let mut is_poly = false;
            for &given in &poly_args {
                self.budget.work(2)?;
                if given == index {
                    is_poly = true;
                    break;
                }
            }
            let position = if is_poly {
                Position::PolyArg
            } else {
                Position::Value
            };
            pending.push(|| Step::Expr(arg.value, position))?;
        }
        if let Some(base) = receiver {
            let mut is_poly = false;
            if let (Some(res), Some(poly)) = (resolved, poly) {
                for &param in poly.iter() {
                    self.budget.work(2)?;
                    if matches!(
                        res.args.get(param as usize),
                        Some(crate::check::ArgSource::Receiver)
                    ) {
                        is_poly = true;
                        break;
                    }
                }
            }
            let position = if is_poly {
                Position::PolyArg
            } else {
                Position::Value
            };
            pending.push(|| Step::Expr(base, position))?;
        }
        self.retire_sequence(poly_args.len())?;
        Ok(())
    }

    fn call_target(
        &mut self,
        expr: ExprId,
        callee: Option<ExprId>,
        target: Option<CallTarget>,
        pending: &mut Pending<'a>,
    ) -> Result<(), CompilerError> {
        match target {
            Some(CallTarget::Fn(id)) => {
                self.calls.insert_in(self.budget, id)?;
                self.budget.work(1)?;
                self.apply_call_summary(expr, &self.analysis.fns[id.0 as usize])?;
            }
            Some(CallTarget::Builtin(id)) => {
                self.budget.work(1)?;
                let found = self.primitive_summary(self.world.builtin(id).kind)?;
                self.apply_call_summary(expr, &found)?;
                self.retire_effects(found)?;
            }
            Some(CallTarget::Value) | None => {
                if let Some(callee) = callee {
                    pending.push(|| Step::Expr(callee, Position::Callee))?;
                } else {
                    self.effects.unknown = true;
                }
            }
            _ => {}
        }
        if !matches!(target, Some(CallTarget::Value) | None)
            && let Some(callee) = callee
        {
            self.budget.work(1)?;
            if let ExprKind::Field { base, .. } = self.ast().expr(callee).kind {
                pending.push(|| Step::Expr(base, Position::Value))?;
            }
        }
        Ok(())
    }

    fn apply_call_summary(&mut self, expr: ExprId, found: &FnEffects) -> Result<(), CompilerError> {
        self.absorb_direct(found)?;
        for &param in found.cleanup_params.iter() {
            self.budget.work(1)?;
            self.budget.lookup(4)?;
            if let Some(args) = self.tables.call_type_args.get(&expr) {
                self.budget.work(1)?;
                if let Some(ty) = args.get(param as usize) {
                    self.absorb_cleanup(ty)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::CallRes;
    use crate::check::effects::EffectSet;
    use crate::check::types::BuiltinId;
    use crate::check::world::World;
    use crate::compiler_control::CompilerControl;

    fn append(module: &mut ast::Module, kind: ExprKind) -> ExprId {
        let id = ExprId(module.exprs.len() as u32);
        module.exprs.push(ast::Expr {
            kind,
            span: Span::new(0, 0),
        });
        id
    }

    #[test]
    fn nested_closures_and_blocks_keep_effects_on_an_ordinary_stack() {
        std::thread::spawn(|| {
            let world = World::new();
            let print = BuiltinId(
                world
                    .builtins
                    .iter()
                    .position(|builtin| matches!(builtin.kind, world::Builtin::Print))
                    .expect("print builtin") as u32,
            );
            let mut module = ast::Module::default();
            let mut tables = ModuleTables::default();
            let callee = append(&mut module, ExprKind::Name("print".into()));
            let text = append(
                &mut module,
                ExprKind::Str(vec![ast::StrPart::Text("value".into())]),
            );
            let mut expr = append(
                &mut module,
                ExprKind::Call {
                    callee,
                    type_args: Vec::new(),
                    args: vec![ast::Arg {
                        label: None,
                        value: text,
                        is_ref: false,
                    }],
                },
            );
            tables.call_res.insert(
                expr,
                CallRes {
                    target: CallTarget::Builtin(print),
                    args: vec![crate::check::ArgSource::Given(0)],
                },
            );
            for _ in 0..20_000 {
                let body = append(
                    &mut module,
                    ExprKind::Block(ast::Block {
                        stmts: Vec::new(),
                        tail: Some(expr),
                    }),
                );
                let closure = append(
                    &mut module,
                    ExprKind::Closure {
                        params: Vec::new(),
                        ret: None,
                        body,
                    },
                );
                expr = append(&mut module, ExprKind::Spawn(closure));
            }
            let analysis = EffectAnalysis {
                fns: Vec::new(),
                tests: Vec::new(),
            };
            let budget = CompilerControl::new(Default::default());
            let mut walker = Walker::new(
                &budget,
                true,
                &world,
                &module,
                &analysis,
                &tables,
                SlotEffects::new_in(&budget).unwrap(),
            )
            .unwrap();
            walker.enter_test().unwrap();
            walker.expr(expr, Position::Value).unwrap();
            assert_eq!(walker.scopes.len(), 1);
            assert!(walker.diagnostics.is_empty());
            assert!(!walker.effects.unknown);
            assert_eq!(
                walker.effects.ground,
                EffectSet::of([world.effects.lookup("io").unwrap()])
            );
        })
        .join()
        .expect("effect traversal fits the ordinary thread stack");
    }

    #[test]
    fn a_closure_summary_returns_to_its_binding_before_a_later_call() {
        let world = World::new();
        let print = BuiltinId(
            world
                .builtins
                .iter()
                .position(|builtin| matches!(builtin.kind, world::Builtin::Print))
                .expect("print builtin") as u32,
        );
        let mut module = ast::Module::default();
        let mut tables = ModuleTables::default();
        let print_name = append(&mut module, ExprKind::Name("print".into()));
        tables.name_res.insert(print_name, NameRes::Builtin(print));
        let body = append(
            &mut module,
            ExprKind::Call {
                callee: print_name,
                type_args: Vec::new(),
                args: Vec::new(),
            },
        );
        tables.call_res.insert(
            body,
            CallRes {
                target: CallTarget::Builtin(print),
                args: Vec::new(),
            },
        );
        let closure = append(
            &mut module,
            ExprKind::Closure {
                params: Vec::new(),
                ret: None,
                body,
            },
        );
        let stored = append(&mut module, ExprKind::Name("stored".into()));
        tables.name_res.insert(stored, NameRes::Local(7));
        let call = append(
            &mut module,
            ExprKind::Call {
                callee: stored,
                type_args: Vec::new(),
                args: Vec::new(),
            },
        );
        tables.call_res.insert(
            call,
            CallRes {
                target: CallTarget::Value,
                args: Vec::new(),
            },
        );
        let analysis = EffectAnalysis {
            fns: Vec::new(),
            tests: Vec::new(),
        };
        let budget = CompilerControl::new(Default::default());
        let mut walker = Walker::new(
            &budget,
            true,
            &world,
            &module,
            &analysis,
            &tables,
            SlotEffects::new_in(&budget).unwrap(),
        )
        .unwrap();
        walker.enter_test().unwrap();
        walker.expr(closure, Position::Bind(0, 7)).unwrap();
        let io = EffectSet::of([world.effects.lookup("io").unwrap()]);
        assert!(walker.effects.is_empty_in(&budget).unwrap());
        assert_eq!(
            walker
                .slots
                .get_in(&budget, &(None, 7))
                .unwrap()
                .unwrap()
                .ground,
            io
        );
        walker.expr(call, Position::Value).unwrap();
        assert_eq!(walker.scopes.len(), 1);
        assert_eq!(walker.effects.ground, io);
        assert!(!walker.effects.unknown);
        assert!(walker.diagnostics.is_empty());
    }

    #[test]
    fn pending_frames_have_exact_growth_and_disposal_bills() {
        use crate::compiler_control::{CompilerLimits, CompilerUsage};
        for (count, work, storage) in [(0, 3, 64), (1, 6, 160), (5, 22, 448)] {
            for (work_limit, storage_limit, succeeds) in [
                (work, storage, true),
                (work - 1, storage, false),
                (work, storage - 1, false),
            ] {
                let budget = CompilerControl::new(
                    CompilerLimits {
                        work: work_limit,
                        storage: storage_limit,
                        ..CompilerLimits::V1
                    }
                    .validate()
                    .unwrap(),
                );
                let result = (|| {
                    let mut pending = Pending::new(&budget)?;
                    for value in 0..count {
                        pending.push(|| Step::Expr(ExprId(value), Position::Value))?;
                    }
                    for value in (0..count).rev() {
                        assert!(
                            matches!(pending.next()?, Some(Step::Expr(ExprId(found), Position::Value)) if found == value)
                        );
                    }
                    assert!(pending.next()?.is_none());
                    pending.finish()
                })();
                if succeeds {
                    result.unwrap();
                    assert_eq!(
                        budget.usage(),
                        CompilerUsage {
                            work,
                            storage,
                            ..CompilerUsage::default()
                        }
                    );
                } else {
                    let error = result.unwrap_err();
                    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                    assert_eq!(budget.poll(), Err(error));
                }
            }
        }
    }

    #[test]
    fn pending_preparation_precedes_construction_and_cancellation_preserves_capacity() {
        use crate::compiler_control::CompilerLimits;
        let budget = CompilerControl::new(
            CompilerLimits {
                work: 1,
                storage: 64,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut pending = Pending::new(&budget).unwrap();
        assert!(matches!(
            pending.push(|| panic!("refused frames are not constructed")),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert!(pending.steps.is_empty());
        let budget = CompilerControl::new(Default::default());
        let mut pending = Pending::new(&budget).unwrap();
        assert!(matches!(
            pending.push(|| {
                budget.cancel_handle().cancel();
                Step::Expr(ExprId(0), Position::Value)
            }),
            Err(CompilerError::Cancelled)
        ));
        assert!(pending.steps.is_empty());
        assert_eq!(pending.capacity, 4);
        assert_eq!(budget.usage().work, 2);
        assert_eq!(budget.usage().storage, 160);
    }

    #[test]
    fn receiver_given_and_default_arguments_keep_original_execution_order() {
        use crate::check::types::FnId;
        let budget = CompilerControl::new(Default::default());
        let world = World::new();
        let module = ast::Module::default();
        let mut tables = ModuleTables::default();
        tables.call_res.insert(
            ExprId(9),
            CallRes {
                target: CallTarget::Fn(FnId(0)),
                args: vec![
                    crate::check::ArgSource::Default(ExprId(3)),
                    crate::check::ArgSource::Given(0),
                    crate::check::ArgSource::Receiver,
                ],
            },
        );
        let mut summary = FnEffects::new_in(&budget).unwrap();
        for param in [0, 1, 2] {
            summary.params.insert_in(&budget, param).unwrap();
        }
        let analysis = EffectAnalysis {
            fns: vec![summary],
            tests: Vec::new(),
        };
        let args = [
            ast::Arg {
                label: None,
                value: ExprId(1),
                is_ref: false,
            },
            ast::Arg {
                label: None,
                value: ExprId(2),
                is_ref: false,
            },
        ];
        let mut walker = Walker::new(
            &budget,
            false,
            &world,
            &module,
            &analysis,
            &tables,
            SlotEffects::new_in(&budget).unwrap(),
        )
        .unwrap();
        let mut pending = Pending::new(&budget).unwrap();
        walker
            .schedule_call(ExprId(9), None, &args, Some(ExprId(0)), &mut pending)
            .unwrap();
        assert!(matches!(
            pending.next().unwrap(),
            Some(Step::Expr(ExprId(0), Position::PolyArg))
        ));
        assert!(matches!(
            pending.next().unwrap(),
            Some(Step::Expr(ExprId(1), Position::PolyArg))
        ));
        assert!(matches!(
            pending.next().unwrap(),
            Some(Step::Expr(ExprId(2), Position::Value))
        ));
        assert!(matches!(
            pending.next().unwrap(),
            Some(Step::FnValue(ExprId(3)))
        ));
        assert!(matches!(
            pending.next().unwrap(),
            Some(Step::CallTarget(
                ExprId(9),
                None,
                Some(CallTarget::Fn(FnId(0)))
            ))
        ));
        assert!(pending.next().unwrap().is_none());
        pending.finish().unwrap();
        assert!(walker.finish().unwrap().diagnostics.is_empty());
    }
}
